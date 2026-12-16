//! 面向前端（CLI / GUI）的高层操作。
//!
//! 所有补丁动作都在这里编排：解析目标路径 → 关闭相关进程 → 应用/还原补丁 → 汇总日志。
//! 每个高层函数返回 `Vec<String>` 日志行，CLI 直接打印、GUI 追加到日志区，二者共用同一套逻辑。

use crate::{
    devicelist,
    install::{self, pc_manager_installer, xiaoai_installer},
    patches::{ai, audio, camera, camera::dotnet, continuity, device, hotkey, locale},
    uninstall,
};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 各功能在打补丁前需要关闭的进程（不含扩展名）。补丁后由用户手动重新打开。
pub const PROC_LOCALE: &[&str] = &["micont_service"];
pub const PROC_CAMERA: &[&str] = &["XiaomiPcManager"];
pub const PROC_HOTKEY: &[&str] = &["XiaomiPcManager", "XiaomiPcHost"];
pub const PROC_AUDIO: &[&str] = &["MiPCAudio", "MiPlayCastService", "MAFSvr", "MASFvr"];
pub const PROC_DEVICE: &[&str] = &["XiaomiPcManager"];
pub const PROC_XIAOAI: &[&str] = &["XiaoaiAgent"];

const RESTART_HINT: &str = "提示：补丁已完成，请手动重新启动小米电脑管家使其生效。";
const XIAOAI_RESTART_HINT: &str = "提示：请重启电脑，使超级小爱补丁完整生效。";

/// 音频广播介质。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BroadcastMode {
    Wireless,
    Wired,
}

impl From<BroadcastMode> for audio::BroadcastMode {
    fn from(mode: BroadcastMode) -> Self {
        match mode {
            BroadcastMode::Wireless => audio::BroadcastMode::Wireless,
            BroadcastMode::Wired => audio::BroadcastMode::Wired,
        }
    }
}

// ===================== 探测 / 可用性 =====================

/// 是否探测到完整版小米电脑管家（决定摄像头/音频/设备伪装是否可用）。
pub fn full_features_available() -> bool {
    install::find_install_root().is_some()
}

/// 是否探测到任一版本的超级小爱。
pub fn xiaoai_available() -> bool {
    install::find_xiaoai_root()
        .and_then(|root| xiaoai_installer::latest_version_dir(&root).ok())
        .is_some()
}

/// 是否探测到支持局域网互联修复的产品（小米电脑管家或小米互联）。
pub fn continuity_available() -> bool {
    install::find_install_root().is_some() || install::find_pc_continuity_root().is_some()
}

// ===================== 状态汇总 =====================

