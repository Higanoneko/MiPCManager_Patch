//! 模拟 SCM、登录任务和日志。文件事务仅在临时目录中执行。
use super::*;
use anyhow::{bail, ensure};
use std::cell::{Cell, RefCell};
use transaction::run;

const APPLY: Action = Action::Apply { guard: true };
pub(super) struct Fake {
    pub(super) services: RefCell<BTreeMap<&'static str, Snapshot>>,
    guard: Cell<Guard>,
    health: Cell<Health>,
    next_health: Cell<Option<Health>>,
    pub(super) events: RefCell<Vec<String>>,
    writes: Cell<usize>,
    fail_writes: Cell<&'static [usize]>,
    fail_start: Cell<bool>,
    fail_task: Cell<bool>,
}

impl Fake {
    pub(super) fn new() -> Self {
        let info = |pid| Snapshot {
            pid: Some(pid),
            config: Config {
                start: Start::Manual,
                delayed: false,
                dependencies: vec!["RpcSs".into()],
            },
        };
        Self {
            services: RefCell::new(
                [
                    (CORE_SERVICE, info(77)),
                    (Member::Dist.name(), info(78)),
                    (SSO, info(76)),
                ]
                .into(),
            ),
            guard: Cell::new(Guard::Absent),
            health: Cell::new(Health::Unknown),
            next_health: Cell::new(None),
            events: RefCell::default(),
            writes: Cell::default(),
            fail_writes: Cell::new(&[]),
            fail_start: Cell::default(),
            fail_task: Cell::default(),
        }
    }
    fn event(&self, text: String) {
        self.events.borrow_mut().push(text);
    }
    pub(super) fn live(&self) -> Inventory {
        Inventory::read(self).unwrap()
    }
}

impl Host for Fake {
    fn query(&self, name: &str) -> Result<Option<Snapshot>> {
        Ok(self.services.borrow().get(name).cloned())
    }
    fn write(&self, member: Member, before: &Config, after: &Config) -> Result<()> {
        self.writes.set(self.writes.get() + 1);
        if self.fail_writes.get().contains(&self.writes.get()) {
            bail!("write failure");
        }
        let mut services = self.services.borrow_mut();
        let svc = services.get_mut(member.name()).unwrap();
        assert_eq!(svc.config, *before);
        assert_eq!(before.steps_to(after).len(), 1);
        svc.config = after.clone();
        Ok(())
    }
    fn stop(&self, member: Member, pid: u32) -> Result<()> {
        assert_eq!(
            self.services
                .borrow_mut()
                .get_mut(member.name())
                .unwrap()
                .pid
                .take(),
            Some(pid)
        );
        self.event(format!("-{}", member.name()));
        Ok(())
    }
    fn start(&self, member: Member) -> Result<()> {
        ensure!(!self.fail_start.replace(false), "start failure");
        self.services
            .borrow_mut()
            .get_mut(member.name())
            .unwrap()
            .pid = Some(100 + member as u32);
        self.event(format!("+{}", member.name()));
        Ok(())
    }
    fn guard(&self, _: &Path) -> Result<Guard> {
        Ok(self.guard.get())
    }
    fn set_guard(&self, _: &Path, enable: bool) -> Result<()> {
        ensure!(!self.fail_task.get(), "task failure");
        assert_ne!(self.guard.get(), Guard::Other);
        self.event(format!("guard {enable}"));
        self.guard
            .set(if enable { Guard::Owned } else { Guard::Absent });
        Ok(())
    }
    fn health(&self, _: Option<u32>) -> Health {
        self.health.get()
    }
    fn pause(&self) {
        if let Some(next) = self.next_health.take() {
            self.health.set(next);
        }
    }
}

#[test]
fn end_to_end_apply_defer_restart_noop_and_exact_revert() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let host = Fake::new();
    let original = host.live();
    run(&host, dir, APPLY, false).unwrap();
    assert_eq!(host.events.take(), ["guard true"]);
    assert_eq!(host.writes.get(), 4);
    run(&host, dir, APPLY, true).unwrap();
    assert_eq!(
        host.events.take(),
        [
            "-dist_service",
            "-micont_service",
            "+micont_service",
            "+dist_service"
        ]
    );
    run(&host, dir, APPLY, true).unwrap();
    assert!(host.events.take().is_empty());
    assert_eq!(host.writes.get(), 4);
    run(&host, dir, Action::Revert, true).unwrap();
    assert_eq!(host.guard.get(), Guard::Absent);
    for (name, before) in original.services {
        assert_eq!(host.live().services[&name].config, before.config);
    }
    assert!(state::read(dir, &host.live()).unwrap().is_none());
    host.events.take();
    run(&host, dir, Action::Revert, true).unwrap();
    assert!(host.events.take().is_empty());
}

