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

// 仅向前端提供安装源选择需要的接口，安装执行仍由本模块统筹。
pub use pc_manager_installer::{
    classify_installer, download_installer as download_manager_installer,
    find_local_installers as manager_installers, patcher_dir,
};

pub fn download_manager(url: &str) -> Result<PathBuf> {
    download_manager_installer(url, &patcher_dir()?)
}

pub fn download_and_install_manager(url: &str) -> Result<Vec<String>> {
    let installer = download_manager(url)?;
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
/// 6.0 与无法确认版本的管家安装包直接普通启动。
pub fn install_from_path(installer: &Path) -> Result<Vec<String>> {
    let path = installer
        .canonicalize()
        .with_context(|| format!("无法解析安装包路径 {}", installer.display()))?;
    let installer = path.as_path();
    let kind = pc_manager_installer::classify_installer(installer);
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    ensure_install_allowed(kind, manager_root.as_deref(), continuity_root.as_deref())?;
    let legacy = pc_manager_installer::legacy_installer(installer);
    let pid = if legacy {
        crate::patches::legacy_installer::launch_installer(installer)?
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
