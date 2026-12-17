//! 缺少原生菜单时，沿用 MiDropShellExtForWindows11 的本地消息格式。
use anyhow::{Context, Result, bail, ensure};
use mipcplus::patches::midrop::Client;
use mipcplus_midrop::selection::Selection;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::WindowsAndMessaging::{
            FindWindowExW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT,
            SendMessageTimeoutW, WM_COPYDATA,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

fn owner(hwnd: HWND) -> Option<PathBuf> {
    let mut pid = 0;
    // SAFETY: 只查询窗口所属映像路径，不读取目标进程的内存。
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = vec![0; 32768];
        let mut len = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        Some(PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    }
}

fn matches_owner(hwnd: HWND, receivers: &[PathBuf]) -> bool {
    let Some(found) = owner(hwnd).and_then(|p| p.canonicalize().ok()) else {
        return false;
    };
    receivers
        .iter()
        .any(|candidate| candidate.canonicalize().is_ok_and(|path| path == found))
}

fn window(receivers: &[PathBuf], classes: &[PCWSTR]) -> Option<HWND> {
    for &class in classes {
        let mut previous = None;
        for _ in 0..32 {
            let Ok(next) = (unsafe { FindWindowExW(None, previous, class, PCWSTR::null()) }) else {
                break;
            };
            if matches_owner(next, receivers) {
                return Some(next);
            }
            previous = Some(next);
        }
    }
    None
}

pub(super) fn send(client: &Client, files: &Selection) -> Result<()> {
    send_to(
        client,
        files,
        &[w!("XiaomiPCManager"), w!("MiPcContinuity")],
    )
}

fn send_to(client: &Client, files: &Selection, classes: &[PCWSTR]) -> Result<()> {
    if window(&client.receivers, classes).is_none() {
        // 仅在用户主动选择互传时启动客户端。启动器可能将工作交给子进程后退出。
        let _launcher = Command::new(&client.launcher)
            .spawn()
            .context("无法启动小米互联客户端")?;
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(hwnd) = window(&client.receivers, classes) {
            return notify(hwnd, &client.receivers, files);
        }
        if Instant::now() >= deadline {
            bail!("未找到可确认身份的小米互传窗口，请检查客户端是否已启动");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn notify(hwnd: HWND, receivers: &[PathBuf], files: &Selection) -> Result<()> {
    ensure!(
        matches_owner(hwnd, receivers),
        "互传窗口已发生变化，请重新发送"
    );
    let data = COPYDATASTRUCT {
        dwData: 0,
        cbData: u32::try_from(std::mem::size_of_val(files.units()))?,
        lpData: files.units().as_ptr().cast_mut().cast(),
    };
    // SAFETY: 消息用同步调用发送，整个调用期间数据和 UTF-16 缓冲区都存活且只读。
    // 客户端可能返回 0，沿用原协议只判断消息是否送达；不自动重发。
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(1),
            LPARAM(std::ptr::from_ref(&data) as isize),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            5000,
            None,
        )
    };
    ensure!(sent.0 != 0, "小米互传没有响应，请检查客户端状态");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::{
        Foundation::LRESULT, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
    };

    thread_local! {
        static RECEIVED: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn receive(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_COPYDATA {
            let data = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
            if w.0 == 1 && data.dwData == 0 && data.cbData.is_multiple_of(2) {
                let units = unsafe {
                    std::slice::from_raw_parts(data.lpData.cast::<u16>(), data.cbData as usize / 2)
                };
                RECEIVED.with_borrow_mut(|saved| saved.extend_from_slice(units));
            }
            return LRESULT(1);
        }
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    #[test]
    fn only_an_expected_local_receiver_can_get_the_protocol_payload() -> Result<()> {
        let files = Selection::from_paths([r"D:\中文 & 1.jpg", r"C:\two\目录"])?;
        // 使用专属窗口类和隐藏的顶层窗口，走真实查找流程，绝不向小米客户端发送。
        unsafe {
            let class = WNDCLASSW {
                lpszClassName: w!("MIPCPlus.Share.Test.Receiver"),
                lpfnWndProc: Some(receive),
                hInstance: GetModuleHandleW(None)?.into(),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            assert!(notify(hwnd, &["wrong.exe".into()], &files).is_err());
            RECEIVED.with_borrow(|saved| assert!(saved.is_empty()));
            let client = Client {
                launcher: PathBuf::new(),
                receivers: vec![std::env::current_exe()?],
                native_menu: false,
            };
            let classes = [w!("MIPCPlus.Share.Test.Absent"), class.lpszClassName];
            assert!(window(&["wrong.exe".into()], &classes).is_none());
            send_to(&client, &files, &classes)?;
            RECEIVED.with_borrow(|saved| assert_eq!(saved, files.units()));
            DestroyWindow(hwnd)?;
            UnregisterClassW(class.lpszClassName, Some(class.hInstance))?;
        }
        Ok(())
    }
}
