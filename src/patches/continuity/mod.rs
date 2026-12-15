//! 局域网互联修复：解决开机服务竞态与锁屏前提前启动导致的同局域网设备无法发现 / 无法互联问题。
//!
//! ## 根因
//! 1. **开机服务启动竞态**：Windows 开机时，`micont_service`（XiaoMi Continuity Service）与
//!    `MiService`（小米账号 SSO 管道服务）同为普通自启动（`AUTO_START`）且无服务依赖关系。
//!    `micont_service` 常抢在 `MiService` 完成子服务初始化前请求账号状态，触发
//!    `MiAccountImpl::RefreshAccountRegion: get account region timeout` 且不再重试。
//! 2. **锁屏阶段提前启动卡死**：即使已为 `micont_service` 配置延迟启动（`AUTO_START (DELAYED)`）
//!    与 `MiService` 依赖，Windows 仍会在开机约 2 分钟后（用户尚未登录桌面的锁屏阶段）拉起服务。
//!    此时无交互式用户会话（`UserInfo::GetRegionCode: can not get user token` /
//!    `RefreshAccountRegion timeout`），底层随后固定写入 `set account_id=0000`。用户稍后登录桌面时，
//!    `dmsdk` 虽会同步云端设备列表，但 `lyra-identity-account` 不会补发 `MiAccountBase::OnAccountLogin`，
//!    `this_account_id` 永久停留在 `[0000]`，将同局域网已收到 mDNS/BLE 广播的同账号手机判定为不可信设备
//!    （`trusted_types=0`）；单纯重启桌面端 `XiaomiPCManager.exe` 不会重启 Windows 系统服务 `micont_service`。
//!
//! ## 方案
//! 1. **第一层（服务启动顺序与依赖）**：将 `micont_service` 配置为 `AUTO_START (DELAYED)`，并在本机存在
//!    `MiService` 时显式添加对 `MiService` 的服务依赖；对本机已安装且未禁用的关联协同服务
//!    （`dist_service`、`DistributedService`、`handoff_service`）一并配置为 `AUTO_START (DELAYED)`
//!    并依赖 `micont_service`，确保启动顺序为 `MiService -> micont_service -> 关联服务`。
//! 2. **第二层（用户登录桌面自愈守护任务）**：注册 Windows 计划任务 `\MiPCM_ContinuityLogonGuard`
//!    （`LogonTrigger` 延迟 15 秒，以 `NT AUTHORITY\SYSTEM` `S-1-5-18` 最高权限运行，不限交流电/电池，
//!    通过内嵌 UTF-16LE `-EncodedCommand` 执行且不在磁盘落地额外 `.ps1` 脚本，通过全局互斥锁
//!    `Global\MiPCM_ContinuityLogonGuard` 防止并发重入）。仅按当前运行进程 PID 扫描日志，确认账号仍卡在
//!    `0000` / 超时未登录态且在执行重启前二次复核仍需修复时，才按依赖顺序重启服务。
//! 3. **修改归属追踪与精确还原**：每次修改同时记录修改前原始配置与本工具写入的目标配置至
//!    `.mipcm_continuity_services`（兼容读取旧版 `version=1` 状态文件）；后续重放可增量追加新启用服务，
//!    还原时若发现服务已被用户或其它操作修改（如手动禁用），跳过覆盖并保留冲突记录。

use crate::infra::powershell::{
    decode_console_bytes, run_powershell, system_powershell_path, system32_tool_path,
};
use crate::install;
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// 小米跨端协同核心服务名（XiaoMi Continuity Service）。
pub const CORE_SERVICE: &str = "micont_service";
/// 小米账号 SSO 与基础服务名（完整版小米电脑管家存在）。
pub const SSO_SERVICE: &str = "MiService";
/// 依赖 `micont_service` 的关联协同服务（仅对本机已安装且未禁用的服务生效）。
pub const DEPENDENT_SERVICES: &[&str] = &["dist_service", "DistributedService", "handoff_service"];
/// 用户登录桌面自愈守护计划任务完整 URI。
pub const LOGON_TASK_NAME: &str = r"\MiPCM_ContinuityLogonGuard";

const LOGON_TASK_SHORT_NAME: &str = "MiPCM_ContinuityLogonGuard";
const LOGON_TASK_DELAY: &str = "PT15S";
const LOGON_GUARD_MUTEX: &str = r"Global\MiPCM_ContinuityLogonGuard";
pub(crate) const STATE_FILE_NAME: &str = ".mipcm_continuity_services";
const LYRA_LOG_DIR: &str = r"C:\ProgramData\MI\Lyra\Log";
const MAX_LOG_SCAN_BYTES: u64 = 16 * 1024 * 1024;

/// Windows 服务启动类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Auto,
    DelayedAuto,
    Demand,
    Disabled,
}

impl StartMode {
    pub fn as_sc_arg(self) -> &'static str {
        match self {
            StartMode::Auto => "auto",
            StartMode::DelayedAuto => "delayed-auto",
            StartMode::Demand => "demand",
            StartMode::Disabled => "disabled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StartMode::Auto => "自动",
            StartMode::DelayedAuto => "自动(延迟启动)",
            StartMode::Demand => "手动",
            StartMode::Disabled => "已禁用",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim() {
            "auto" => Ok(StartMode::Auto),
            "delayed-auto" => Ok(StartMode::DelayedAuto),
            "demand" => Ok(StartMode::Demand),
            "disabled" => Ok(StartMode::Disabled),
            other => bail!("无效的服务启动类型：{other}"),
        }
    }

    fn from_registry_values(start: u32, delayed: u32) -> Result<Self> {
        match start {
            2 if delayed != 0 => Ok(StartMode::DelayedAuto),
            2 => Ok(StartMode::Auto),
            3 => Ok(StartMode::Demand),
            4 => Ok(StartMode::Disabled),
            other => bail!("不支持的服务 Start 数值：{other}"),
        }
    }
}

/// 单个 Windows 服务的启动类型与依赖配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub name: String,
    pub start_mode: StartMode,
    pub dependencies: Vec<String>,
}

/// 服务实时运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceRuntimeState {
    Stopped,
    StartPending,
    StopPending,
    Running,
    Other,
}

/// 单项服务的备份与归属记录（同时保留修改前配置与本工具写入的目标配置）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedServiceRecord {
    orig: ServiceConfig,
    applied: Option<ServiceConfig>,
}

impl SavedServiceRecord {
    fn matches_applied(&self, current: &ServiceConfig) -> bool {
        match &self.applied {
            Some(applied) => current == applied,
            // 旧版 v1 未记录写入目标：仅当当前配置仍符合原本期望目标或原始形态时才允许覆盖，
            // 避免服务被用户改为手动+其它依赖或禁用后被误还原。
            None => {
                if current.start_mode == StartMode::Disabled {
                    return false;
                }
                if current == &self.orig {
                    return true;
                }
                if self.orig.name.eq_ignore_ascii_case(CORE_SERVICE) {
                    current == &target_config_for(&self.orig, false)
                        || current == &target_config_for(&self.orig, true)
                } else {
                    current == &target_config_for(&self.orig, false)
                }
            }
        }
    }
}

/// 持久化的局域网互联修复备份状态（支持 `version=2` 归属追踪与兼容旧版 `version=1`）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedState {
    services: Vec<SavedServiceRecord>,
    conflicts: Vec<SavedServiceRecord>,
    logon_task: Option<String>,
    pending_restart: Vec<String>,
    started_disabled: Vec<String>,
}

/// 应用局域网互联修复后的结果汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub configured: Vec<String>,
    pub already_configured: Vec<String>,
    pub restarted: Vec<String>,
    pub sso_service_present: bool,
    pub state_saved: bool,
    pub logon_task_created: bool,
    pub logon_task_updated: bool,
}

/// 还原局域网互联服务配置后的结果汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOutcome {
    pub restored: Vec<String>,
    pub skipped_missing: Vec<String>,
    pub skipped_modified: Vec<String>,
    pub restarted: Vec<String>,
    pub logon_task_removed: bool,
}

trait ContinuityExecutor {
    fn query_service_config(&self, name: &str) -> Result<Option<ServiceConfig>>;
    fn query_service_runtime_state(&self, name: &str) -> Result<ServiceRuntimeState>;
    fn apply_service_config(&self, cfg: &ServiceConfig) -> Result<()>;
    fn stop_service(&self, name: &str) -> Result<()>;
    fn start_service(&self, name: &str) -> Result<()>;
    fn query_task_exists(&self) -> Result<bool>;
    fn install_logon_task(&self) -> Result<()>;
    fn remove_logon_task(&self) -> Result<bool>;
    fn query_running_pid(&self, name: &str) -> Option<u32>;
    fn sleep(&self, dur: Duration);
}

struct RealContinuityExecutor;

impl ContinuityExecutor for RealContinuityExecutor {
    fn query_service_config(&self, name: &str) -> Result<Option<ServiceConfig>> {
        query_service_config(name)
    }

    fn query_service_runtime_state(&self, name: &str) -> Result<ServiceRuntimeState> {
        query_service_runtime_state_sc(name)
    }

    fn apply_service_config(&self, cfg: &ServiceConfig) -> Result<()> {
        apply_service_config(cfg)
    }

    fn stop_service(&self, name: &str) -> Result<()> {
        stop_service_and_wait(name, |d| self.sleep(d))
    }

    fn start_service(&self, name: &str) -> Result<()> {
        start_service_and_wait(name, |d| self.sleep(d))
    }

    fn query_task_exists(&self) -> Result<bool> {
        query_logon_task_exists()
    }

    fn install_logon_task(&self) -> Result<()> {
        install_logon_task()
    }

    fn remove_logon_task(&self) -> Result<bool> {
        remove_logon_task()
    }

    fn query_running_pid(&self, name: &str) -> Option<u32> {
        query_running_service_pid(name)
    }

    fn sleep(&self, dur: Duration) {
        std::thread::sleep(dur);
    }
}

fn service_is_usable(exec: &dyn ContinuityExecutor, name: &str) -> Result<bool> {
    Ok(matches!(
        exec.query_service_config(name)?,
        Some(cfg) if cfg.start_mode != StartMode::Disabled
    ))
}

/// 应用局域网互联修复：配置延迟启动与依赖关系、注册登录自愈守护任务，并可选按序重启服务。
///
/// `state_dir` 为状态文件 `.mipcm_continuity_services` 所在目录（通常为安装根目录）。
pub fn apply(state_dir: &Path, restart_services: bool) -> Result<ApplyOutcome> {
    apply_with_executor(state_dir, restart_services, &RealContinuityExecutor)
}

fn has_dep_ci(deps: &[String], target: &str) -> bool {
    deps.iter().any(|d| d.eq_ignore_ascii_case(target))
}

