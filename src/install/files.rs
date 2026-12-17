//! 同目录临时文件刷盘后再发布。备份只允许首次创建，绝不覆盖其他操作留下的原件。

use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub fn backup_path(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".orig.bak");
    path.into()
}

pub fn ensure_backup(file: &Path) -> Result<PathBuf> {
    let backup = backup_path(file);
    if !backup.try_exists()? {
        let bytes = fs::read(file).with_context(|| format!("无法读取原件 {}", file.display()))?;
        publish(&backup, &bytes, false)
            .with_context(|| format!("备份失败 {} -> {}", file.display(), backup.display()))?;
    }
    ensure!(
        fs::symlink_metadata(&backup)?.is_file(),
        "备份路径不是文件：{}",
        backup.display()
    );
    Ok(backup)
}

pub fn restore_backup(file: &Path) -> Result<()> {
    let backup = backup_path(file);
    let bytes = fs::read(&backup)
        .with_context(|| format!("未找到或无法读取备份文件 {}", backup.display()))?;
    write_file_atomic(file, &bytes)
}

pub fn write_file_atomic(file: &Path, data: &[u8]) -> Result<()> {
    publish(file, data, true)
}

pub(super) fn write_new(file: &Path, data: &[u8]) -> Result<()> {
    publish(file, data, false)
}

fn publish(dst: &Path, data: &[u8], replace: bool) -> Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut name = dst.as_os_str().to_owned();
    name.push(format!(
        ".{}.{}.patch.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = PathBuf::from(name);
    let mut file = fs::File::create_new(&temp)
        .with_context(|| format!("无法创建临时文件 {}", temp.display()))?;
    let result = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);

    // Windows 的 std::fs::rename 已支持覆盖目标，无需先删除原文件。
    let result = result.and_then(|()| {
        if replace {
            fs::rename(&temp, dst)
        } else {
            publish_new(&temp, dst)
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.with_context(|| format!("无法原子写入 {}", dst.display()))
}

#[cfg(windows)]
fn publish_new(temp: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (src, dst) = (wide(temp), wide(dst));
    // SAFETY: 两个路径均以 NUL 结尾并存活至调用结束，不指定 REPLACE_EXISTING。
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_new(temp: &Path, dst: &Path) -> std::io::Result<()> {
    fs::hard_link(temp, dst)?;
    fs::remove_file(temp)
}
