//! 安装与卸载入口，不在状态探测和启动时执行。

use super::{
    PatchOp, apply_xiaoai,
    diagnostics::{install_request, installation_snapshot},
    run_patch,
};
use crate::{
    devicelist,
    install::{self, diagnostics, pc_manager_installer, xiaoai_installer},
    patches::{ai, device},
    uninstall,
};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::path::{Path, PathBuf};

pub use install::{InstallerCandidate, InstallerFamily};
pub use pc_manager_installer::patcher_dir;

impl InstallerFamily {
    pub fn label_for(self, path: &Path, lang: crate::i18n::Lang) -> &'static str {
        match self {
            Self::Manager => pc_manager_installer::classify_installer(path).label_for(lang),
            Self::Xiaoai => crate::i18n::tr("install.kind.xiaoai", lang),
        }
    }

    pub fn download(self, url: &str, dir: &Path) -> Result<PathBuf> {
        diagnostics::record(
            "download.started",
            json!({
                "family": self, "directory": dir.to_string_lossy(),
            }),
        );
        diagnostics::measure("download.finished", || match self {
            Self::Manager => pc_manager_installer::download_installer(url, dir),
            Self::Xiaoai => xiaoai_installer::download_installer(url, dir),
        })
        .inspect(|path| {
            diagnostics::record("download.saved", json!({"path": path.to_string_lossy()}))
        })
    }

    pub fn install(self, path: &Path) -> Result<Vec<String>> {
        install_request(self, path);
        installation_snapshot("install.before");
        let result = diagnostics::measure("install.finished", || {
            let installer = install::validated_executable(path)?;
            diagnostics::record(
                "install.validated",
                json!({"path": installer.to_string_lossy()}),
            );
            match self {
                Self::Manager => install_manager(&installer),
                Self::Xiaoai => install_xiaoai(&installer),
            }
        });
        installation_snapshot("install.after");
        result
    }
}

pub fn download_and_install_manager(url: &str) -> Result<Vec<String>> {
    let installer = InstallerFamily::Manager.download(url, &patcher_dir()?)?;
    let mut log = vec![format!("✓ 安装包已下载：{}", installer.display())];
    log.extend(install_from_path(&installer)?);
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
            if !no_kill {
                uninstall::restart_explorer()?;
            }
            Ok(())
        },
        |_| {
            vec![
                format!("✓ 已卸载 MiDrop Ext MSIX 包：{pkg}"),
                if no_kill {
                    "请手动重启资源管理器。"
                } else {
                    "✓ 已重启资源管理器"
                }
                .to_string(),
            ]
        },
    )?;
    Ok(log)
}

pub use uninstall::UninstallPlan;

/// 显示计划中的产品和版本目录，等待用户确认。
pub fn prepare_uninstall_product() -> Result<UninstallPlan> {
    UninstallPlan::detect()
}

/// 只接受已经展示的计划，执行时再次检查目标是否发生变化。
pub fn uninstall_product(plan: UninstallPlan) -> Result<Vec<String>> {
    crate::patches::continuity::exclusive(|| plan.execute())
}

// ===================== 安装 =====================

/// 下载并安装超级小爱，返回可直接呈现的完整操作日志。
pub fn download_and_install_xiaoai(url: &str) -> Result<Vec<String>> {
    let installer = InstallerFamily::Xiaoai.download(url, &patcher_dir()?)?;
    let mut log = vec![format!("✓ 超级小爱安装包已下载：{}", installer.display())];
    log.extend(install_xiaoai_from_path(&installer)?);
    Ok(log)
}

/// 根据所选安装包安装小米电脑管家 / 小米互联：自动识别产品、校验共存、启动安装。
///
/// 安装器退出后只读取当前版本。返回零或发现现有目录均不能证明本次安装完成。
pub fn install_from_path(installer: &Path) -> Result<Vec<String>> {
    InstallerFamily::Manager.install(installer)
}

