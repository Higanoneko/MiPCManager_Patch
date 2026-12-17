//! Windows 共享目标只声明 StorageItems，不接收没有文件路径的位图、网页或文本。
use crate::dispatch;
use anyhow::{Context, Result};
use mipcplus_midrop::selection::Selection;
use windows::{
    ApplicationModel::{
        Activation::ShareTargetActivatedEventArgs, AppInstance,
        DataTransfer::ShareTarget::ShareOperation,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Interface},
};

pub fn activate() -> Result<()> {
    // StorageItems 异步操作在 MTA 等待。发送阶段的 Shell COM 接口由单独的 STA 线程调用。
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let result = receive();
    unsafe { RoUninitialize() };
    result
}

fn receive() -> Result<()> {
    let args: ShareTargetActivatedEventArgs = AppInstance::GetActivatedEventArgs()
        .and_then(|args| args.cast())
        .context("请从 Windows 分享面板选择小米互传")?;
    let operation = args.ShareOperation()?;
    operation.ReportStarted()?;
    match files(&operation).and_then(dispatch::send) {
        Ok(()) => operation.ReportCompleted()?,
        Err(err) => {
            if operation
                .ReportError(&HSTRING::from(format!("{err:#}")))
                .is_err()
            {
                return Err(err);
            }
        }
    }
    Ok(())
}

fn files(operation: &ShareOperation) -> Result<Selection> {
    let items = operation.Data()?.GetStorageItemsAsync()?.join()?;
    let mut paths = Vec::new();
    for i in 0..items.Size()? {
        paths.push(items.GetAt(i)?.Path()?.to_os_string());
    }
    let files = Selection::from_paths(paths)?;
    operation.ReportDataRetrieved()?;
    Ok(files)
}
