//! 完整版管家的版本选择。卸载项仅用于定位路径，绝不执行它的命令行。

use super::{latest_version_dir, version_of_dir};
use crate::infra::registry;
use anyhow::Result;
use std::path::{Path, PathBuf};

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\XiaomiPCManager";

pub fn is_manager_60(dir: &Path) -> bool {
    version_of_dir(dir).is_some_and(|v| v.starts_with(&[6, 0]))
}

fn from_uninstaller(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let command = if let Some(rest) = value.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        let end = value.to_ascii_lowercase().find("uninstall.exe")? + "uninstall.exe".len();
        if !value[end..].is_empty() && !value[end..].starts_with(char::is_whitespace) {
            return None;
        }
        &value[..end]
    };
    let path = Path::new(command);
    let version = path.parent()?;
    if !path.is_absolute()
        || !path
            .file_name()?
            .to_str()?
            .eq_ignore_ascii_case("uninstall.exe")
        || !is_manager_60(version)
        || !version.join("XiaomiPCManager.dll").is_file()
    {
        return None;
    }
    Some(version.to_owned())
}

pub(super) fn registered_version() -> Option<PathBuf> {
    from_uninstaller(&registry::machine_string(UNINSTALL_KEY, "UninstallString").ok()??)
}

pub fn manager_version_dir(root: &Path) -> Result<PathBuf> {
    if let Some(version) = registered_version().filter(|v| v.parent() == Some(root)) {
        return Ok(version);
    }
    latest_version_dir(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_quotes_arguments_and_stale_uninstall_entries() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join("Mi Tools").join("6.0.2.30");
        std::fs::create_dir_all(&version).unwrap();
        let exe = version.join("Uninstall.exe");
        let quoted = format!(r#""{}" /s"#, exe.display());
        assert!(from_uninstaller(&quoted).is_none());
        std::fs::write(version.join("XiaomiPCManager.dll"), b"fixture").unwrap();
        assert_eq!(from_uninstaller(&quoted).unwrap(), version);
        assert_eq!(
            from_uninstaller(&format!("{} /S", exe.display())).unwrap(),
            version
        );
        assert!(from_uninstaller(&format!("{}.old", exe.display())).is_none());
        assert!(from_uninstaller(r"6.0.0.39\uninstall.exe").is_none());
    }
}
