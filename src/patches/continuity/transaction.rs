//! 执行边界。先落盘本轮要提交的差异，逐步校验。失败后只回退本轮已接手的配置。
use super::*;
use anyhow::{bail, ensure};
use state::{Attempt, Journal};

fn write(host: &dyn Host, member: Member, before: &Config, after: &Config) -> Result<()> {
    let mut previous = before.clone();
    for step in before.steps_to(after) {
        host.write(member, &previous, &step)
            .with_context(|| format!("修改服务 {} 失败", member.name()))?;
        previous = step;
    }
    Ok(())
}

fn undo(host: &dyn Host, change: &Record) -> Result<()> {
    let current = host
        .query(change.member.name())?
        .context("服务已不存在")?
        .config;
    if current == change.original {
        return Ok(());
    }
    ensure!(
        change.original.steps_to(&change.applied).contains(&current),
        "当前配置与本轮任一步均不匹配，保留外部修改"
    );
    write(host, change.member, &current, &change.original)
}

fn sync_guard(host: &dyn Host, root: &Path, enabled: bool) -> Result<()> {
    let desired = if enabled { Guard::Owned } else { Guard::Absent };
    match host.guard(root)? {
        Guard::Other => bail!("同名登录任务不归本工具管理，已保留"),
        current if current == desired => return Ok(()),
        _ => host.set_guard(root, enabled)?,
    }
    ensure!(host.guard(root)? == desired, "登录任务写入后验证失败");
    Ok(())
}

/// 保留上次失败的记录，直到每项均恢复成功。每次重试均按当前值校验，不盲目覆盖。
#[derive(Clone, Copy)]
enum Recovery {
    Rollback,
    Retry,
}

fn recover(host: &dyn Host, root: &Path, journal: &Journal, mode: Recovery) -> Result<()> {
    let Some(attempt) = &journal.attempt else {
        return Ok(());
    };
    let mut failures = Vec::new();
    // 只在本次写入失败后恢复刚删掉的任务。处理历史记录时，创建任务必须由本次应用明确要求。
    if (!attempt.guard_before || matches!(mode, Recovery::Rollback))
        && attempt.guard_before != attempt.guard_after
        && let Err(e) = sync_guard(host, root, attempt.guard_before)
    {
        failures.push(format!("登录检查：{e:#}"));
    }
    for change in attempt.changes.iter().rev() {
        if let Err(e) = undo(host, change) {
            failures.push(format!("{}：{e:#}", change.member.name()));
        }
    }
    ensure!(
        failures.is_empty(),
        "已保留未完成的恢复记录：{}",
        failures.join("；")
    );
    state::save(root, &Journal::stable(journal.state.clone()))
}

fn restart_services(
    host: &dyn Host,
    plan: &Plan,
    live: &Inventory,
    stopped: &mut Vec<Member>,
) -> Result<()> {
    for &member in plan.restart.iter().rev() {
        let current = host.query(member.name())?.context("服务已不存在")?;
        let original = &live.services[&member];
        let expected = plan
            .changes
            .iter()
            .find(|r| r.member == member)
            .map_or(&original.config, |r| &r.applied);
        ensure!(
            &current.config == expected && current.pid == original.pid,
            "{} 已发生变化，取消重启",
            member.name()
        );
        let pid = current.pid.context("服务已停止")?;
        if let Err(error) = host.stop(member, pid) {
            if host
                .query(member.name())
                .ok()
                .flatten()
                .is_some_and(|s| s.pid.is_none())
            {
                stopped.push(member);
            }
            return Err(error.context(format!("停止 {} 失败", member.name())));
        }
        stopped.push(member);
    }
    while let Some(&member) = stopped.last() {
        host.start(member)
            .with_context(|| format!("启动 {} 失败", member.name()))?;
        stopped.pop();
    }
    Ok(())
}