fn push_unique_ci(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|x| x.eq_ignore_ascii_case(item)) {
        list.push(item.to_string());
    }
}

fn is_partial_apply_state(
    orig: &ServiceConfig,
    applied: &ServiceConfig,
    current: &ServiceConfig,
) -> bool {
    current == orig
        || current == applied
        || (current.start_mode == applied.start_mode && current.dependencies == orig.dependencies)
        || (current.start_mode == orig.start_mode && current.dependencies == applied.dependencies)
}

fn save_or_remove_state(state_path: &Path, state: &SavedState) -> Result<()> {
    if state.services.is_empty()
        && state.conflicts.is_empty()
        && state.logon_task.is_none()
        && state.pending_restart.is_empty()
        && state.started_disabled.is_empty()
    {
        remove_state_file(state_path)
    } else {
        write_state_file(state_path, state)
    }
}

fn apply_with_executor(
    state_dir: &Path,
    restart_services: bool,
    exec: &dyn ContinuityExecutor,
) -> Result<ApplyOutcome> {
    // 仅当 MiService 存在且未被禁用时，才将其纳入 micont_service 强依赖。
    let sso_service_usable = service_is_usable(exec, SSO_SERVICE)?;

    let Some(core) = exec.query_service_config(CORE_SERVICE)? else {
        bail!(
            "未检测到 XiaoMi Continuity Service（{CORE_SERVICE}）服务，请确认已安装小米电脑管家或小米互联"
        );
    };

    let mut current_configs = vec![core];
    for &name in DEPENDENT_SERVICES {
        if let Some(cfg) = exec.query_service_config(name)?
            && cfg.start_mode != StartMode::Disabled
        {
            // 仅接管未禁用的关联协同服务，尊重用户禁用配置。
            current_configs.push(cfg);
        }
    }

    let task_existed = exec.query_task_exists()?;
    let state_path = state_file_path(state_dir);
    let existing_saved = read_state_file(&state_path)?;
    let mut next_services = existing_saved
        .as_ref()
        .map(|s| s.services.clone())
        .unwrap_or_default();
    let mut next_conflicts = existing_saved
        .as_ref()
        .map(|s| s.conflicts.clone())
        .unwrap_or_default();
    let next_pending_restart = existing_saved
        .as_ref()
        .map(|s| s.pending_restart.clone())
        .unwrap_or_default();
    let mut next_started_disabled = existing_saved
        .as_ref()
        .map(|s| s.started_disabled.clone())
        .unwrap_or_default();

    let mut to_update: Vec<(ServiceConfig, ServiceConfig)> = Vec::new();
    let mut already_configured = Vec::new();

    for current in &current_configs {
        let mut target = target_config_for(current, sso_service_usable);
        // 若此前本工具为 micont_service 添加了 MiService 依赖，但 MiService 后续被禁用，则剥离该依赖。
        if current.name.eq_ignore_ascii_case(CORE_SERVICE)
            && !sso_service_usable
            && has_dep_ci(&target.dependencies, SSO_SERVICE)
            && next_services
                .iter()
                .find(|r| r.orig.name.eq_ignore_ascii_case(CORE_SERVICE))
                .is_some_and(|saved| !has_dep_ci(&saved.orig.dependencies, SSO_SERVICE))
        {
            target
                .dependencies
                .retain(|d| !d.eq_ignore_ascii_case(SSO_SERVICE));
        }
        if current == &target {
            already_configured.push(current.name.clone());
        } else {
            to_update.push((current.clone(), target));
        }
    }

    let mut state_dirty = false;

    for (orig, target) in &to_update {
        let before_conflicts = next_conflicts.len();
        next_conflicts.retain(|c| !c.orig.name.eq_ignore_ascii_case(&orig.name));
        if next_conflicts.len() != before_conflicts {
            state_dirty = true;
        }

        if let Some(existing) = next_services
            .iter_mut()
            .find(|r| r.orig.name.eq_ignore_ascii_case(&orig.name))
        {
            // 若当前状态处于上次双步配置写入（start=/depend=）中断后的中间态，保留原始配置。
            let is_partial = existing
                .applied
                .as_ref()
                .is_some_and(|prev_applied| is_partial_apply_state(&existing.orig, prev_applied, orig));
            if !is_partial && !existing.matches_applied(orig) {
                existing.orig = orig.clone();
                state_dirty = true;
            }
            if existing.applied.as_ref() != Some(target) {
                existing.applied = Some(target.clone());
                state_dirty = true;
            }
        } else {
            next_services.push(SavedServiceRecord {
                orig: orig.clone(),
                applied: Some(target.clone()),
            });
            state_dirty = true;
        }
    }

    if restart_services
        && current_configs[0].start_mode == StartMode::Disabled
        && !has_dep_ci(&next_started_disabled, CORE_SERVICE)
    {
        next_started_disabled.push(CORE_SERVICE.to_string());
        state_dirty = true;
    }

    if existing_saved.as_ref().and_then(|s| s.logon_task.as_deref()) != Some(LOGON_TASK_NAME) {
        state_dirty = true;
    }

    let mut state_saved = false;
    if state_dirty {
        let next_state = SavedState {
            services: next_services,
            conflicts: next_conflicts,
            logon_task: Some(LOGON_TASK_NAME.to_string()),
            pending_restart: next_pending_restart,
            started_disabled: next_started_disabled,
        };
        write_state_file(&state_path, &next_state)?;
        state_saved = true;
    }

    let mut configured = Vec::new();
    for (_, target) in &to_update {
        exec.apply_service_config(target)?;
        configured.push(target.name.clone());
    }

    exec.install_logon_task()?;
    let logon_task_created = !task_existed;
    let logon_task_updated = task_existed;

    let restarted = if restart_services {
        let active_dependents: Vec<&str> = current_configs
            .iter()
            .skip(1)
            .map(|cfg| cfg.name.as_str())
            .collect();
        restart_service_chain_with_executor(sso_service_usable, &active_dependents, &[], exec)?
    } else {
        Vec::new()
    };

    Ok(ApplyOutcome {
        configured,
        already_configured,
        restarted,
        sso_service_present: sso_service_usable,
        state_saved,
        logon_task_created,
        logon_task_updated,
    })
}

/// 按状态文件 `.mipcm_continuity_services` 还原归属本工具的服务原始配置与依赖，并卸载登录守护任务。
///
/// 若某服务在应用后被用户或其它操作修改，将跳过覆盖并保留冲突记录。
pub fn revert(state_dir: &Path, restart_services: bool) -> Result<RevertOutcome> {
    revert_with_executor(state_dir, restart_services, &RealContinuityExecutor)
}

fn revert_with_executor(
    state_dir: &Path,
    restart_services: bool,
    exec: &dyn ContinuityExecutor,
) -> Result<RevertOutcome> {
    let state_path = state_file_path(state_dir);
    let saved = read_state_file(&state_path)?;
    let task_present = exec.query_task_exists()?;

    let Some(saved_state) = saved else {
        if task_present {
            bail!(
                "未找到当前目录的局域网互联状态文件（{}），已保留全局守护任务 {} 以免误删其他目录的配置",
                state_path.display(),
                LOGON_TASK_NAME
            );
        }
        bail!(
            "未找到局域网互联服务配置备份（{}），尚未应用该修复或备份已被移除",
            state_path.display()
        );
    };

    let logon_task_removed = if task_present && saved_state.logon_task.is_some() {
        exec.remove_logon_task()?
    } else {
        false
    };

    let mut restored = Vec::new();
    let mut skipped_missing = Vec::new();
    let mut skipped_modified = Vec::new();
    let mut remaining_services = Vec::new();
    let mut conflicts = Vec::new();

    for rec in &saved_state.services {
        match exec.query_service_config(&rec.orig.name)? {
            None => {
                // 暂不存在时保留还原记录，待服务重新出现后重试可继续还原。
                skipped_missing.push(rec.orig.name.clone());
                remaining_services.push(rec.clone());
            }
            Some(current) => {
                if rec.matches_applied(&current) {
                    exec.apply_service_config(&rec.orig)?;
                    restored.push(rec.orig.name.clone());
                } else {
                    skipped_modified.push(rec.orig.name.clone());
                    conflicts.push(rec.clone());
                }
            }
        }
    }
    for prev_conflict in &saved_state.conflicts {
        if !conflicts
            .iter()
            .any(|c| c.orig.name.eq_ignore_ascii_case(&prev_conflict.orig.name))
            && !restored
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&prev_conflict.orig.name))
        {
            conflicts.push(prev_conflict.clone());
        }
    }

    let mut next_state = SavedState {
        services: remaining_services,
        conflicts,
        logon_task: None,
        pending_restart: saved_state.pending_restart.clone(),
        started_disabled: saved_state.started_disabled.clone(),
    };
    save_or_remove_state(&state_path, &next_state)?;

    let core_skipped = skipped_modified
        .iter()
        .any(|s| s.eq_ignore_ascii_case(CORE_SERVICE));
    let core_restored = restored
        .iter()
        .any(|s| s.eq_ignore_ascii_case(CORE_SERVICE));

    let restarted = if restart_services && !core_skipped {
        match exec.query_service_config(CORE_SERVICE)? {
            Some(core_after) if core_after.start_mode == StartMode::Disabled => {
                let was_started_disabled = core_restored
                    || has_dep_ci(&next_state.started_disabled, CORE_SERVICE);
                if was_started_disabled
                    && exec.query_service_runtime_state(CORE_SERVICE)?
                        != ServiceRuntimeState::Stopped
                {
                    for &name in DEPENDENT_SERVICES.iter().rev() {
                        if let Some(cfg) = exec.query_service_config(name)?
                            && has_dep_ci(&cfg.dependencies, CORE_SERVICE)
                            && exec.query_service_runtime_state(name)?
                                != ServiceRuntimeState::Stopped
                        {
                            exec.stop_service(name)?;
                        }
                    }
                    exec.stop_service(CORE_SERVICE)?;
                }
                next_state
                    .started_disabled
                    .retain(|s| !s.eq_ignore_ascii_case(CORE_SERVICE));
                next_state.pending_restart.clear();
                save_or_remove_state(&state_path, &next_state)?;
                Vec::new()
            }
            Some(_) => {
                let sso_usable = service_is_usable(exec, SSO_SERVICE)?;
                let mut active_dependents = Vec::new();
                for &name in DEPENDENT_SERVICES {
                    if skipped_modified
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(name))
                    {
                        continue;
                    }
                    if let Some(cfg) = exec.query_service_config(name)?
                        && cfg.start_mode != StartMode::Disabled
                    {
                        active_dependents.push(name);
                    }
                }

                let prev_pending = next_state.pending_restart.clone();
                let mut planned_pending = prev_pending.clone();
                for &dep in &active_dependents {
                    if let Some(cfg) = exec.query_service_config(dep)? {
                        let rt = exec.query_service_runtime_state(dep)?;
                        let is_active = matches!(
                            rt,
                            ServiceRuntimeState::Running
                                | ServiceRuntimeState::StartPending
                                | ServiceRuntimeState::StopPending
                        );
                        let is_auto =
                            matches!(cfg.start_mode, StartMode::Auto | StartMode::DelayedAuto);
                        if is_active || is_auto {
                            push_unique_ci(&mut planned_pending, dep);
                        }
                    }
                }
                next_state.pending_restart = planned_pending;
                save_or_remove_state(&state_path, &next_state)?;

                let restarted_list = restart_service_chain_with_executor(
                    sso_usable,
                    &active_dependents,
                    &prev_pending,
                    exec,
                )?;
                next_state.pending_restart.clear();
                next_state
                    .started_disabled
                    .retain(|s| !s.eq_ignore_ascii_case(CORE_SERVICE));
                save_or_remove_state(&state_path, &next_state)?;
                restarted_list
            }
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    Ok(RevertOutcome {
        restored,
        skipped_missing,
        skipped_modified,
        restarted,
        logon_task_removed,
    })
}

