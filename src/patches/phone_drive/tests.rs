use super::*;
use crate::install::backup_path;
use std::fs;

const TEXT_RAW: usize = 0x400;
const TEXT_RVA: u32 = 0x1000;
const TEXT_SIZE: usize = 0x400;
const RDATA_RAW: usize = 0x800;
const RDATA_RVA: u32 = 0x2000;
const RDATA_SIZE: usize = 0x200;
const XREF: usize = 0x100;
const GUARD: usize = 0x80;
const TARGET: usize = 0x200;
const ANCHOR_IN_TEXT: usize = 0x20;

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_i32(data: &mut [u8], offset: usize, value: i64) {
    data[offset..offset + 4].copy_from_slice(&(value as i32).to_le_bytes());
}

fn section(data: &mut [u8], offset: usize, name: &str, rva: u32, raw: u32, size: usize) {
    data[offset..offset + 8].fill(0);
    data[offset..offset + name.len()].copy_from_slice(name.as_bytes());
    put_u32(data, offset + 8, size as u32);
    put_u32(data, offset + 12, rva);
    put_u32(data, offset + 16, size as u32);
    put_u32(data, offset + 20, raw);
}

fn lea(disp: i64) -> [u8; 7] {
    let mut bytes = [0x48, 0x8d, 0x15, 0, 0, 0, 0];
    bytes[3..].copy_from_slice(&(disp as i32).to_le_bytes());
    bytes
}

/// 最小 PE32+：`.text` 中有守卫与对日志字符串的唯一 `lea`，`.rdata` 中有日志字符串。
fn fixture() -> Vec<u8> {
    let mut data = vec![0u8; RDATA_RAW + RDATA_SIZE];
    data[0..2].copy_from_slice(b"MZ");
    put_u32(&mut data, 0x3c, 0x80);
    let pe = 0x80;
    data[pe..pe + 4].copy_from_slice(b"PE\0\0");
    put_u16(&mut data, pe + 4, 0x8664);
    put_u16(&mut data, pe + 6, 2);
    put_u16(&mut data, pe + 20, 0xf0);
    let opt = pe + 24;
    put_u16(&mut data, opt, 0x20b);
    put_u32(&mut data, opt + 32, 0x1000);
    put_u32(&mut data, opt + 36, 0x200);
    put_u32(&mut data, opt + 56, 0x3000);
    put_u32(&mut data, opt + 60, 0x400);
    put_u32(&mut data, opt + 108, 16);
    let table = opt + 0xf0;
    section(
        &mut data,
        table,
        ".text",
        TEXT_RVA,
        TEXT_RAW as u32,
        TEXT_SIZE,
    );
    section(
        &mut data,
        table + 40,
        ".rdata",
        RDATA_RVA,
        RDATA_RAW as u32,
        RDATA_SIZE,
    );

    let anchor_offset = RDATA_RAW + ANCHOR_IN_TEXT;
    data[anchor_offset..anchor_offset + ANCHOR.len()].copy_from_slice(ANCHOR);
    let anchor_rva = RDATA_RVA + ANCHOR_IN_TEXT as u32;
    let xref_rva = TEXT_RVA + XREF as u32;
    let xref = lea(i64::from(anchor_rva) - i64::from(xref_rva) - 7);
    data[TEXT_RAW + XREF..TEXT_RAW + XREF + 7].copy_from_slice(&xref);

    let guard_rva = TEXT_RVA + GUARD as u32;
    let target_rva = TEXT_RVA + TARGET as u32;
    data[TEXT_RAW + GUARD] = 0x0f;
    data[TEXT_RAW + GUARD + 1] = 0x85;
    put_i32(
        &mut data,
        TEXT_RAW + GUARD + 2,
        i64::from(target_rva) - i64::from(guard_rva) - 6,
    );
    data[TEXT_RAW + TARGET - 5] = 0xe9;
    data
}

