//! 管家 6.0 的功能解锁。DLL 固定在版本目录，设置脚本复用鼠标快捷键的选址规则。

use super::{
    PatchOp, ensure_full_feature_path_supported, hotkey_file_for_version, resolve_full_version_dir,
};
use crate::{
    install,
    patches::{
        PatchOutcome,
        control_center::{self, DllUpdate, Report, Selection, Status},
    },
};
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

/// 显式传入独立 DLL 时，不触碰工作目录中正好同名的其它脚本。
fn settings_path(path: &Path) -> Option<PathBuf> {
    path.parent()
        .filter(|d| install::is_manager_60(d))
        .and_then(hotkey_file_for_version)
}

/// 名称仅用于展示。是否可修改由补丁层检查文件结构和实际调用条件。
fn check_name(method: &str) -> &str {
    crate::i18n::tr(method, crate::i18n::Lang::Zh)
}

fn skipped_line(reason: &str) -> String {
    if let Some((key, detail)) = reason.split_once('（')
        && check_name(key) != key
    {
        return format!("跳过：{}（{detail}", check_name(key));
    }
    format!("跳过：{reason}")
}

fn describe_checks(label: &str, unit: &str, status: Status, show_methods: bool) -> Vec<String> {
    let mut summary = format!("  {label}：{}", status.state.label());
    if !status.checks.is_empty() {
        summary.push_str(&format!(
            "（{}/{} {unit}）",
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
    lines.extend(
        status
            .skipped
            .into_iter()
            .map(|s| format!("    {}", skipped_line(&s))),
    );
    lines
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ControlFeature {
    pub key: String,
    pub applied: bool,
    pub settings: bool,
}

impl ControlFeature {
    pub fn label(&self, lang: crate::i18n::Lang) -> &str {
        crate::i18n::tr(&self.key, lang)
    }
}

fn collect_features(features: &mut Vec<ControlFeature>, status: &Status, settings: bool) {
    use crate::patches::PatchState;
    install::diagnostics::record(
        "detection.controls",
        serde_json::json!({
            "source": if settings { "settings" } else { "control_center" },
            "state": format!("{:?}", status.state),
            "applied": status.applied(),
            "total": status.checks.len(),
            "skipped": status.skipped,
        }),
    );
    if matches!(
        status.state,
        PatchState::Original | PatchState::Partial | PatchState::Applied
    ) {
        features.extend(status.checks.iter().map(|c| ControlFeature {
            key: c.method.clone(),
            applied: c.applied,
            settings,
        }));
    }
}

pub(super) fn describe_control_center(
    path: &Path,
    show_methods: bool,
) -> Result<(Vec<String>, Vec<ControlFeature>)> {
    let mut features = Vec::new();
    let dll = control_center::current_state(path)
        .inspect_err(|e| install::diagnostics::detection_error("manager.controls", e))?;
    collect_features(&mut features, &dll, false);
    let mut lines = describe_checks("控制中心功能解锁", "项", dll, show_methods);
    if let Some(script) = settings_path(path) {
        if show_methods {
            lines.push(format!("设置页：{}", script.display()));
        }
        match control_center::settings::current_state(&script)
            .inspect_err(|e| install::diagnostics::detection_error("manager.settings", e))
        {
            Ok(status) => {
                collect_features(&mut features, &status, true);
                lines.extend(describe_checks(
                    "设置页功能入口",
                    "组",
                    status,
                    show_methods,
                ));
            }
            Err(e) => lines.push(format!("  设置页读取失败：{e:#}")),
        }
    } else {
        lines.push("  未找到对应版本的 main.js，仅处理控制中心。".into());
    }
    Ok((lines, features))
}

pub fn control_center_status(dll: Option<PathBuf>) -> Result<Vec<String>> {
    let path = target(dll)?;
    let mut lines = vec![format!("目标：{}", path.display())];
    let (details, _) = describe_control_center(&path, true)?;
    lines.extend(details);
    lines.push("驱动和性能调节随设备显示。设置页计数只表示入口条件，实际开关由用户控制。".into());
    Ok(lines)
}

pub fn apply_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    update_features(target(dll)?, no_kill, true, Selection::All)
}

pub fn revert_control_center(dll: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    update_features(target(dll)?, no_kill, false, Selection::All)
}

fn report_lines(label: &str, unit: &str, path: &Path, report: &Report, apply: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if report.outcome == PatchOutcome::AlreadyPatched {
        lines.push(format!("• {label}无需写入：{}", path.display()));
    } else {
        let action = if apply { "已应用" } else { "已还原" };
        let names = report
            .changed
            .iter()
            .map(|key| check_name(key))
            .collect::<Vec<_>>();
        lines.push(format!("✓ {label}{action}：{}", path.display()));
        lines.push(format!("  {} {unit}：{}", names.len(), names.join("、")));
    }
    lines.extend(report.skipped.iter().map(|s| skipped_line(s)));
    lines
}

/// 空选择或过期键在进程处理和写文件之前拒绝。
pub fn update_selected_features(
    dll: Option<PathBuf>,
    no_kill: bool,
    keys: &[String],
    apply: bool,
) -> Result<Vec<String>> {
    ensure!(!keys.is_empty(), "请先选择要操作的功能");
    update_features(target(dll)?, no_kill, apply, Selection::Only(keys))
}

fn update_features(
    path: PathBuf,
    no_kill: bool,
    apply: bool,
    selection: Selection<'_>,
) -> Result<Vec<String>> {
    let script = settings_path(&path);
    let plan = control_center::plan_features(&path, script.as_deref(), apply, selection)?;
    let changed = plan.changed();
    PatchOp::new(PROC_CONTROL_CENTER, no_kill).execute(plan, |update| {
        let mut lines = match &update.dll {
            DllUpdate::Changed(report) => {
                let mut lines = report_lines("控制中心功能解锁", "项", &path, report, apply);
                if apply && !install::backup_path(&path).is_file() {
                    lines.push("未找到控制中心原始备份，请用原工具还原或修复安装。".into());
                }
                lines
            }
            DllUpdate::NotSelected => Vec::new(),
            DllUpdate::KeepUnmanaged => {
                vec!["控制中心原始备份缺失，保留 DLL，仅还原设置页。".into()]
            }
        };
        if let (Some(script), Some(report)) = (&script, &update.settings) {
            lines.extend(report_lines("设置页功能入口", "组", script, report, apply));
        } else if script.is_none() {
            lines.push("未找到对应版本的 main.js，仅处理控制中心。".into());
        }
        if apply {
            lines.push(
                "保留真实机型，驱动和性能调节随设备显示。功能仍需对应硬件和服务支持，文件服务等开关由你自行设置。".into(),
            );
        }
        if changed {
            lines.push(super::RESTART_HINT.into());
        }
        Ok(lines)
    })
}