/// 生成用于 `status` 展示的局域网互联服务与登录守护任务状态摘要（只读，不报错）。
pub fn current_state_summary(state_dir: &Path) -> String {
    current_state_summary_with_executor(state_dir, &RealContinuityExecutor)
}

fn current_state_summary_with_executor(
    state_dir: &Path,
    exec: &dyn ContinuityExecutor,
) -> String {
    let core = match exec.query_service_config(CORE_SERVICE) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return format!("未检测到 {CORE_SERVICE} 服务"),
        Err(error) => return format!("查询失败（{error}）"),
    };

    let sso_usable = service_is_usable(exec, SSO_SERVICE).unwrap_or(false);
    let saved_opt = read_state_file(&state_file_path(state_dir)).ok().flatten();
    let has_backup = saved_opt
        .as_ref()
        .is_some_and(|s| !s.services.is_empty() || s.logon_task.is_some());
    let target_core = target_config_for(&core, sso_usable);
    let task_present = exec.query_task_exists().unwrap_or(false);
    let race_detected = detect_latest_boot_race_with_pid(exec.query_running_pid(CORE_SERVICE));

    format_state_summary(&core, &target_core, has_backup, task_present, race_detected)
}

fn format_state_summary(
    core: &ServiceConfig,
    target_core: &ServiceConfig,
    has_backup: bool,
    task_present: bool,
    race_detected: bool,
) -> String {
    let deps_text = if core.dependencies.is_empty() {
        "无依赖".to_string()
    } else {
        format!("依赖 {}", core.dependencies.join(", "))
    };
    let backup_text = if has_backup {
        "；已记录还原备份"
    } else {
        ""
    };
    let base = if core == target_core && task_present {
        format!(
            "已修复（{}，{}；已配置登录自检守护{backup_text}）",
            core.start_mode.label(),
            deps_text
        )
    } else if core == target_core {
        format!(
            "部分修复（{}，{}；缺少登录自检守护任务，建议重新应用{backup_text}）",
            core.start_mode.label(),
            deps_text
        )
    } else {
        let task_note = if task_present {
            "；已存在登录守护任务"
        } else {
            ""
        };
        format!(
            "未修复（{}，{}{task_note}{backup_text}）",
            core.start_mode.label(),
            deps_text
        )
    };

    if race_detected {
        format!("{base} ⚠ 检测到近期开机/锁屏账号初始化超时或卡在未登录态(0000)，建议执行修复")
    } else {
        base
    }
}

/// 为检测到的服务列表计算目标配置（纯逻辑，便于单元测试）。
#[cfg_attr(not(test), allow(dead_code))]
fn plan_target_configs(
    existing: &[ServiceConfig],
    sso_service_present: bool,
) -> Vec<ServiceConfig> {
    existing
        .iter()
        .filter(|cfg| {
            cfg.name.eq_ignore_ascii_case(CORE_SERVICE) || cfg.start_mode != StartMode::Disabled
        })
        .map(|cfg| target_config_for(cfg, sso_service_present))
        .collect()
}

fn target_config_for(current: &ServiceConfig, sso_service_present: bool) -> ServiceConfig {
    let mut deps = current.dependencies.clone();
    let required_dep = if current.name.eq_ignore_ascii_case(CORE_SERVICE) {
        sso_service_present.then_some(SSO_SERVICE)
    } else if DEPENDENT_SERVICES
        .iter()
        .any(|name| current.name.eq_ignore_ascii_case(name))
    {
        Some(CORE_SERVICE)
    } else {
        None
    };

    if let Some(dep) = required_dep
        && !deps
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(dep))
    {
        deps.push(dep.to_string());
    }

    ServiceConfig {
        name: current.name.clone(),
        start_mode: StartMode::DelayedAuto,
        dependencies: deps,
    }
}

// ── Windows SCM 查询 / 配置 / 按序重启 ───────────────────────────

fn query_service_config(name: &str) -> Result<Option<ServiceConfig>> {
    validate_service_name(name)?;
    let script = format!(
        "$p = 'HKLM:\\SYSTEM\\CurrentControlSet\\Services\\{name}'; \
         if (-not (Test-Path $p)) {{ exit 0 }}; \
         $props = Get-ItemProperty -Path $p -ErrorAction Stop; \
         $delayed = if ($null -ne $props.DelayedAutostart) {{ [int]$props.DelayedAutostart }} else {{ 0 }}; \
         $deps = if ($null -ne $props.DependOnService) {{ ($props.DependOnService | Where-Object {{ $_ -and $_.Trim() -ne '' }}) -join '/' }} else {{ '' }}; \
         '{{0}}|{{1}}|{{2}}|{{3}}' -f '{name}', [int]$props.Start, $delayed, $deps"
    );
    let output = run_powershell(&script).with_context(|| format!("查询服务 {name} 配置失败"))?;
    let Some(line) = output.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return Ok(None);
    };
    parse_registry_query_line(line).map(Some)
}

fn parse_sc_query_state(text: &str) -> ServiceRuntimeState {
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if upper.contains("STATE") || line.contains("状态") {
            if upper.contains("STOP_PENDING") {
                return ServiceRuntimeState::StopPending;
            }
            if upper.contains("START_PENDING") {
                return ServiceRuntimeState::StartPending;
            }
            if upper.contains("STOPPED") {
                return ServiceRuntimeState::Stopped;
            }
            if upper.contains("RUNNING") {
                return ServiceRuntimeState::Running;
            }
        }
    }
    ServiceRuntimeState::Other
}

fn query_service_runtime_state_sc(name: &str) -> Result<ServiceRuntimeState> {
    validate_service_name(name)?;
    let sc = system32_tool_path("sc.exe")?;
    let out = Command::new(&sc)
        .args(["query", name])
        .output()
        .with_context(|| format!("执行 sc.exe query {name} 失败"))?;
    let stdout = decode_console_bytes(&out.stdout);
    let stderr = decode_console_bytes(&out.stderr);
    let txt = format!("{stdout}{stderr}");
    if !out.status.success() {
        if out.status.code() == Some(1060) || txt.contains("1060") {
            return Ok(ServiceRuntimeState::Stopped);
        }
        bail!(
            "查询服务 {name} 运行状态失败（退出码 {:?}）：{}",
            out.status.code(),
            txt.trim()
        );
    }
    Ok(parse_sc_query_state(&txt))
}

fn stop_service_and_wait(name: &str, sleep: impl Fn(Duration)) -> Result<()> {
    validate_service_name(name)?;
    let initial = query_service_runtime_state_sc(name)?;
    if initial == ServiceRuntimeState::Stopped {
        return Ok(());
    }

    let sc = system32_tool_path("sc.exe")?;
    if initial != ServiceRuntimeState::StopPending {
        let out = Command::new(&sc)
            .args(["stop", name])
            .output()
            .with_context(|| format!("执行 sc.exe stop {name} 失败"))?;
        let code = out.status.code();
        if !out.status.success() && !matches!(code, Some(1060) | Some(1062)) {
            let detail = format!(
                "{}{}",
                decode_console_bytes(&out.stdout),
                decode_console_bytes(&out.stderr)
            );
            if !detail.contains("1062") && !detail.contains("1060") {
                bail!("停止服务 {name} 失败（退出码 {code:?}）：{}", detail.trim());
            }
        }
    }

    for _ in 0..40 {
        if query_service_runtime_state_sc(name)? == ServiceRuntimeState::Stopped {
            return Ok(());
        }
        sleep(Duration::from_millis(250));
    }
    bail!("停止服务 {name} 超时（10 秒后仍未进入 STOPPED 状态）");
}

fn start_service_and_wait(name: &str, sleep: impl Fn(Duration)) -> Result<()> {
    validate_service_name(name)?;
    for _ in 0..40 {
        if query_service_runtime_state_sc(name)? != ServiceRuntimeState::StopPending {
            break;
        }
        sleep(Duration::from_millis(250));
    }
    let state_before = query_service_runtime_state_sc(name)?;
    match state_before {
        ServiceRuntimeState::Running => return Ok(()),
        ServiceRuntimeState::StopPending => {
            bail!("服务 {name} 仍处于 STOP_PENDING，无法启动");
        }
        ServiceRuntimeState::StartPending => {}
        ServiceRuntimeState::Stopped | ServiceRuntimeState::Other => {
            let sc = system32_tool_path("sc.exe")?;
            let out = Command::new(&sc)
                .args(["start", name])
                .output()
                .with_context(|| format!("执行 sc.exe start {name} 失败"))?;
            let code = out.status.code();
            if !out.status.success() && code != Some(1056) {
                let detail = format!(
                    "{}{}",
                    decode_console_bytes(&out.stdout),
                    decode_console_bytes(&out.stderr)
                );
                if !detail.contains("1056") {
                    bail!("启动服务 {name} 失败（退出码 {code:?}）：{}", detail.trim());
                }
            }
        }
    }

    for _ in 0..40 {
        if query_service_runtime_state_sc(name)? == ServiceRuntimeState::Running {
            return Ok(());
        }
        sleep(Duration::from_millis(250));
    }
    bail!("启动服务 {name} 超时（10 秒后仍未进入 RUNNING 状态）");
}

