//! 6.0 手机盘（电脑访问手机）的运行时机型守卫。
//!
//! `MiSmartShareDLL.dll` 的 `DistFileBusinessMgr::Init` 在检查机型白名单后，用一条
//! 条件跳转决定是否进入支持路径。这里只把该跳转改成无条件跳转，不改机型、名单或驱动。
//! 定位以日志字符串为锚点，必须唯一命中预期指令形态，否则一律放弃。

use crate::{
    infra::{bytes, pe::PeImage},
    install::{FileChange, FilePlan, FileSnapshot},
    patches::{PatchOutcome, PatchState},
};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

pub const TARGET_DLL: &str = "MiSmartShareDLL.dll";
pub const FEATURE_KEY: &str = "PhoneDrive";

const ANCHOR: &[u8] = b"[dist_file] current device unsupport distfile";
const SEARCH_WINDOW: usize = 512;
const GUARD_LEN: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: PatchState,
    pub note: Option<String>,
}

/// 只有明确不兼容的可选组件允许全选时跳过。文件或备份错误必须向上传递。
pub(crate) enum Preparation {
    Change(FileChange),
    Unchanged,
    Incompatible(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Site {
    offset: usize,
    original: [u8; GUARD_LEN],
    patched: [u8; GUARD_LEN],
    applied: bool,
}

fn read_i32(bytes: &[u8]) -> i64 {
    i32::from_le_bytes(bytes.try_into().expect("四字节位移")) as i64
}

fn guard_site(
    data: &[u8],
    pe: &PeImage<&[u8]>,
    text_offset: usize,
    q_rva: i64,
    target_rva: i64,
    applied: bool,
) -> Option<Site> {
    let target = u32::try_from(target_rva).ok()?;
    let target_offset = pe.rva_to_offset(target)?;
    if target_offset < 5 || data.get(target_offset - 5) != Some(&0xe9) {
        return None;
    }

    let (original, patched) = if applied {
        let mut original = [0u8; GUARD_LEN];
        original[0] = 0x0f;
        original[1] = 0x85;
        let disp = i32::try_from(target_rva - (q_rva + 6)).ok()?;
        original[2..].copy_from_slice(&disp.to_le_bytes());
        let patched = data
            .get(text_offset..text_offset + GUARD_LEN)?
            .try_into()
            .ok()?;
        (original, patched)
    } else {
        let original = data
            .get(text_offset..text_offset + GUARD_LEN)?
            .try_into()
            .ok()?;
        let mut patched = [0u8; GUARD_LEN];
        patched[0] = 0xe9;
        let disp = i32::try_from(target_rva - (q_rva + 5)).ok()?;
        patched[1..5].copy_from_slice(&disp.to_le_bytes());
        patched[5] = 0x90;
        (original, patched)
    };
    Some(Site {
        offset: text_offset,
        original,
        patched,
        applied,
    })
}

fn analyze(data: &[u8]) -> Result<Site> {
    let pe = PeImage::parse_ref(data).context("无法解析 MiSmartShareDLL.dll")?;
    let sections = pe.sections();
    let text_index = (0..sections.len())
        .find(|&i| pe.section_name(i) == Some(".text"))
        .context("DLL 中没有 .text 节")?;
    let text = sections[text_index];
    let text_offset = text.raw_pointer as usize;
    let text_size = text.raw_size as usize;
    ensure!(text_size >= 16, ".text 节过小");
    let code = data
        .get(text_offset..text_offset.checked_add(text_size).context(".text 节越界")?)
        .context(".text 节超出文件范围")?;

    let anchor_rvas: Vec<u32> = bytes::offsets(data, ANCHOR)
        .filter_map(|offset| pe.offset_to_rva(offset))
        .collect();
    ensure!(
        !anchor_rvas.is_empty(),
        "未找到手机盘机型日志字符串（可能版本差异过大）"
    );

    let text_base = text.virtual_address as i64;
    let mut xrefs = Vec::new();
    for p in 0..=code.len() - 7 {
        if !matches!(code[p], 0x48..=0x4d)
            || code[p + 1] != 0x8d
            || !matches!(
                code[p + 2],
                0x05 | 0x0d | 0x15 | 0x1d | 0x25 | 0x2d | 0x35 | 0x3d
            )
        {
            continue;
        }
        let target = text_base + p as i64 + 7 + read_i32(&code[p + 3..p + 7]);
        if anchor_rvas.iter().any(|&rva| i64::from(rva) == target) {
            xrefs.push(p);
        }
    }
    ensure!(
        xrefs.len() == 1,
        "日志字符串的引用数={}（期望 1），版本结构变化，放弃",
        xrefs.len()
    );

    let xref_offset = xrefs[0];
    let xref_rva = text_base + xref_offset as i64;
    let mut original = Vec::new();
    let mut patched = Vec::new();
    for q in xref_offset.saturating_sub(SEARCH_WINDOW)..xref_offset {
        if q + GUARD_LEN > code.len() {
            continue;
        }
        let q_rva = text_base + q as i64;
        if code[q] == 0x0f && code[q + 1] == 0x85 {
            let target_rva = q_rva + 6 + read_i32(&code[q + 2..q + 6]);
            if target_rva > xref_rva
                && let Some(site) = guard_site(data, &pe, text_offset + q, q_rva, target_rva, false)
            {
                original.push(site);
            }
        } else if code[q] == 0xe9 && code[q + 5] == 0x90 {
            let target_rva = q_rva + 5 + read_i32(&code[q + 1..q + 5]);
            if target_rva > xref_rva
                && let Some(site) = guard_site(data, &pe, text_offset + q, q_rva, target_rva, true)
            {
                patched.push(site);
            }
        }
    }
    ensure!(
        original.len() + patched.len() == 1,
        "手机盘机型守卫候选不唯一（未处理 {}，已处理 {}），版本结构变化，放弃",
        original.len(),
        patched.len()
    );
    Ok(original.pop().or_else(|| patched.pop()).expect("唯一候选"))
}

pub fn current_state(path: &Path) -> Result<Status> {
    let snapshot = FileSnapshot::read(path)?;
    let (state, note) = match analyze(snapshot.bytes()) {
        Err(error) => (PatchState::Incompatible, Some(format!("{error:#}"))),
        Ok(site) => match check_backup(&snapshot, &site) {
            Err(error) => {
                let state = if snapshot.backup().is_none() {
                    PatchState::NeedsRecovery
                } else {
                    PatchState::External
                };
                (state, Some(format!("{error:#}")))
            }
            Ok(()) if site.applied => (PatchState::Applied, None),
            Ok(()) => (PatchState::Original, None),
        },
    };
    Ok(Status { state, note })
}

/// 备份必须能解释整个当前文件，不能拿另一版 DLL 覆盖更新后的程序。
fn check_backup(snapshot: &FileSnapshot, site: &Site) -> Result<()> {
    if !site.applied {
        ensure!(
            !snapshot.has_distinct_backup(),
            "手机盘组件与原始备份不匹配"
        );
        return Ok(());
    }
    let current = snapshot.bytes();
    let original = snapshot.original()?;
    let range = site.offset..site.offset + site.original.len();
    ensure!(
        original.get(range.clone()) == Some(&site.original[..])
            && original[..range.start] == current[..range.start]
            && original[range.end..] == current[range.end..],
        "手机盘组件已被外部修改或升级，备份与当前文件不匹配"
    );
    Ok(())
}

fn edit_bytes(data: &mut [u8], site: &Site, apply: bool) {
    let bytes = if apply { &site.patched } else { &site.original };
    data[site.offset..site.offset + GUARD_LEN].copy_from_slice(bytes);
}

pub(crate) fn prepare_selected(path: &Path, apply: bool) -> Result<Preparation> {
    let snapshot = FileSnapshot::read(path)?;
    let site = match analyze(snapshot.bytes()) {
        Ok(site) => site,
        Err(error) => return Ok(Preparation::Incompatible(format!("{error:#}"))),
    };
    check_backup(&snapshot, &site)?;
    if site.applied == apply {
        return Ok(Preparation::Unchanged);
    }
    if !apply {
        return Ok(Preparation::Change(snapshot.restore()?));
    }

    let mut change = snapshot.edit();
    edit_bytes(&mut change.after, &site, apply);
    let verified = analyze(&change.after).context("手机盘功能补丁写入后无法复核")?;
    ensure!(
        verified.applied == apply && verified.offset == site.offset,
        "手机盘功能补丁写入后状态不一致，已中止"
    );
    Ok(Preparation::Change(change))
}

fn update(path: &Path, apply: bool) -> Result<PatchOutcome> {
    match prepare_selected(path, apply)? {
        Preparation::Change(change) => FilePlan::new([change], PatchOutcome::Patched).commit(),
        Preparation::Unchanged => Ok(PatchOutcome::AlreadyPatched),
        Preparation::Incompatible(reason) => bail!("手机盘组件不兼容：{reason}"),
    }
}

pub fn apply(path: &Path) -> Result<PatchOutcome> {
    update(path, true)
}

pub fn revert(path: &Path) -> Result<()> {
    update(path, false).map(|_| ())
}

#[cfg(test)]
mod tests;
