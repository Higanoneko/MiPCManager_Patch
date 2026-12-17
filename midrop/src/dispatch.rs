//! 普通用户权限运行。优先使用本机 Explorer 命令，缺少命令或必要接口时使用兼容消息。
mod compatibility;

use anyhow::{Context, Result, ensure};
use mipcplus::patches::midrop::{Client, detect_client};
use mipcplus_midrop::selection::Selection;
use windows::{
    Win32::{
        Foundation::{E_NOINTERFACE, E_NOTIMPL, REGDB_E_CLASSNOTREG},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{ECS_DISABLED, ECS_HIDDEN, IExplorerCommand},
    },
    core::GUID,
};

pub fn send(files: Selection) -> Result<()> {
    ensure!(
        files.paths().all(|path| path.is_file() || path.is_dir()),
        "所选文件或文件夹已不可用，请重新选择"
    );
    let client = detect_client().context("请先安装小米电脑管家或小米互联")?;
    if client.native_menu {
        return std::thread::Builder::new()
            .spawn(move || {
                // 与系统分享的 MTA 隔离；先释放所有 Shell 指针，后退出 COM 单元。
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
                let result = native(&files);
                unsafe { CoUninitialize() };
                if result? {
                    Ok(())
                } else {
                    compatibility::send(&client, &files)
                }
            })?
            .join()
            .map_err(|_| anyhow::anyhow!("无法调用小米互传菜单"))?;
    }
    compatibility::send(&client, &files)
}

fn native(files: &Selection) -> Result<bool> {
    let id = GUID::try_from(Client::COMMAND.trim_matches(['{', '}']))?;
    // 固定的小米 COM 类，绝不从文件名、用户输入或命令行构造 CLSID。
    let command: IExplorerCommand =
        match unsafe { CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER) } {
            Ok(command) => command,
            Err(e) if matches!(e.code(), REGDB_E_CLASSNOTREG | E_NOINTERFACE) => return Ok(false),
            Err(e) => return Err(e).context("无法初始化小米互传原生命令"),
        };
    let items = files.shell_items()?;
    // SAFETY: 在创建命令的 STA 中使用本次选择，两个接口均在调用结束后释放。
    let state = unsafe { command.GetState(&items, true) };
    invoke(state, || unsafe { command.Invoke(&items, None) })
}

fn invoke(
    state: windows::core::Result<u32>,
    send: impl FnOnce() -> windows::core::Result<()>,
) -> Result<bool> {
    let state = match state {
        // 老版本可能只实现部分接口。仅在尚未发送、命令确实缺少接口时回退。
        Err(e) if matches!(e.code(), E_NOINTERFACE | E_NOTIMPL) => return Ok(false),
        other => other.context("无法查询小米互传菜单状态")?,
    };
    ensure!(
        state & (ECS_DISABLED.0 | ECS_HIDDEN.0) as u32 == 0,
        "小米互传当前不可用，请在管家中检查互联状态"
    );
    // Invoke 后不再走备用路径，以免失败返回时用户收到两次请求。
    send().context("小米互传未能接收选择的文件")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::SIGDN_FILESYSPATH};

    #[test]
    fn only_missing_native_support_before_send_allows_compatibility_fallback() -> Result<()> {
        for code in [E_NOINTERFACE, E_NOTIMPL] {
            assert!(!invoke(Err(code.into()), || panic!(
                "接口不完整，不能调用发送"
            ))?);
        }
        for state in [ECS_DISABLED, ECS_HIDDEN] {
            assert!(invoke(Ok(state.0 as u32), || panic!("禁用的命令不能发送")).is_err());
        }
        assert!(invoke(Err(windows::Win32::Foundation::E_FAIL.into()), || panic!()).is_err());
        assert!(invoke(Ok(0), || Ok(()))?);
        // 同一错误发生在 Invoke 之后，无法确定是否已交接，禁止重发。
        assert!(invoke(Ok(0), || Err(E_NOTIMPL.into())).is_err());
        Ok(())
    }

    #[test]
    fn native_selection_keeps_cross_directory_order_and_folder() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("多选📁");
        let first = temp.path().join("a&b.jpg");
        let second = folder.join("混合 中文.txt");
        std::fs::create_dir(&folder)?;
        std::fs::write(&first, [])?;
        std::fs::write(&second, [])?;
        let files = Selection::from_paths([second, first, folder])?;
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let array = files.shell_items()?;
            assert_eq!(array.GetCount()?, 3);
            for (index, expected) in files.paths().enumerate() {
                let name = array
                    .GetItemAt(index as u32)?
                    .GetDisplayName(SIGDN_FILESYSPATH)?;
                let actual = PathBuf::from(OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.as_ptr().cast()));
                assert_eq!(actual.canonicalize()?, expected.canonicalize()?);
            }
            drop(array);
            CoUninitialize();
        }
        Ok(())
    }
}