#[test]
fn apply_or_revert_partial_write_and_failed_rollback_can_be_retried() {
    for reverting in [false, true] {
        for failures in [&[2][..], &[2, 3][..]] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let host = Fake::new();
            let original = host.live();
            let action = if reverting {
                run(&host, dir, APPLY, false).unwrap();
                Action::Revert
            } else {
                APPLY
            };
            host.writes.set(0);
            host.fail_writes.set(failures);
            assert!(run(&host, dir, action, true).is_err());
            let journal = state::read(dir, &host.live()).unwrap();
            assert_eq!(
                journal.is_some_and(|j| j.attempt.is_some()),
                failures.len() == 2
            );
            host.fail_writes.set(&[]);
            run(&host, dir, Action::Revert, false).unwrap();
            assert_eq!(host.live(), original);
            assert!(state::read(dir, &host.live()).unwrap().is_none());
        }
    }
}

#[test]
fn restart_or_guard_failure_rolls_back_configuration_and_running_services() {
    for task_failure in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let host = Fake::new();
        let original = host.live();
        host.fail_task.set(task_failure);
        host.fail_start.set(!task_failure);
        assert!(run(&host, tmp.path(), APPLY, true).is_err());
        for (name, before) in original.services {
            let after = &host.live().services[&name];
            assert_eq!(after.config, before.config);
            assert!(after.pid.is_some());
        }
        assert_eq!(host.guard.get(), Guard::Absent);
        assert!(state::read(tmp.path(), &host.live()).unwrap().is_none());
    }
}

#[test]
fn foreign_task_is_never_replaced_and_transient_timeout_never_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    host.guard.set(Guard::Other);
    assert!(run(&host, tmp.path(), APPLY, true).is_err());
    assert_eq!(host.writes.get(), 0);
    let no_guard = Action::Apply { guard: false };
    run(&host, tmp.path(), no_guard, true).unwrap();
    host.events.take();
    host.health.set(Health::Stuck);
    host.next_health.set(Some(Health::Healthy));
    run(&host, tmp.path(), no_guard, true).unwrap();
    assert!(host.events.take().is_empty());
    host.health.set(Health::Stuck);
    run(&host, tmp.path(), no_guard, true).unwrap();
    assert_eq!(host.events.take().len(), 4);
    run(&host, tmp.path(), Action::Revert, true).unwrap();
    assert_eq!(host.guard.get(), Guard::Other);
}

#[test]
fn status_is_read_only_including_pending_and_conflict_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    run(&host, tmp.path(), APPLY, false).unwrap();
    host.events.take();
    host.services
        .borrow_mut()
        .get_mut(Member::Dist.name())
        .unwrap()
        .config
        .dependencies
        .push("NewService".into());
    host.health.set(Health::Stuck);
    let before = host.live();
    let saved = state::read(tmp.path(), &before).unwrap();
    let result = status(&host, tmp.path()).unwrap();
    let text = result.lines.join("\n");
    assert!(
        result.available
            && text.contains("待重启")
            && text.contains("已变化")
            && text.contains("超时")
    );
    assert!(host.events.take().is_empty());
    assert_eq!(host.live(), before);
    assert_eq!(state::read(tmp.path(), &before).unwrap(), saved);
}

#[test]
fn cleanup_removes_only_known_tasks_and_valid_recovery_files() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    host.guard.set(Guard::Other);
    assert!(!remove_guard(&host, tmp.path()).unwrap());
    assert_eq!(host.guard.get(), Guard::Other);
    host.guard.set(Guard::Owned);
    assert!(remove_guard(&host, tmp.path()).unwrap());
    assert!(!remove_guard(&host, tmp.path()).unwrap());
    let unexpected = tmp.path().join(".mipcm_continuity_services");
    std::fs::write(&unexpected, "external data").unwrap();
    assert!(remove_recovery_file(tmp.path()).is_err());
    assert_eq!(
        std::fs::read_to_string(&unexpected).unwrap(),
        "external data"
    );
}

