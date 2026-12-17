//! 三端共用入口。解析路径和构建计划均只读，之后由 PatchOp 管理副作用。

mod continuity;
mod control_center;
mod diagnostics;
mod execution;
mod midrop;
mod product;
mod status;
mod targets;

pub use continuity::*;
pub use control_center::*;
pub use diagnostics::*;
pub use execution::{PatchOp, run_patch};
pub use midrop::*;
pub use product::*;
pub use status::*;
pub use targets::*;

use crate::{
    install,
    patches::{PatchOutcome, ai, audio, camera, device, hotkey, locale},
};
use anyhow::{Result, bail};
pub use audio::BroadcastMode;
pub use locale::normalize_region;
use std::path::{Path, PathBuf};

pub fn camera_status(dll: Option<PathBuf>) -> Result<Vec<String>> {
    ensure_camera_hook_supported(dll.as_deref())?;
    let path = resolve_full_feature_dll(dll, camera::TARGET_DLL)?;
    Ok(vec![format!(
        "{}：{}",
        path.display(),
        camera::current_state(&path)?.label()
    )])
}

pub fn locale_status(dll: Option<PathBuf>) -> Result<Vec<String>> {
    let path = resolve_locale_dll(dll)?;
    let mut lines = vec![format!("目标：{}", path.display())];
    lines.extend(describe_locale(&path)?);
    Ok(lines)
}

fn describe_locale(path: &Path) -> Result<Vec<String>> {
    let status = locale::current_state(path)?;
    let mut lines = vec![format!(
        "  {}：{}",
        status.strategy.label(),
        status.state.label()
    )];
    if !status.detail.is_empty() {
        lines.push(format!("    {}", status.detail));
    }
    Ok(lines)
}

/// 各功能在打补丁前需要关闭的进程（不含扩展名）。补丁后由用户手动重新打开。
pub const PROC_LOCALE: &[&str] = &[crate::patches::continuity::CORE_SERVICE];
pub const PROC_CAMERA: &[&str] = &["XiaomiPcManager"];
pub const PROC_HOTKEY: &[&str] = &["XiaomiPcManager", "XiaomiPcHost"];
pub const PROC_AUDIO: &[&str] = &["MiPCAudio", "MiPlayCastService", "MAFSvr", "MASFvr"];
pub const PROC_DEVICE: &[&str] = &["XiaomiPcManager"];
pub const PROC_XIAOAI: &[&str] = &["XiaoaiAgent"];

const RESTART_HINT: &str = "提示：补丁已完成，请手动重新启动小米电脑管家使其生效。";
const XIAOAI_RESTART_HINT: &str = "提示：请重启电脑，使超级小爱补丁完整生效。";

pub fn apply_locale(
    dll: Option<PathBuf>,
    region: &str,
    write_registry: bool,
    no_kill: bool,
) -> Result<Vec<String>> {
    let path = resolve_locale_dll(dll)?;
    let region = locale::normalize_region(region)?;
    let plan = locale::plan_apply(&path, &region, write_registry)?;
    let mut log = run_locale(&plan, no_kill)?;
    log.push(format!(
        "{}：{}",
        if plan.files.changed() {
            "已更新地区文件"
        } else {
            "地区文件无需改动"
        },
        path.display()
    ));
    if write_registry {
        log.push(format!("互联地区：{region}"));
    } else {
        log.push("已跳过注册表操作。".into());
    }
    Ok(log)
}

pub fn revert_locale(
    dll: Option<PathBuf>,
    remove_registry: bool,
    no_kill: bool,
) -> Result<Vec<String>> {
    let path = resolve_locale_dll(dll)?;
    let plan = locale::plan_revert(&path, remove_registry)?;
    let mut log = run_locale(&plan, no_kill)?;
    log.push(format!("已还原地区文件：{}", path.display()));
    if !remove_registry {
        log.push("已保留注册表配置。".into());
    }
    Ok(log)
}

