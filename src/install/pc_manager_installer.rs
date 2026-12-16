use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{i18n, infra::powershell::system_powershell_path};

/// 安装包所属产品。
///
/// - `XiaomiPcManager`：完整版小米电脑管家，6.0 不再使用机型伪装。
/// - `PcContinuity`：小米互联 / 互联互通，支持地区设置和局域网互联修复。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// 只有明确识别的旧版管家、独立互联才继续使用旧流程。版本未知时普通启动。
pub(crate) fn legacy_installer(installer: &Path) -> bool {
    let name = installer
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let continuity = classify_installer(installer) == InstallerKind::PcContinuity;
    let Some((prefix, suffix)) = name.split_once("xiaomipcmanager") else {
        return continuity;
    };
    if continuity {
        return false;
    }
    // 只接受产品名之后的单个明确旧版本。混合版本或 6.0 等不完整版本均普通启动。
    fn versions(name: &str) -> impl Iterator<Item = Vec<u64>> + '_ {
        name.split(|ch: char| !ch.is_ascii_digit() && ch != '.')
            .filter_map(super::parse_version)
            .filter(|parts| parts.len() >= 2)
    }
    if versions(prefix).any(|v| v[0] >= 6) {
        return false;
    }
    let mut versions = versions(suffix);
    versions.next().is_some_and(|v| {
        v.len() >= 3 && super::ManagerSeries::from_version(&v) == super::ManagerSeries::Legacy
    }) && versions.next().is_none()
}

/// 返回 Patcher 可执行文件所在目录。
pub fn patcher_dir() -> Result<PathBuf> {
    let executable = std::env::current_exe().context("无法确定 Patcher 可执行文件路径")?;
    executable
        .parent()
        .map(Path::to_path_buf)
        .context("无法确定 Patcher 所在目录")
}

/// 从 HTTP(S) URL 推导安全的本地安装包文件名。
pub fn download_filename(url: &str) -> Result<String> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        bail!("下载地址必须使用 http:// 或 https://");
    }
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let candidate = without_query.rsplit('/').next().unwrap_or_default();
    let filename = Path::new(candidate)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| {
            name.to_ascii_lowercase().ends_with(".exe")
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        })
        .unwrap_or("XiaomiPCManagerInstaller.exe");
    Ok(filename.to_string())
}

/// 使用 Windows PowerShell 的 Invoke-WebRequest 将安装包下载到 Patcher 同目录。
pub fn download_installer(url: &str, target_dir: &Path) -> Result<PathBuf> {
    let target = target_dir.join(download_filename(url)?);
    if target.exists() {
        bail!("下载目标已存在，为避免覆盖已取消：{}", target.display());
    }
    let mut temporary_name = target.as_os_str().to_os_string();
    temporary_name.push(".download.tmp");
    let temporary = PathBuf::from(temporary_name);
    if temporary.exists() {
        fs::remove_file(&temporary)
            .with_context(|| format!("无法清理临时下载文件 {}", temporary.display()))?;
    }

    // URL 和目标路径通过环境变量传递，避免将用户输入拼接进 PowerShell 脚本。
    let script = "$ErrorActionPreference = 'Stop'; \
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
        Invoke-WebRequest -UseBasicParsing -Uri $env:MIPCM_DOWNLOAD_URL -OutFile $env:MIPCM_DOWNLOAD_TARGET";
    let powershell = system_powershell_path()?;
    let status = Command::new(&powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .env("MIPCM_DOWNLOAD_URL", url)
        .env("MIPCM_DOWNLOAD_TARGET", &temporary)
        .status()
        .context("无法启动 Windows PowerShell 下载安装包")?;
    if !status.success() {
        let _ = fs::remove_file(&temporary);
        bail!("Windows PowerShell 下载失败（退出码：{status}）");
    }
    fs::rename(&temporary, &target)
        .with_context(|| format!("无法将下载文件保存为 {}", target.display()))?;
    Ok(target)
}

/// 普通安装不准备设备代理，也不改动机型配置。
pub(crate) fn launch_plain(installer: &Path) -> Result<u32> {
    let parent = installer.parent().context("无法确定安装包所在目录")?;
    let child = Command::new(installer)
        .current_dir(parent)
        .spawn()
        .with_context(|| format!("无法启动安装包 {}", installer.display()))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "mipcm_installer_{label}_{}_{}",
            std::process::id(),
            nonce
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_only_xiaomi_pc_manager_installer_executables() {
        let dir = fixture_dir("discovery");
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

        let found = find_local_installers(&dir).unwrap();

        assert_eq!(
            found,
            expected.map(|name| dir.join(name)).to_vec(),
            "安装包应按文件名稳定排序"
        );
        fs::remove_dir_all(dir).unwrap();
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
        assert!(legacy_installer(Path::new("HyperConnect_2.0.0.429.exe")));
        assert!(legacy_installer(Path::new(
            "PC_XiaomiPCManager_5.8.0.95.exe"
        )));
        assert!(!legacy_installer(Path::new(
            "PC_XiaomiPCManager_6.0.0.39.exe"
        )));
    }

    #[test]
    fn discovery_does_not_select_legacy_mode_for_unknown_or_modern_names() {
        for name in [
            "XiaomiPCManager.exe",
            "XiaomiPCManager6.0.2.47.EXE",
            "PreXiaomiPCManager_5.8.0.77_6.0.2.47.exe",
            "xiaomipcmanager-latest.exe",
        ] {
            assert!(classify_installer_filename(name).is_some(), "{name}");
            assert!(!legacy_installer(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn discovers_pc_continuity_installer_by_chinese_name() {
        let dir = fixture_dir("discovery_continuity");
        let continuity = "小米互联最新版本_1.1.2.36_d887cad6.exe";
        let manager = "AAA_XiaomiPCManager_stable_5.8.0.75.exe";
        fs::write(dir.join(continuity), b"fixture").unwrap();
        fs::write(dir.join(manager), b"fixture").unwrap();
        fs::write(dir.join("readme.txt"), b"fixture").unwrap();

        let found = find_local_installers(&dir).unwrap();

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
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn derives_safe_download_name_from_http_url() {
        assert_eq!(
            download_filename(
                "https://example.com/releases/NeR5_XiaomiPCManager_feature_5.8.0.74.exe?token=abc"
            )
            .unwrap(),
            "NeR5_XiaomiPCManager_feature_5.8.0.74.exe"
        );
        assert_eq!(
            download_filename("https://example.com/download?id=123").unwrap(),
            "XiaomiPCManagerInstaller.exe"
        );
        assert!(download_filename("ftp://example.com/setup.exe").is_err());
    }

    #[test]
    fn downloads_installer_with_windows_powershell() {
        let dir = fixture_dir("download");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload",
                )
                .unwrap();
        });
        let url = format!("http://{address}/Test_XiaomiPCManager_feature_5.8.0.74.exe");

        let downloaded = download_installer(&url, &dir).unwrap();

        server.join().unwrap();
        assert_eq!(fs::read(downloaded).unwrap(), b"payload");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn resolves_powershell_from_the_windows_system_directory() {
        let powershell = system_powershell_path().unwrap();
        assert!(powershell.is_absolute());
        assert_eq!(
            powershell.file_name().unwrap().to_string_lossy(),
            "powershell.exe"
        );
        assert!(powershell.is_file());
    }
}
