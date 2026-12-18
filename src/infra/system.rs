//! Windows 本机路径和当前桌面会话。不通过 PATH 查找系统工具。
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    System::{
        SystemInformation::GetWindowsDirectoryW,
        Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            QueryFullProcessImageNameW, TerminateProcess,
        },
    },
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

pub(crate) fn windows_dir() -> Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: 缓冲区长度以 UTF-16 单元计，返回数值不含末尾 NUL。
    let size = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if size == 0 {
        return Err(std::io::Error::last_os_error()).context("无法获取 Windows 目录");
    }
    ensure!(size < buf.len(), "Windows 目录路径过长");
    Ok(PathBuf::from(OsString::from_wide(&buf[..size])))
}

/// 仅用于原有的强制关闭操作。先对照进程快照中的完整路径，核对和关闭共用同一句柄。
pub(crate) fn close_application(
    pid: u32,
    expected: &Path,
    still_target: impl FnOnce() -> bool,
) -> Result<()> {
    ensure!(
        pid != 0 && pid != std::process::id() && expected.is_absolute(),
        "无效的应用进程或路径"
    );
    // SAFETY: 只请求核对映像和关闭所需的权限，非空句柄交给 OwnedHandle 唯一持有。
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            0,
            pid,
        )
    };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error()).context("无法打开指定应用");
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut image = vec![0u16; 32768];
    let mut size = image.len() as u32;
    // SAFETY: 传入实际缓冲区的 UTF-16 单元数，成功时 size 不含末尾 NUL。
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, image.as_mut_ptr(), &mut size)
    } == 0
    {
        return Err(std::io::Error::last_os_error()).context("无法核对应用路径");
    }
    let actual = OsString::from_wide(&image[..size as usize]);
    ensure!(
        actual.eq_ignore_ascii_case(expected.as_os_str()) && still_target(),
        "目标应用已变化，已跳过关闭"
    );
    // SAFETY: 句柄仍指向刚核对的进程，执行期间不再根据 PID 查找进程。
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法关闭指定应用");
    }
    Ok(())
}

fn shell_pid() -> Option<u32> {
    let mut pid = 0;
    // SAFETY: 只读当前桌面的外壳窗口。没有窗口时不查询任何进程。
    unsafe {
        let shell = GetShellWindow();
        if !shell.is_null() {
            GetWindowThreadProcessId(shell, &mut pid);
        }
    }
    (pid != 0).then_some(pid)
}

/// 仅供用户确认重启资源管理器时使用。避免按进程名称结束其它桌面会话。
pub(crate) fn restart_explorer() -> Result<()> {
    use std::time::{Duration, Instant};
    let image = windows_dir()?.join("explorer.exe");
    if let Some(pid) = shell_pid() {
        close_application(pid, &image, || shell_pid() == Some(pid))
            .context("无法关闭当前桌面的资源管理器")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while shell_pid() == Some(pid) {
            ensure!(Instant::now() < deadline, "等待资源管理器退出超时");
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if shell_pid().is_none() {
        std::process::Command::new(image)
            .spawn()
            .context("无法启动资源管理器")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_closes_the_matching_test_child() {
        use std::{
            io::Read,
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        const ROLE: &str = "MIPCPLUS_CLOSE_TEST_CHILD";
        if std::env::var_os(ROLE).is_some() {
            // 父进程若中止测试，管道随之关闭，测试子进程也会退出。
            let _ = std::io::stdin().read(&mut [0]);
            return;
        }
        let image = std::env::current_exe().unwrap();
        assert!(close_application(std::process::id(), &image, || true).is_err());
        let mut child = Command::new(&image)
            .args([
                "--exact",
                "infra::system::tests::only_closes_the_matching_test_child",
            ])
            .env(ROLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(close_application(pid, &image.with_extension("other"), || true).is_err());
        assert!(close_application(pid, &image, || false).is_err());
        assert!(child.try_wait().unwrap().is_none());
        // 实际维护操作使用 sysinfo 返回的映像路径，也要能和句柄上的路径匹配。
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let id = Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[id]),
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        let process = system.process(id).unwrap();
        let path = process.exe().unwrap();
        assert!(
            path.file_name()
                .unwrap()
                .eq_ignore_ascii_case(process.name())
        );
        close_application(pid, path, || true).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}
