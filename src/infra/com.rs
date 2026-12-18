//! COM 和 WinRT 只在独立的 MTA 线程上使用，不更改 UI 线程已有的单元模型。
use anyhow::{Result, anyhow};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: 只在 RoInitialize 成功的同一线程释放，包括返回 S_FALSE 的情况。
        unsafe { RoUninitialize() };
    }
}

pub(crate) fn with_mta<T: Send>(operation: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                // SAFETY: 线程由本次调用创建，所有 COM 对象先于 apartment 释放。
                unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
                let _apartment = Apartment;
                operation()
            })?
            .join()
            .map_err(|_| anyhow!("Windows COM 工作线程异常结束"))?
    })
}
