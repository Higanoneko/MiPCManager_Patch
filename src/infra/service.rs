//! 临时停止正在运行的服务，并在操作完成或回滚后恢复其运行状态。
//! 不修改启动类型、依赖关系或登录任务。

use anyhow::{Context, Result};

trait Service {
    fn running(&self) -> Result<bool>;
    fn stop(&self) -> Result<()>;
    fn start(&self) -> Result<()>;
}

fn stopped(
    service: Option<&dyn Service>,
    mut action: impl FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()>,
) -> Result<bool> {
    let Some(service) = service else {
        action(&mut || Ok(()))?;
        return Ok(false);
    };
    if !service.running()? {
        action(&mut || Ok(()))?;
        return Ok(false);
    }

    // 在文件及配置事务结束前尝试恢复服务。失败则触发二者的逆序回滚，
    // 再以原配置启动一次。停止失败时也检查是否需要恢复。
    let mut resumed = false;
    let result = service.stop().and_then(|()| {
        action(&mut || {
            service.start().context("新配置下服务未能恢复")?;
            resumed = true;
            Ok(())
        })
    });
    if !resumed {
        let recovery = service
            .running()
            .and_then(|running| if running { Ok(()) } else { service.start() });
        if let Err(recovery) = recovery {
            return match result {
                Err(error) => Err(error.context(format!("恢复原服务状态也失败：{recovery:#}"))),
                Ok(_) => Err(recovery.context("无法恢复原服务状态")),
            };
        }
    }
    result.map(|()| true)
}

pub(crate) fn with_stopped(
    name: &str,
    action: impl FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()>,
) -> Result<bool> {
    #[cfg(all(windows, not(test)))]
    let handle = windows::Handle::open(name)?;
    #[cfg(all(windows, not(test)))]
    let service = handle.as_ref().map(|h| h as &dyn Service);
    #[cfg(all(not(test), not(windows)))]
    let service = None;
    #[cfg(not(test))]
    let result = stopped(service, action);
    #[cfg(test)]
    let result = tests::run_with_fake(action);
    result.with_context(|| format!("服务 {name} 关联操作未完成"))
}

#[cfg(all(windows, not(test)))]
mod windows {
    use super::*;
    use anyhow::{bail, ensure};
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
            // SAFETY: 两个空参数表示本机默认的服务控制管理器。
            let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
            if manager.is_null() {
                return Err(io::Error::last_os_error()).context("无法连接服务管理器");
            }
            let manager = Handle(manager);
            let name = name.encode_utf16().chain([0]).collect::<Vec<_>>();
            // SAFETY: manager 存活，服务名是 NUL 结尾的 UTF-16 字符串。
            let service = unsafe {
                OpenServiceW(
                    manager.0,
                    name.as_ptr(),
                    SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START,
                )
            };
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
}

#[cfg(test)]
pub(crate) use tests::simulate_failed_restart;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Fake {
        active: Cell<bool>,
        stops: Cell<u32>,
        starts: Cell<u32>,
        fail_start: Cell<bool>,
    }

    impl Service for Fake {
        fn running(&self) -> Result<bool> {
            Ok(self.active.get())
        }
        fn stop(&self) -> Result<()> {
            self.stops.set(self.stops.get() + 1);
            self.active.set(false);
            Ok(())
        }
        fn start(&self) -> Result<()> {
            self.starts.set(self.starts.get() + 1);
            if self.fail_start.replace(false) {
                anyhow::bail!("模拟启动失败");
            }
            self.active.set(true);
            Ok(())
        }
    }

    #[test]
    fn originally_stopped_or_absent_services_stay_untouched() {
        let svc = Fake::default();
        assert!(!stopped(Some(&svc), |resume| resume()).unwrap());
        assert!(!stopped(None, |resume| resume()).unwrap());
        assert_eq!((svc.starts.get(), svc.stops.get()), (0, 0));
    }

    #[test]
    fn restores_service_when_action_fails_or_succeeds() {
        let svc = Fake::default();
        svc.active.set(true);
        assert!(stopped(Some(&svc), |_| anyhow::bail!("模拟写入失败")).is_err());
        assert!(svc.active.get());
        assert!(
            stopped(Some(&svc), |resume| {
                assert!(!svc.active.get());
                resume()
            })
            .unwrap()
        );
        assert!(svc.active.get());
        assert_eq!((svc.starts.get(), svc.stops.get()), (2, 2));
    }

    thread_local! {
        static SERVICE: std::cell::RefCell<Option<Fake>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn run_with_fake(
        action: impl FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()>,
    ) -> Result<bool> {
        SERVICE.with_borrow(|slot| stopped(slot.as_ref().map(|s| s as &dyn Service), action))
    }

    pub(crate) fn simulate_failed_restart(action: impl FnOnce()) {
        let svc = Fake::default();
        svc.active.set(true);
        svc.fail_start.set(true);
        SERVICE.set(Some(svc));
        action();
        let svc = SERVICE.take().unwrap();
        assert!(svc.active.get());
        assert_eq!((svc.starts.get(), svc.stops.get()), (2, 1));
    }
}
