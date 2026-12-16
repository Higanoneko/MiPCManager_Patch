//! 快捷键设置页鼠标按键支持。
//!
//! 小米电脑管家的 Web 设置页已经能把中键、右键编码为
//! `MMouseButtonDown` / `RMouseButtonDown`，但没有捕获浏览器侧键；
//! `MiScreenShare.exe` 则已经原生识别 `XMouseButtonDown` 与
//! `XMouseButtonDown2`。本补丁补齐设置页的侧键映射，并允许“打开搜索”
//! 使用原本被界面禁用的中键和右键。

#[cfg(test)]
use crate::install;
use crate::{
    infra,
    install::{FileChange, FilePlan},
};
use anyhow::{Context, Result, bail};
use std::path::Path;

/// 相对于小米电脑管家版本目录或组件目录的目标文件。
pub const TARGET_RELATIVE_PATH: &str = "dist/static/js/main.js";

const MOUSE_HANDLER_PREFIX: &[u8] = b"onMouseDown:e=>{1!==e.button||";
const MOUSE_MID_SEP: &[u8] = b"||(e.preventDefault(),";
const MOUSE_MMB_TO_RMB: &[u8] = b"(\"MMouseButtonDown\")),2!==e.button||";
const MOUSE_RMB_TAIL: &[u8] = b"(\"RMouseButtonDown\"))";

const ORIGINAL_SEARCH_FLAGS: &[u8] = b"allowThree:!0,disableRightKey:!0,disableMiddleKey:!0";
const PATCHED_SEARCH_FLAGS: &[u8] = b"allowThree:!0,disableRightKey:!1,disableMiddleKey:!1";

pub use super::PatchOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchState {
    Original,
    Patched,
    Partial,
    Unknown,
}

impl PatchState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "未应用",
            Self::Patched => "已启用鼠标按键",
            Self::Partial => "部分补丁（建议还原后重试）",
            Self::Unknown => "无法识别当前版本",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MouseHandlerMatch {
    /// 末尾 `}` 的偏移量（原始形态为 `}` 本身；已补丁形态为追加映射的终止 `}` 位置）。
    close_brace_pos: usize,
    /// 使用本版本的回调标识符生成侧键映射。
    mapping: String,
    is_patched: bool,
}

fn is_js_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_js_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn read_js_ident(slice: &[u8]) -> Option<(&[u8], usize)> {
    let first = *slice.first()?;
    if !is_js_ident_start(first) {
        return None;
    }
    let mut len = 1;
    while len < slice.len() && len < 32 && is_js_ident_continue(slice[len]) {
        len += 1;
    }
    Some((&slice[..len], len))
}

fn parse_mouse_handler_at(data: &[u8], start: usize) -> Option<MouseHandlerMatch> {
    let mut cur = start;
    if !data.get(cur..)?.starts_with(MOUSE_HANDLER_PREFIX) {
        return None;
    }
    cur += MOUSE_HANDLER_PREFIX.len();

    let (_, id1_len) = read_js_ident(data.get(cur..)?)?;
    cur += id1_len;

    if !data.get(cur..)?.starts_with(MOUSE_MID_SEP) {
        return None;
    }
    cur += MOUSE_MID_SEP.len();

    let (fn1, fn1_len) = read_js_ident(data.get(cur..)?)?;
    cur += fn1_len;

    if !data.get(cur..)?.starts_with(MOUSE_MMB_TO_RMB) {
        return None;
    }
    cur += MOUSE_MMB_TO_RMB.len();

    let (_, id2_len) = read_js_ident(data.get(cur..)?)?;
    cur += id2_len;

    if !data.get(cur..)?.starts_with(MOUSE_MID_SEP) {
        return None;
    }
    cur += MOUSE_MID_SEP.len();

    let (fn2, fn2_len) = read_js_ident(data.get(cur..)?)?;
    if fn1 != fn2 {
        return None;
    }
    cur += fn2_len;

    if !data.get(cur..)?.starts_with(MOUSE_RMB_TAIL) {
        return None;
    }
    cur += MOUSE_RMB_TAIL.len();

    let tail = data.get(cur..)?;
    let callback = std::str::from_utf8(fn1).ok()?;
    let mapping = format!(
        ",3!==e.button||(e.preventDefault(),{callback}(\"XMouseButtonDown\")),4!==e.button||(e.preventDefault(),{callback}(\"XMouseButtonDown2\"))"
    );
    if tail.starts_with(b"}") {
        return Some(MouseHandlerMatch {
            close_brace_pos: cur,
            mapping,
            is_patched: false,
        });
    }
    if tail.starts_with(mapping.as_bytes()) && tail.get(mapping.len()) == Some(&b'}') {
        return Some(MouseHandlerMatch {
            close_brace_pos: cur + mapping.len(),
            mapping,
            is_patched: true,
        });
    }
    None
}

