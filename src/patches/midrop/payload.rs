//! 已签名的 MSIX 只需临时落盘。开发注册在独立的用户目录中保留文件，
//! 还原只清理回执中记录且内容未改变的六个文件，不递归清理目录。
use super::Distribution;
use crate::install::write_file_atomic;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(super) const MANIFEST: &str = "AppxManifest.xml";
const RECEIPT: &str = "MiPCM.sha256";
const NAMES: [&str; 6] = [
    MANIFEST,
    "mipcm_midrop.dll",
    "MiDropShare.exe",
    "MiDrop.ico",
    "Logo.png",
    "NOTICE.txt",
];

#[derive(Clone, Copy)]
pub(super) struct Payload {
    pub mode: Distribution,
    pub data: &'static [&'static [u8]],
}

#[cfg(midrop_layout)]
pub(super) const EMBEDDED: Payload = Payload {
    mode: Distribution::Development,
    data: &[
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/AppxManifest.xml")),
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/mipcm_midrop.dll")),
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/MiDropShare.exe")),
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/MiDrop.ico")),
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/Logo.png")),
        include_bytes!(concat!(env!("MIPCM_MIDROP_INPUT"), "/NOTICE.txt")),
    ],
};

#[cfg(midrop_signed)]
pub(super) const EMBEDDED: Payload = Payload {
    mode: Distribution::Signed,
    data: &[include_bytes!(env!("MIPCM_MIDROP_INPUT"))],
};

#[cfg(not(any(midrop_layout, midrop_signed)))]
pub(super) const EMBEDDED: Payload = Payload {
    mode: Distribution::Missing,
    data: &[],
};

fn regular(path: &Path, directory: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "MiDropExt 路径类型异常，已保留 {}",
        path.display()
    );
    Ok(())
}

fn receipt(bytes: &[&[u8]]) -> String {
    bytes
        .iter()
        .map(|data| format!("{:x}\n", Sha256::digest(data)))
        .collect()
}

pub(super) fn pending(root: &Path) -> Result<bool> {
    if !root.try_exists()? {
        return Ok(false);
    }
    regular(root, true)?;
    Ok(root.join(RECEIPT).try_exists()?)
}

/// 对照安装时记录的摘要，允许用户升级补丁工具后清理前一版。不接受外部文件名。
fn check(root: &Path, allow_missing: bool) -> Result<(String, Vec<PathBuf>)> {
    regular(root, true)?;
    let record = root.join(RECEIPT);
    regular(&record, false)?;
    let expected = fs::read_to_string(&record)?;
    ensure!(
        expected.lines().count() == NAMES.len(),
        "MiDropExt 回执格式错误"
    );
    let mut files = Vec::new();
    for (name, hash) in NAMES.iter().zip(expected.lines()) {
        let path = root.join(name);
        if allow_missing && !path.try_exists()? {
            continue;
        }
        regular(&path, false)?;
        ensure!(
            format!("{:x}", Sha256::digest(fs::read(&path)?)) == hash,
            "扩展文件已被其他程序修改，保留 {}",
            path.display()
        );
        files.push(path);
    }
    Ok((expected, files))
}

pub(super) fn matches(root: &Path, payload: Payload) -> Result<bool> {
    let (hashes, _) = check(root, false)?;
    Ok(hashes == receipt(payload.data))
}

pub(super) fn stage(root: &Path, payload: Payload) -> Result<bool> {
    ensure!(
        payload.mode == Distribution::Development && payload.data.len() == NAMES.len(),
        "缺少完整的 MiDropExt 文件"
    );
    if root.try_exists()? {
        ensure!(
            matches(root, payload)?,
            "已有其他版本的开发文件，请先还原 MiDropExt"
        );
        return Ok(false);
    }
    let parent = root.parent().context("缺少用户目录")?;
    let tmp = tempfile::Builder::new()
        .prefix("MiPCM-MiDrop-")
        .tempdir_in(parent)?;
    for (name, bytes) in NAMES.iter().zip(payload.data) {
        write_file_atomic(&tmp.path().join(name), bytes)?;
    }
    write_file_atomic(&tmp.path().join(RECEIPT), receipt(payload.data).as_bytes())?;
    ensure!(matches(tmp.path(), payload)?, "MiDropExt 写入回读校验失败");
    fs::rename(tmp.path(), root).context("无法发布 MiDropExt 开发目录")?;
    Ok(true)
}

pub(super) fn clean(root: &Path) -> Result<bool> {
    if !pending(root)? {
        return Ok(false);
    }
    let (_, files) = check(root, true)?;
    for path in files {
        fs::remove_file(&path)
            .with_context(|| format!("请关闭相关窗口再执行还原，以清理 {}", path.display()))?;
    }
    fs::remove_file(root.join(RECEIPT))?;
    if fs::read_dir(root)?.next().is_none() {
        fs::remove_dir(root)?;
    }
    Ok(true)
}
