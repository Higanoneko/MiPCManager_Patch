//! 文件名仅用于发现候选。手选路径和下载结果只校验文件类型，不决定安装是否成功。
use super::{diagnostics, pc_manager_installer, xiaoai_installer};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallerFamily {
    Manager,
    Xiaoai,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallerCandidate {
    pub family: InstallerFamily,
    pub path: PathBuf,
}

impl InstallerFamily {
    pub fn find_in(self, dir: &Path) -> Result<Vec<PathBuf>> {
        Ok(discover_installers(dir)?
            .into_iter()
            .filter(|entry| entry.family == self)
            .map(|entry| entry.path)
            .collect())
    }

    pub(crate) fn matches(self, name: &str) -> bool {
        match self {
            Self::Manager => pc_manager_installer::classify_installer_filename(name).is_some(),
            Self::Xiaoai => xiaoai_installer::is_installer_filename(name),
        }
    }
}

pub fn discover_installers(dir: &Path) -> Result<Vec<InstallerCandidate>> {
    diagnostics::record(
        "discovery.started",
        json!({"directory": dir.to_string_lossy()}),
    );
    diagnostics::measure("discovery.finished", || {
        discover_in(dir, &std::env::current_exe()?.canonicalize()?)
    })
}

fn discover_in(dir: &Path, current: &Path) -> Result<Vec<InstallerCandidate>> {
    let mut result = Vec::new();
    let mut executables = Vec::new();
    let mut count = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("无法读取目录 {}", dir.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let filename = entry.file_name();
        let name = filename.to_string_lossy();
        if !entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            continue;
        }
        let mut matches = Vec::new();
        for family in [InstallerFamily::Manager, InstallerFamily::Xiaoai] {
            if family.matches(&name) && entry.path().canonicalize()? != current {
                matches.push(family);
                result.push(InstallerCandidate {
                    family,
                    path: entry.path(),
                });
            }
        }
        count += 1;
        if executables.len() < 128 || !matches.is_empty() {
            executables.push(json!({
                "name": name, "matches": matches,
                "product": pc_manager_installer::classify_installer_filename(&name),
            }));
        }
    }
    diagnostics::record(
        "discovery.completed",
        json!({
            "directory": dir.to_string_lossy(), "matched": result.len(),
            "exe_count": count, "omitted": count - executables.len(), "executables": executables,
        }),
    );
    result.sort_by_cached_key(|item| {
        let name = item.path.file_name().unwrap_or_default();
        (name.to_string_lossy().to_ascii_lowercase(), name.to_owned())
    });
    Ok(result)
}

pub(crate) fn validated_executable(path: &Path) -> Result<PathBuf> {
    let file = path
        .canonicalize()
        .with_context(|| format!("无法解析安装包路径 {}", path.display()))?;
    ensure!(
        file.is_file()
            && file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "请选择有效的 .exe 安装包：{}",
        path.display()
    );
    ensure!(
        file != std::env::current_exe()?.canonicalize()?,
        "不能以工具自身作为安装包"
    );
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_patcher_and_matching_parent_folder_are_not_candidates() {
        let tmp = tempfile::Builder::new()
            .prefix("XiaoaiAgent")
            .tempdir()
            .unwrap();
        let current = tmp.path().join("XiaomiPCManagerPatch.exe");
        fs::write(&current, b"patcher").unwrap();
        fs::write(tmp.path().join("setup.exe"), b"other").unwrap();
        assert!(
            discover_in(tmp.path(), &current.canonicalize().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(validated_executable(&std::env::current_exe().unwrap()).is_err());
    }
}
