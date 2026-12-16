//! 6.0 地区文件由核心服务使用。配置了启动顺序后，需先暂停实际依赖它的协同服务。
use super::*;
use crate::infra::service;
use anyhow::ensure;

pub(crate) fn with_stopped(
    action: impl FnMut(&mut dyn FnMut() -> Result<()>) -> Result<()>,
) -> Result<bool> {
    #[cfg(test)]
    return service::with_stopped(CORE_SERVICE, action);
    #[cfg(not(test))]
    service::exclusive(LOCK, || {
        with_dependents(&platform::System, || {
            service::with_stopped(CORE_SERVICE, action)
        })
    })
}

fn active_dependents(live: &Inventory) -> Result<Vec<Member>> {
    if live.core_pid().is_none() {
        return Ok(Vec::new());
    }
    let configs = live
        .services
        .iter()
        .map(|(&m, s)| (m, s.config.clone()))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        plan::can_restart(&configs[&Member::Core], live),
        "核心服务或依赖项无法安全重启，未修改地区。请检查服务状态，或使用 --no-kill 手动管理服务"
    );
    let mut chain = vec![Member::Core];
    for member in plan::ordered(&configs)? {
        let snapshot = &live.services[&member];
        if snapshot.pid.is_some()
            && chain
                .iter()
                .any(|dependency| snapshot.config.depends_on(dependency.name()))
        {
            ensure!(
                plan::can_restart(&snapshot.config, live),
                "{} 或其依赖项无法安全重启，未修改地区",
                member.name()
            );
            chain.push(member);
        }
    }
    Ok(chain.into_iter().skip(1).collect())
}

fn with_dependents<T>(host: &dyn Host, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let live = Inventory::read(host)?;
    let mut stopped = Vec::new();
    let result = (|| {
        for member in active_dependents(&live)?.into_iter().rev() {
            let pid = live.services[&member].pid.context("互联服务进程已停止")?;
            let stop = host.stop(member, pid);
            if stop.is_ok()
                || host
                    .query(member.name())
                    .ok()
                    .flatten()
                    .is_some_and(|s| s.pid.is_none())
            {
                stopped.push(member);
            }
            stop?;
        }
        action()
    })();
    let mut failures = Vec::new();
    for member in stopped.into_iter().rev() {
        if let Err(e) = host.start(member) {
            failures.push(format!("{}：{e:#}", member.name()));
        }
    }
    if !failures.is_empty() {
        let detail = format!(
            "无法恢复以下关联服务，请核对地区状态：{}",
            failures.join("；")
        );
        return match result {
            Err(e) => Err(e.context(detail)),
            Ok(_) => Err(anyhow::anyhow!(detail)),
        };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patches::continuity::tests::Fake;
    #[test]
    fn locale_does_not_stop_a_service_it_cannot_safely_restart() {
        let host = Fake::new();
        host.services.borrow_mut().get_mut(SSO).unwrap().pid = None;
        host.services
            .borrow_mut()
            .get_mut(CORE_SERVICE)
            .unwrap()
            .config
            .dependencies
            .push(SSO.into());
        assert!(with_dependents(&host, || Ok(())).is_err());
        host.services
            .borrow_mut()
            .get_mut(CORE_SERVICE)
            .unwrap()
            .config
            .dependencies
            .clear();
        host.services
            .borrow_mut()
            .get_mut(CORE_SERVICE)
            .unwrap()
            .config
            .start = Start::Disabled;
        assert!(with_dependents(&host, || Ok(())).is_err());
        assert!(host.events.take().is_empty());
    }

    #[test]
    fn only_actual_dependents_are_temporarily_stopped_even_when_locale_fails() {
        let host = Fake::new();
        with_dependents(&host, || Ok(())).unwrap();
        assert!(host.events.take().is_empty());
        host.services
            .borrow_mut()
            .get_mut(Member::Dist.name())
            .unwrap()
            .config
            .dependencies
            .push(CORE_SERVICE.into());
        let failed: Result<()> = with_dependents(&host, || {
            assert!(host.live().services[&Member::Dist].pid.is_none());
            anyhow::bail!("locale failed")
        });
        assert!(failed.is_err());
        assert_eq!(host.events.take(), ["-dist_service", "+dist_service"]);
        assert!(host.live().services[&Member::Dist].pid.is_some());
    }
}
