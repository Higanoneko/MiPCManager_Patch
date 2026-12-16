//! 传递完整选择。任意一项无效都会中止，避免只发出部分文件。

use anyhow::{Result, ensure};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            Common::ITEMIDLIST, IShellItemArray, SHCreateShellItemArrayFromIDLists,
            SHParseDisplayName,
        },
    },
    core::HSTRING,
};

const SEPARATOR: u16 = b'|' as u16;
const MAX_UNITS: usize = 512 * 1024;

/// 客户端只接受以竖线分隔的 UTF-16 路径，末尾不加 NUL。
pub struct Selection(Vec<u16>);

struct ItemId(*const ITEMIDLIST);
impl Drop for ItemId {
    fn drop(&mut self) {
        // SAFETY: SHParseDisplayName 为每项单独分配，失败时也由 Vec 的 Drop 回收已成功的项。
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

impl Selection {
    /// 在已初始化 COM 的线程上保留多目录、多选和文件夹的顺序。
    pub fn shell_items(&self) -> Result<IShellItemArray> {
        let mut items = Vec::new();
        for path in self.paths() {
            let name = HSTRING::from(path.as_os_str());
            let mut id = std::ptr::null_mut();
            unsafe { SHParseDisplayName(&name, None, &mut id, 0, None)? };
            ensure!(!id.is_null(), "无法创建资源管理器项目");
            items.push(ItemId(id));
        }
        // SAFETY: 创建数组期间 PIDL 均有效。Shell 复制条目后，原列表可立即释放。
        let ids: Vec<_> = items.iter().map(|item| item.0).collect();
        Ok(unsafe { SHCreateShellItemArrayFromIDLists(&ids)? })
    }

    pub fn from_paths(paths: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Self> {
        let mut units = Vec::new();
        for path in paths {
            let path = path.as_ref();
            ensure!(
                Path::new(path).is_absolute(),
                "需要本地文件或文件夹的完整路径"
            );
            if !units.is_empty() {
                units.push(SEPARATOR);
            }
            for unit in path.encode_wide() {
                ensure!(!matches!(unit, 0 | SEPARATOR), "文件路径包含无效字符");
                ensure!(units.len() < MAX_UNITS, "所选文件过多，请分批发送");
                units.push(unit);
            }
        }
        ensure!(!units.is_empty(), "没有选择文件");
        Ok(Self(units))
    }

    pub fn units(&self) -> &[u16] {
        &self.0
    }

    pub fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.0
            .split(|unit| *unit == SEPARATOR)
            .map(|p| PathBuf::from(OsString::from_wide(p)))
    }

    /// 私有管道先传 UTF-16 单元数。遇到短写或中途断开时接收方拒绝整个请求。
    pub fn write_to(&self, mut pipe: impl Write) -> Result<()> {
        pipe.write_all(&(self.0.len() as u32).to_le_bytes())?;
        let bytes: Vec<_> = self.0.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        pipe.write_all(&bytes)?;
        Ok(())
    }

    pub fn read_from(mut pipe: impl Read) -> Result<Self> {
        let mut header = [0; 4];
        pipe.read_exact(&mut header)?;
        let len = u32::from_le_bytes(header) as usize;
        ensure!((1..=MAX_UNITS).contains(&len), "无效的文件列表长度");
        let mut bytes = vec![0; len * 2];
        pipe.read_exact(&mut bytes)?;
        ensure!(pipe.read(&mut [0])? == 0, "文件列表长度不符");
        let list = Self(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect(),
        );
        ensure!(
            !list.0.contains(&0) && list.paths().all(|p| p.is_absolute()),
            "文件列表含无效路径"
        );
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    #[test]
    fn paths_survive_pipe_without_shell_interpretation_or_nul() {
        let paths = [
            r"C:\中文 & (作品)\a'$.png",
            r"\\server\共享\文件夹",
            r"D:\🎶.flac",
        ];
        let list = Selection::from_paths(paths).unwrap();
        let mut pipe = Vec::new();
        list.write_to(&mut pipe).unwrap();
        let wire = Selection::read_from(&pipe[..]).unwrap();
        assert_eq!(
            wire.units(),
            paths.join("|").encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(wire.paths().collect::<Vec<_>>(), paths.map(PathBuf::from));
        let unusual = OsString::from_wide(&[67, 58, 92, 0xd800]);
        assert_eq!(
            Selection::from_paths([&unusual]).unwrap().paths().next(),
            Some(unusual.into())
        );
    }

    #[test]
    fn invalid_or_incomplete_selection_never_sends_a_subset() {
        assert!(Selection::from_paths(Vec::<String>::new()).is_err());
        for invalid in ["", "relative", r"C:local", "C:\\a\0", r"C:\a|D:\b"] {
            assert!(
                Selection::from_paths([r"C:\valid", invalid]).is_err(),
                "{invalid}"
            );
        }
        let list = Selection::from_paths([r"C:\a", r"C:\ab"]).unwrap();
        let mut pipe = Vec::new();
        list.write_to(&mut pipe).unwrap();
        for len in 0..pipe.len() {
            assert!(Selection::read_from(&pipe[..len]).is_err());
        }
        pipe.push(0);
        assert!(Selection::read_from(&pipe[..]).is_err());
        assert!(Selection::read_from(&u32::MAX.to_le_bytes()[..]).is_err());
    }
}