fn apply_service_config(cfg: &ServiceConfig) -> Result<()> {
    validate_service_name(&cfg.name)?;
    for dep in &cfg.dependencies {
        validate_service_name(dep)?;
    }

    let start_arg = cfg.start_mode.as_sc_arg();
    let depend_arg = if cfg.dependencies.is_empty() {
        "/".to_string()
    } else {
        cfg.dependencies.join("/")
    };

    let sc = system32_tool_path("sc.exe")?;
    let out1 = Command::new(&sc)
        .args(["config", &cfg.name, "start=", start_arg])
        .output()
        .with_context(|| format!("修改服务 {} 启动类型失败", cfg.name))?;
    if !out1.status.success() {
        let detail = format!(
            "{}{}",
            decode_console_bytes(&out1.stdout),
            decode_console_bytes(&out1.stderr)
        );
        bail!(
            "修改服务 {} 启动类型（{}）失败（退出码 {:?}）：{}",
            cfg.name,
            start_arg,
            out1.status.code(),
            detail.trim()
        );
    }

    let out2 = Command::new(&sc)
        .args(["config", &cfg.name, "depend=", &depend_arg])
        .output()
        .with_context(|| format!("修改服务 {} 依赖失败", cfg.name))?;
    if !out2.status.success() {
        let detail = format!(
            "{}{}",
            decode_console_bytes(&out2.stdout),
            decode_console_bytes(&out2.stderr)
        );
        bail!(
            "修改服务 {} 依赖（{}）失败（退出码 {:?}）：{}",
            cfg.name,
            depend_arg,
            out2.status.code(),
            detail.trim()
        );
    }
    Ok(())
}

fn restart_service_chain_with_executor(
    sso_service_usable: bool,
    active_dependents: &[&str],
    must_restart_deps: &[String],
    exec: &dyn ContinuityExecutor,
) -> Result<Vec<String>> {
    for &name in active_dependents {
        validate_service_name(name)?;
    }

    // 防御性校验：若核心服务依赖已禁用服务，先中止以免停服后无法重启。
    if let Some(core_cfg) = exec.query_service_config(CORE_SERVICE)? {
        for dep in &core_cfg.dependencies {
            if let Some(dep_cfg) = exec.query_service_config(dep)?
                && dep_cfg.start_mode == StartMode::Disabled
            {
                bail!(
                    "核心服务 {CORE_SERVICE} 当前仍依赖已禁用的服务 {dep}，已中止重启以免服务无法重新启动"
                );
            }
        }
    }

    let mut restarted = Vec::new();

    if sso_service_usable
        && let Some(sso) = exec.query_service_config(SSO_SERVICE)?
        && sso.start_mode != StartMode::Disabled
        && exec.query_service_runtime_state(SSO_SERVICE)? != ServiceRuntimeState::Running
    {
        exec.start_service(SSO_SERVICE)?;
        exec.sleep(Duration::from_secs(2));
        restarted.push(SSO_SERVICE.to_string());
    }

    let mut target_deps = Vec::new();
    for &name in active_dependents {
        if let Some(cfg) = exec.query_service_config(name)?
            && cfg.start_mode != StartMode::Disabled
        {
            let rt = exec.query_service_runtime_state(name)?;
            let was_active = matches!(
                rt,
                ServiceRuntimeState::Running
                    | ServiceRuntimeState::StartPending
                    | ServiceRuntimeState::StopPending
            );
            let is_auto = matches!(cfg.start_mode, StartMode::Auto | StartMode::DelayedAuto);
            let was_pending = has_dep_ci(must_restart_deps, name);
            if was_active || is_auto || was_pending {
                target_deps.push((name, was_active, was_pending));
            }
        }
    }

    for &(dep, was_active, _) in target_deps.iter().rev() {
        if was_active {
            exec.stop_service(dep)?;
        }
    }

    let core_rt = exec.query_service_runtime_state(CORE_SERVICE)?;
    if core_rt != ServiceRuntimeState::Stopped {
        exec.stop_service(CORE_SERVICE)?;
        exec.sleep(Duration::from_secs(1));
    }

    exec.start_service(CORE_SERVICE)?;
    restarted.push(CORE_SERVICE.to_string());

    if !target_deps.is_empty() {
        exec.sleep(Duration::from_secs(2));
        for &(dep, was_active, was_pending) in &target_deps {
            match exec.start_service(dep) {
                Ok(()) => restarted.push(dep.to_string()),
                Err(err) if was_active || was_pending => return Err(err),
                Err(_) => {}
            }
        }
    }

    Ok(restarted)
}

// ── Windows 登录桌面自愈守护计划任务 ─────────────────────────────

fn query_logon_task_exists() -> Result<bool> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $t = Get-ScheduledTask -TaskName '{LOGON_TASK_SHORT_NAME}' -TaskPath '\\' -ErrorAction SilentlyContinue; \
         if ($null -ne $t) {{ 'present' }} else {{ 'missing' }}"
    );
    let output = run_powershell(&script).context("查询局域网互联登录守护计划任务失败")?;
    match output.trim() {
        "present" => Ok(true),
        "missing" => Ok(false),
        other => bail!("查询登录守护计划任务返回异常输出：{other}"),
    }
}

fn install_logon_task() -> Result<()> {
    let ps_exe = system_powershell_path()?;
    let xml = build_logon_task_xml(
        &ps_exe,
        LOGON_TASK_NAME,
        "MiPCM Patch LAN Continuity logon self-healing guard for micont_service.",
    );
    let xml_b64 = encode_base64(xml.as_bytes());
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $bytes = [System.Convert]::FromBase64String('{xml_b64}'); \
         $xml = [System.Text.Encoding]::UTF8.GetString($bytes); \
         Register-ScheduledTask -TaskName '{LOGON_TASK_SHORT_NAME}' -TaskPath '\\' -Xml $xml -Force | Out-Null; \
         'ok'"
    );
    let output = run_powershell(&script).context("注册局域网互联登录守护计划任务失败")?;
    if output.trim() != "ok" {
        bail!("注册登录守护计划任务返回异常输出：{}", output.trim());
    }
    Ok(())
}

/// 若存在局域网互联登录守护任务 `\MiPCM_ContinuityLogonGuard`，则将其卸载。
pub fn remove_logon_task_if_present() -> Result<bool> {
    if !query_logon_task_exists()? {
        return Ok(false);
    }
    remove_logon_task()
}

fn remove_logon_task() -> Result<bool> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $t = Get-ScheduledTask -TaskName '{LOGON_TASK_SHORT_NAME}' -TaskPath '\\' -ErrorAction SilentlyContinue; \
         if ($null -eq $t) {{ 'absent' }} else {{ \
             Unregister-ScheduledTask -TaskName '{LOGON_TASK_SHORT_NAME}' -TaskPath '\\' -Confirm:$false -ErrorAction Stop; \
             'removed' \
         }}"
    );
    let output = run_powershell(&script).context("移除局域网互联登录守护计划任务失败")?;
    match output.trim() {
        "removed" => Ok(true),
        "absent" => Ok(false),
        other => bail!("移除登录守护计划任务返回异常输出：{other}"),
    }
}

