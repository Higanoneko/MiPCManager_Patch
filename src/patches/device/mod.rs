use crate::infra::registry;
use crate::install;
use anyhow::{Result, bail};
use std::path::Path;

/// 代理 DLL 文件名。
pub const PROXY_DLL_NAME: &str = "msimg32.dll";

/// 内嵌的代理 DLL 字节（编译期打入二进制）；调整绕过行为时直接替换 `dlls/msimg32.dll`。
const EMBEDDED_MSIMG32: &[u8] = include_bytes!("dlls/msimg32.dll");

/// 伪装机型写入的注册表位置。
const REG_SUBKEY: &str = r"Software\SmartSharePatch";
const REG_VALUE: &str = "SpoofDevice";

// 机型代号与名称由 `crate::devicelist` 的 devicelist.yaml 统一维护；
// 本模块只负责写入用户选定（或自定义）的代号。

pub fn supported(dir: &Path) -> bool {
    // 显式 --dir 也必须是可识别的旧版目录，不能把安装根或组件子目录当作旧版。
    install::ManagerSeries::from_dir(dir) == install::ManagerSeries::Legacy
        && !dir.ancestors().any(|parent| {
            parent
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(install::MISMART_SHARE_REL))
        })
}

pub(crate) fn validate_target(dir: &Path, model: &str) -> Result<()> {
    if !supported(dir) {
        bail!("请选择旧版管家的版本目录。6.0 请用 control-center apply 解锁功能，保留真实机型。");
    }
    if model.trim().is_empty() {
        bail!("机型代号不能为空");
    }
    Ok(())
}

/// 应用设备伪装：释放代理 DLL 到版本目录，并写入注册表机型。
pub fn apply(version_dir: &Path, model: &str) -> Result<()> {
    validate_target(version_dir, model)?;
    deploy_proxy(version_dir)?;
    set_registry(model.trim())?;
    Ok(())
}

/// 读取当前伪装机型注册表值。
pub fn current_spoof_model() -> Option<String> {
    read_registry()
}

/// 读取当前伪装机型注册表值（区分不存在与读取失败）。
pub fn try_current_spoof_model() -> Result<Option<String>> {
    registry::try_get_hkcu_string(REG_SUBKEY, REG_VALUE)
}

/// 仅写入伪装机型注册表（安装包启动前用于绕过「暂不支持本设备」）。
pub fn ensure_spoof_model(model: &str) -> Result<()> {
    if model.trim().is_empty() {
        bail!("机型代号不能为空");
    }
    set_registry(model.trim())
}

/// 恢复伪装机型注册表到指定历史状态（`Some(model)` 写回，`None` 删除）。
pub fn restore_spoof_model(previous: Option<&str>) -> Result<()> {
    match previous {
        Some(model) => set_registry(model),
        None => remove_registry(),
    }
}

/// 将内嵌代理 DLL 释放到指定目录，必要时备份已有文件。
pub fn deploy_proxy(target_dir: &Path) -> Result<std::path::PathBuf> {
    let target = target_dir.join(PROXY_DLL_NAME);

    // 若目标已存在且并非我们的 DLL，则先备份（避免覆盖系统/他人文件）。
    if target.try_exists()? {
        let current = std::fs::read(&target)?;
        if current == EMBEDDED_MSIMG32 {
            return Ok(target);
        }
        let backup = install::ensure_backup(&target)?;
        if std::fs::read(&backup)? != current {
            bail!("现有文件与原始备份不一致，已停止覆盖 {}", target.display());
        }
    }
    install::write_file_atomic(&target, EMBEDDED_MSIMG32)?;
    Ok(target)
}

/// 还原设备伪装：移除注册表机型，删除我们释放的代理 DLL（或还原原文件）。
pub fn revert(version_dir: &Path) -> Result<()> {
    let target = version_dir.join(PROXY_DLL_NAME);
    let backup = install::backup_path(&target);
    let previous = try_current_spoof_model()?;
    if !target.is_file() || std::fs::read(&target)? != EMBEDDED_MSIMG32 {
        bail!(
            "未找到本工具部署的 {}，已保留现有文件与机型配置",
            target.display()
        );
    }
    let restore_file = || -> Result<()> {
        if backup.try_exists()? {
            install::restore_backup(&target)
        } else {
            Ok(std::fs::remove_file(&target)?)
        }
    };
    remove_registry()?;
    if let Err(err) = restore_file() {
        if let Err(recovery) = restore_spoof_model(previous.as_deref()) {
            return Err(err.context(format!("恢复机型配置失败：{recovery:#}")));
        }
        return Err(err);
    }
    Ok(())
}

/// 读取当前状态：(代理DLL是否就位, 注册表机型)。用于 status 展示。
pub fn current_state(version_dir: &Path) -> (bool, Option<String>) {
    (proxy_is_current(version_dir), read_registry())
}

/// 检查指定目录中是否已是内嵌代理 DLL。
pub fn proxy_is_current(dir: &Path) -> bool {
    let target = dir.join(PROXY_DLL_NAME);
    std::fs::read(&target)
        .map(|c| c == EMBEDDED_MSIMG32)
        .unwrap_or(false)
}

fn set_registry(model: &str) -> Result<()> {
    registry::set_hkcu_string(REG_SUBKEY, REG_VALUE, model)
}

fn remove_registry() -> Result<()> {
    registry::delete_hkcu_value(REG_SUBKEY, REG_VALUE)
}

fn read_registry() -> Option<String> {
    try_current_spoof_model().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn stale_backup_never_replaces_an_unrelated_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(PROXY_DLL_NAME);
        let backup = install::backup_path(&file);
        fs::write(&file, b"current").unwrap();
        fs::write(&backup, b"previous").unwrap();
        assert!(deploy_proxy(dir.path()).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"current");
        assert_eq!(fs::read(&backup).unwrap(), b"previous");
    }

    #[test]
    fn revert_refuses_external_file_and_preserves_model() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(PROXY_DLL_NAME);
        fs::write(&file, b"external").unwrap();
        fs::write(install::backup_path(&file), b"older").unwrap();
        ensure_spoof_model("TM2430").unwrap();
        assert!(revert(dir.path()).is_err());
        assert_eq!(
            try_current_spoof_model().unwrap().as_deref(),
            Some("TM2430")
        );
        assert_eq!(fs::read(file).unwrap(), b"external");
    }
}
