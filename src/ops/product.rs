//! 安装与卸载入口，不在状态探测和启动时执行。

use super::{PatchOp, apply_xiaoai, run_patch};
use crate::{
    devicelist,
    install::{self, pc_manager_installer, xiaoai_installer},
    patches::{ai, device},
    uninstall,
};
use anyhow::{Context, Result, bail};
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
        match self {
            Self::Manager => pc_manager_installer::download_installer(url, dir),
            Self::Xiaoai => xiaoai_installer::download_installer(url, dir),
        }
    }

    pub fn install(self, path: &Path) -> Result<Vec<String>> {
        match self {
            Self::Manager => install_from_path(path),
            Self::Xiaoai => install_xiaoai_from_path(path),
        }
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
/// 6.0 与无法确认版本的管家安装包直接普通启动。
pub fn install_from_path(installer: &Path) -> Result<Vec<String>> {
    let path = install::validated_executable(installer)?;
    let installer = path.as_path();
    let kind = pc_manager_installer::classify_installer(installer);
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    ensure_install_allowed(kind, manager_root.as_deref(), continuity_root.as_deref())?;
    let legacy = pc_manager_installer::legacy_installer(installer);
    let pid = if legacy {
        crate::patches::installer_launcher::launch_installer(installer)?
    } else {
        pc_manager_installer::launch_plain(installer)?
    };
    let detail = if legacy {
        format!(
            "  旧版安装兼容模式：{}，机型 {}",
            device::PROXY_DLL_NAME,
            devicelist::default_code()
        )
    } else {
        "  普通启动，未部署设备代理或写入伪装机型。6.0 安装完成后可按需选择功能解锁和互联地区。"
            .into()
    };
    Ok(vec![
        format!(
            "✓ 已启动{}安装包：{} (PID {pid})",
            kind.label(),
            installer.display()
        ),
        detail,
    ])
}

/// 安装超级小爱，等待安装器退出后向最新版本目录部署专用代理。
pub fn install_xiaoai_from_path(installer: &Path) -> Result<Vec<String>> {
    let installer = install::validated_executable(installer)?;
    // 手动指定的未知名称只做普通启动，避免在不相关的目录准备兼容文件。
    if !installer
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(xiaoai_installer::is_installer_filename)
    {
        let pid = pc_manager_installer::launch_plain(&installer)?;
        return Ok(vec![format!(
            "已普通启动 {} (PID {pid})，请自行确认安装结果，安装后可单独应用小爱补丁。",
            installer.display()
        )]);
    }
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
