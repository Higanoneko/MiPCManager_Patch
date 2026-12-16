//! 控制中心仅作用于完整版管家的版本根目录，不能使用 MiSmartShare 的组件定位规则。

use super::{
    PatchOp, ensure_full_feature_path_supported, file_log, resolve_full_version_dir, revert_log,
};
use crate::{install, patches::control_center};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub const PROC_CONTROL_CENTER: &[&str] = &["XiaomiPcManager", "XiaomiPcHost"];

fn target(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let path = if let Some(path) = explicit {
        ensure_full_feature_path_supported(&path, install::find_pc_continuity_root().as_deref())?;
        if let Some(parent) = path.parent()
            && install::version_of_dir(parent).is_some()
        {
            ensure!(
                install::is_manager_60(parent),
                "控制中心功能解锁仅支持完整版小米电脑管家 6.0"
            );
        }
        path
    } else {
        let version = resolve_full_version_dir()?;
        ensure!(
            install::is_manager_60(&version),
            "控制中心功能解锁仅支持完整版小米电脑管家 6.0"
        );
        version.join(control_center::TARGET_DLL)
    };
    ensure!(
        path.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(control_center::TARGET_DLL)),
        "请选择版本目录中的 {}",
        control_center::TARGET_DLL
    );
    Ok(path)
}

/// 名称仅用于展示。是否可修改仍由补丁层的签名和方法体检查决定。
fn check_name(method: &str) -> &str {
    match method {
        "IsPortraitCenterSupported" => "人像居中",
        "IsNoiseReductionSupported" => "AI 降噪",
        "IsSmartTrackSupported" => "智能跟踪拾音",
        "IsControlCenterSmartTrackSupported" => "控制中心智能跟踪入口",
        "IsSubtitleTranscriptionSupported" => "字幕转录",
        "IsNfcShareSupported" => "NFC 分享",
        "IsTouchpadInstallationGuideSupported" => "触控板安装引导",
        _ => method,
    }
}

pub(super) fn describe_control_center(path: &Path, show_methods: bool) -> Result<Vec<String>> {
    let status = control_center::current_state(path)?;
    let mut summary = format!("  控制中心功能解锁：{}", status.state.label());
    if !status.checks.is_empty() {
        summary.push_str(&format!(
            "（{}/{} 项）",
            status.applied(),
            status.checks.len()
        ));
    }
    let mut lines = vec![summary];
    for check in status.checks {
        let state = if check.applied {
            "已应用"
        } else {
            "未应用"
        };
        let name = check_name(&check.method);
        let mut line = format!("    {state} · {name}");
        if show_methods && name != check.method {
            line.push_str(&format!("（{}）", check.method));
        }
        lines.push(line);
    }
    lines.extend(status.skipped.into_iter().map(|s| format!("    跳过：{s}")));
    Ok(lines)
}

pub fn control_center_status(dll: Option<PathBuf>) -> Result<Vec<String>> {
    let path = target(dll)?;
    let mut lines = vec![format!("目标：{}", path.display())];
    lines.extend(describe_control_center(&path, true)?);
    Ok(lines)
}

pub fn apply_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = target(dll)?;
    let plan = control_center::plan_apply(&path)?;
    PatchOp::new(PROC_CONTROL_CENTER, no_kill).execute(plan, |report| {
        let mut lines = file_log("控制中心功能解锁", &path, report.outcome);
        if !report.changed.is_empty() {
            lines.push(format!(
                "已更新 {} 项：{}",
                report.changed.len(),
                report
                    .changed
                    .iter()
                    .map(|method| check_name(method))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        } else if !install::backup_path(&path).is_file() {
            lines.push("未找到本工具的原始备份，请用原工具还原或修复安装。".into());
        }
        lines.extend(report.skipped.iter().map(|s| format!("跳过：{s}")));
        lines.push("保留真实机型。字幕转录、AI 降噪等功能仍需硬件和驱动支持。".into());
        Ok(lines)
    })
}

pub fn revert_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = target(dll)?;
    PatchOp::new(PROC_CONTROL_CENTER, no_kill).execute(control_center::plan_revert(&path)?, |_| {
        Ok(revert_log("控制中心功能解锁", &path))
    })
}
