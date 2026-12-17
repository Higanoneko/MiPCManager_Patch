//! 新版只携带完整的签名包。旧开发注册的文件仅用于核对回执和还原。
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
    pub msix: &'static [u8],
    pub der: &'static [u8],
    pub pair: &'static str,
    pub expires: &'static str,
    pub self_signed: bool,
}

impl Payload {
    /// 避免把传输或存储中损坏的内嵌数据用于证书导入或部署。最终签名由 Windows 验证。
    pub fn verify(&self) -> Result<()> {
        let digest = Sha256::new()
            .chain_update(self.der)
            .chain_update(self.msix)
            .finalize();
        ensure!(
            format!("{digest:X}") == self.pair,
            "内嵌证书或扩展包已损坏，请重新下载完整工具"
        );
        Ok(())
    }
}

#[cfg(midrop_signed)]
pub(super) const EMBEDDED: Option<Payload> = Some(Payload {
    msix: include_bytes!(concat!(env!("OUT_DIR"), "/MiDropExt.msix")),
    der: include_bytes!(concat!(env!("OUT_DIR"), "/MiDropExt.cer")),
    pair: env!("MIPCM_MIDROP_PAIR"),
    expires: env!("MIPCM_MIDROP_EXPIRES"),
    self_signed: cfg!(midrop_self_signed),
});

#[cfg(not(midrop_signed))]
pub(super) const EMBEDDED: Option<Payload> = None;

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

pub(super) fn pending(root: &Path) -> Result<bool> {
    if !root.try_exists()? {
        return Ok(false);
    }
    regular(root, true)?;
    Ok(root.join(RECEIPT).try_exists()?)
}

/// 对照安装时记录的摘要，允许用户升级补丁工具后清理前一版。不接受外部文件名。
fn checked_files(root: &Path) -> Result<Vec<PathBuf>> {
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
        if !path.try_exists()? {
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
    Ok(files)
}

pub(super) fn clean(root: &Path) -> Result<bool> {
    if !pending(root)? {
        return Ok(false);
    }
    let files = checked_files(root)?;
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