fn run_locale(plan: &locale::Plan, no_kill: bool) -> Result<Vec<String>> {
    let procs = if !plan.changed() || plan.v6 || no_kill {
        &[][..]
    } else {
        PROC_LOCALE
    };
    let op = PatchOp {
        procs,
        required: true,
        no_kill,
    };
    let mut log = vec![format!("地区方案：{}", plan.strategy.label())];
    run_patch(
        &op,
        &mut log,
        || {
            if plan.v6 && plan.changed() && !no_kill {
                crate::patches::continuity::with_stopped(|resume| plan.commit_with(resume))
            } else {
                plan.commit_with(|| Ok(false))
            }
        },
        |restarted| {
            if !plan.changed() {
                vec![]
            } else if *restarted {
                vec!["已恢复互联服务的运行状态。".into()]
            } else if no_kill {
                vec!["已跳过进程和服务操作，若互联正在运行，请手动重启互联服务。".into()]
            } else if !plan.v6 {
                vec![RESTART_HINT.into()]
            } else {
                vec!["互联服务原先未运行或未安装，已保留原状态。".into()]
            }
        },
    )?;
    Ok(log)
}

fn file_log(name: &str, path: &Path, outcome: PatchOutcome) -> Vec<String> {
    match outcome {
        PatchOutcome::Patched => vec![
            format!("✓ {name}已应用：{}", path.display()),
            RESTART_HINT.to_owned(),
        ],
        PatchOutcome::AlreadyPatched => {
            vec![format!("• {name}已应用，跳过文件写入：{}", path.display())]
        }
    }
}

fn revert_log(name: &str, path: &Path) -> Vec<String> {
    vec![
        format!("✓ 已还原{name}：{}", path.display()),
        RESTART_HINT.to_owned(),
    ]
}

// ===================== 摄像头弹窗 =====================

/// 摄像头弹窗 Hook 是否仍适用：6.0 及以上版本不再需要。
pub fn camera_hook_available() -> bool {
    install::find_install_root()
        .and_then(|root| install::manager_version_dir(&root).ok())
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
    PatchOp::new(PROC_CAMERA, no_kill).execute(camera::plan_apply(&path)?, |outcome| {
        Ok(file_log("摄像头弹窗补丁", &path, *outcome))
    })
}

pub fn revert_camera(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    ensure_camera_hook_supported(dll.as_deref())?;
    let path = resolve_full_feature_dll(dll, camera::TARGET_DLL)?;
    PatchOp::new(PROC_CAMERA, no_kill).execute(camera::plan_revert(&path)?, |_| {
        Ok(revert_log("摄像头弹窗补丁", &path))
    })
}

pub fn apply_mouse_hotkeys(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = resolve_hotkey_file(dir)?;
    PatchOp::new(PROC_HOTKEY, no_kill).execute(hotkey::plan_apply(&path)?, |outcome| {
        let mut log = file_log("鼠标快捷键补丁", &path, *outcome);
        log.push("现在可在快捷键输入框中按鼠标中键、右键或两个侧键进行设置。".into());
        Ok(log)
    })
}

pub fn revert_mouse_hotkeys(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = resolve_hotkey_file(dir)?;
    PatchOp::new(PROC_HOTKEY, no_kill).execute(hotkey::plan_revert(&path)?, |_| {
        Ok(revert_log("鼠标快捷键补丁", &path))
    })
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
    let plan = audio::plan_apply(&dir, mode)?;
    PatchOp::new(PROC_AUDIO, no_kill).execute(plan, |results| {
        let mut log = vec![format!("✓ 音频流转广播模式：{}", mode.label())];
        for (file, outcome) in results {
            log.push(format!(
                "  {file}: 改写 {} 处, 已是目标 {} 处",
                outcome.patched, outcome.already
            ));
        }
        match (mode, no_wifi_local_route) {
            (BroadcastMode::Wireless, false) => match audio::apply_wifi_route(&dir)? {
                Some(true) => log.push(
                    "  已添加 Wi-Fi 本地子网优先路由：音频会话走 Wi-Fi，本机默认流量仍走有线。"
                        .to_string(),
                ),
                Some(false) => log.push("  Wi-Fi 本地子网优先路由已存在。".to_string()),
                None => log.push(
                    "  未检测到可用 Wi-Fi IPv4 接口；已保留无线广播补丁，未添加本地路由。"
                        .to_string(),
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
    })
}

pub fn revert_audio(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_component_dir_or(dir)?;
    PatchOp::new(PROC_AUDIO, no_kill).execute(audio::plan_revert(&dir)?, |_| {
        let mut log = revert_log("音频流转补丁", &dir);
        if audio::revert_wifi_route(&dir)? {
            log.push("  已移除 Wi-Fi 本地子网优先路由。".into());
        }
        Ok(log)
    })
}

// ===================== 设备伪装 =====================

pub fn apply_device(model: &str, dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = resolve_full_version_dir_or(dir)?;
    device::validate_target(&dir, model)?;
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

#[cfg(test)]
mod tests;
