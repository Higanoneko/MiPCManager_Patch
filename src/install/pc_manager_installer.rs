use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use super::{InstallerFamily, download};
use crate::i18n;

/// 安装包所属产品。
///
/// - `XiaomiPcManager`：完整版小米电脑管家。
/// - `PcContinuity`：小米互联 / 互联互通，支持地区设置和局域网互联修复。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallerKind {
    XiaomiPcManager,
    PcContinuity,
}

impl InstallerKind {
    pub fn label(self) -> &'static str {
        match self {
            InstallerKind::XiaomiPcManager => "小米电脑管家 (XiaomiPCManager)",
            InstallerKind::PcContinuity => "小米互联 / 互联互通 (HyperConnect / PcContinuity)",
        }
    }

    pub fn label_for(self, lang: i18n::Lang) -> &'static str {
        match self {
            InstallerKind::XiaomiPcManager => i18n::tr("install.kind.manager", lang),
            InstallerKind::PcContinuity => i18n::tr("install.kind.continuity", lang),
        }
    }
}

/// 按文件名发现管家或互联安装包，不据此判断版本和安装结果。
pub fn classify_installer_filename(name: &str) -> Option<InstallerKind> {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe")?;
    if stem.contains("小米互联") || stem.contains("hyperconnect") {
        Some(InstallerKind::PcContinuity)
    } else if stem.contains("xiaomipcmanager") {
        Some(InstallerKind::XiaomiPcManager)
    } else {
        None
    }
}

/// 判定安装包路径所属产品；无法识别时按普通管家安装包处理。
pub fn classify_installer(installer: &Path) -> InstallerKind {
    installer
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(classify_installer_filename)
        .unwrap_or(InstallerKind::XiaomiPcManager)
}

/// 在 Patcher 同目录中查找小米电脑管家 / 小米互联安装包。
pub fn find_local_installers(dir: &Path) -> Result<Vec<PathBuf>> {
    super::InstallerFamily::Manager.find_in(dir)
}

/// 返回 Patcher 可执行文件所在目录。
pub fn patcher_dir() -> Result<PathBuf> {
    let executable = std::env::current_exe().context("无法确定 Patcher 可执行文件路径")?;
    executable
        .parent()
        .map(Path::to_path_buf)
        .context("无法确定 Patcher 所在目录")
}

/// 保留公开接口，两个产品的下载规则统一在 install::download 中处理。
pub fn download_filename(url: &str) -> Result<String> {
    download::filename(InstallerFamily::Manager, url).map(str::to_owned)
}

pub fn download_installer(url: &str, target_dir: &Path) -> Result<PathBuf> {
    download::save(InstallerFamily::Manager, url, target_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn discovers_only_xiaomi_pc_manager_installer_executables() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let expected = [
            "AAA_XiaomiPCManager_stable_5.8.0.75.exe",
            "NeR5_XiaomiPCManager_feature_p52_5.8.0.74_9900fa23.exe",
            "testXIaoMIpcMaNaGeRsetup.ExE",
            "XiaomiPCManager.exe",
            "XiaomiPCManager6.0.2.47.exe",
        ];
        for name in expected {
            fs::write(dir.join(name), b"fixture").unwrap();
        }
        fs::write(dir.join("XiaoaiAgent.exe"), b"fixture").unwrap();
        fs::write(
            dir.join("NeR5_XiaomiPCManager_feature_p52_5.8.0.74.txt"),
            b"fixture",
        )
        .unwrap();
        fs::create_dir(dir.join("Fake_XiaomiPCManager_folder.exe")).unwrap();

        let found = find_local_installers(dir).unwrap();

        assert_eq!(
            found,
            expected.map(|name| dir.join(name)).to_vec(),
            "安装包应按文件名稳定排序"
        );
    }

    #[test]
    fn classifies_installer_names_by_product() {
        assert_eq!(
            classify_installer_filename("小米互联最新版本_1.1.2.36_d887cad6.exe"),
            Some(InstallerKind::PcContinuity)
        );
        assert_eq!(
            classify_installer_filename("小米互联.exe"),
            Some(InstallerKind::PcContinuity)
        );
        // 新版 HyperConnect 2.0 安装包（英文命名）。
        assert_eq!(
            classify_installer_filename("HyperConnect_2.0.0.429_abc123.exe"),
            Some(InstallerKind::PcContinuity)
        );
        assert_eq!(
            classify_installer_filename("小米互联互通最新版本_2.0.0.429_abc123.exe"),
            Some(InstallerKind::PcContinuity)
        );
        assert_eq!(
            classify_installer_filename("NeR5_XiaomiPCManager_feature_p52_5.8.0.74_9900fa23.exe"),
            Some(InstallerKind::XiaomiPcManager)
        );
        assert_eq!(
            classify_installer_filename("AAA_XiaomiPCManager_stable_5.8.0.75.exe"),
            Some(InstallerKind::XiaomiPcManager)
        );
        assert_eq!(
            classify_installer_filename("XiaomiPCManager.exe"),
            Some(InstallerKind::XiaomiPcManager)
        );
        assert_eq!(classify_installer_filename("XiaomiPCManager.exe.tmp"), None);
        assert_eq!(
            classify_installer_filename("小米互联最新版本_1.1.2.36.txt"),
            None
        );
    }

    #[test]
    fn classifies_unknown_and_modern_manager_names() {
        for name in [
            "XiaomiPCManager.exe",
            "XiaomiPCManager6.0.2.47.EXE",
            "PreXiaomiPCManager_5.8.0.77_6.0.2.47.exe",
            "xiaomipcmanager-latest.exe",
        ] {
            assert_eq!(
                classify_installer_filename(name),
                Some(InstallerKind::XiaomiPcManager),
                "{name}"
            );
        }
    }

    #[test]
    fn discovers_pc_continuity_installer_by_chinese_name() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let continuity = "小米互联最新版本_1.1.2.36_d887cad6.exe";
        let manager = "AAA_XiaomiPCManager_stable_5.8.0.75.exe";
        fs::write(dir.join(continuity), b"fixture").unwrap();
        fs::write(dir.join(manager), b"fixture").unwrap();
        fs::write(dir.join("readme.txt"), b"fixture").unwrap();

        let found = find_local_installers(dir).unwrap();

        assert!(
            found.contains(&dir.join(continuity)),
            "应识别小米互联安装包"
        );
        assert!(
            found.contains(&dir.join(manager)),
            "应识别小米电脑管家安装包"
        );
        assert_eq!(found.len(), 2, "仅应识别两个安装包");
        assert_eq!(
            classify_installer(&dir.join(continuity)),
            InstallerKind::PcContinuity
        );
    }
}