/// 生成供登录触发计划任务内联 `-EncodedCommand` 执行的 PowerShell 守护脚本。
///
/// 零磁盘外部脚本依赖，使用 `Global\MiPCM_ContinuityLogonGuard` 互斥锁防止并发重入；
/// 严格仅扫描当前运行进程的 PID 日志（绝不回退到旧进程历史日志），并在重启前二次复核状态。
pub fn build_logon_guard_script() -> String {
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
function Test-MiContLogStuck {{
    param(
        [string]$LogDir,
        [int]$ProcId,
        [long]$MaxBytes,
        [Nullable[DateTime]]$MinWriteTime = $null
    )
    if ($ProcId -le 0 -or -not (Test-Path -LiteralPath $LogDir)) {{ return $false }}
    $pidTag = ('_{{0:D6}}_' -f $ProcId)
    $files = @(Get-ChildItem -LiteralPath $LogDir -Filter "micont_service_micont_*$pidTag*.log" -File |
        Where-Object {{ $null -eq $MinWriteTime -or $_.LastWriteTime -ge $MinWriteTime }} |
        Sort-Object Name)
    if ($files.Count -eq 0) {{ return $false }}
    $stuck = $false
    $loggedIn = $false
    $explicitLogout = $false
    foreach ($f in $files) {{
        $fs = $null
        $sr = $null
        try {{
            $fs = [System.IO.File]::Open($f.FullName, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
            $sr = New-Object System.IO.StreamReader($fs, [System.Text.Encoding]::UTF8, $true)
            $readBytes = 0L
            while ($null -ne ($line = $sr.ReadLine())) {{
                $readBytes += [long]$line.Length + 2L
                if ($readBytes -gt $MaxBytes) {{ break }}
                if ($line.Contains('MiAccountBase::OnAccountLogin')) {{
                    $loggedIn = $true
                    $stuck = $false
                    $explicitLogout = $false
                }} elseif ($line.Contains('MiAccountBase::OnAccountLogout')) {{
                    $loggedIn = $false
                    $explicitLogout = $true
                }} elseif ($line.Contains('SetAdvertisingConfig')) {{
                    $idx = $line.IndexOf('set account_id=')
                    if ($idx -ge 0) {{
                        $val = ($line.Substring($idx + 15).Trim() -split '[\s,;\]\)]')[0]
                        if ($val -match '^0+$') {{
                            $stuck = $true
                            $loggedIn = $false
                        }} elseif ($val.Length -gt 0) {{
                            $loggedIn = $true
                            $stuck = $false
                            $explicitLogout = $false
                        }}
                    }}
                }} elseif (($line.Contains('RefreshAccountRegion') -and $line.Contains('get account region timeout')) -or ($line.Contains('UserInfo::GetRegionCode') -and $line.Contains('can not get user token')) -or $line.Contains('this_account_id=[0000')) {{
                    $stuck = $true
                }}
            }}
        }} finally {{
            if ($null -ne $sr) {{ $sr.Dispose() }}
            if ($null -ne $fs) {{ $fs.Dispose() }}
        }}
    }}
    return ($stuck -and -not $loggedIn -and -not $explicitLogout)
}}

$created = $false
$mtx = New-Object System.Threading.Mutex($false, '{LOGON_GUARD_MUTEX}', [ref]$created)
$acquired = $false
try {{
    try {{
        $acquired = $mtx.WaitOne(0)
    }} catch [System.Threading.AbandonedMutexException] {{
        $acquired = $true
    }}
    if (-not $acquired) {{ return }}

    $svc = Get-CimInstance Win32_Service -Filter "Name='{CORE_SERVICE}'"
    if ($null -eq $svc -or $svc.StartMode -eq 'Disabled') {{ return }}

    for ($i = 0; $i -lt 10 -and (($svc.State -replace '\s', '') -match '^(StartPending|StopPending)$'); $i++) {{
        Start-Sleep -Seconds 1
        $svc = Get-CimInstance Win32_Service -Filter "Name='{CORE_SERVICE}'"
        if ($null -eq $svc -or $svc.StartMode -eq 'Disabled') {{ return }}
    }}

    $sso = Get-CimInstance Win32_Service -Filter "Name='{SSO_SERVICE}'"
    if ($null -ne $sso -and $sso.StartMode -ne 'Disabled' -and $sso.State -ne 'Running') {{
        Start-Service -Name '{SSO_SERVICE}' -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 3
        $svc = Get-CimInstance Win32_Service -Filter "Name='{CORE_SERVICE}'"
        if ($null -eq $svc -or $svc.StartMode -eq 'Disabled') {{ return }}
    }}

    $wasRunning = (($svc.State -replace '\s', '') -eq 'Running')
    $initialPid = [int]$svc.ProcessId
    $needAction = -not $wasRunning

    if ($wasRunning -and $initialPid -gt 0) {{
        $procStart = $null
        try {{
            $p = Get-Process -Id $initialPid -ErrorAction Stop
            if ($null -ne $p.StartTime) {{ $procStart = $p.StartTime.AddSeconds(-5) }}
        }} catch {{}}
        $needAction = Test-MiContLogStuck -LogDir '{LYRA_LOG_DIR}' -ProcId $initialPid -MaxBytes {MAX_LOG_SCAN_BYTES}L -MinWriteTime $procStart
    }}

    if (-not $needAction) {{ return }}

    Start-Sleep -Seconds 2
    $svcNow = Get-CimInstance Win32_Service -Filter "Name='{CORE_SERVICE}'"
    if ($null -eq $svcNow -or $svcNow.StartMode -eq 'Disabled') {{ return }}
    $nowRunning = (($svcNow.State -replace '\s', '') -eq 'Running')
    if ($wasRunning) {{
        if ($nowRunning) {{
            $nowPid = [int]$svcNow.ProcessId
            $nowStart = $null
            try {{
                $pNow = Get-Process -Id $nowPid -ErrorAction Stop
                if ($null -ne $pNow.StartTime) {{ $nowStart = $pNow.StartTime.AddSeconds(-5) }}
            }} catch {{}}
            if (-not (Test-MiContLogStuck -LogDir '{LYRA_LOG_DIR}' -ProcId $nowPid -MaxBytes {MAX_LOG_SCAN_BYTES}L -MinWriteTime $nowStart)) {{
                return
            }}
        }} else {{
            $wasRunning = $false
        }}
    }} elseif ($nowRunning) {{
        return
    }}

    $deps = @()
    foreach ($dName in @('dist_service', 'DistributedService', 'handoff_service')) {{
        $dSvc = Get-CimInstance Win32_Service -Filter "Name='$dName'"
        if ($null -ne $dSvc -and $dSvc.StartMode -ne 'Disabled') {{
            if (($wasRunning -and $dSvc.State -eq 'Running') -or (-not $wasRunning -and $dSvc.StartMode -eq 'Auto')) {{
                $deps += $dName
            }}
        }}
    }}

    if ($wasRunning) {{
        for ($i = $deps.Count - 1; $i -ge 0; $i--) {{
            Stop-Service -Name $deps[$i] -Force -ErrorAction SilentlyContinue
        }}
        Stop-Service -Name '{CORE_SERVICE}' -Force -ErrorAction SilentlyContinue
        for ($i = 0; $i -lt 20; $i++) {{
            $chk = Get-CimInstance Win32_Service -Filter "Name='{CORE_SERVICE}'"
            if ($null -eq $chk -or (($chk.State -replace '\s', '') -eq 'Stopped')) {{ break }}
            Start-Sleep -Milliseconds 500
        }}
    }}

    Start-Service -Name '{CORE_SERVICE}' -ErrorAction Stop
    if ($deps.Count -gt 0) {{
        Start-Sleep -Seconds 2
        foreach ($dName in $deps) {{
            Start-Service -Name $dName -ErrorAction SilentlyContinue
        }}
    }}
}} finally {{
    if ($acquired) {{
        try {{ $mtx.ReleaseMutex() }} catch {{}}
    }}
    if ($null -ne $mtx) {{ $mtx.Dispose() }}
}}"#
    )
}

fn build_logon_task_xml(powershell_exe: &Path, task_uri: &str, description: &str) -> String {
    let encoded_cmd = encode_powershell_encoded_command(&build_logon_guard_script());
    let command = escape_xml_text(&powershell_exe.to_string_lossy());
    let uri = escape_xml_text(task_uri);
    let desc = escape_xml_text(description);
    let arguments = escape_xml_text(&format!(
        "-NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {encoded_cmd}"
    ));

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo>\r\n\
    <Description>{desc}</Description>\r\n\
    <URI>{uri}</URI>\r\n\
  </RegistrationInfo>\r\n\
  <Triggers>\r\n\
    <LogonTrigger>\r\n\
      <Enabled>true</Enabled>\r\n\
      <Delay>{LOGON_TASK_DELAY}</Delay>\r\n\
    </LogonTrigger>\r\n\
  </Triggers>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <UserId>S-1-5-18</UserId>\r\n\
      <RunLevel>HighestAvailable</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>true</AllowHardTerminate>\r\n\
    <StartWhenAvailable>false</StartWhenAvailable>\r\n\
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\r\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n\
    <Enabled>true</Enabled>\r\n\
    <Hidden>false</Hidden>\r\n\
    <RunOnlyIfIdle>false</RunOnlyIfIdle>\r\n\
    <WakeToRun>false</WakeToRun>\r\n\
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>\r\n\
    <Priority>7</Priority>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{command}</Command>\r\n\
      <Arguments>{arguments}</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>"
    )
}

fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_powershell_encoded_command(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    encode_base64(&bytes)
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ── 状态文件序列化 / 校验 ────────────────────────────────────────

fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

fn write_state_file(path: &Path, state: &SavedState) -> Result<()> {
    let content = serialize_state(state)?;
    install::write_file_atomic(path, content.as_bytes())
}

fn read_state_file(path: &Path) -> Result<Option<SavedState>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("读取局域网互联服务状态文件失败 {}", path.display()))?;
    parse_state(&content).map(Some)
}

fn remove_state_file(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)
            .with_context(|| format!("删除局域网互联服务状态文件失败 {}", path.display()))?;
    }
    Ok(())
}

fn format_record_line(prefix: &str, rec: &SavedServiceRecord) -> Result<String> {
    validate_service_name(&rec.orig.name)?;
    for dep in &rec.orig.dependencies {
        validate_service_name(dep)?;
    }
    if let Some(applied) = &rec.applied {
        validate_service_name(&applied.name)?;
        for dep in &applied.dependencies {
            validate_service_name(dep)?;
        }
        Ok(format!(
            "{prefix}={}|{}|{}|{}|{}\n",
            rec.orig.name,
            rec.orig.start_mode.as_sc_arg(),
            rec.orig.dependencies.join("/"),
            applied.start_mode.as_sc_arg(),
            applied.dependencies.join("/"),
        ))
    } else {
        Ok(format!(
            "{prefix}={}|{}|{}\n",
            rec.orig.name,
            rec.orig.start_mode.as_sc_arg(),
            rec.orig.dependencies.join("/"),
        ))
    }
}

fn parse_record_fields(record: &str) -> Result<SavedServiceRecord> {
    let fields: Vec<&str> = record.split('|').collect();
    if fields.len() != 3 && fields.len() != 5 {
        bail!("状态记录格式无效：{record}");
    }
    let name = fields[0].trim();
    validate_service_name(name)?;
    let orig_start = StartMode::parse(fields[1].trim())?;
    let orig_deps = parse_dependency_list(fields[2].trim())?;
    let orig = ServiceConfig {
        name: name.to_string(),
        start_mode: orig_start,
        dependencies: orig_deps,
    };
    let applied = if fields.len() == 5 {
        let app_start = StartMode::parse(fields[3].trim())?;
        let app_deps = parse_dependency_list(fields[4].trim())?;
        Some(ServiceConfig {
            name: name.to_string(),
            start_mode: app_start,
            dependencies: app_deps,
        })
    } else {
        None
    };
    Ok(SavedServiceRecord { orig, applied })
}

fn serialize_state(state: &SavedState) -> Result<String> {
    let mut out = String::from("version=2\n");
    for rec in &state.services {
        out.push_str(&format_record_line("service", rec)?);
    }
    for rec in &state.conflicts {
        out.push_str(&format_record_line("conflict", rec)?);
    }
    for svc in &state.pending_restart {
        validate_service_name(svc)?;
        out.push_str(&format!("pending_restart={svc}\n"));
    }
    for svc in &state.started_disabled {
        validate_service_name(svc)?;
        out.push_str(&format!("started_disabled={svc}\n"));
    }
    if let Some(task) = &state.logon_task {
        validate_task_name(task)?;
        out.push_str(&format!("task={task}\n"));
    }
    Ok(out)
}

fn parse_state(content: &str) -> Result<SavedState> {
    let mut version_seen = false;
    let mut services = Vec::new();
    let mut conflicts = Vec::new();
    let mut logon_task = None;
    let mut pending_restart = Vec::new();
    let mut started_disabled = Vec::new();

    for line in content.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(version) = line.strip_prefix("version=") {
            if version != "1" && version != "2" {
                bail!("不支持的局域网互联状态文件版本：{version}");
            }
            version_seen = true;
            continue;
        }
        if let Some(record) = line.strip_prefix("service=") {
            services.push(parse_record_fields(record)?);
            continue;
        }
        if let Some(record) = line.strip_prefix("conflict=") {
            conflicts.push(parse_record_fields(record)?);
            continue;
        }
        if let Some(svc) = line.strip_prefix("pending_restart=") {
            let trimmed = svc.trim();
            validate_service_name(trimmed)?;
            push_unique_ci(&mut pending_restart, trimmed);
            continue;
        }
        if let Some(svc) = line.strip_prefix("started_disabled=") {
            let trimmed = svc.trim();
            validate_service_name(trimmed)?;
            push_unique_ci(&mut started_disabled, trimmed);
            continue;
        }
        if let Some(task) = line.strip_prefix("task=") {
            let trimmed = task.trim();
            validate_task_name(trimmed)?;
            if logon_task.is_some() {
                bail!("状态文件包含重复的 task 记录：{line}");
            }
            logon_task = Some(trimmed.to_string());
            continue;
        }
        bail!("状态文件包含未知条目：{line}");
    }
    if !version_seen
        || (services.is_empty()
            && conflicts.is_empty()
            && logon_task.is_none()
            && pending_restart.is_empty()
            && started_disabled.is_empty())
    {
        bail!("局域网互联服务状态文件为空或格式无效");
    }
    Ok(SavedState {
        services,
        conflicts,
        logon_task,
        pending_restart,
        started_disabled,
    })
}