#[cfg(windows)]
#[test]
fn offline_logon_action_rechecks_account_state_before_restart() {
    let (_, body) = include_str!("logon.ps1")
        .split_once("function Invoke-ContinuityCheck")
        .unwrap();
    let (body, _) = body.split_once("# Task entry").unwrap();
    let fixture = include_str!("tests/logon_mock.ps1");
    let script = format!("function Invoke-ContinuityCheck{body}\n{fixture}");
    let result = crate::infra::powershell::run_powershell(&script).unwrap();
    assert_eq!(
        result.trim(),
        "StopService dist_service,StopService micont_service,StartService micont_service,StartService dist_service"
    );
}

#[cfg(windows)]
#[test]
fn login_task_requires_matching_owner_action_and_trigger() {
    let (_, body) = include_str!("task.ps1")
        .split_once("function Test-ContinuityIdentity")
        .unwrap();
    let (helpers, _) = body.split_once("$scheduler =").unwrap();
    let fixture = include_str!("tests/task_mock.ps1");
    let result = crate::infra::powershell::run_powershell(&format!(
        "function Test-ContinuityIdentity{helpers}\n{fixture}"
    ))
    .unwrap();
    assert_eq!(
        result.lines().collect::<Vec<_>>(),
        ["True", "False", "False", "False"]
    );
}

#[test]
fn late_enabling_sso_or_a_dependent_does_not_replace_the_first_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    let mut sso = host.services.borrow_mut().remove(SSO).unwrap();
    sso.config.start = Start::Disabled;
    sso.pid = None;
    let mut extra = sso.clone();
    host.services.borrow_mut().insert(SSO, sso);
    host.services
        .borrow_mut()
        .insert(Member::Handoff.name(), extra.clone());
    let original = host.live();
    run(&host, tmp.path(), APPLY, false).unwrap();
    assert!(!host.live().services[&Member::Core].config.depends_on(SSO));
    assert_eq!(host.live().services[&Member::Handoff], extra);
    extra.config.start = Start::Manual;
    host.services
        .borrow_mut()
        .insert(Member::Handoff.name(), extra.clone());
    host.services
        .borrow_mut()
        .get_mut(SSO)
        .unwrap()
        .config
        .start = Start::Auto;
    run(&host, tmp.path(), APPLY, true).unwrap();
    assert!(host.live().services[&Member::Core].config.depends_on(SSO));
    assert!(
        host.live().services[&Member::Handoff]
            .config
            .depends_on(CORE_SERVICE)
    );
    assert_eq!(
        host.events.take(),
        ["guard true"],
        "不能隐式启动原本已停止的 MiService"
    );
    run(&host, tmp.path(), Action::Revert, false).unwrap();
    assert_eq!(host.live().services[&Member::Handoff], extra);
    assert_eq!(
        host.live().services[&Member::Core],
        original.services[&Member::Core]
    );
    assert_eq!(host.live().sso.unwrap().config.start, Start::Auto);
}

#[test]
fn a_later_service_process_clears_the_deferred_restart_without_disruption() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    run(&host, tmp.path(), APPLY, false).unwrap();
    for service in host.services.borrow_mut().values_mut() {
        service.pid = service.pid.map(|pid| pid + 1000);
    }
    host.events.take();
    run(&host, tmp.path(), APPLY, true).unwrap();
    assert!(host.events.take().is_empty());
    let record = state::read(tmp.path(), &host.live()).unwrap().unwrap();
    assert!(record.state.pending.is_empty());
    run(&host, tmp.path(), Action::Apply { guard: false }, true).unwrap();
    assert_eq!(host.events.take(), ["guard false"]);
    assert_eq!(host.writes.get(), 4);
}

#[test]
fn a_revert_retry_does_not_reinstall_an_already_removed_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    let mut journal = state::Journal::stable(State {
        guard: true,
        ..Default::default()
    });
    journal.attempt = Some(state::Attempt {
        changes: vec![],
        guard_before: true,
        guard_after: false,
    });
    state::save(tmp.path(), &journal).unwrap();
    run(&host, tmp.path(), Action::Revert, false).unwrap();
    assert!(
        host.events.take().is_empty(),
        "还原过程中不能重建已删除的任务"
    );
    assert!(state::read(tmp.path(), &host.live()).unwrap().is_none());
}
