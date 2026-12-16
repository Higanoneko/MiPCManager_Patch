//! Windows 服务的类型化配置、只读快照和启停操作。业务层决定要操作的服务。

use anyhow::{Context, Result};
mod config;
pub(crate) use config::{Config, Snapshot, Start};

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

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use windows::{exclusive, query, start, stop, write_step};

#[cfg(not(windows))]
pub(crate) fn exclusive<T>(_name: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    action()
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
