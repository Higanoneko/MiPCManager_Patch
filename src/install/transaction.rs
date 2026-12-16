//! 补丁的文件事务。规划阶段只读，持久备份记录首次原件，撤回则使用本次操作前的快照。
//! 原子性以单个文件为单位。进程崩溃后仍需结合状态检查和 .orig.bak 恢复。

use super::{backup_path, ensure_backup, write_file_atomic};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct FileChange {
    path: PathBuf,
    before: Vec<u8>,
    backup: Option<Vec<u8>>,
    pub after: Vec<u8>,
}

impl FileChange {
    pub fn read(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path)
            .with_context(|| format!("目标文件不存在或无法读取：{}", path.display()))?;
        ensure!(meta.is_file(), "目标不是常规文件：{}", path.display());
        let before = read(path)?;
        let bak = backup_path(path);
        let backup = if bak.try_exists()? {
            ensure!(
                fs::symlink_metadata(&bak)?.is_file(),
                "备份路径不是文件：{}",
                bak.display()
            );
            Some(read(&bak)?)
        } else {
            None
        };
        Ok(Self {
            path: path.into(),
            after: before.clone(),
            before,
            backup,
        })
    }

    pub fn backup(&self) -> Option<&[u8]> {
        self.backup.as_deref()
    }

    pub fn original(&self) -> Result<&[u8]> {
        self.backup()
            .with_context(|| format!("缺少备份文件 {}", backup_path(&self.path).display()))
    }

    /// 只接受原件或从该原件确定性生成的版本，不能拿旧版本备份还原已升级的程序。
    pub fn validate_backup<T>(&self, patch: impl FnOnce(&mut Vec<u8>) -> Result<T>) -> Result<()> {
        if let Some(original) = self.backup()
            && original != self.before
        {
            let mut expected = original.to_vec();
            patch(&mut expected).context("备份无法识别")?;
            ensure!(
                expected == self.before,
                "{} 已被外部修改或升级，备份与当前文件不匹配",
                self.path.display()
            );
        }
        Ok(())
    }

    pub fn restore(&mut self) -> Result<()> {
        self.after = self.original()?.to_vec();
        Ok(())
    }

    fn changed(&self) -> bool {
        self.before != self.after
    }

    fn check(&self, expected: &[u8]) -> Result<()> {
        ensure!(
            read(&self.path)? == expected,
            "文件已被外部修改：{}",
            self.path.display()
        );
        Ok(())
    }

    fn prepare(&self, create_backup: bool) -> Result<()> {
        self.check(&self.before)?;
        let path = if self.backup.is_some() {
            // 原始备份在预检之后消失时，禁止拿当前已打补丁的文件补建备份。
            backup_path(&self.path)
        } else if create_backup {
            ensure_backup(&self.path)?
        } else {
            ensure!(
                !backup_path(&self.path).try_exists()?,
                "预检后出现新备份，已停止操作：{}",
                self.path.display()
            );
            return Ok(());
        };
        ensure!(
            read(&path)? == self.backup().unwrap_or(&self.before),
            "备份已改变，已停止写入：{}",
            path.display()
        );
        Ok(())
    }

    fn rollback(&self) -> Result<()> {
        // 避免在其他程序也改写文件时回滚覆盖用户数据。
        self.check(&self.after)?;
        write_file_atomic(&self.path, &self.before)?;
        self.check(&self.before)
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("读取失败：{}", path.display()))
}

pub(crate) struct FilePlan<T> {
    changes: Vec<FileChange>,
    backup_unchanged: bool,
    pub outcome: T,
}

impl<T> FilePlan<T> {
    pub fn new(changes: impl Into<Vec<FileChange>>, outcome: T) -> Self {
        Self {
            changes: changes.into(),
            backup_unchanged: false,
            outcome,
        }
    }

    /// 目标文件在出厂时就可能处于所选模式；仍需保存基线，便于撤销附带的配置。
    pub fn backup_unchanged(mut self) -> Self {
        self.backup_unchanged = true;
        self
    }

    pub fn changed(&self) -> bool {
        self.changes.iter().any(FileChange::changed)
    }

    pub fn commit(self) -> Result<T> {
        self.commit_with(|| Ok(()))?;
        Ok(self.outcome)
    }

    /// 在文件校验后执行注册表等最后步骤。调用方负责最后步骤自身的回滚。
    pub fn commit_with<R>(&self, finish: impl FnOnce() -> Result<R>) -> Result<R> {
        // 有文件变化时成组备份。只改配置时也核对原件，避免接受预检后被替换的备份。
        let create_backup = self.changed() || self.backup_unchanged;
        for change in &self.changes {
            change.prepare(create_backup)?;
        }

        let mut written = Vec::new();
        let result = (|| {
            for change in self.changes.iter().filter(|c| c.changed()) {
                change.check(&change.before)?;
                write_file_atomic(&change.path, &change.after)?;
                written.push(change);
                change.check(&change.after)?;
            }
            finish()
        })();

        result.map_err(|mut error| {
            for change in written.into_iter().rev() {
                if let Err(cause) = change.rollback() {
                    error = error.context(format!(
                        "回滚 {} 失败，已保留原始备份：{cause:#}",
                        change.path.display()
                    ));
                }
            }
            error
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &Path) -> FileChange {
        fs::write(path, b"before").unwrap();
        let mut edit = FileChange::read(path).unwrap();
        edit.after = b"after".to_vec();
        edit
    }

    #[test]
    fn configuration_failure_restores_this_run_not_the_first_backup() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(backup_path(&a), b"factory").unwrap();
        let plan = FilePlan::new([change(&a), change(&b)], ());
        let err = plan
            .commit_with(|| -> Result<()> {
                assert_eq!(read(&a)?, b"after");
                assert_eq!(read(&b)?, b"after");
                anyhow::bail!("配置写入失败")
            })
            .unwrap_err();
        assert!(err.to_string().contains("配置写入失败"));
        assert_eq!(read(&a).unwrap(), b"before");
        assert_eq!(read(&b).unwrap(), b"before");
        assert_eq!(read(&backup_path(&a)).unwrap(), b"factory");
        assert_eq!(read(&backup_path(&b)).unwrap(), b"before");
    }

    #[test]
    fn stale_plan_cannot_overwrite_updated_file_or_backup() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let plan = FilePlan::new([change(&a)], ());
        fs::write(&a, b"upgrade").unwrap();
        assert!(plan.commit().is_err());
        assert_eq!(read(&a).unwrap(), b"upgrade");
        assert!(!backup_path(&a).exists());
        let plan = FilePlan::new([change(&a)], ());
        fs::write(backup_path(&a), b"another").unwrap();
        assert!(plan.commit().is_err());
        assert_eq!(read(&a).unwrap(), b"before");
        assert_eq!(read(&backup_path(&a)).unwrap(), b"another");
    }

    #[cfg(windows)]
    #[test]
    fn second_file_locked_rolls_back_first_and_can_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        let plan = FilePlan::new([change(&a), change(&b)], ());
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&b)
            .unwrap();
        assert!(plan.commit_with(|| Ok(())).is_err());
        assert_eq!(read(&a).unwrap(), b"before");
        assert_eq!(read(&b).unwrap(), b"before");
        drop(lock);
        plan.commit().unwrap();
        assert_eq!(read(&a).unwrap(), b"after");
        assert_eq!(read(&b).unwrap(), b"after");
    }
}
