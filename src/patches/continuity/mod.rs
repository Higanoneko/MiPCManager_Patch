//! 局域网互联。采集一次只读快照，纯函数计算配置差异，再由事务执行器写回。
mod health;
mod maintenance;
pub(crate) use maintenance::with_stopped;
mod plan;
mod platform;
mod state;
#[cfg(test)]
mod tests;
mod transaction;
use crate::infra::service::{Config, Snapshot, Start};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const CORE_SERVICE: &str = "micont_service";
pub const LOGON_TASK_NAME: &str = r"\MIPCPlus_ContinuityLogonGuard";
const PREVIOUS_LOGON_TASK_NAME: &str = r"\MiPCM_ContinuityLogonGuard";
const SSO: &str = "MiService";
const LOCK: &str = r"Global\MiPCM_ContinuityMaintenance_v3";

/// 唯一允许改动的四个服务。服务名不来自文件、命令行或日志。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Member {
    #[serde(rename = "micont_service")]
    Core,
    #[serde(rename = "dist_service")]
    Dist,
    #[serde(rename = "DistributedService")]
    Distributed,
    #[serde(rename = "handoff_service")]
    Handoff,
}

impl Member {
    const ALL: [Self; 4] = [Self::Core, Self::Dist, Self::Distributed, Self::Handoff];

    fn name(self) -> &'static str {
        match self {
            Self::Core => CORE_SERVICE,
            Self::Dist => "dist_service",
            Self::Distributed => "DistributedService",
            Self::Handoff => "handoff_service",
        }
    }

    fn dependency(self) -> &'static str {
        match self {
            Self::Core => SSO,
            _ => CORE_SERVICE,
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Debug)]
struct Inventory {
    services: BTreeMap<Member, Snapshot>,
    sso: Option<Snapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    member: Member,
    original: Config,
    applied: Config,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    member: Member,
    pid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct State {
    records: Vec<Record>,
    guard: bool,
    pending: Vec<Pending>,
}

impl State {
    fn record(&self, member: Member) -> Option<&Record> {
        self.records.iter().find(|r| r.member == member)
    }
}

#[derive(Clone, Copy)]
enum Action {
    Apply { guard: bool },
    Revert,
}

#[derive(Debug)]
struct Plan {
    changes: Vec<Record>,
    next: State,
    restart: Vec<Member>,
    conflicts: Vec<Member>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guard {
    Absent,
    Owned,
    Other,
}

use anyhow::{Context, Result};
use health::Health;
use std::path::Path;

trait Host {
    fn query(&self, name: &str) -> Result<Option<Snapshot>>;
    fn write(&self, member: Member, before: &Config, after: &Config) -> Result<()>;
    fn stop(&self, member: Member, pid: u32) -> Result<()>;
    fn start(&self, member: Member) -> Result<()>;
    fn guard(&self, root: &Path) -> Result<Guard>;
    fn set_guard(&self, root: &Path, enable: bool) -> Result<()>;
    fn health(&self, pid: Option<u32>) -> Health;
    fn pause(&self);
}

impl Inventory {
    fn read(host: &dyn Host) -> Result<Self> {
        let mut services = BTreeMap::new();
        for member in Member::ALL {
            if let Some(snapshot) = host
                .query(member.name())
                .with_context(|| format!("无法查询 {}", member.name()))?
            {
                services.insert(member, snapshot);
            }
        }
        Ok(Self {
            services,
            sso: host.query(SSO)?,
        })
    }

