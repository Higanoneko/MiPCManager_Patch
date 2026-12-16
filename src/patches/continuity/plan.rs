use super::*;
use anyhow::{Context, Result, ensure};

pub(super) fn target(member: Member, original: &Config, use_sso: bool) -> Config {
    let mut dependencies = original.dependencies.clone();
    let required = member.dependency();
    if (member != Member::Core || use_sso) && !original.depends_on(required) {
        dependencies.push(required.into());
    }
    Config {
        start: Start::Auto,
        delayed: true,
        dependencies,
    }
}

/// 计算启动顺序时保留同组服务之间原有的依赖。例如 handoff 可能还依赖 dist。
pub(super) fn ordered(configs: &BTreeMap<Member, Config>) -> Result<Vec<Member>> {
    let mut left: Vec<_> = configs.keys().copied().collect();
    let mut result = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let index = left
            .iter()
            .position(|key| !left.iter().any(|dep| configs[key].depends_on(dep.name())))
            .context("互联服务存在循环依赖，已取消操作")?;
        result.push(left.remove(index));
    }
    Ok(result)
}

/// 运行中的服务可能已经被手动禁用，或其上游已停止。此时不能先停再寄希望于 SCM 恢复。
pub(super) fn can_restart(config: &Config, live: &Inventory) -> bool {
    let running = |s: &Snapshot| s.pid.is_some() && s.config.start != Start::Disabled;
    config.start != Start::Disabled
        && (!config.depends_on(SSO) || live.sso.as_ref().is_some_and(running))
        && Member::ALL.iter().all(|dep| {
            !config.depends_on(dep.name()) || live.services.get(dep).is_some_and(running)
        })
}