/// 生成与 CLI `status` 一致的状态文本行。
pub fn status_lines() -> Vec<String> {
    let mut out = Vec::new();
    out.push("== 小米电脑管家 / 超级小爱补丁状态 ==".to_string());
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    let xiaoai_root = install::find_xiaoai_root();
    if manager_root.is_none() && continuity_root.is_none() && xiaoai_root.is_none() {
        out.push("未探测到安装目录（可用 --dll/--dir 手动指定）。".to_string());
        return out;
    }
    if let Some(root) = manager_root {
        out.push(String::new());
        out.push("-- XiaomiPCManager (全功能)--".to_string());
        push_full_installation_status(&root, &mut out);
    }
    if let Some(root) = continuity_root {
        out.push(String::new());
        out.push("-- 小米互联 / 互联互通（HyperConnect / PcContinuity，仅地区伪装）--".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match install::latest_version_dir(&root) {
            Ok(version) => {
                out.push(format!("最新版本目录：{}", version.display()));
                let component = install::component_dir(&version);
                out.push(format!("组件目录：{}", component.display()));
                push_file_status(&component.join(locale::TARGET_DLL), &mut out);
                out.push(format!(
                    "  局域网互联服务: {}",
                    continuity::current_state_summary(&root)
                ));
                out.push("  其他功能：当前产品仅支持地区伪装与局域网互联修复".to_string());
            }
            Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
        }
    }
    if let Some(root) = xiaoai_root {
        out.push(String::new());
        out.push("-- 超级小爱 --".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match xiaoai_installer::latest_version_dir(&root) {
            Ok(version) => {
                out.push(format!("最新版本目录：{}", version.display()));
                out.push(format!(
                    "  {}: {}",
                    ai::PROXY_DLL_NAME,
                    if ai::current_state(&version) {
                        "已就位"
                    } else {
                        "未就位"
                    }
                ));
            }
            Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
        }
    }
    out
}

fn push_full_installation_status(root: &Path, out: &mut Vec<String>) {
    out.push(format!("安装根目录：{}", root.display()));
    match install::latest_version_dir(root) {
        Ok(version) => {
            // 6.0 起组件迁入 <版本目录>\MiSmartShare；msimg32.dll 仍需与
            // XiaomiPCManager.exe 同目录，因此设备伪装始终检查版本目录本身。
            let is_v6 = install::is_v6_or_newer(&version);
            let component = install::component_dir(&version);
            out.push(format!("最新版本目录：{}", version.display()));
            out.push(format!(
                "组件目录：{}（{}）",
                component.display(),
                if is_v6 {
                    "6.0+ MiSmartShare 布局"
                } else {
                    "旧版布局"
                }
            ));
            push_file_status(&component.join(locale::TARGET_DLL), out);
            if is_v6 {
                out.push("  摄像头弹窗补丁：6.0 及以上版本不再需要".to_string());
            } else {
                push_file_status(&component.join(camera::TARGET_DLL), out);
            }
            let hotkey_state = match hotkey_file_for_version(&version) {
                Some(hotkey_path) => hotkey::current_state(&hotkey_path)
                    .map(|state| state.label().to_string())
                    .unwrap_or_else(|error| format!("读取失败：{error}")),
                None => "目标文件不存在".to_string(),
            };
            out.push(format!("  鼠标快捷键: {hotkey_state}"));
            out.push("  -- 音频流转广播模式 --".to_string());
            for (file, state) in audio::current_state(&component) {
                out.push(format!("     {file}: {state}"));
            }
            out.push(format!(
                "     Wi-Fi 本地路由: {}",
                audio::wifi_route_state(&component)
            ));
            out.push(format!(
                "  局域网互联服务: {}",
                continuity::current_state_summary(root)
            ));
            out.push("  -- 设备伪装（版本目录） --".to_string());
            let (dll_ok, model) = device::current_state(&version);
            out.push(format!(
                "     msimg32.dll: {} | 注册表机型: {}",
                if dll_ok { "已就位" } else { "未就位" },
                model.unwrap_or_else(|| "未设置".to_string())
            ));
        }
        Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
    }
}

fn push_file_status(path: &Path, out: &mut Vec<String>) {
    let exists = path.exists();
    let bak = install::backup_path(path).exists();
    out.push(format!(
        "  {} | 存在:{} | 备份:{}",
        path.file_name().unwrap().to_string_lossy(),
        if exists { "是" } else { "否" },
        if bak { "有" } else { "无" }
    ));
}

// ===================== 统一补丁流水线 =====================

/// 描述一次补丁操作中关闭进程的策略。
pub struct PatchOp {
    pub procs: &'static [&'static str],
    /// true → 必须关闭（`close_apps_required`）；false → 尽力关闭（`close_apps`）。
    pub required: bool,
    pub no_kill: bool,
}

/// 统一补丁流水线：关闭进程 → 重试执行动作 → 追加成功日志。
///
/// 调用方负责在之后追加 [`RESTART_HINT`] 与其他业务日志。
pub fn run_patch<T, F>(
    op: &PatchOp,
    log: &mut Vec<String>,
    action: F,
    on_success: impl FnOnce(&T) -> Vec<String>,
) -> Result<()>
where
    F: FnMut() -> Result<T>,
{
    if op.required {
        close_apps_required(op.procs, op.no_kill, log)?;
    } else {
        close_apps(op.procs, op.no_kill, log);
    }
    let result = retry_patch_after_access_denied(op.procs, op.no_kill, log, action)?;
    log.extend(on_success(&result));
    Ok(())
}

// ===================== 地区伪装 =====================

pub fn apply_locale(
    dll: Option<PathBuf>,
    region: &str,
    write_registry: bool,
    no_kill: bool,
) -> Result<Vec<String>> {
    let path = resolve_locale_dll(dll)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_LOCALE,
            required: true,
            no_kill,
        },
        &mut log,
        || locale::apply(&path, region, write_registry),
        |outcome| {
            let mut lines = Vec::new();
            match outcome {
                locale::PatchOutcome::Patched => {
                    lines.push(format!("✓ 地区伪装已应用：{}", path.display()));
                }
                locale::PatchOutcome::AlreadyPatched => {
                    lines.push(format!("• DLL 已是补丁状态（跳过）：{}", path.display()));
                }
            }
            if write_registry {
                lines.push(format!(
                    "  注册表 HKCU\\Control Panel\\International\\Geo\\XCN = {region}"
                ));
            }
            lines
        },
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_locale(
    dll: Option<PathBuf>,
    remove_registry: bool,
    no_kill: bool,
) -> Result<Vec<String>> {
    let path = resolve_locale_dll(dll)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_LOCALE,
            required: true,
            no_kill,
        },
        &mut log,
        || locale::revert(&path, remove_registry),
        |_| vec![format!("✓ 已还原地区伪装：{}", path.display())],
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 摄像头弹窗 =====================

/// 摄像头弹窗 Hook 是否仍适用：6.0 及以上版本不再需要。
pub fn camera_hook_available() -> bool {
    install::find_install_root()
        .and_then(|root| install::latest_version_dir(&root).ok())
        .is_none_or(|version| !install::is_v6_or_newer(&version))
}

/// 自动探测到 6.0+ 时拒绝执行 Hook；显式 `--dll` 仍允许用户自行指定目标文件。
fn ensure_camera_hook_supported(explicit: Option<&Path>) -> Result<()> {
    if explicit.is_some() || camera_hook_available() {
        return Ok(());
    }
    bail!("当前小米电脑管家为 6.0 及以上版本，不再需要摄像头弹窗补丁")
}

pub fn apply_camera(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    ensure_camera_hook_supported(dll.as_deref())?;
    let path = resolve_full_feature_dll(dll, camera::TARGET_DLL)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_CAMERA,
            required: false,
            no_kill,
        },
        &mut log,
        || camera::apply(&path),
        |outcome| {
            vec![match outcome {
                dotnet::InjectOutcome::Patched => {
                    format!("✓ 摄像头弹窗补丁已应用：{}", path.display())
                }
                dotnet::InjectOutcome::AlreadyPatched => {
                    format!("• 已是补丁状态（跳过）：{}", path.display())
                }
            }]
        },
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_camera(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    ensure_camera_hook_supported(dll.as_deref())?;
    let path = resolve_full_feature_dll(dll, camera::TARGET_DLL)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_CAMERA,
            required: false,
            no_kill,
        },
        &mut log,
        || camera::revert(&path),
        |_| vec![format!("✓ 已还原摄像头弹窗补丁：{}", path.display())],
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 鼠标快捷键 =====================

pub fn apply_mouse_hotkeys(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = resolve_hotkey_file(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_HOTKEY,
            required: false,
            no_kill,
        },
        &mut log,
        || hotkey::apply(&path),
        |outcome| {
            vec![match outcome {
                hotkey::PatchOutcome::Patched => {
                    format!("✓ 鼠标快捷键补丁已应用：{}", path.display())
                }
                hotkey::PatchOutcome::AlreadyPatched => {
                    format!("• 已是补丁状态（跳过）：{}", path.display())
                }
            }]
        },
    )?;
    log.push("  现在可在快捷键输入框中按鼠标中键、右键或两个侧键进行设置。".to_string());
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_mouse_hotkeys(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = resolve_hotkey_file(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_HOTKEY,
            required: false,
            no_kill,
        },
        &mut log,
        || hotkey::revert(&path),
        |_| vec![format!("✓ 已还原鼠标快捷键补丁：{}", path.display())],
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 音频流转 =====================

/// 应用音频补丁；GUI 等不需要公开高级选项的调用方使用默认的双网卡修复行为。
pub fn apply_audio(
    mode: BroadcastMode,
    dir: Option<PathBuf>,
    no_kill: bool,
) -> Result<Vec<String>> {
    apply_audio_with_options(mode, dir, no_kill, false)
}

/// 应用音频补丁，并允许 CLI 显式关闭 Wi-Fi 本地子网路由修复。
///
/// 路由修复仅在 WiFi 模式下需要：当有线 + Wi-Fi 位于同一子网时，有线因跃点更低会抢走
/// 音频媒体会话的出站流量，导致会话来源 IP 与发现身份不一致，手机立即 TEARDOWN。
/// 在 Wi-Fi 子网上添加 metric=1 的持久路由可强制媒体会话走 Wi-Fi。
///
/// 有线模式下无需路由修复：发现身份已切换为有线 MAC，默认路由自然走有线（有线跃点更低），
/// 两者一致。
pub fn apply_audio_with_options(
    mode: BroadcastMode,
    dir: Option<PathBuf>,
    no_kill: bool,
    no_wifi_local_route: bool,
) -> Result<Vec<String>> {
    let dir = resolve_component_dir_or(dir)?;
    let mut log = Vec::new();
    let patch_mode: audio::BroadcastMode = mode.into();
    run_patch(
        &PatchOp {
            procs: PROC_AUDIO,
            required: false,
            no_kill,
        },
        &mut log,
        || audio::apply(&dir, patch_mode),
        |results| {
            let mut lines = vec![format!(
                "✓ 音频流转广播模式已切换为：{}",
                patch_mode.label()
            )];
            for (file, outcome) in results {
                lines.push(format!(
                    "  {file}: 改写 {} 处, 已是目标 {} 处",
                    outcome.patched, outcome.already
                ));
            }
            lines.push("  （三处网卡身份已统一 → 手机端应为单设备）".to_string());
            lines
        },
    )?;
    match (mode, no_wifi_local_route) {
        (BroadcastMode::Wireless, false) => match audio::apply_wifi_route(&dir)? {
            Some(true) => log.push(
                "  已添加 Wi-Fi 本地子网优先路由：音频会话走 Wi-Fi，本机默认流量仍走有线。"
                    .to_string(),
            ),
            Some(false) => log.push("  Wi-Fi 本地子网优先路由已存在。".to_string()),
            None => log.push(
                "  未检测到可用 Wi-Fi IPv4 接口；已保留无线广播补丁，未添加本地路由。".to_string(),
            ),
        },
        (BroadcastMode::Wired, _) => {
            if audio::revert_wifi_route(&dir)? {
                log.push(
                    "  已移除 Wi-Fi 本地子网优先路由（有线模式下发现与媒体均走有线，无需此路由）。"
                        .to_string(),
                );
            }
        }
        (BroadcastMode::Wireless, true) => {}
    }
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_audio(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_component_dir_or(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_AUDIO,
            required: false,
            no_kill,
        },
        &mut log,
        || audio::revert(&dir),
        |_| vec![],
    )?;
    if audio::revert_wifi_route(&dir)? {
        log.push("  已移除 Wi-Fi 本地子网优先路由。".to_string());
    }
    log.push("✓ 已还原音频流转补丁（MiPCAudio.exe / idmruntime.dll）".to_string());
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 局域网互联修复 =====================

/// 修复同局域网设备无法互联：为 `micont_service` 及关联服务配置延迟启动与依赖关系，
/// 注册用户登录桌面自愈守护任务 `\MiPCM_ContinuityLogonGuard`，并默认按依赖顺序重启服务以立即恢复设备发现。
pub fn apply_continuity(dir: Option<PathBuf>, no_restart: bool) -> Result<Vec<String>> {
    let state_dir = resolve_continuity_state_dir(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: &[],
            required: false,
            no_kill: true,
        },
        &mut log,
        || continuity::apply(&state_dir, !no_restart),
        |outcome| {
            let mut lines = Vec::new();
            if outcome.configured.is_empty() {
                lines
                    .push("• 局域网互联服务已是推荐的延迟启动与依赖配置（跳过修改）。".to_string());
            } else {
                lines.push(format!(
                    "✓ 已更新局域网互联服务配置（延迟启动 + 依赖链）：{}",
                    outcome.configured.join(", ")
                ));
                if outcome.sso_service_present {
                    lines.push(
                        "  依赖顺序：MiService → micont_service → dist_service / DistributedService / handoff_service"
                            .to_string(),
                    );
                } else {
                    lines.push(
                        "  已为 micont_service 启用延迟启动（当前未检测到可用 MiService）。"
                            .to_string(),
                    );
                }
            }
            if !outcome.already_configured.is_empty() && !outcome.configured.is_empty() {
                lines.push(format!(
                    "  以下服务原本已是目标配置（跳过）：{}",
                    outcome.already_configured.join(", ")
                ));
            }
            if outcome.logon_task_created {
                lines.push(format!(
                    "✓ 已注册用户登录桌面自愈守护计划任务：{}（防锁屏提前启动失联）",
                    continuity::LOGON_TASK_NAME
                ));
            } else if outcome.logon_task_updated {
                lines.push(format!(
                    "✓ 已刷新用户登录桌面自愈守护计划任务：{}",
                    continuity::LOGON_TASK_NAME
                ));
            }
            if outcome.state_saved {
                lines.push(format!(
                    "  已保存原始服务配置备份至：{}",
                    state_dir.display()
                ));
            }
            if !outcome.restarted.is_empty() {
                lines.push(format!(
                    "✓ 已按序重启服务：{}",
                    outcome.restarted.join(" → ")
                ));
            }
            lines
        },
    )?;
    if no_restart {
        log.push(
            "提示：已更新服务启动配置与登录守护任务，请重启电脑或手动重启 XiaoMi Continuity Service 使其生效。"
                .to_string(),
        );
    } else {
        log.push(
            "提示：局域网互联服务已按依赖顺序重启，并已开启登录自愈守护；如小米电脑管家已运行将自动重连，否则请手动启动。"
                .to_string(),
        );
    }
    Ok(log)
}

/// 按状态备份还原 `micont_service` 及关联服务的原始启动配置与依赖，并移除登录自愈守护任务。
pub fn revert_continuity(dir: Option<PathBuf>, no_restart: bool) -> Result<Vec<String>> {
    let state_dir = resolve_continuity_state_dir(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: &[],
            required: false,
            no_kill: true,
        },
        &mut log,
        || continuity::revert(&state_dir, !no_restart),
        |outcome| {
            let mut lines = Vec::new();
            if outcome.logon_task_removed {
                lines.push(format!(
                    "✓ 已移除用户登录桌面自愈守护计划任务：{}",
                    continuity::LOGON_TASK_NAME
                ));
            }
            if !outcome.restored.is_empty() {
                lines.push(format!(
                    "✓ 已还原局域网互联服务原始配置：{}",
                    outcome.restored.join(", ")
                ));
            }
            if !outcome.skipped_missing.is_empty() {
                lines.push(format!(
                    "  以下服务已不存在（跳过）：{}",
                    outcome.skipped_missing.join(", ")
                ));
            }
            if !outcome.skipped_modified.is_empty() {
                lines.push(format!(
                    "  ⚠ 以下服务已被用户或其它工具修改，已跳过覆盖并保留冲突记录：{}",
                    outcome.skipped_modified.join(", ")
                ));
            }
            if !outcome.restarted.is_empty() {
                lines.push(format!(
                    "✓ 已按序重启服务：{}",
                    outcome.restarted.join(" → ")
                ));
            }
            lines
        },
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

fn resolve_continuity_state_dir(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    resolve_continuity_state_dir_from_roots(
        explicit,
        manager_root.as_deref(),
        continuity_root.as_deref(),
    )
}

fn resolve_continuity_state_dir_from_roots(
    explicit: Option<PathBuf>,
    manager_root: Option<&Path>,
    continuity_root: Option<&Path>,
) -> Result<PathBuf> {
    match explicit {
        Some(dir) if dir.is_dir() => Ok(dir),
        Some(dir) => bail!("指定的目录不存在：{}", dir.display()),
        None => manager_root
            .or(continuity_root)
            .map(Path::to_path_buf)
            .context("未找到小米电脑管家或小米互联安装目录（可用 --dir 手动指定状态目录）"),
    }
}

// ===================== 设备伪装 =====================

pub fn apply_device(model: &str, dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    // msimg32.dll 代理由主程序加载，必须与 XiaomiPCManager.exe 同在版本目录，
    // 不能随 6.0 的组件一起放进 MiSmartShare。
    let dir = resolve_full_version_dir_or(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_DEVICE,
            required: false,
            no_kill,
        },
        &mut log,
        || device::apply(&dir, model),
        |_| {
            vec![
                format!("✓ 设备伪装已应用：机型 = {model}"),
                format!("  已释放 {} 至 {}", device::PROXY_DLL_NAME, dir.display()),
                format!("  注册表 HKCU\\Software\\SmartSharePatch\\SpoofDevice = {model}"),
            ]
        },
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_device(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_full_version_dir_or(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_DEVICE,
            required: false,
            no_kill,
        },
        &mut log,
        || device::revert(&dir),
        |_| vec!["✓ 已还原设备伪装（移除 msimg32.dll 与注册表机型）".to_string()],
    )?;
    log.push(RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 超级小爱 =====================

pub fn apply_xiaoai(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_xiaoai_version_dir_or(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_XIAOAI,
            required: false,
            no_kill,
        },
        &mut log,
        || ai::apply(&dir),
        |outcome| {
            vec![match outcome {
                ai::PatchOutcome::Patched => format!(
                    "✓ 超级小爱补丁已应用：{}",
                    dir.join(ai::PROXY_DLL_NAME).display()
                ),
                ai::PatchOutcome::AlreadyPatched => {
                    format!("• 超级小爱补丁已就位（跳过）：{}", dir.display())
                }
            }]
        },
    )?;
    log.push(XIAOAI_RESTART_HINT.to_string());
    Ok(log)
}

pub fn revert_xiaoai(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_xiaoai_version_dir_or(dir)?;
    let mut log = Vec::new();
    run_patch(
        &PatchOp {
            procs: PROC_XIAOAI,
            required: false,
            no_kill,
        },
        &mut log,
        || ai::revert(&dir),
        |_| vec![format!("✓ 已还原超级小爱补丁：{}", dir.display())],
    )?;
    log.push(XIAOAI_RESTART_HINT.to_string());
    Ok(log)
}

// ===================== 卸载 =====================

/// 卸载 MiDrop Ext MSIX 包，完成后重启资源管理器。
pub fn uninstall_msix(no_kill: bool) -> Result<Vec<String>> {
    let package = match uninstall::detect_msix()? {
        Some(p) => p,
        None => return Ok(vec!["未检测到 MiDrop Ext MSIX 包".to_string()]),
    };

    let mut log = Vec::new();
    let pkg = package.clone();
    run_patch(
        &PatchOp {
            procs: &[],
            required: false,
            no_kill,
        },
        &mut log,
        || {
            uninstall::remove_msix(&package)?;
            uninstall::restart_explorer()?;
            Ok(())
        },
        |_| {
            vec![
                format!("✓ 已卸载 MiDrop Ext MSIX 包：{pkg}"),
                "✓ 已重启资源管理器".to_string(),
            ]
        },
    )?;
    Ok(log)
}

/// 获取产品卸载描述（用于前端确认提示）。
pub fn uninstall_product_description() -> Result<String> {
    uninstall::uninstall_description()
}

/// 卸载小米电脑管家 / 小米互联（完整流程：主程序 + 子产品 + 服务 + 文件清理）。
///
/// 此操作不可逆，调用方需在执行前获取用户确认。
pub fn uninstall_product() -> Result<Vec<String>> {
    let mut log = Vec::new();

    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();

    match (manager_root, continuity_root) {
        (Some(_), Some(_)) => {
            bail!("同时检测到小米电脑管家和小米互联，不支持同时安装。请逐一卸载。");
        }
        (Some(root), None) => {
            uninstall::uninstall_xiaomi_pc_manager(&root, &mut log)?;
        }
        (None, Some(root)) => {
            uninstall::uninstall_pc_continuity(&root, &mut log)?;
        }
        (None, None) => {
            bail!("未检测到已安装的小米电脑管家或小米互联");
        }
    }

    Ok(log)
}

// ===================== 安装 =====================

/// 下载并安装超级小爱，返回可直接呈现的完整操作日志。
pub fn download_and_install_xiaoai(url: &str) -> Result<Vec<String>> {
    let dir = pc_manager_installer::patcher_dir()?;
    let installer = xiaoai_installer::download_installer(url, &dir)?;
    let mut log = vec![format!("✓ 超级小爱安装包已下载：{}", installer.display())];
    log.extend(install_xiaoai_from_path(&installer)?);
    Ok(log)
}

/// 安装 Patcher 所在目录中唯一的超级小爱安装包，供 TUI 快速执行。
pub fn install_local_xiaoai() -> Result<Vec<String>> {
    let dir = pc_manager_installer::patcher_dir()?;
    let installers = xiaoai_installer::find_local_installers(&dir)?;
    match installers.as_slice() {
        [installer] => install_xiaoai_from_path(installer),
        [] => bail!(
            "未在 {} 找到 XiaoaiAgent_Setup.exe 或 s6bK_XiaoaiAgent_3.5.0.220_31444585.exe",
            dir.display()
        ),
        _ => bail!(
            "在 {} 找到多个超级小爱安装包，请使用 CLI --installer 显式指定",
            dir.display()
        ),
    }
}

/// 根据所选安装包安装小米电脑管家 / 小米互联：自动识别产品、校验共存、启动安装。
///
/// 安装后的设备伪装由独立的 `device apply` 负责，这里不再复制 `msimg32.dll`。
pub fn install_from_path(installer: &Path) -> Result<Vec<String>> {
    let kind = pc_manager_installer::classify_installer(installer);
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    ensure_install_allowed(kind, manager_root.as_deref(), continuity_root.as_deref())?;
    let pid = pc_manager_installer::launch_installer(installer)?;
    Ok(vec![
        format!("✓ 已启动{}安装包：{}", kind.label(), installer.display()),
        format!(
            "  已在安装包同目录释放 {}、写入 SpoofDevice={}，注入并旁路 WinVersionMatch(需Win11) + MatchProduct*| PID: {pid}",
            device::PROXY_DLL_NAME,
            devicelist::default_code()
        ),
    ])
}

/// 安装超级小爱，等待安装器退出后向最新版本目录部署专用代理。
pub fn install_xiaoai_from_path(installer: &Path) -> Result<Vec<String>> {
    let installer = installer
        .canonicalize()
        .with_context(|| format!("无法解析安装包路径 {}", installer.display()))?;
    let installer_dir = installer.parent().context("无法确定安装包所在目录")?;
    ai::with_temporary_proxy(installer_dir, || {
        xiaoai_installer::launch_installer_and_wait(&installer)
    })?;
    let root = install::find_xiaoai_root()
        .context("安装器已退出，但未探测到超级小爱安装目录；请确认安装已经完成")?;
    let version_dir = xiaoai_installer::latest_version_dir(&root)?;
    let version = version_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未知版本".to_string());
    let mut log = vec![format!(
        "✓ 超级小爱安装程序已结束，检测到版本 {version}：{}",
        installer.display()
    )];
    log.extend(apply_xiaoai(Some(version_dir), false)?);
    Ok(log)
}

/// 校验所选安装包所属产品能否安装：两个产品不允许同时安装。
pub fn ensure_install_allowed(
    kind: pc_manager_installer::InstallerKind,
    manager_root: Option<&Path>,
    continuity_root: Option<&Path>,
) -> Result<()> {
    use pc_manager_installer::InstallerKind;
    match kind {
        InstallerKind::XiaomiPcManager => {
            if let Some(root) = continuity_root {
                bail!(
                    "已安装小米互联 / 互联互通（{}），官方不支持与小米电脑管家同时安装",
                    root.display()
                );
            }
        }
        InstallerKind::PcContinuity => {
            if let Some(root) = manager_root {
                bail!(
                    "已安装小米电脑管家（{}），不支持与小米互联 / 互联互通同时安装",
                    root.display()
                );
            }
        }
    }
    Ok(())
}

// ===================== 目标路径解析 =====================

/// 解析地区伪装 DLL：优先显式路径，否则先找完整版电脑管家，再找 PcContinuity。
pub fn resolve_locale_dll(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        if !p.exists() {
            bail!("指定的文件不存在：{}", p.display());
        }
        return Ok(p);
    }
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    resolve_locale_dll_from_roots(manager_root.as_deref(), continuity_root.as_deref())
}

pub fn resolve_locale_dll_from_roots(
    manager_root: Option<&Path>,
    continuity_root: Option<&Path>,
) -> Result<PathBuf> {
    let mut errors = Vec::new();
    for root in [manager_root, continuity_root].into_iter().flatten() {
        match install::latest_version_dir(root) {
            Ok(version) => {
                // 6.0 起组件位于 <版本目录>\MiSmartShare；
                // HyperConnect 2.0 的 DLL 位于 resources\native-interconnect\win32。
                let component = install::component_dir(&version);
                let dll = component.join(locale::TARGET_DLL);
                if dll.exists() {
                    return Ok(dll);
                }
                errors.push(format!(
                    "在 {} 中未找到 {}",
                    component.display(),
                    locale::TARGET_DLL
                ));
            }
            Err(error) => errors.push(error.to_string()),
        }
    }
    if errors.is_empty() {
        bail!("未找到 XiaomiPCManager 或 PcContinuity 安装目录");
    }
    bail!("未找到可用的 {}：{}", locale::TARGET_DLL, errors.join("；"))
}

/// 解析仅完整版电脑管家支持的 DLL。
pub fn resolve_full_feature_dll(explicit: Option<PathBuf>, filename: &str) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if !path.exists() {
            bail!("指定的文件不存在：{}", path.display());
        }
        let continuity_root = install::find_pc_continuity_root();
        ensure_full_feature_path_supported(&path, continuity_root.as_deref())?;
        return Ok(path);
    }
    let version = resolve_full_version_dir()?;
    let component = install::component_dir(&version);
    let path = component.join(filename);
    if !path.exists() {
        bail!("在 {} 中未找到 {filename}", component.display());
    }
    Ok(path)
}

/// 探测完整版电脑管家的最新版本目录。
pub fn resolve_full_version_dir() -> Result<PathBuf> {
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    resolve_full_version_dir_from_roots(manager_root.as_deref(), continuity_root.as_deref())
}

pub fn resolve_full_version_dir_from_roots(
    manager_root: Option<&Path>,
    continuity_root: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(root) = manager_root {
        return install::latest_version_dir(root);
    }
    if continuity_root.is_some() {
        bail!(
            "小米互联 / 互联互通（HyperConnect / PcContinuity）暂时仅支持地区伪装，其他功能不可用"
        );
    }
    bail!("未找到 XiaomiPCManager 安装目录")
}

/// 显式版本目录优先，否则自动探测完整版电脑管家。
pub fn resolve_full_version_dir_or(explicit: Option<PathBuf>) -> Result<PathBuf> {
    match explicit {
        Some(d) if d.is_dir() => {
            let continuity_root = install::find_pc_continuity_root();
            ensure_full_feature_path_supported(&d, continuity_root.as_deref())?;
            Ok(d)
        }
        Some(d) => bail!("指定的版本目录不存在：{}", d.display()),
        None => resolve_full_version_dir(),
    }
}

/// 解析功能组件目录：显式 `--dir` 优先，否则自动探测完整版电脑管家。
///
/// 6.0 及以上版本按版本目录名映射到 `<版本目录>\MiSmartShare`，旧版仍是版本目录自身。
/// 显式参数既可以是版本目录，也可以已经是 `MiSmartShare` 组件目录。
pub fn resolve_component_dir_or(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let version = resolve_full_version_dir_or(explicit)?;
    let component = install::component_dir(&version);
    if !component.is_dir() {
        bail!(
            "组件目录不存在：{}（6.0 及以上版本的组件位于 <版本目录>\\{}）",
            component.display(),
            install::MISMART_SHARE_REL
        );
    }
    Ok(component)
}

/// 在给定版本目录（或直接传入的组件目录）下查找快捷键 Web 脚本 `dist/static/js/main.js`。
///
/// 兼容两种 6.x 目录结构：如 6.0.0.39 将 `dist` 直接放在版本根目录，而部分 6.0.x 版本放在 `MiSmartShare` 下。
pub fn hotkey_file_for_version(version_dir: &Path) -> Option<PathBuf> {
    let direct = version_dir.join(hotkey::TARGET_RELATIVE_PATH);
    if direct.is_file() {
        return Some(direct);
    }
    let component = install::component_dir(version_dir).join(hotkey::TARGET_RELATIVE_PATH);
    if component.is_file() {
        return Some(component);
    }
    None
}

/// 解析快捷键设置的 `main.js` 路径：显式 `--dir` 优先，否则自动探测。
pub fn resolve_hotkey_file(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let base = resolve_full_version_dir_or(explicit)?;
    if let Some(found) = hotkey_file_for_version(&base) {
        return Ok(found);
    }
    let direct = base.join(hotkey::TARGET_RELATIVE_PATH);
    let component = install::component_dir(&base).join(hotkey::TARGET_RELATIVE_PATH);
    if direct == component {
        bail!("未找到快捷键设置脚本：{}", direct.display());
    }
    bail!(
        "在 {} 与 {} 中均未找到快捷键设置脚本",
        direct.display(),
        component.display()
    );
}

/// 解析超级小爱最新版本目录。
pub fn resolve_xiaoai_version_dir_or(explicit: Option<PathBuf>) -> Result<PathBuf> {
    match explicit {
        Some(path) => {
            xiaoai_installer::ensure_version_dir(&path)?;
            Ok(path)
        }
        None => {
            let root = install::find_xiaoai_root().context("未探测到超级小爱安装目录")?;
            xiaoai_installer::latest_version_dir(&root)
        }
    }
}

pub fn ensure_full_feature_path_supported(
    path: &Path,
    continuity_root: Option<&Path>,
) -> Result<()> {
    let Some(root) = continuity_root else {
        return Ok(());
    };
    let normalized_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let normalized_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if normalized_path.starts_with(&normalized_root) {
        bail!(
            "小米互联 / 互联互通（HyperConnect / PcContinuity）暂时仅支持地区伪装，其他功能不可用"
        );
    }
    Ok(())
}

// ===================== 进程关闭 / 重试 =====================

/// 打补丁前关闭相关进程（软失败：结束不了也继续）。
fn close_apps(procs: &[&str], no_kill: bool, log: &mut Vec<String>) {
    if no_kill {
        return;
    }
    let n = install::kill_by_names(procs);
    if n > 0 {
        log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
    }
}

/// 需要确保进程已退出的补丁操作使用该函数；若仍在运行则拒绝继续 Patch。
fn close_apps_required(procs: &[&str], no_kill: bool, log: &mut Vec<String>) -> Result<()> {
    let (n, running) = if no_kill {
        (0, install::running_by_names(procs))
    } else {
        install::kill_by_names_until_gone(procs, Duration::from_secs(5))
    };
    if n > 0 {
        log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
    }
    if !running.is_empty() {
        bail!(
            "补丁前必须关闭相关进程，但以下进程仍在运行：{}。请手动结束后重试。",
            running.join(", ")
        );
    }
    Ok(())
}

/// 文件被进程占用时，Windows 常返回 access denied / sharing violation；
/// 当未禁用自动杀进程（`no_kill == false`）时，关闭对应进程并重试一次。
fn retry_patch_after_access_denied<T, F>(
    procs: &[&str],
    no_kill: bool,
    log: &mut Vec<String>,
    mut patch: F,
) -> Result<T>
where
    F: FnMut() -> Result<T>,
{
    match patch() {
        Ok(v) => Ok(v),
        Err(e) if is_access_denied(&e) && !no_kill => {
            log.push(format!(
                "遇到拒绝访问，正在关闭相关进程后重试一次：{}",
                procs.join(", ")
            ));
            let (n, running) = install::kill_by_names_until_gone(procs, Duration::from_secs(5));
            if n > 0 {
                log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
            }
            if !running.is_empty() {
                log.push(format!(
                    "以下进程仍在运行，将按要求重试一次：{}",
                    running.join(", ")
                ));
            }
            patch()
        }
        Err(e) if is_access_denied(&e) => Err(e).context(format!(
            "目标文件正被占用且已启用 --no-kill，未自动关闭进程（{}）；请手动退出相关程序后重试",
            procs.join(", ")
        )),
        Err(e) => Err(e),
    }
}

fn is_access_denied(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            io.kind() == std::io::ErrorKind::PermissionDenied
                || matches!(io.raw_os_error(), Some(5) | Some(32) | Some(1175))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mipcm_ops_{label}_{}_{}",
            std::process::id(),
            nonce
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn locale_auto_resolution_uses_pc_continuity() {
        let continuity_root = fixture_root("locale_continuity");
        let version = continuity_root.join("1.1.2.36");
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join(locale::TARGET_DLL), b"fixture").unwrap();

        let resolved = resolve_locale_dll_from_roots(None, Some(&continuity_root)).unwrap();

        assert_eq!(resolved, version.join(locale::TARGET_DLL));
        fs::remove_dir_all(continuity_root).unwrap();
    }

    #[test]
    fn locale_auto_resolution_uses_hyperconnect_nested_layout() {
        let hyperconnect_root = fixture_root("locale_hyperconnect");
        let win32 = hyperconnect_root
            .join("2.0.0.429")
            .join("resources")
            .join("native-interconnect")
            .join("win32");
        fs::create_dir_all(&win32).unwrap();
        fs::write(win32.join(locale::TARGET_DLL), b"fixture").unwrap();

        let resolved = resolve_locale_dll_from_roots(None, Some(&hyperconnect_root)).unwrap();

        assert_eq!(resolved, win32.join(locale::TARGET_DLL));
        fs::remove_dir_all(hyperconnect_root).unwrap();
    }

    #[test]
    fn full_features_are_unavailable_for_pc_continuity_only() {
        let continuity_root = fixture_root("full_feature_continuity");
        fs::create_dir_all(continuity_root.join("1.1.2.36")).unwrap();

        let error = resolve_full_version_dir_from_roots(None, Some(&continuity_root))
            .unwrap_err()
            .to_string();

        assert!(error.contains("暂时仅支持地区伪装"));
        fs::remove_dir_all(continuity_root).unwrap();
    }

    #[test]
    fn explicit_full_feature_path_inside_pc_continuity_is_rejected() {
        let continuity_root = fixture_root("explicit_continuity");
        let version = continuity_root.join("1.1.2.36");
        fs::create_dir_all(&version).unwrap();

        let error = ensure_full_feature_path_supported(&version, Some(&continuity_root))
            .unwrap_err()
            .to_string();

        assert!(error.contains("暂时仅支持地区伪装"));
        fs::remove_dir_all(continuity_root).unwrap();
    }

    #[test]
    fn install_gating_rejects_coexisting_products() {
        use pc_manager_installer::InstallerKind;
        let manager_root = Path::new(r"C:\Program Files\MI\XiaomiPCManager");
        let continuity_root = Path::new(r"C:\Program Files\MI\PcContinuity");

        // 全新环境：两种产品都可安装。
        assert!(ensure_install_allowed(InstallerKind::XiaomiPcManager, None, None).is_ok());
        assert!(ensure_install_allowed(InstallerKind::PcContinuity, None, None).is_ok());

        // 已装小米互联：可继续安装/升级小米互联，但不允许再装小米电脑管家。
        assert!(
            ensure_install_allowed(InstallerKind::PcContinuity, None, Some(continuity_root))
                .is_ok()
        );
        let error =
            ensure_install_allowed(InstallerKind::XiaomiPcManager, None, Some(continuity_root))
                .unwrap_err()
                .to_string();
        assert!(error.contains("已安装小米互联"));

        // 已装小米电脑管家：可继续安装/升级，但不允许再装小米互联。
        assert!(
            ensure_install_allowed(InstallerKind::XiaomiPcManager, Some(manager_root), None)
                .is_ok()
        );
        let error = ensure_install_allowed(InstallerKind::PcContinuity, Some(manager_root), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("已安装小米电脑管家"));
    }

    #[test]
    fn v6_patches_use_mismartshare_component_dir() {
        let root = fixture_root("v6_component");
        let version = root.join("6.0.2.19");
        let component = version.join(install::MISMART_SHARE_REL);
        fs::create_dir_all(&component).unwrap();
        fs::write(component.join(locale::TARGET_DLL), b"fixture").unwrap();

        let resolved = resolve_locale_dll_from_roots(Some(&root), None).unwrap();
        assert_eq!(resolved, component.join(locale::TARGET_DLL));
        let dir = resolve_component_dir_or(Some(version.clone())).unwrap();
        assert_eq!(dir, component);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_patches_stay_in_version_dir() {
        let root = fixture_root("legacy_component");
        let version = root.join("5.8.0.95");
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join(locale::TARGET_DLL), b"fixture").unwrap();

        let resolved = resolve_locale_dll_from_roots(Some(&root), None).unwrap();
        assert_eq!(resolved, version.join(locale::TARGET_DLL));
        let dir = resolve_component_dir_or(Some(version.clone())).unwrap();
        assert_eq!(dir, version);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_component_dir_is_accepted() {
        let root = fixture_root("explicit_component");
        let component = root.join("6.0.2.19").join(install::MISMART_SHARE_REL);
        fs::create_dir_all(&component).unwrap();

        let dir = resolve_component_dir_or(Some(component.clone())).unwrap();
        assert_eq!(dir, component);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn continuity_state_dir_accepts_manager_or_pc_continuity() {
        let manager = Path::new(r"C:\Program Files\MI\XiaomiPCManager");
        let continuity_root = Path::new(r"C:\Program Files\MI\HyperConnect");

        assert_eq!(
            resolve_continuity_state_dir_from_roots(None, Some(manager), Some(continuity_root))
                .unwrap(),
            manager
        );
        assert_eq!(
            resolve_continuity_state_dir_from_roots(None, None, Some(continuity_root)).unwrap(),
            continuity_root
        );
        assert!(resolve_continuity_state_dir_from_roots(None, None, None).is_err());
    }

    #[test]
    fn hotkey_resolution_handles_version_root_and_mismartshare() {
        let root_direct = fixture_root("hotkey_direct");
        let v_direct = root_direct.join("6.0.0.39");
        let direct_js = v_direct.join(hotkey::TARGET_RELATIVE_PATH);
        fs::create_dir_all(direct_js.parent().unwrap()).unwrap();
        fs::write(&direct_js, b"js").unwrap();
        assert_eq!(hotkey_file_for_version(&v_direct), Some(direct_js));
        fs::remove_dir_all(root_direct).unwrap();

        let root_nested = fixture_root("hotkey_nested");
        let v_nested = root_nested.join("6.0.2.19");
        let nested_js = v_nested
            .join(install::MISMART_SHARE_REL)
            .join(hotkey::TARGET_RELATIVE_PATH);
        fs::create_dir_all(nested_js.parent().unwrap()).unwrap();
        fs::write(&nested_js, b"js").unwrap();
        assert_eq!(hotkey_file_for_version(&v_nested), Some(nested_js));
        fs::remove_dir_all(root_nested).unwrap();
    }

    #[test]
    fn no_kill_skips_retry_on_access_denied() {
        let mut log = Vec::new();
        let mut attempts = 0usize;
        let err = retry_patch_after_access_denied::<(), _>(
            &["NonExistentProc"],
            true,
            &mut log,
            || {
                attempts += 1;
                Err(anyhow::Error::new(std::io::Error::from_raw_os_error(5)))
            },
        )
        .unwrap_err();
        assert_eq!(attempts, 1, "--no-kill 时不应重试杀进程");
        assert!(format!("{err:#}").contains("--no-kill"));
        assert!(log.is_empty());
    }
}