    fn core_pid(&self) -> Option<u32> {
        self.services.get(&Member::Core).and_then(|s| s.pid)
    }
}

/// 应用和还原均通过同一事务执行器，避免三端对服务状态作出不同决定。
pub fn apply(root: &Path, restart: bool, guard: bool) -> Result<Vec<String>> {
    operate(root, Action::Apply { guard }, restart)
}

pub fn revert(root: &Path, restart: bool) -> Result<Vec<String>> {
    operate(root, Action::Revert, restart)
}

fn operate(root: &Path, action: Action, restart: bool) -> Result<Vec<String>> {
    exclusive(|| transaction::run(&platform::System, root, action, restart))
}

#[derive(Debug)]
pub struct Status {
    pub available: bool,
    pub lines: Vec<String>,
}

pub fn current_state(root: &Path) -> Result<Status> {
    status(&platform::System, root)
}

fn status(host: &dyn Host, root: &Path) -> Result<Status> {
    let live = Inventory::read(host)?;
    let saved = state::read(root, &live)?;
    let core = live.services.get(&Member::Core);
    let available = saved.is_some() || core.is_some_and(|s| s.config.start != Start::Disabled);
    let mut lines = Vec::new();
    let sso = live
        .sso
        .as_ref()
        .is_some_and(|s| s.config.start != Start::Disabled);
    if let Some(service) = core {
        let running = if service.pid.is_some() {
            "运行中"
        } else {
            "已停止"
        };
        let health = host.health(service.pid);
        let eligible = live
            .services
            .iter()
            .filter(|(_, s)| s.config.start != Start::Disabled);
        let total = eligible.clone().count();
        let aligned = eligible
            .filter(|(m, s)| plan::target(**m, &s.config, sso) == s.config)
            .count();
        let state = if service.config.start == Start::Disabled {
            "核心服务已禁用".into()
        } else {
            format!("启动配置 {aligned}/{total} 项就绪")
        };
        lines.push(format!(
            "局域网互联：{state}，{running}，{}",
            health.label()
        ));
        for (member, snapshot) in &live.services {
            let cfg = &snapshot.config;
            let start = match cfg.start {
                Start::Disabled => "禁用",
                Start::Manual => "手动",
                Start::Auto if cfg.delayed => "自动（延迟）",
                Start::Auto => "自动",
            };
            let deps = if cfg.dependencies.is_empty() {
                "无".to_string()
            } else {
                cfg.dependencies.join("、")
            };
            lines.push(format!("  {}：{start}，依赖 {deps}", member.name()));
        }
    } else {
        lines.push("局域网互联：未安装 micont_service".into());
    }
    if let Some(journal) = saved {
        if journal.attempt.is_some() {
            lines.push("  上次操作未完成，下次应用或还原时将先尝试恢复。".into());
        }
        if journal
            .state
            .pending
            .iter()
            .any(|p| live.services.get(&p.member).and_then(|s| s.pid) == Some(p.pid))
        {
            lines.push("  启动顺序待重启生效。".into());
        }
        for record in &journal.state.records {
            if !live
                .services
                .get(&record.member)
                .is_some_and(|s| s.config == record.applied)
            {
                lines.push(format!(
                    "  {} 已变化或不存在，保留恢复记录。",
                    record.member.name()
                ));
            }
        }
        if journal.state.guard {
            lines.push(match host.guard(root) {
                Ok(Guard::Owned) => "  登录检查：已启用".into(),
                Ok(Guard::Other) => "  登录检查：同名任务已变化或来自其它安装。".into(),
                Ok(Guard::Absent) => "  登录检查：任务缺失。".into(),
                Err(error) => format!("  登录检查：无法读取（{error:#}）"),
            });
        } else {
            lines.push("  登录检查：未启用。".into());
        }
    }
    Ok(Status { available, lines })
}

pub(crate) fn exclusive<T>(action: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::infra::lock::exclusive(LOCK, action)
}

/// 只在已确认主产品卸载成功后调用。任务名相同但归属不同的任务保留。
pub(crate) fn remove_owned_guard(root: &Path) -> Result<bool> {
    remove_guard(&platform::System, root)
}

fn remove_guard(host: &dyn Host, root: &Path) -> Result<bool> {
    if host.guard(root)? != Guard::Owned {
        return Ok(false);
    }
    host.set_guard(root, false)?;
    anyhow::ensure!(
        host.guard(root)? == Guard::Absent,
        "未能删除局域网互联登录检查"
    );
    Ok(true)
}

pub(crate) fn remove_recovery_file(root: &Path) -> Result<bool> {
    // 保留无法确认为本工具所写的同名文件。
    if state::read(root, &Inventory::default())?.is_none() {
        return Ok(false);
    }
    state::remove(root)
}
