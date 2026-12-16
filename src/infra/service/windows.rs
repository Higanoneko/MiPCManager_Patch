use super::Service;
use anyhow::{Context, Result, bail, ensure};
use std::{
    io, ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::ERROR_SERVICE_DOES_NOT_EXIST, System::Services::*};

pub(super) struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Handle 只持有成功打开且唯一拥有的 SCM 或服务句柄。
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl Handle {
    pub(super) fn open(name: &str) -> Result<Option<Self>> {
        Self::open_with(name, SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START)
    }

    fn open_with(name: &str, access: u32) -> Result<Option<Self>> {
        // SAFETY: 两个空参数表示本机默认的服务控制管理器。
        let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(io::Error::last_os_error()).context("无法连接服务管理器");
        }
        let manager = Handle(manager);
        let name = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: manager 存活，服务名是 NUL 结尾的 UTF-16 字符串。
        let service = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
        if service.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) {
                return Ok(None);
            }
            return Err(error).context("无法打开互联服务");
        }
        Ok(Some(Self(service)))
    }

    fn stable_state(&self) -> Result<u32> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut info = SERVICE_STATUS::default();
            // SAFETY: 句柄有效，输出指针指向可写的 SERVICE_STATUS。
            if unsafe { QueryServiceStatus(self.0, &mut info) } == 0 {
                return Err(io::Error::last_os_error()).context("查询服务状态失败");
            }
            match info.dwCurrentState {
                SERVICE_RUNNING | SERVICE_STOPPED => return Ok(info.dwCurrentState),
                SERVICE_START_PENDING | SERVICE_STOP_PENDING => {
                    ensure!(Instant::now() < deadline, "等待服务状态稳定超时");
                    std::thread::sleep(Duration::from_millis(150));
                }
                state => bail!("服务状态为 {state}，请先手动确认服务状态"),
            }
        }
    }
}

impl Service for Handle {
    fn running(&self) -> Result<bool> {
        Ok(self.stable_state()? == SERVICE_RUNNING)
    }
    fn stop(&self) -> Result<()> {
        let mut info = SERVICE_STATUS::default();
        // SAFETY: 服务句柄有效，状态缓冲区在调用期间可写。
        if unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut info) } == 0 {
            return Err(io::Error::last_os_error()).context("停止互联服务失败");
        }
        ensure!(!self.running()?, "互联服务仍在运行");
        Ok(())
    }
    fn start(&self) -> Result<()> {
        if self.running()? {
            return Ok(());
        }
        // SAFETY: 有效服务句柄，不传递启动参数。
        if unsafe { StartServiceW(self.0, 0, ptr::null()) } == 0 {
            return Err(io::Error::last_os_error()).context("启动互联服务失败");
        }
        ensure!(self.running()?, "互联服务未能启动");
        Ok(())
    }
}
