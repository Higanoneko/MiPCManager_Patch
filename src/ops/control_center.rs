//! 控制中心仅作用于完整版管家的版本根目录，不能使用 MiSmartShare 的组件定位规则。

use super::{
    PatchOp, ensure_full_feature_path_supported, file_log, resolve_full_version_dir, revert_log,
};
use crate::{install, patches::control_center};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub const PROC_CONTROL_CENTER: &[&str] = &["XiaomiPcManager", "XiaomiPcHost"];

pub fn control_center_available() -> bool {
    resolve_full_version_dir().is_ok_and(|dir| {
        install::is_manager_60(&dir) && dir.join(control_center::TARGET_DLL).is_file()
    })
}

fn target(explicit: Option<PathBuf>) -> Result<PathBuf> {
    let path = if let Some(path) = explicit {
        ensure_full_feature_path_supported(&path, install::find_pc_continuity_root().as_deref())?;
        if let Some(parent) = path.parent()
            && install::version_of_dir(parent).is_some()
        {
            ensure!(
                install::is_manager_60(parent),
                "控制中心适配仅支持完整版小米电脑管家 6.0"
            );
        }
        path
    } else {
        let version = resolve_full_version_dir()?;
        ensure!(
            install::is_manager_60(&version),
            "控制中心适配仅支持完整版小米电脑管家 6.0"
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

pub(super) fn describe_control_center(path: &Path) -> Result<Vec<String>> {
    let status = control_center::current_state(path)?;
    let mut lines = vec![format!(
        "  控制中心机型适配：{}（已应用 {}/{} 项）",
        status.state.label(),
        status.applied,
        status.eligible
    )];
    lines.extend(status.skipped.into_iter().map(|s| format!("    跳过：{s}")));
    Ok(lines)
}

pub fn control_center_status(dll: Option<PathBuf>) -> Result<Vec<String>> {
    let path = target(dll)?;
    let mut lines = vec![format!("目标：{}", path.display())];
    lines.extend(describe_control_center(&path)?);
    Ok(lines)
}

pub fn apply_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = target(dll)?;
    let plan = control_center::plan_apply(&path)?;
    PatchOp::new(PROC_CONTROL_CENTER, no_kill).execute(plan, |report| {
        let mut lines = file_log("控制中心机型适配", &path, report.outcome);
        if !report.changed.is_empty() {
            lines.push(format!(
                "已更新 {} 项：{}",
                report.changed.len(),
                report.changed.join("、")
            ));
        } else if !install::backup_path(&path).is_file() {
            lines.push("未找到本工具的原始备份，请用原工具还原或修复安装。".into());
        }
        lines.extend(report.skipped.iter().map(|s| format!("跳过：{s}")));
        lines.push("字幕转录、AI 降噪等实际可用性仍受硬件和驱动支持限制。".into());
        Ok(lines)
    })
}

pub fn revert_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let path = target(dll)?;
    PatchOp::new(PROC_CONTROL_CENTER, no_kill).execute(control_center::plan_revert(&path)?, |_| {
        Ok(revert_log("控制中心机型适配", &path))
    })
}
