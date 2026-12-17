//! 三端共用的调试日志导出入口。只导出已发生的识别和安装事件。
use crate::{
    i18n::{self, Lang},
    install::{self, InstallerFamily, diagnostics, pc_manager_installer},
};
use anyhow::Result;
use serde_json::json;
use std::path::{Path, PathBuf};

pub fn debug_log_filename() -> String {
    format!("MIPCPlus-debug-{}.json", diagnostics::unix_ms())
}

pub fn export_debug_log(path: &Path, lang: Lang) -> Result<Vec<String>> {
    diagnostics::export(path)?;
    Ok(vec![
        i18n::tr("debug.saved", lang).replace("{path}", &path.display().to_string()),
    ])
}

pub fn clear_debug_log() {
    diagnostics::clear();
}

/// 命令行在启动前也可能发生取消或选择错误。地址、提示框输入不进入日志。
pub fn record_installer_selection(family: InstallerFamily, selection: &Result<Option<PathBuf>>) {
    diagnostics::record(
        "install.selection",
        json!({
            "family": family,
            "outcome": match selection {
                Ok(Some(_)) => "selected",
                Ok(None) => "cancelled",
                Err(_) => "error",
            },
            "error": selection.as_ref().err().map(diagnostics::error_info),
        }),
    );
}

pub(super) fn install_request(family: InstallerFamily, path: &Path) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let metadata = std::fs::metadata(path).ok();
    diagnostics::record(
        "install.request",
        json!({
            "family": family,
            "path": path.to_string_lossy(),
            "size_bytes": metadata.as_ref().map(std::fs::Metadata::len),
            "is_file": metadata.as_ref().is_some_and(std::fs::Metadata::is_file),
            "matches_family": family.matches(&name),
            "manager_product": pc_manager_installer::classify_installer_filename(&name),
            "matches_xiaoai": InstallerFamily::Xiaoai.matches(&name),
        }),
    );
}

/// 安装失败或取消后也保留探测结果。退出码为零时仍需对照安装前后的版本。
pub(super) fn installation_snapshot(event: &'static str) {
    let manager = install::find_install_root();
    let continuity = install::find_pc_continuity_root();
    let xiaoai = install::find_xiaoai_root();
    let describe = |root: Option<&Path>, resolve: fn(&Path) -> Result<PathBuf>| {
        root.map(|root| {
            let version = resolve(root);
            json!({
                "root": root.to_string_lossy(),
                "version_dir": version.as_ref().ok().map(|v| v.to_string_lossy()),
                "error": version.as_ref().err().map(diagnostics::error_info),
            })
        })
    };
    diagnostics::record(
        event,
        json!({
            "manager": describe(manager.as_deref(), install::manager_version_dir),
            "continuity": describe(continuity.as_deref(), install::latest_version_dir),
            "xiaoai": describe(xiaoai.as_deref(), install::latest_version_dir),
        }),
    );
}