fn write_fixture(dir: &tempfile::TempDir, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(TARGET_DLL);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn locates_edits_backs_up_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let original = fixture();
    let path = write_fixture(&dir, &original);

    let status = current_state(&path).unwrap();
    assert_eq!(status.state, PatchState::Original);
    assert!(status.note.is_none());

    assert_eq!(apply(&path).unwrap(), PatchOutcome::Patched);
    let patched = fs::read(&path).unwrap();
    let guard = TEXT_RAW + GUARD;
    assert_eq!(
        &patched[guard..guard + 6],
        &[0xe9, 0x7b, 0x01, 0x00, 0x00, 0x90]
    );
    assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
    let status = current_state(&path).unwrap();
    assert_eq!(status.state, PatchState::Applied);
    assert!(status.note.is_none());

    assert_eq!(apply(&path).unwrap(), PatchOutcome::AlreadyPatched);
    assert_eq!(fs::read(&path).unwrap(), patched);

    revert(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(current_state(&path).unwrap().state, PatchState::Original);
    assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
}

#[test]
fn missing_backup_prevents_direct_and_combined_restore() {
    use crate::patches::control_center::{Selection, plan_features};
    let dir = tempfile::tempdir().unwrap();
    let original = fixture();
    let path = write_fixture(&dir, &original);
    apply(&path).unwrap();
    fs::remove_file(backup_path(&path)).unwrap();

    let existing = fs::read(&path).unwrap();
    let selected = [FEATURE_KEY.to_string()];
    let other = dir.path().join("unselected.dll");
    assert!(plan_features(&other, None, Some(&path), false, Selection::Only(&selected)).is_err());
    assert!(revert(&path).is_err());
    assert_eq!(
        current_state(&path).unwrap().state,
        PatchState::NeedsRecovery
    );
    assert_eq!(fs::read(&path).unwrap(), existing);
    assert!(!backup_path(&path).exists());
}

#[test]
fn mixed_restore_aborts_before_writing_either_file_if_the_original_is_lost() {
    use crate::patches::control_center::{Selection, plan_features};
    let dir = tempfile::tempdir().unwrap();
    let unmanaged = dir.path().join("untouched.dll");
    let share = write_fixture(&dir, &fixture());
    let script = dir.path().join("main.js");
    let bytes = include_bytes!("../../../tests/fixtures/Settings.js");
    fs::write(&script, bytes).unwrap();
    let keys = [FEATURE_KEY.to_owned(), "RemoteFileManager".to_owned()];
    let plan = |apply| {
        plan_features(
            &unmanaged,
            Some(&script),
            Some(&share),
            apply,
            Selection::Only(&keys),
        )
    };
    plan(true).unwrap().commit().unwrap();
    let original = fs::read(backup_path(&share)).unwrap();
    let changed = (fs::read(&script).unwrap(), fs::read(&share).unwrap());
    fs::remove_file(backup_path(&share)).unwrap();
    assert!(plan(false).is_err());
    assert_eq!(fs::read(&script).unwrap(), changed.0);
    assert_eq!(fs::read(&share).unwrap(), changed.1);
    assert!(!backup_path(&share).exists());
    fs::write(backup_path(&share), &original).unwrap();
    plan(false).unwrap().commit().unwrap();
    assert_eq!(fs::read(&script).unwrap(), bytes);
    assert_eq!(fs::read(&share).unwrap(), original);
    assert!(!unmanaged.exists());
}

#[test]
fn conflicting_original_blocks_edits_instead_of_overwriting_other_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_fixture(&dir, &fixture());
    apply(&path).unwrap();
    let changed = fs::read(&path).unwrap();
    let backup = backup_path(&path);
    fs::write(&backup, b"other version").unwrap();
    assert_eq!(current_state(&path).unwrap().state, PatchState::External);
    assert!(revert(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), changed);
    assert_eq!(fs::read(&backup).unwrap(), b"other version");
}

#[test]
fn unrelated_changes_outside_the_patch_are_not_lost_on_restore() {
    let dir = tempfile::tempdir().unwrap();
    let original = fixture();
    let path = write_fixture(&dir, &original);
    apply(&path).unwrap();
    let mut external = fs::read(&path).unwrap();
    *external.last_mut().unwrap() ^= 1;
    fs::write(&path, &external).unwrap();
    assert_eq!(current_state(&path).unwrap().state, PatchState::External);
    assert!(revert(&path).is_err());
    assert!(apply(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), external);
    assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
}

