#![windows_subsystem = "windows"]

#[cfg(windows)]
mod dispatch;
#[cfg(windows)]
mod share;

#[cfg(windows)]
fn run() -> anyhow::Result<()> {
    use mipcplus_midrop::selection::Selection;
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [flag] if flag == "--selection" => {
            let items = Selection::read_from(std::io::stdin().lock())?;
            dispatch::send(items)
        }
        // 系统激活可能附有启动参数。只有 WinRT 提供真实分享对象时才读取选择。
        _ => share::activate(),
    }
}

fn main() {
    #[cfg(windows)]
    if let Err(error) = run() {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::{HSTRING, w},
        };
        let message = HSTRING::from(format!("{error:#}"));
        // 失败提示留在共享进程，不向 Explorer 抛出异常，文件列表不写入日志。
        unsafe {
            let _ = MessageBoxW(
                None,
                &message,
                w!("小米互传 · MiDropExt"),
                MB_OK | MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}