fn commit(
    host: &dyn Host,
    root: &Path,
    live: &Inventory,
    state: State,
    plan: &Plan,
    guard_before: bool,
) -> Result<()> {
    let guard_change = guard_before != plan.next.guard;
    if !guard_change && plan.changes.is_empty() && plan.restart.is_empty() && state == plan.next {
        return Ok(());
    }
    let mut journal = Journal::stable(state);
    let mut stopped = Vec::new();
    let result = (|| -> Result<()> {
        // 每接手一个新服务先更新恢复记录，避免未开始的后续服务卷入回滚。
        for change in &plan.changes {
            let attempt = journal.attempt.get_or_insert_with(|| Attempt {
                changes: vec![],
                guard_before,
                guard_after: guard_before,
            });
            attempt.changes.push(change.clone());
            state::save(root, &journal)?;
            write(host, change.member, &change.original, &change.applied)?;
        }
        if guard_change {
            journal
                .attempt
                .get_or_insert_with(|| Attempt {
                    changes: vec![],
                    guard_before,
                    guard_after: guard_before,
                })
                .guard_after = plan.next.guard;
            state::save(root, &journal)?;
            sync_guard(host, root, plan.next.guard)?;
        }
        restart_services(host, plan, live, &mut stopped)?;
        if journal.attempt.is_some() || journal.state != plan.next {
            state::save(root, &Journal::stable(plan.next.clone()))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        if let Err(e) = recover(host, root, &journal, Recovery::Rollback) {
            failures.push(format!("{e:#}"));
        }
        for member in stopped.into_iter().rev() {
            if let Err(e) = host.start(member) {
                failures.push(format!("无法恢复 {} 的运行状态：{e:#}", member.name()));
            }
        }
        if !failures.is_empty() {
            return Err(error.context(format!("恢复未全部完成：{}", failures.join("；"))));
        }
        return Err(error);
    }
    Ok(())
}

fn persistent_timeout(host: &dyn Host, live: &Inventory) -> Result<bool> {
    let Some(pid) = live.core_pid() else {
        return Ok(false);
    };
    if host.health(Some(pid)) != Health::Stuck {
        return Ok(false);
    }
    host.pause();
    ensure!(
        Inventory::read(host)? == *live,
        "复核期间服务状态发生变化，已取消"
    );
    Ok(host.health(Some(pid)) == Health::Stuck)
}

pub(super) fn run(
    host: &dyn Host,
    root: &Path,
    action: Action,
    restart: bool,
) -> Result<Vec<String>> {
    let mut live = Inventory::read(host)?;
    let mut log = Vec::new();
    let saved = state::read(root, &live)?;
    if let Some(journal) = &saved
        && journal.attempt.is_some()
    {
        recover(host, root, journal, Recovery::Retry)?;
        log.push("已回滚上次未完成的互联操作。".into());
        live = Inventory::read(host)?;
    }
    let state = saved.map(|s| s.state).unwrap_or_default();
    if matches!(action, Action::Revert) && state == State::default() {
        log.push("没有本工具需要还原的局域网互联记录。".into());
        return Ok(log);
    }
    let stuck =
        restart && matches!(action, Action::Apply { .. }) && persistent_timeout(host, &live)?;
    let plan = plan::plan(&live, &state, action, restart, stuck)?;
    let guard = if state.guard || plan.next.guard {
        host.guard(root)?
    } else {
        Guard::Absent
    };
    if guard == Guard::Other {
        ensure!(
            !plan.next.guard,
            "同名登录任务属于其它配置，已取消。可选择不启用登录检查"
        );
        log.push("同名登录任务并非本次安装创建，已保留。".into());
    }
    commit(host, root, &live, state, &plan, guard == Guard::Owned)?;
    if plan.changes.is_empty() {
        log.push("互联服务配置无需修改。".into());
    }
    for change in &plan.changes {
        log.push(format!(
            "✓ {}：{}",
            change.member.name(),
            if matches!(action, Action::Revert) {
                "已还原原配置"
            } else {
                "已配置延迟启动和依赖"
            }
        ));
    }
    if !plan.restart.is_empty() {
        log.push(format!(
            "✓ 已依次恢复运行：{}",
            plan.restart
                .iter()
                .map(|m| m.name())
                .collect::<Vec<_>>()
                .join(" → ")
        ));
    } else if !plan.next.pending.is_empty() {
        log.push("未重启服务。可稍后再次应用，或重启电脑使配置生效。".into());
    }
    if plan.restart.is_empty() && !plan.changes.is_empty() && plan.next.pending.is_empty() {
        log.push("未重启服务，修改将在下次启动服务时生效。".into());
    }
    for conflict in &plan.conflicts {
        log.push(format!(
            "⚠ {} 已变化或不存在，已跳过并保留恢复记录。",
            conflict.name()
        ));
    }
    if plan.next.guard {
        log.push(format!("✓ 已启用当前用户登录检查：{LOGON_TASK_NAME}"));
    } else if guard == Guard::Owned {
        log.push("✓ 已移除本工具的登录检查。".into());
    }
    Ok(log)
}
