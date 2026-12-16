//! 同一功能在不同前端之间的进程互斥。
use anyhow::Result;
#[cfg(windows)]
use anyhow::{Context, bail};
#[cfg(windows)]
use std::{io, ptr};

#[cfg(not(windows))]
pub(crate) fn exclusive<T>(_name: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    action()
}

#[cfg(windows)]
/// 与其它前端及系统任务共用非阻塞互斥锁，不因并行操作覆盖第一次备份。
pub(crate) fn exclusive<T>(name: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0},
        System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    };
    struct Lock(HANDLE);
    impl Drop for Lock {
        fn drop(&mut self) {
            // SAFETY: 本线程持有互斥锁，与成功等待一一对应。
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }
    let name = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: 使用默认安全属性和有效的空终止名称。
    let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error()).context("无法创建操作锁");
    }
    // SAFETY: handle 由 CreateMutexW 返回，当前线程没有等待其它锁。
    match unsafe { WaitForSingleObject(handle, 0) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => {
            let _lock = Lock(handle);
            action()
        }
        code => {
            let error = io::Error::last_os_error();
            // SAFETY: 未获得锁的所有权，只需关闭本次打开的句柄。
            unsafe { CloseHandle(handle) };
            if code == WAIT_FAILED {
                return Err(error).context("无法获取操作锁");
            }
            bail!("已有同类操作正在执行，请稍后再试")
        }
    }
}