#[test]
fn optional_incompatible_component_is_skipped_only_for_all_features() {
    use crate::patches::control_center::{PhoneUpdate, Selection, plan_features};

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("main.js");
    let dll = dir.path().join("untouched.dll");
    let other = write_fixture(&dir, b"unknown format");
    let initial = include_bytes!("../../../tests/fixtures/Settings.js");
    fs::write(&script, initial).unwrap();
    let plan =
        |apply, selection| plan_features(&dll, Some(&script), Some(&other), apply, selection);
    let settings = ["RemoteFileManager".to_owned()];
    plan(true, Selection::Only(&settings))
        .unwrap()
        .commit()
        .unwrap();
    let modified = fs::read(&script).unwrap();
    assert_ne!(modified, initial);
    let both = ["RemoteFileManager".to_owned(), FEATURE_KEY.to_owned()];
    assert!(plan(false, Selection::Only(&both)).is_err());
    assert_eq!(fs::read(&script).unwrap(), modified);

    let all = plan(false, Selection::All).unwrap();
    assert!(matches!(
        all.outcome.phone_drive,
        Some(PhoneUpdate::Skipped(_))
    ));
    all.commit().unwrap();
    assert_eq!(fs::read(&script).unwrap(), initial);
    assert_eq!(fs::read(&other).unwrap(), b"unknown format");
    assert!(!backup_path(&other).exists());
    assert!(!dll.exists());
}

#[test]
fn combined_preflight_does_not_swallow_read_errors() {
    use crate::patches::control_center::{Selection, plan_features};
    let dir = tempfile::tempdir().unwrap();
    let path = write_fixture(&dir, &fixture());
    fs::create_dir(backup_path(&path)).unwrap();
    let other = dir.path().join("untouched.dll");
    let Err(err) = plan_features(&other, None, Some(&path), true, Selection::All) else {
        panic!("预检应该失败");
    };
    assert!(format!("{err:#}").contains("备份路径不是文件"), "{err:#}");
    assert_eq!(fs::read(&path).unwrap(), fixture());
}

#[test]
fn refuses_ambiguous_string_references() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture();
    // 第二个日志字符串和第二个 lea 引用。
    let second_anchor = RDATA_RAW + 0x80;
    data[second_anchor..second_anchor + ANCHOR.len()].copy_from_slice(ANCHOR);
    let second_xref = 0x180usize;
    let xref_rva = TEXT_RVA + second_xref as u32;
    let anchor_rva = RDATA_RVA + 0x80;
    let lea = lea(i64::from(anchor_rva) - i64::from(xref_rva) - 7);
    data[TEXT_RAW + second_xref..TEXT_RAW + second_xref + 7].copy_from_slice(&lea);
    let path = write_fixture(&dir, &data);

    let status = current_state(&path).unwrap();
    assert_eq!(status.state, PatchState::Incompatible);
    assert!(status.note.as_deref().unwrap().contains("引用数=2"));
    let before = fs::read(&path).unwrap();
    assert!(apply(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!backup_path(&path).exists());
}

#[test]
fn refuses_unknown_layout_or_missing_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture();
    let anchor_offset = RDATA_RAW + ANCHOR_IN_TEXT;
    data[anchor_offset] = b'X';
    let path = write_fixture(&dir, &data);
    let status = current_state(&path).unwrap();
    assert_eq!(status.state, PatchState::Incompatible);
    assert!(status.note.is_some());
    let before = fs::read(&path).unwrap();
    assert!(apply(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn rejects_non_unique_guard_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture();
    // 在窗口内再放一条跳向同一目标前的 E9 的 JNE。
    let q = TEXT_RAW + 0x40;
    data[q] = 0x0f;
    data[q + 1] = 0x85;
    let q_rva = TEXT_RVA + 0x40;
    let target_rva = TEXT_RVA + TARGET as u32;
    put_i32(
        &mut data,
        q + 2,
        i64::from(target_rva) - i64::from(q_rva) - 6,
    );
    let path = write_fixture(&dir, &data);
    let status = current_state(&path).unwrap();
    assert_eq!(status.state, PatchState::Incompatible);
    assert!(status.note.as_deref().unwrap().contains("候选不唯一"));
    assert!(apply(&path).is_err());
}

#[test]
#[ignore = "requires MIPCM_PHONE_DRIVE_FIXTURE pointing to a real MiSmartShareDLL.dll"]
fn real_fixture_locates_guard() {
    let path = std::path::PathBuf::from(
        std::env::var_os("MIPCM_PHONE_DRIVE_FIXTURE")
            .expect("MIPCM_PHONE_DRIVE_FIXTURE must point to MiSmartShareDLL.dll"),
    );
    let status = current_state(&path).unwrap();
    assert!(
        matches!(status.state, PatchState::Original | PatchState::Applied),
        "{status:?}"
    );
}