fn parse_registry_query_line(line: &str) -> Result<ServiceConfig> {
    let mut fields = line.split('|');
    let name = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少名称"))?
        .trim();
    let start = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少 Start 值"))?
        .trim()
        .parse::<u32>()
        .context("服务 Start 值无效")?;
    let delayed = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少 DelayedAutostart 值"))?
        .trim()
        .parse::<u32>()
        .context("服务 DelayedAutostart 值无效")?;
    let deps_raw = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少依赖字段"))?
        .trim();
    if fields.next().is_some() {
        bail!("服务查询结果格式无效：{line}");
    }
    validate_service_name(name)?;
    let start_mode = StartMode::from_registry_values(start, delayed)?;
    let dependencies = parse_dependency_list(deps_raw)?;
    Ok(ServiceConfig {
        name: name.to_string(),
        start_mode,
        dependencies,
    })
}

fn parse_dependency_list(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut deps = Vec::new();
    for item in raw.split('/').map(str::trim).filter(|s| !s.is_empty()) {
        validate_service_name(item)?;
        deps.push(item.to_string());
    }
    Ok(deps)
}

fn validate_service_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        bail!("无效的 Windows 服务名：{name}");
    }
    Ok(())
}

fn validate_task_name(task: &str) -> Result<()> {
    if !task.starts_with('\\')
        || task.len() < 2
        || task.len() > 200
        || task.contains("..")
        || task.contains('/')
        || task
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '|' | '?' | '*'))
    {
        bail!("无效的计划任务名：{task}");
    }
    Ok(())
}

// ── 只读开机/锁屏账号状态日志诊断 ─────────────────────────────────

#[derive(Debug, Default)]
struct LogAuthScanState {
    saw_stuck_signal: bool,
    logged_in: bool,
    explicit_logout: bool,
}

impl LogAuthScanState {
    fn feed_line(&mut self, line: &str) {
        if line.contains("MiAccountBase::OnAccountLogin") {
            self.logged_in = true;
            self.saw_stuck_signal = false;
            self.explicit_logout = false;
            return;
        }
        if line.contains("MiAccountBase::OnAccountLogout") {
            self.logged_in = false;
            self.explicit_logout = true;
            return;
        }
        if line.contains("SetAdvertisingConfig") {
            if let Some(val) = extract_account_id_value(line) {
                if val.bytes().all(|b| b == b'0') {
                    self.saw_stuck_signal = true;
                    self.logged_in = false;
                } else {
                    self.logged_in = true;
                    self.saw_stuck_signal = false;
                    self.explicit_logout = false;
                }
            }
            return;
        }
        if (line.contains("RefreshAccountRegion") && line.contains("get account region timeout"))
            || (line.contains("UserInfo::GetRegionCode") && line.contains("can not get user token"))
            || line.contains("this_account_id=[0000")
        {
            self.saw_stuck_signal = true;
        }
    }

    fn is_stuck(&self) -> bool {
        self.saw_stuck_signal && !self.logged_in && !self.explicit_logout
    }
}

fn extract_account_id_value(line: &str) -> Option<&str> {
    let rest = line.split_once("set account_id=")?.1.trim_start();
    let val = rest
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ']' | ')'))
        .next()
        .unwrap_or("")
        .trim();
    (!val.is_empty()).then_some(val)
}

fn query_running_service_pid(name: &str) -> Option<u32> {
    validate_service_name(name).ok()?;
    let sc = system32_tool_path("sc.exe").ok()?;
    let out = Command::new(&sc).args(["queryex", name]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let txt = decode_console_bytes(&out.stdout);
    for line in txt.lines() {
        let trimmed = line.trim();
        if let Some((left, right)) = trimmed.split_once(':')
            && left.trim().eq_ignore_ascii_case("PID")
        {
            return right.trim().parse::<u32>().ok().filter(|&p| p > 0);
        }
    }
    None
}

/// 检查当前 `micont_service` 日志是否出现开机超时/锁屏未拿到用户令牌且后续未成功恢复登录。
fn detect_latest_boot_race_with_pid(running_pid: Option<u32>) -> bool {
    let Ok(entries) = fs::read_dir(LYRA_LOG_DIR) else {
        return false;
    };
    let all_logs: Vec<(String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if !(name.starts_with("micont_service_micont_") && name.ends_with(".log")) {
                return None;
            }
            let meta = e.metadata().ok()?;
            (meta.is_file() && meta.len() <= MAX_LOG_SCAN_BYTES).then_some((name, e.path()))
        })
        .collect();

    if all_logs.is_empty() {
        return false;
    }

    let mut target_files: Vec<(String, PathBuf)> = if let Some(pid) = running_pid {
        // 服务正在运行时，严格仅分析当前 PID 日志；若当前进程尚未写日志，绝不回退旧 PID 日志。
        let pid_tag = format!("_{pid:06}_");
        all_logs
            .iter()
            .filter(|(name, _)| name.contains(&pid_tag))
            .cloned()
            .collect()
    } else {
        let mut sorted = all_logs;
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        sorted.pop().into_iter().collect()
    };

    if target_files.is_empty() {
        return false;
    }
    target_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut state = LogAuthScanState::default();
    for (_, path) in target_files {
        let Ok(file) = fs::File::open(path) else {
            continue;
        };
        scan_reader_into_state(BufReader::new(file), &mut state);
    }
    state.is_stuck()
}

fn scan_reader_into_state<R: BufRead>(mut reader: R, state: &mut LogAuthScanState) {
    let mut buf = Vec::new();
    let mut bytes_read = 0u64;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes_read = bytes_read.saturating_add(n as u64);
                if bytes_read > MAX_LOG_SCAN_BYTES {
                    break;
                }
                let line = String::from_utf8_lossy(&buf);
                state.feed_line(&line);
            }
            Err(_) => break,
        }
    }
}

