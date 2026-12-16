//! 安装布局和显式路径解析。

use crate::{
    install::{self, xiaoai_installer},
    patches::{hotkey, locale},
};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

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
        let version = if Some(root) == manager_root {
            install::manager_version_dir(root)
        } else {
            install::latest_version_dir(root)
        };
        match version {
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
        return install::manager_version_dir(root);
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