fn find_mouse_handler_matches(data: &[u8]) -> Vec<MouseHandlerMatch> {
    let mut matches = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = infra::bytes::find_bytes(&data[offset..], MOUSE_HANDLER_PREFIX) {
        let pos = offset + rel;
        if let Some(m) = parse_mouse_handler_at(data, pos) {
            matches.push(m);
        }
        offset = pos + MOUSE_HANDLER_PREFIX.len();
    }
    matches
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchFlagsState {
    Original,
    Patched,
    Absent,
    Ambiguous,
}

fn inspect_search_flags(data: &[u8]) -> SearchFlagsState {
    let orig_pos = infra::bytes::find_bytes(data, ORIGINAL_SEARCH_FLAGS);
    let patched_pos = infra::bytes::find_bytes(data, PATCHED_SEARCH_FLAGS);
    match (orig_pos, patched_pos) {
        (None, None) => SearchFlagsState::Absent,
        (Some(pos), None) => {
            if pos + 1 < data.len()
                && infra::bytes::find_bytes(&data[pos + 1..], ORIGINAL_SEARCH_FLAGS).is_some()
            {
                SearchFlagsState::Ambiguous
            } else {
                SearchFlagsState::Original
            }
        }
        (None, Some(pos)) => {
            if pos + 1 < data.len()
                && infra::bytes::find_bytes(&data[pos + 1..], PATCHED_SEARCH_FLAGS).is_some()
            {
                SearchFlagsState::Ambiguous
            } else {
                SearchFlagsState::Patched
            }
        }
        (Some(_), Some(_)) => SearchFlagsState::Ambiguous,
    }
}

fn unique_mouse_handler(data: &[u8]) -> Result<MouseHandlerMatch> {
    let mut matches = find_mouse_handler_matches(data);
    match matches.len() {
        0 => bail!("未在 main.js 中找到快捷键鼠标事件处理器特征，可能版本结构已变更"),
        1 => Ok(matches.pop().unwrap()),
        _ => bail!("main.js 中的快捷键鼠标事件处理器特征不唯一，已中止以免误改"),
    }
}

fn checked_search_flags(data: &[u8]) -> Result<SearchFlagsState> {
    let state = inspect_search_flags(data);
    if state == SearchFlagsState::Ambiguous {
        bail!("main.js 中的搜索快捷键鼠标按键开关特征不唯一或同时存在新旧状态，已中止以免误改");
    }
    Ok(state)
}

/// 支持不同构建的回调名，以及 6.0.0.39 等没有搜索开关的版本。
pub fn patch_bytes(data: &mut Vec<u8>) -> Result<PatchOutcome> {
    let handler = unique_mouse_handler(data)?;
    let flags = checked_search_flags(data)?;
    if handler.is_patched && flags != SearchFlagsState::Original {
        return Ok(PatchOutcome::AlreadyPatched);
    }
    if !handler.is_patched {
        let pos = handler.close_brace_pos;
        data.splice(pos..pos, handler.mapping.bytes());
    }
    if flags == SearchFlagsState::Original {
        replace_signature(
            data,
            ORIGINAL_SEARCH_FLAGS,
            PATCHED_SEARCH_FLAGS,
            "搜索快捷键鼠标按键开关",
        )?;
    }
    Ok(PatchOutcome::Patched)
}

pub fn state_bytes(data: &[u8]) -> PatchState {
    let matches = find_mouse_handler_matches(data);
    let search_state = inspect_search_flags(data);

    match (matches.as_slice(), search_state) {
        ([m], SearchFlagsState::Original) => {
            if !m.is_patched {
                PatchState::Original
            } else {
                PatchState::Partial
            }
        }
        ([m], SearchFlagsState::Patched) => {
            if m.is_patched {
                PatchState::Patched
            } else {
                PatchState::Partial
            }
        }
        ([m], SearchFlagsState::Absent) => {
            if m.is_patched {
                PatchState::Patched
            } else {
                PatchState::Original
            }
        }
        ([], SearchFlagsState::Absent) => PatchState::Unknown,
        ([], _) | (_, SearchFlagsState::Ambiguous) => PatchState::Partial,
        _ => PatchState::Partial,
    }
}

pub fn current_state(path: &Path) -> Result<PatchState> {
    let data = std::fs::read(path)
        .with_context(|| format!("无法读取快捷键设置脚本 {}", path.display()))?;
    Ok(state_bytes(&data))
}

pub(crate) fn plan_apply(path: &Path) -> Result<FilePlan<PatchOutcome>> {
    let mut file = FileChange::read(path)?;
    let outcome = patch_bytes(&mut file.after)?;
    if let Some(backup) = file.backup() {
        // 应用前确认之后能针对该备份执行选择性还原。
        restore_hotkeys(&mut file.after.clone(), Some(backup))?;
    }
    Ok(FilePlan::new([file], outcome))
}

pub fn apply(path: &Path) -> Result<PatchOutcome> {
    plan_apply(path)?.commit()
}

pub fn unpatch_bytes(data: &mut Vec<u8>) -> Result<bool> {
    restore_hotkeys(data, None)
}

/// 只恢复补丁新增的部分。备份已经启用的侧键或搜索选项、其他脚本修改均原样保留。
fn restore_hotkeys(data: &mut Vec<u8>, backup: Option<&[u8]>) -> Result<bool> {
    let handler = unique_mouse_handler(data)?;
    let flags = checked_search_flags(data)?;
    let mut remove_mapping = handler.is_patched;
    let mut restore_flags = flags == SearchFlagsState::Patched;
    if let Some(backup) = backup {
        let original = unique_mouse_handler(backup).context("无法识别快捷键备份")?;
        let original_flags = checked_search_flags(backup)?;
        if handler.mapping != original.mapping
            || (flags == SearchFlagsState::Absent) != (original_flags == SearchFlagsState::Absent)
        {
            bail!("快捷键备份与当前脚本版本不匹配，已中止还原");
        }
        remove_mapping &= !original.is_patched;
        restore_flags &= original_flags == SearchFlagsState::Original;
    }
    if remove_mapping {
        // parse_mouse_handler_at 已验证整段映射及其右花括号。
        let end = handler.close_brace_pos;
        data.drain(end - handler.mapping.len()..end);
    }
    if restore_flags {
        replace_signature(
            data,
            PATCHED_SEARCH_FLAGS,
            ORIGINAL_SEARCH_FLAGS,
            "搜索快捷键鼠标按键开关",
        )?;
    }
    Ok(remove_mapping || restore_flags)
}

pub(crate) fn plan_revert(path: &Path) -> Result<FilePlan<()>> {
    let mut file = FileChange::read(path)?;
    let mut bytes = std::mem::take(&mut file.after);
    restore_hotkeys(&mut bytes, Some(file.original()?))?;
    file.after = bytes;
    Ok(FilePlan::new([file], ()))
}

pub fn revert(path: &Path) -> Result<()> {
    plan_revert(path)?.commit()
}

fn replace_signature(
    data: &mut Vec<u8>,
    original: &[u8],
    patched: &[u8],
    label: &str,
) -> Result<bool> {
    let original_position = infra::bytes::find_bytes(data, original);
    let patched_position = infra::bytes::find_bytes(data, patched);
    match (original_position, patched_position) {
        (None, Some(position)) => {
            ensure_unique(data, patched, position, label)?;
            Ok(false)
        }
        (Some(position), None) => {
            ensure_unique(data, original, position, label)?;
            data.splice(position..position + original.len(), patched.iter().copied());
            Ok(true)
        }
        (Some(_), Some(_)) => bail!("main.js 同时包含{label}的原始和补丁特征，已中止以免误改"),
        (None, None) => bail!("未在 main.js 中找到{label}特征，可能版本结构已变更"),
    }
}

fn ensure_unique(data: &[u8], signature: &[u8], position: usize, label: &str) -> Result<()> {
    let next = position + 1;
    if next < data.len() && infra::bytes::find_bytes(&data[next..], signature).is_some() {
        bail!("main.js 中的{label}特征不唯一，已中止以免误改");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_MOUSE_HANDLER: &[u8] = br#"onMouseDown:e=>{1!==e.button||d||(e.preventDefault(),j("MMouseButtonDown")),2!==e.button||u||(e.preventDefault(),j("RMouseButtonDown"))}"#;
    const LEGACY_PATCHED_MOUSE_HANDLER: &[u8] = br#"onMouseDown:e=>{1!==e.button||d||(e.preventDefault(),j("MMouseButtonDown")),2!==e.button||u||(e.preventDefault(),j("RMouseButtonDown")),3!==e.button||(e.preventDefault(),j("XMouseButtonDown")),4!==e.button||(e.preventDefault(),j("XMouseButtonDown2"))}"#;

    fn fixture() -> Vec<u8> {
        [
            b"prefix,".as_slice(),
            LEGACY_MOUSE_HANDLER,
            b",middle,".as_slice(),
            ORIGINAL_SEARCH_FLAGS,
            b",suffix".as_slice(),
        ]
        .concat()
    }

    #[test]
    fn patches_mouse_buttons_and_is_idempotent() {
        let mut data = fixture();

        assert_eq!(state_bytes(&data), PatchState::Original);
        assert_eq!(patch_bytes(&mut data).unwrap(), PatchOutcome::Patched);
        assert_eq!(state_bytes(&data), PatchState::Patched);
        assert!(infra::bytes::find_bytes(&data, b"XMouseButtonDown").is_some());
        assert!(infra::bytes::find_bytes(&data, b"XMouseButtonDown2").is_some());
        assert_eq!(
            patch_bytes(&mut data).unwrap(),
            PatchOutcome::AlreadyPatched
        );
    }

    #[test]
    fn patches_v6_minified_handler_without_search_flags() {
        let mut data = br#"abc,onMouseDown:e=>{1!==e.button||f||(e.preventDefault(),P("MMouseButtonDown")),2!==e.button||d||(e.preventDefault(),P("RMouseButtonDown"))},clear:v?void 0:M"#.to_vec();

        assert_eq!(state_bytes(&data), PatchState::Original);
        assert_eq!(patch_bytes(&mut data).unwrap(), PatchOutcome::Patched);
        assert_eq!(state_bytes(&data), PatchState::Patched);
        assert!(
            infra::bytes::find_bytes(
                &data,
                br#"3!==e.button||(e.preventDefault(),P("XMouseButtonDown"))"#
            )
            .is_some()
        );
        assert!(
            infra::bytes::find_bytes(
                &data,
                br#"4!==e.button||(e.preventDefault(),P("XMouseButtonDown2"))"#
            )
            .is_some()
        );
        assert_eq!(
            patch_bytes(&mut data).unwrap(),
            PatchOutcome::AlreadyPatched
        );
    }

    #[test]
    fn rejects_unknown_version() {
        let mut data = b"unrelated javascript".to_vec();
        assert!(patch_bytes(&mut data).is_err());
        assert_eq!(state_bytes(&data), PatchState::Unknown);
    }

    #[test]
    fn completes_a_partial_patch() {
        let mut data = [
            LEGACY_PATCHED_MOUSE_HANDLER,
            b",".as_slice(),
            ORIGINAL_SEARCH_FLAGS,
        ]
        .concat();

        assert_eq!(state_bytes(&data), PatchState::Partial);
        assert_eq!(patch_bytes(&mut data).unwrap(), PatchOutcome::Patched);
        assert_eq!(state_bytes(&data), PatchState::Patched);
    }

    /// 用未入库的小米电脑管家 Web 资源验证真实版本。
    #[test]
    #[ignore = "requires MIPCM_HOTKEY_FIXTURE pointing to the real dist/static/js/main.js"]
    fn patches_real_xiaomi_pc_manager_fixture() {
        let path = std::env::var_os("MIPCM_HOTKEY_FIXTURE")
            .map(std::path::PathBuf::from)
            .expect("MIPCM_HOTKEY_FIXTURE must point to dist/static/js/main.js");
        let original = std::fs::read(path).expect("failed to read XiaomiPCManager main.js");
        let mut patched = original.clone();

        assert_eq!(state_bytes(&original), PatchState::Original);
        assert_eq!(patch_bytes(&mut patched).unwrap(), PatchOutcome::Patched);
        assert_eq!(state_bytes(&patched), PatchState::Patched);
        assert!(patched.len() > original.len());
        assert_eq!(
            patch_bytes(&mut patched).unwrap(),
            PatchOutcome::AlreadyPatched
        );
        assert!(unpatch_bytes(&mut patched).unwrap());
        assert_eq!(patched, original);
        assert_eq!(state_bytes(&patched), PatchState::Original);
    }

    #[test]
    fn rollback_requires_a_readable_backup_and_preserves_original_hotkeys() {
        let dir = std::env::temp_dir().join(format!("mipcm_key_retry_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let js = dir.join("main.js");
        let original = [LEGACY_MOUSE_HANDLER, b",", PATCHED_SEARCH_FLAGS].concat();
        std::fs::write(&js, &original).unwrap();
        apply(&js).unwrap();
        let patched = std::fs::read(&js).unwrap();
        let backup = install::backup_path(&js);
        std::fs::remove_file(&backup).unwrap();
        assert!(revert(&js).is_err());
        assert_eq!(std::fs::read(&js).unwrap(), patched);
        std::fs::write(&backup, &original).unwrap();
        std::fs::write(&js, [patched.as_slice(), b";/*independent*/"].concat()).unwrap();
        revert(&js).unwrap();
        assert_eq!(
            std::fs::read(&js).unwrap(),
            [original.as_slice(), b";/*independent*/"].concat()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revert_preserves_unrelated_edits_and_first_backup() {
        let dir = std::env::temp_dir().join(format!("mipcm_hotkey_r2_{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        let js = dir.join("main.js");
        let bak = install::backup_path(&js);

        let base = fixture();
        let custom_non_hotkey = [base.as_slice(), b";/*other-edit*/"].concat();

        // 1. 当前快捷键为 Original 时调用 revert，绝不回滚其它前端修改或删除备份
        std::fs::write(&js, &custom_non_hotkey).unwrap();
        std::fs::write(&bak, &base).unwrap();
        assert_eq!(current_state(&js).unwrap(), PatchState::Original);
        revert(&js).unwrap();
        assert_eq!(std::fs::read(&js).unwrap(), custom_non_hotkey);
        assert!(bak.is_file());

        // 2. 在已有其它修改之上应用再还原：精准移除侧键代码、保留其它修改及原备份
        assert_eq!(apply(&js).unwrap(), PatchOutcome::Patched);
        assert_eq!(current_state(&js).unwrap(), PatchState::Patched);
        revert(&js).unwrap();
        assert_eq!(std::fs::read(&js).unwrap(), custom_non_hotkey);
        assert!(bak.is_file());

        // 3. 标准出厂文件应用再还原：回到精确出厂字节并保留首次备份
        std::fs::remove_file(&bak).unwrap();
        std::fs::write(&js, &base).unwrap();
        assert_eq!(apply(&js).unwrap(), PatchOutcome::Patched);
        revert(&js).unwrap();
        assert_eq!(std::fs::read(&js).unwrap(), base);
        assert_eq!(std::fs::read(&bak).unwrap(), base);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