#[cfg(test)]
fn detect_boot_race_in_reader<R: BufRead>(reader: R) -> bool {
    let mut state = LogAuthScanState::default();
    scan_reader_into_state(reader, &mut state);
    state.is_stuck()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Default)]
    struct SimEnv {
        services: BTreeMap<String, (ServiceConfig, ServiceRuntimeState)>,
        task_exists: bool,
        start_calls: Vec<String>,
        stop_calls: Vec<String>,
        fail_stop_once: Option<String>,
    }

    struct SimExecutor {
        env: RefCell<SimEnv>,
    }

    impl SimExecutor {
        fn with_full_defaults() -> Self {
            let mut env = SimEnv::default();
            for (name, start_mode, rt) in [
                (SSO_SERVICE, StartMode::Auto, ServiceRuntimeState::Running),
                (CORE_SERVICE, StartMode::Auto, ServiceRuntimeState::Running),
                ("dist_service", StartMode::Auto, ServiceRuntimeState::Running),
                (
                    "handoff_service",
                    StartMode::Demand,
                    ServiceRuntimeState::Stopped,
                ),
            ] {
                env.services.insert(
                    name.to_string(),
                    (
                        ServiceConfig {
                            name: name.to_string(),
                            start_mode,
                            dependencies: Vec::new(),
                        },
                        rt,
                    ),
                );
            }
            Self {
                env: RefCell::new(env),
            }
        }
    }

    impl ContinuityExecutor for SimExecutor {
        fn query_service_config(&self, name: &str) -> Result<Option<ServiceConfig>> {
            Ok(self
                .env
                .borrow()
                .services
                .get(name)
                .map(|(cfg, _)| cfg.clone()))
        }

        fn query_service_runtime_state(&self, name: &str) -> Result<ServiceRuntimeState> {
            Ok(self
                .env
                .borrow()
                .services
                .get(name)
                .map(|(_, rt)| *rt)
                .unwrap_or(ServiceRuntimeState::Stopped))
        }

        fn apply_service_config(&self, cfg: &ServiceConfig) -> Result<()> {
            let mut env = self.env.borrow_mut();
            let entry = env
                .services
                .get_mut(&cfg.name)
                .ok_or_else(|| anyhow!("missing service {}", cfg.name))?;
            entry.0 = cfg.clone();
            Ok(())
        }

        fn stop_service(&self, name: &str) -> Result<()> {
            let mut env = self.env.borrow_mut();
            if env.fail_stop_once.as_deref() == Some(name) {
                env.fail_stop_once = None;
                bail!("simulated stop failure for {name}");
            }
            env.stop_calls.push(name.to_string());
            if let Some((_, rt)) = env.services.get_mut(name) {
                *rt = ServiceRuntimeState::Stopped;
            }
            Ok(())
        }

        fn start_service(&self, name: &str) -> Result<()> {
            let mut env = self.env.borrow_mut();
            env.start_calls.push(name.to_string());
            if let Some((cfg, rt)) = env.services.get_mut(name) {
                if cfg.start_mode == StartMode::Disabled {
                    bail!("cannot start disabled service {name}");
                }
                *rt = ServiceRuntimeState::Running;
            }
            Ok(())
        }

        fn query_task_exists(&self) -> Result<bool> {
            Ok(self.env.borrow().task_exists)
        }

        fn install_logon_task(&self) -> Result<()> {
            self.env.borrow_mut().task_exists = true;
            Ok(())
        }

        fn remove_logon_task(&self) -> Result<bool> {
            let mut env = self.env.borrow_mut();
            let was = env.task_exists;
            env.task_exists = false;
            Ok(was)
        }

        fn query_running_pid(&self, _name: &str) -> Option<u32> {
            None
        }

        fn sleep(&self, _dur: Duration) {}
    }

    fn temp_state_dir(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mipcm_cont_{tag}_{}_{}",
            std::process::id(),
            nonce
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn decode_utf16le_base64(b64: &str) -> String {
        fn val(ch: u8) -> u8 {
            match ch {
                b'A'..=b'Z' => ch - b'A',
                b'a'..=b'z' => ch - b'a' + 26,
                b'0'..=b'9' => ch - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => unreachable!(),
            }
        }
        let mut bytes = Vec::new();
        for chunk in b64.as_bytes().as_chunks::<4>().0 {
            let a = val(chunk[0]);
            let b = val(chunk[1]);
            let c = if chunk[2] == b'=' { 0 } else { val(chunk[2]) };
            let d = if chunk[3] == b'=' { 0 } else { val(chunk[3]) };
            let n = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
            bytes.push((n >> 16) as u8);
            if chunk[2] != b'=' {
                bytes.push((n >> 8) as u8);
            }
            if chunk[3] != b'=' {
                bytes.push(n as u8);
            }
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn encodes_rfc4648_base64_and_utf16le_encoded_command() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");

        let script = build_logon_guard_script();
        let encoded = encode_powershell_encoded_command(&script);
        assert_eq!(decode_utf16le_base64(&encoded), script);
    }

    #[test]
    fn builds_valid_system_logon_task_xml_without_external_scripts() {
        let ps = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
        let xml = build_logon_task_xml(ps, LOGON_TASK_NAME, "Guard <A & B>");
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
        assert!(xml.contains("<URI>\\MiPCM_ContinuityLogonGuard</URI>"));
        assert!(xml.contains("<Description>Guard &lt;A &amp; B&gt;</Description>"));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<Delay>PT15S</Delay>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("-NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand "));
        assert!(!xml.to_ascii_uppercase().contains("<!DOCTYPE"));
        assert!(!xml.to_ascii_uppercase().contains("<!ENTITY"));

        let script = build_logon_guard_script();
        assert!(script.contains(LOGON_GUARD_MUTEX));
        assert!(script.contains("Test-MiContLogStuck"));
        assert!(script.contains("MinWriteTime"));
        assert!(script.contains("StartTime"));
        assert!(script.contains("Disabled"));
        assert!(script.contains("FileShare]::ReadWrite"));
        assert!(script.contains("StartPending"));
        assert!(script.contains("MiAccountBase::OnAccountLogin"));
        assert!(script.contains("MiAccountBase::OnAccountLogout"));
        assert!(script.contains("UserInfo::GetRegionCode"));
        assert!(script.contains("this_account_id=[0000"));
        assert!(
            !script.contains("Select-Object -Last 1"),
            "绝不能回退扫描其它旧 PID 日志"
        );
    }

    #[test]
    fn parses_registry_query_and_sc_state() {
        let auto = parse_registry_query_line("micont_service|2|0|").unwrap();
        assert_eq!(
            auto,
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            }
        );

        let delayed = parse_registry_query_line("micont_service|2|1|MiService").unwrap();
        assert_eq!(
            delayed,
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::DelayedAuto,
                dependencies: vec!["MiService".to_string()],
            }
        );

        let multi = parse_registry_query_line("MiService|3|0|RPCSS/Tcpip").unwrap();
        assert_eq!(multi.start_mode, StartMode::Demand);
        assert_eq!(multi.dependencies, vec!["RPCSS", "Tcpip"]);

        assert_eq!(
            parse_sc_query_state("STATE : 3 STOP_PENDING"),
            ServiceRuntimeState::StopPending
        );
        assert_eq!(
            parse_sc_query_state("STATE : 2 START_PENDING"),
            ServiceRuntimeState::StartPending
        );
        assert_eq!(
            parse_sc_query_state("STATE : 4 RUNNING"),
            ServiceRuntimeState::Running
        );
        assert_eq!(
            parse_sc_query_state("STATE : 1 STOPPED"),
            ServiceRuntimeState::Stopped
        );
    }

    #[test]
    fn plans_full_manager_dependency_chain_idempotently_and_skips_disabled() {
        let initial = vec![
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "dist_service".to_string(),
                start_mode: StartMode::Disabled,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "handoff_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec!["RPCSS".to_string()],
            },
        ];

        let planned = plan_target_configs(&initial, true);
        assert_eq!(planned.len(), 2);
        assert_eq!(planned[0].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned[0].dependencies, vec!["MiService"]);
        assert_eq!(planned[1].name, "handoff_service");
        assert_eq!(planned[1].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned[1].dependencies, vec!["RPCSS", "micont_service"]);

        let second = plan_target_configs(&planned, true);
        assert_eq!(second, planned);

        let core_disabled = vec![
            ServiceConfig {
                name: CORE_SERVICE.to_string(),
                start_mode: StartMode::Disabled,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "dist_service".to_string(),
                start_mode: StartMode::Disabled,
                dependencies: vec![],
            },
        ];
        let planned_core = plan_target_configs(&core_disabled, true);
        assert_eq!(planned_core.len(), 1);
        assert_eq!(planned_core[0].name, CORE_SERVICE);
        assert_eq!(planned_core[0].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned_core[0].dependencies, vec![SSO_SERVICE]);
    }

    #[test]
    fn plans_standalone_continuity_without_miservice_dependency() {
        let initial = vec![ServiceConfig {
            name: "micont_service".to_string(),
            start_mode: StartMode::Auto,
            dependencies: vec![],
        }];

        let planned = plan_target_configs(&initial, false);
        assert_eq!(planned[0].start_mode, StartMode::DelayedAuto);
        assert!(planned[0].dependencies.is_empty());
    }

    #[test]
    fn state_file_roundtrips_and_supports_legacy_v1_upgrade() {
        let legacy = "version=1\nservice=micont_service|auto|\nservice=dist_service|demand|RPCSS/EventLog\n";
        let parsed_legacy = parse_state(legacy).unwrap();
        assert_eq!(parsed_legacy.services.len(), 2);
        assert_eq!(parsed_legacy.services[0].applied, None);
        assert_eq!(parsed_legacy.logon_task, None);

        let with_task = SavedState {
            services: parsed_legacy.services.clone(),
            conflicts: vec![],
            logon_task: Some(LOGON_TASK_NAME.to_string()),
            pending_restart: vec![],
            started_disabled: vec![],
        };
        let serialized = serialize_state(&with_task).unwrap();
        assert_eq!(parse_state(&serialized).unwrap(), with_task);

        let v2_with_applied = SavedState {
            services: vec![SavedServiceRecord {
                orig: ServiceConfig {
                    name: "micont_service".to_string(),
                    start_mode: StartMode::Auto,
                    dependencies: vec![],
                },
                applied: Some(ServiceConfig {
                    name: "micont_service".to_string(),
                    start_mode: StartMode::DelayedAuto,
                    dependencies: vec!["MiService".to_string()],
                }),
            }],
            conflicts: vec![],
            logon_task: Some(LOGON_TASK_NAME.to_string()),
            pending_restart: vec![],
            started_disabled: vec![],
        };
        let ser_v2 = serialize_state(&v2_with_applied).unwrap();
        assert_eq!(parse_state(&ser_v2).unwrap(), v2_with_applied);

        assert!(parse_state("version=2\nservice=bad;cmd|auto|\n").is_err());
        assert!(parse_state("version=2\ntask=no_leading_slash\n").is_err());
        assert!(parse_state("version=2\ntask=\\a\\..\\b\n").is_err());
        assert!(parse_state("version=99\nservice=micont_service|auto|\n").is_err());
        assert!(parse_state("version=1\n").is_err());
    }

    #[test]
    fn review_later_enabled_service_must_be_restored() {
        let dir = temp_state_dir("later_enabled");
        let exec = SimExecutor::with_full_defaults();
        {
            let mut env = exec.env.borrow_mut();
            let dist = env.services.get_mut("dist_service").unwrap();
            dist.0.start_mode = StartMode::Disabled;
            dist.1 = ServiceRuntimeState::Stopped;
        }

        apply_with_executor(&dir, false, &exec).unwrap();
        {
            let mut env = exec.env.borrow_mut();
            let dist = env.services.get_mut("dist_service").unwrap();
            dist.0.start_mode = StartMode::Demand;
            dist.0.dependencies = vec!["RpcSs".to_string()];
        }

        let second = apply_with_executor(&dir, false, &exec).unwrap();
        assert!(second.configured.contains(&"dist_service".to_string()));

        let rev = revert_with_executor(&dir, false, &exec).unwrap();
        assert!(rev.restored.contains(&"dist_service".to_string()));
        let env = exec.env.borrow();
        let dist = &env.services["dist_service"].0;
        assert_eq!(dist.start_mode, StartMode::Demand);
        assert_eq!(dist.dependencies, vec!["RpcSs".to_string()]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_prevent_clobbering_disabled_service_on_revert() {
        let dir = temp_state_dir("no_clobber");
        let exec = SimExecutor::with_full_defaults();
        apply_with_executor(&dir, false, &exec).unwrap();

        {
            let mut env = exec.env.borrow_mut();
            let dist = env.services.get_mut("dist_service").unwrap();
            dist.0.start_mode = StartMode::Disabled;
            dist.1 = ServiceRuntimeState::Stopped;
        }

        let rev = revert_with_executor(&dir, true, &exec).unwrap();
        assert!(rev.restored.contains(&CORE_SERVICE.to_string()));
        assert!(rev.skipped_modified.contains(&"dist_service".to_string()));
        let env = exec.env.borrow();
        assert_eq!(env.services["dist_service"].0.start_mode, StartMode::Disabled);
        assert_eq!(env.services["dist_service"].1, ServiceRuntimeState::Stopped);
        assert!(!env.start_calls.iter().any(|s| s == "dist_service"));
        assert!(
            state_file_path(&dir).is_file(),
            "跳过外部修改项时应保留冲突记录"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_no_dependency_on_disabled_sso() {
        let dir = temp_state_dir("disabled_sso");
        let exec = SimExecutor::with_full_defaults();
        {
            let mut env = exec.env.borrow_mut();
            let sso = env.services.get_mut(SSO_SERVICE).unwrap();
            sso.0.start_mode = StartMode::Disabled;
            sso.1 = ServiceRuntimeState::Stopped;
        }

        let outcome = apply_with_executor(&dir, true, &exec).unwrap();
        assert!(!outcome.sso_service_present);
        let env = exec.env.borrow();
        assert!(env.services[CORE_SERVICE].0.dependencies.is_empty());
        assert!(!env.start_calls.iter().any(|s| s == SSO_SERVICE));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_must_not_start_disabled_core_on_revert() {
        let dir = temp_state_dir("disabled_core_revert");
        let exec = SimExecutor::with_full_defaults();
        {
            let mut env = exec.env.borrow_mut();
            let core = env.services.get_mut(CORE_SERVICE).unwrap();
            core.0.start_mode = StartMode::Disabled;
            core.1 = ServiceRuntimeState::Stopped;
        }

        apply_with_executor(&dir, false, &exec).unwrap();
        exec.env.borrow_mut().start_calls.clear();

        revert_with_executor(&dir, true, &exec).unwrap();
        let env = exec.env.borrow();
        assert_eq!(env.services[CORE_SERVICE].0.start_mode, StartMode::Disabled);
        assert!(!env.start_calls.iter().any(|s| s == CORE_SERVICE));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detects_boot_race_and_lockscreen_prelogon_stuck_states() {
        // 1. 经典开机超时
        let broken_log = "\
01-01 08:00:00.000 I lyra-identity: AccountModuleImpl::UpdateAccountState :172 old uid_hash , new uid_hash \n\
01-01 08:00:05.000 E lyra-identity-account: MiAccountImpl::RefreshAccountRegion :108 get account region timeout\n";
        assert!(detect_boot_race_in_reader(broken_log.as_bytes()));

        // 2. 正常登录后立即写入非零账号哈希
        let healthy_log = "\
01-01 08:01:00.000 I lyra-identity-account: MiAccountBase::OnAccountLogin :50 account login, account_id 12****34\n\
01-01 08:01:01.000 I lyra-adv: AdvertisingConfigImpl::SetAdvertisingConfig :87 set account_id=A1B2\n\
01-01 08:01:01.500 I lyra-identity-account: RefreshAccountRegion :92 user_base_info={\"region\":\"CN\"}\n";
        assert!(!detect_boot_race_in_reader(healthy_log.as_bytes()));

        // 3. 超时后又重新登录成功 -> 不应误报
        let recovered_log = format!("{broken_log}{healthy_log}");
        assert!(!detect_boot_race_in_reader(recovered_log.as_bytes()));

        // 4. 锁屏前提前启动：can not get user token + set account_id=0000；后续即使收到 user_base_info 仍未触发 OnAccountLogin
        let prelogon_stuck_log = "\
01-01 08:00:05.000 E lyra-identity-account: MiAccountImpl::RefreshAccountRegion :108 get account region timeout\n\
01-01 08:00:05.001 W lyra-identity-device: UserInfo::GetRegionCode :68 can not get user token\n\
01-01 08:00:05.010 I lyra-adv: AdvertisingConfigImpl::SetAdvertisingConfig :87 set account_id=0000\n\
01-01 08:15:00.000 I lyra-identity-account: RefreshAccountRegion :92 user_base_info={\"child\":false,\"locale\":\"zh_CN\",\"region\":\"CN\"}\n\
01-01 09:00:00.000 I lyra-disc: DiscoveryDataNormal::NotifyOnDeviceFound :1357 found, device_id=11223344, this_account_id=[0000, 0000, 000000], device_account_id=[A1B2, 0000, 000000]\n";
        assert!(detect_boot_race_in_reader(prelogon_stuck_log.as_bytes()));

        // 5. 轮转日志仅包含运行期发现广播中的 this_account_id=[0000
        let rotated_stuck = "\
01-01 09:00:10.000 I lyra-disc: DiscoveryDataNormal::NotifyOnDeviceFound :1357 found, device_id=11223344, this_account_id=[0000, 0000, 000000]\n";
        assert!(detect_boot_race_in_reader(rotated_stuck.as_bytes()));

        // 6. 主动退出账号后变为 0000 -> 不应误判为故障
        let intentional_logout = "\
01-01 08:01:00.000 I lyra-identity-account: MiAccountBase::OnAccountLogin :50 account login, account_id 12****34\n\
01-01 08:15:00.000 I lyra-identity-account: MiAccountBase::OnAccountLogout :62 account logout\n\
01-01 08:15:00.100 I lyra-adv: AdvertisingConfigImpl::SetAdvertisingConfig :87 set account_id=0000\n";
        assert!(!detect_boot_race_in_reader(intentional_logout.as_bytes()));
    }

    #[test]
    fn formats_status_summary_across_full_partial_and_broken_states() {
        let current = ServiceConfig {
            name: "micont_service".to_string(),
            start_mode: StartMode::Auto,
            dependencies: vec![],
        };
        let target = target_config_for(&current, true);

        let unfixed = format_state_summary(&current, &target, false, false, true);
        assert!(unfixed.contains("未修复"));
        assert!(unfixed.contains("0000"));

        let partial = format_state_summary(&target, &target, true, false, false);
        assert!(partial.contains("部分修复"));
        assert!(partial.contains("缺少登录自检守护任务"));

        let full = format_state_summary(&target, &target, true, true, false);
        assert!(full.contains("已修复"));
        assert!(full.contains("MiService"));
        assert!(full.contains("已配置登录自检守护"));
        assert!(full.contains("已记录还原备份"));
    }

    #[test]
    fn r2_continuity_state_machine_and_recovery_edge_cases() {
        // 1. Disabled + Stopped 核心服务应用(restart=true)再还原(restart=true)必须回到 Stopped
        let dir1 = temp_state_dir("r2_dis_stop");
        let exec1 = SimExecutor::with_full_defaults();
        {
            let mut env = exec1.env.borrow_mut();
            let core = env.services.get_mut(CORE_SERVICE).unwrap();
            core.0.start_mode = StartMode::Disabled;
            core.1 = ServiceRuntimeState::Stopped;
        }
        apply_with_executor(&dir1, true, &exec1).unwrap();
        assert_eq!(
            exec1.env.borrow().services[CORE_SERVICE].1,
            ServiceRuntimeState::Running
        );
        revert_with_executor(&dir1, true, &exec1).unwrap();
        {
            let env = exec1.env.borrow();
            assert_eq!(
                (
                    env.services[CORE_SERVICE].0.start_mode,
                    env.services[CORE_SERVICE].1
                ),
                (StartMode::Disabled, ServiceRuntimeState::Stopped)
            );
        }
        fs::remove_dir_all(dir1).unwrap();

        // 2. 两步写入部分成功后重放，必须保留原始 Auto 与空依赖
        let dir2 = temp_state_dir("r2_half");
        let exec2 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir2, false, &exec2).unwrap();
        {
            let mut env = exec2.env.borrow_mut();
            let core = &mut env.services.get_mut(CORE_SERVICE).unwrap().0;
            core.start_mode = StartMode::DelayedAuto;
            core.dependencies.clear();
        }
        apply_with_executor(&dir2, false, &exec2).unwrap();
        revert_with_executor(&dir2, false, &exec2).unwrap();
        {
            let env = exec2.env.borrow();
            assert_eq!(env.services[CORE_SERVICE].0.start_mode, StartMode::Auto);
            assert!(env.services[CORE_SERVICE].0.dependencies.is_empty());
        }
        fs::remove_dir_all(dir2).unwrap();

        // 3. 应用后 MiService 被禁用：二次应用必须剥离由工具引入的 MiService 依赖
        let dir3 = temp_state_dir("r2_dis_sso");
        let exec3 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir3, false, &exec3).unwrap();
        {
            let mut env = exec3.env.borrow_mut();
            let sso = env.services.get_mut(SSO_SERVICE).unwrap();
            sso.0.start_mode = StartMode::Disabled;
            sso.1 = ServiceRuntimeState::Stopped;
        }
        apply_with_executor(&dir3, true, &exec3).unwrap();
        assert!(
            !exec3.env.borrow().services[CORE_SERVICE]
                .0
                .dependencies
                .iter()
                .any(|s| s.eq_ignore_ascii_case(SSO_SERVICE))
        );
        fs::remove_dir_all(dir3).unwrap();

        // 4. 还原时服务暂不存在 -> 保留记录，重新出现后重试可还原
        let dir4 = temp_state_dir("r2_missing");
        let exec4 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir4, false, &exec4).unwrap();
        let removed = exec4.env.borrow_mut().services.remove("dist_service").unwrap();
        revert_with_executor(&dir4, false, &exec4).unwrap();
        exec4
            .env
            .borrow_mut()
            .services
            .insert("dist_service".into(), removed);
        revert_with_executor(&dir4, false, &exec4).unwrap();
        assert_eq!(
            exec4.env.borrow().services["dist_service"].0.start_mode,
            StartMode::Auto
        );
        fs::remove_dir_all(dir4).unwrap();

        // 5. 无状态目录执行还原绝不误删其它目录注册的全局守护任务
        let dir5a = temp_state_dir("r2_root_a");
        let dir5b = temp_state_dir("r2_root_b");
        let exec5 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir5a, false, &exec5).unwrap();
        assert!(revert_with_executor(&dir5b, false, &exec5).is_err());
        assert!(exec5.env.borrow().task_exists);
        fs::remove_dir_all(dir5a).unwrap();
        fs::remove_dir_all(dir5b).unwrap();

        // 6. 还原时停止核心服务失败，重试仍能拉起此前已停下的关联服务
        let dir6 = temp_state_dir("r2_retry_stop");
        let exec6 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir6, false, &exec6).unwrap();
        exec6.env.borrow_mut().fail_stop_once = Some(CORE_SERVICE.to_string());
        assert!(revert_with_executor(&dir6, true, &exec6).is_err());
        assert_eq!(
            exec6.env.borrow().services["dist_service"].1,
            ServiceRuntimeState::Stopped
        );
        revert_with_executor(&dir6, true, &exec6).unwrap();
        assert_eq!(
            exec6.env.borrow().services["dist_service"].1,
            ServiceRuntimeState::Running
        );
        fs::remove_dir_all(dir6).unwrap();

        // 7. v1 旧版状态遇到外部改为 Demand + RpcSs 应判定冲突跳过
        let dir7 = temp_state_dir("r2_v1_ext");
        let exec7 = SimExecutor::with_full_defaults();
        fs::write(
            state_file_path(&dir7),
            "version=1\nservice=micont_service|auto|\n",
        )
        .unwrap();
        {
            let mut env = exec7.env.borrow_mut();
            let core = env.services.get_mut(CORE_SERVICE).unwrap();
            core.0.start_mode = StartMode::Demand;
            core.0.dependencies = vec!["RpcSs".into()];
            core.1 = ServiceRuntimeState::Stopped;
        }
        revert_with_executor(&dir7, true, &exec7).unwrap();
        {
            let env = exec7.env.borrow();
            let core = &env.services[CORE_SERVICE];
            assert_eq!(
                (core.0.start_mode, core.1),
                (StartMode::Demand, ServiceRuntimeState::Stopped)
            );
            assert_eq!(core.0.dependencies, vec!["RpcSs".to_string()]);
        }
        fs::remove_dir_all(dir7).unwrap();

        // 8. v2 记录遇到外部将核心改为手动+停止，还原时绝不可重启该核心服务
        let dir8 = temp_state_dir("r2_v2_ext_stop");
        let exec8 = SimExecutor::with_full_defaults();
        apply_with_executor(&dir8, false, &exec8).unwrap();
        {
            let mut env = exec8.env.borrow_mut();
            let core = env.services.get_mut(CORE_SERVICE).unwrap();
            core.0.start_mode = StartMode::Demand;
            core.0.dependencies = vec!["RpcSs".into()];
            core.1 = ServiceRuntimeState::Stopped;
        }
        exec8.env.borrow_mut().start_calls.clear();
        revert_with_executor(&dir8, true, &exec8).unwrap();
        {
            let env = exec8.env.borrow();
            let core = &env.services[CORE_SERVICE];
            assert_eq!(
                (core.0.start_mode, core.1),
                (StartMode::Demand, ServiceRuntimeState::Stopped)
            );
            assert!(!env.start_calls.iter().any(|s| s == CORE_SERVICE));
        }
        fs::remove_dir_all(dir8).unwrap();
    }
}