fn install_manager(installer: &Path) -> Result<Vec<String>> {
    if installer
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(xiaoai_installer::is_installer_filename)
    {
        bail!("这是超级小爱安装包，请使用超级小爱安装入口");
    }
    let kind = pc_manager_installer::classify_installer(installer);
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    diagnostics::record(
        "install.product",
        json!({
            "product": kind,
            "manager_root": manager_root.as_deref().map(Path::to_string_lossy),
            "continuity_root": continuity_root.as_deref().map(Path::to_string_lossy),
        }),
    );
    ensure_install_allowed(kind, manager_root.as_deref(), continuity_root.as_deref())?;
    diagnostics::record(
        "install.launch",
        json!({"family": InstallerFamily::Manager}),
    );
    let pid = crate::patches::installer_launcher::launch_installer(installer)?;
    #[cfg(windows)]
    let exit_code =
        install::wait::wait_for_manager(pid).context("安装阶段的设置可能保留，请核实安装结果")?;
    #[cfg(not(windows))]
    let exit_code = None;
    // 安装可能被取消或转交给其他服务。重新探测版本，不能据此改动已有运行目录。
    let detected = match kind {
        pc_manager_installer::InstallerKind::XiaomiPcManager => install::find_install_root()
            .as_deref()
            .map(install::manager_version_dir)
            .transpose(),
        pc_manager_installer::InstallerKind::PcContinuity => install::find_pc_continuity_root()
            .as_deref()
            .map(install::latest_version_dir)
            .transpose(),
    };
    Ok(vec![
        format!(
            "{}安装器已退出：{} (PID {pid})",
            kind.label(),
            installer.display()
        ),
        describe_install_result(exit_code, detected),
        format!(
            "  安装阶段的 {} 和机型设置 SpoofDevice={} 不会随安装器退出自动清除。",
            device::PROXY_DLL_NAME,
            devicelist::default_code()
        ),
    ])
}

fn describe_install_result(exit_code: Option<u32>, detected: Result<Option<PathBuf>>) -> String {
    let hint = match exit_code {
        Some(0) => "请核实安装结果",
        Some(1641 | 3010) => "安装器请求重启，请在重启后核实安装结果",
        _ => "未确认安装结果，请手动核实",
    };
    match detected {
        Ok(Some(dir)) => format!("  当前检测到版本目录：{}。{hint}。", dir.display()),
        Ok(None) => format!("  尚未检测到版本目录。{hint}。"),
        Err(error) => format!("  读取版本目录失败：{error:#}。{hint}。"),
    }
}

/// 安装超级小爱，等待安装器退出后向最新版本目录部署专用代理。
pub fn install_xiaoai_from_path(installer: &Path) -> Result<Vec<String>> {
    InstallerFamily::Xiaoai.install(installer)
}

fn install_xiaoai(installer: &Path) -> Result<Vec<String>> {
    // 手动指定的未知名称只做普通启动，避免在不相关的目录准备代理文件。
    if !installer
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(xiaoai_installer::is_installer_filename)
    {
        diagnostics::record(
            "install.launch",
            json!({"family": InstallerFamily::Xiaoai, "plain": true}),
        );
        xiaoai_installer::launch_installer_and_wait(installer)?;
        return Ok(vec![format!(
            "普通启动的安装器已退出：{}，请确认安装结果，安装后可单独应用小爱补丁。",
            installer.display()
        )]);
    }
    let installer_dir = installer.parent().context("无法确定安装包所在目录")?;
    diagnostics::record(
        "install.launch",
        json!({"family": InstallerFamily::Xiaoai, "plain": false}),
    );
    ai::with_temporary_proxy(installer_dir, || {
        xiaoai_installer::launch_installer_and_wait(installer)
    })?;
    let root = install::find_xiaoai_root()
        .context("安装器已退出，但未探测到超级小爱安装目录；请确认安装已经完成")?;
    let version_dir = xiaoai_installer::latest_version_dir(&root)?;
    let version = version_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未知版本".to_string());
    let mut log = vec![format!(
        "超级小爱安装器已退出，当前检测到版本 {version}，请确认安装结果：{}",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_directory_does_not_prove_an_install_succeeded() {
        for code in [Some(0), None, Some(1641), Some(3010)] {
            let report = describe_install_result(code, Ok(Some("6.0.2.47".into())));
            assert!(report.contains("6.0.2.47") && report.contains("核实"));
            assert_eq!(report.contains("重启"), matches!(code, Some(1641 | 3010)));
            assert_eq!(report.contains("未确认"), code.is_none());
            assert!(!report.contains("安装成功"));
        }
    }

    #[test]
    fn distinguishes_missing_installation_from_failed_detection() {
        let missing = describe_install_result(Some(0), Ok(None));
        let error = describe_install_result(Some(0), Err(anyhow::anyhow!("拒绝访问")));
        assert!(missing.contains("尚未检测到"));
        assert!(error.contains("读取版本目录失败") && error.contains("拒绝访问"));
        assert!(!error.contains("尚未检测到"));
    }
}
