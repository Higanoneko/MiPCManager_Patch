//! 局域网互联的状态目录选择和三端入口。服务启停顺序由补丁计划决定。
use super::{PatchOp, run_patch};
use crate::{install, patches::continuity};
use anyhow::{Result, bail, ensure};
use std::path::{Path, PathBuf};

pub(super) fn continuity_root(
    explicit: Option<PathBuf>,
    manager: Option<&Path>,
    standalone: Option<&Path>,
) -> Result<PathBuf> {
    match (explicit, manager, standalone) {
        (Some(root), _, _) => {
            ensure!(root.is_dir(), "互联状态目录不存在：{}", root.display());
            Ok(root)
        }
        (None, Some(_), Some(_)) => {
            bail!("同时检测到管家和独立互联，请用 continuity apply --dir 指定安装根目录")
        }
        (None, Some(root), None) | (None, None, Some(root)) => Ok(root.to_owned()),
        _ => bail!("未找到管家或独立互联，可用 --dir 指定安装根目录"),
    }
}

fn resolve(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if explicit.is_some() {
        return continuity_root(explicit, None, None);
    }
    continuity_root(
        None,
        install::find_install_root().as_deref(),
        install::find_pc_continuity_root().as_deref(),
    )
}

pub fn continuity_status(dir: Option<PathBuf>) -> Result<Vec<String>> {
    let root = resolve(dir)?;
    let mut lines = vec![format!("互联状态目录：{}", root.display())];
    lines.extend(continuity::current_state(&root)?.lines);
    Ok(lines)
}

fn run(dir: Option<PathBuf>, action: impl Fn(&Path) -> Result<Vec<String>>) -> Result<Vec<String>> {
    let root = resolve(dir)?;
    let mut log = vec![format!("互联状态目录：{}", root.display())];
    run_patch(
        &PatchOp::new(&[], true),
        &mut log,
        || action(&root),
        Clone::clone,
    )?;
    Ok(log)
}

pub fn apply_continuity(
    dir: Option<PathBuf>,
    no_restart: bool,
    logon_guard: bool,
) -> Result<Vec<String>> {
    run(dir, |root| {
        continuity::apply(root, !no_restart, logon_guard)
    })
}

pub fn revert_continuity(dir: Option<PathBuf>, no_restart: bool) -> Result<Vec<String>> {
    run(dir, |root| continuity::revert(root, !no_restart))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuity_prefers_an_explicit_root_and_refuses_ambiguous_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = tmp.path().join("Manager");
        let standalone = tmp.path().join("PcContinuity");
        std::fs::create_dir(&manager).unwrap();
        std::fs::create_dir(&standalone).unwrap();
        assert_eq!(
            continuity_root(None, Some(&manager), None).unwrap(),
            manager
        );
        assert_eq!(
            continuity_root(None, None, Some(&standalone)).unwrap(),
            standalone
        );
        assert!(continuity_root(None, Some(&manager), Some(&standalone)).is_err());
        assert_eq!(
            continuity_root(Some(standalone.clone()), Some(&manager), Some(&standalone)).unwrap(),
            standalone
        );
        assert!(continuity_root(Some(tmp.path().join("missing")), None, None).is_err());
    }
}