pub(super) fn plan(
    live: &Inventory,
    state: &State,
    action: Action,
    restart: bool,
    stuck: bool,
) -> Result<Plan> {
    let applying = matches!(action, Action::Apply { .. });
    let sso = live
        .sso
        .as_ref()
        .filter(|s| s.config.start != Start::Disabled);
    if applying {
        let core = live
            .services
            .get(&Member::Core)
            .context("未安装 micont_service 服务")?;
        ensure!(
            core.config.start != Start::Disabled,
            "micont_service 已禁用，保留原设置"
        );
    }

    let mut next = State::default();
    let mut changes = Vec::new();
    let mut conflicts = Vec::new();
    let mut configs: BTreeMap<_, _> = live
        .services
        .iter()
        .map(|(&key, s)| (key, s.config.clone()))
        .collect();
    for member in Member::ALL {
        let saved = state.record(member);
        let current = live.services.get(&member).map(|s| &s.config);
        if let Some(record) = saved
            && current != Some(&record.applied)
        {
            // 还原后已等于原值时仅清理记录；其它外部编辑和已消失的服务留待人工确认。
            if applying || current != Some(&record.original) {
                conflicts.push(member);
                next.records.push(record.clone());
            }
            continue;
        }
        let Some(current) = current else { continue };
        let desired = match action {
            Action::Apply { .. } if current.start != Start::Disabled => {
                let original = saved.map_or(current, |r| &r.original);
                let desired = target(member, original, sso.is_some());
                desired.validate()?;
                if &desired != original {
                    next.records.push(Record {
                        member,
                        original: original.clone(),
                        applied: desired.clone(),
                    });
                }
                desired
            }
            Action::Revert => match saved {
                Some(record) => record.original.clone(),
                None => continue,
            },
            _ => continue,
        };
        if &desired != current {
            changes.push(Record {
                member,
                original: current.clone(),
                applied: desired.clone(),
            });
            configs.insert(member, desired);
        }
    }

    if applying {
        ensure!(
            !conflicts.contains(&Member::Core),
            "micont_service 已被外部修改，保留原记录，请先检查或还原"
        );
    }
    // 检查 MiService 经由其它协同服务间接反向依赖核心服务的情况。
    let order = ordered(&configs)?;
    if applying && let Some(sso) = sso {
        let mut after_sso: Vec<Member> = Vec::new();
        for &key in &order {
            let cfg = &configs[&key];
            if cfg.depends_on(SSO) || after_sso.iter().any(|m| cfg.depends_on(m.name())) {
                ensure!(
                    !sso.config.depends_on(key.name()),
                    "MiService 与互联服务之间将产生循环依赖"
                );
                after_sso.push(key);
            }
        }
    }
    next.guard = matches!(action, Action::Apply { guard: true });
    // 重启只覆盖正在运行的成员。依赖已停止、被外部改动的服务时不让 SCM 隐式拉起它们。
    let running: Vec<_> = order
        .into_iter()
        .filter(|key| live.services[key].pid.is_some())
        .collect();
    let pending = state
        .pending
        .iter()
        .any(|p| live.services.get(&p.member).and_then(|s| s.pid) == Some(p.pid));
    let need_restart = !changes.is_empty() || (applying && (pending || stuck));
    let blocked =
        !conflicts.is_empty() || running.iter().any(|key| !can_restart(&configs[key], live));
    let restart = if restart && need_restart && !blocked {
        running
    } else {
        if need_restart && applying {
            next.pending = running
                .iter()
                .filter_map(|&member| {
                    Some(Pending {
                        member,
                        pid: live.services[&member].pid?,
                    })
                })
                .collect();
        }
        Vec::new()
    };
    Ok(Plan {
        changes,
        next,
        restart,
        conflicts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLY: Action = Action::Apply { guard: true };

    fn service(start: Start, dependencies: &[&str], pid: Option<u32>) -> Snapshot {
        Snapshot {
            pid,
            config: Config {
                start,
                delayed: false,
                dependencies: dependencies.iter().map(|s| s.to_string()).collect(),
            },
        }
    }

    fn network() -> Inventory {
        Inventory {
            sso: Some(service(Start::Auto, &[], Some(77))),
            services: [
                (Member::Core, service(Start::Auto, &["RpcSs"], Some(42))),
                (
                    Member::Dist,
                    service(Start::Manual, &["+Network", "MiCont_Service"], Some(43)),
                ),
                (Member::Distributed, service(Start::Disabled, &[], None)),
                (Member::Handoff, service(Start::Manual, &[], None)),
            ]
            .into(),
        }
    }

    #[test]
    fn preserve_dependencies_and_restart_only_the_previous_running_chain() {
        let live = network();
        let plan = plan(&live, &State::default(), APPLY, true, false).unwrap();
        assert_eq!(plan.restart, [Member::Core, Member::Dist]);
        assert_eq!(plan.changes.len(), 3);
        assert!(plan.next.guard);
        assert_eq!(
            plan.next.record(Member::Core).unwrap().applied.dependencies,
            ["RpcSs", SSO]
        );
        assert_eq!(
            plan.next.record(Member::Dist).unwrap().applied.dependencies,
            ["+Network", "MiCont_Service"]
        );
        assert!(plan.next.record(Member::Distributed).is_none());
        assert!(
            plan.changes
                .iter()
                .all(|record| record.applied.delayed && record.applied.start == Start::Auto)
        );
    }

    #[test]
    fn delayed_activation_is_once_only_and_external_edits_survive_repeated_revert() {
        let mut live = network();
        let initial = plan(&live, &State::default(), APPLY, false, false).unwrap();
        assert!(initial.restart.is_empty());
        for c in &initial.changes {
            live.services.get_mut(&c.member).unwrap().config = c.applied.clone();
        }
        let deferred = plan(&live, &initial.next, APPLY, true, false).unwrap();
        assert!(deferred.changes.is_empty());
        assert_eq!(deferred.restart, [Member::Core, Member::Dist]);
        let noop = plan(&live, &deferred.next, APPLY, true, false).unwrap();
        assert!(noop.changes.is_empty() && noop.restart.is_empty());
        let edited = live.services.get_mut(&Member::Core).unwrap();
        edited.config.start = Start::Manual;
        edited.pid = None;
        let first = plan(&live, &deferred.next, Action::Revert, true, false).unwrap();
        assert_eq!(first.conflicts, [Member::Core]);
        assert!(first.restart.is_empty() && !first.next.guard);
        for c in &first.changes {
            live.services.get_mut(&c.member).unwrap().config = c.applied.clone();
        }
        let again = plan(&live, &first.next, Action::Revert, true, false).unwrap();
        assert_eq!(again.conflicts, [Member::Core]);
        assert!(again.changes.is_empty() && again.restart.is_empty());
        assert_eq!(again.next, first.next);
    }

    #[test]
    fn absent_disabled_or_circular_sso_is_never_added_and_disabled_core_is_not_enabled() {
        let mut live = network();
        for sso in [None, Some(service(Start::Disabled, &[], None))] {
            live.sso = sso;
            let next = plan(&live, &State::default(), APPLY, true, false)
                .unwrap()
                .next;
            assert_eq!(
                next.record(Member::Core).unwrap().applied.dependencies,
                ["RpcSs"]
            );
        }
        live.sso = Some(service(Start::Auto, &[CORE_SERVICE], Some(7)));
        assert!(plan(&live, &State::default(), APPLY, true, false).is_err());
        live.sso = Some(service(Start::Auto, &[Member::Dist.name()], Some(7)));
        assert!(plan(&live, &State::default(), APPLY, true, false).is_err());
        live.services.get_mut(&Member::Core).unwrap().config.start = Start::Disabled;
        live.sso = None;
        assert!(plan(&live, &State::default(), APPLY, true, false).is_err());
    }
}
