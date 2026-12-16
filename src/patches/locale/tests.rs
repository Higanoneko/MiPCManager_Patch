use super::*;

fn wide(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn v6_target(root: &Path, bytes: &[u8]) -> std::path::PathBuf {
    let dir = root.join("6.0.2.30").join("MiSmartShare");
    std::fs::create_dir_all(&dir).unwrap();
    let dll = dir.join(TARGET_DLL);
    std::fs::write(&dll, bytes).unwrap();
    dll
}

fn original_v6() -> Vec<u8> {
    [wide(GEO_KEY), wide("Name"), vec![0xcc, 0xdd]].concat()
}

#[test]
fn v6_replaces_the_path_only_and_restores_it_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let before = original_v6();
    let target = v6_target(dir.path(), &before);
    let mut expected = before.clone();
    let mut new = wide(r"Software\MI\micont\GeoOverride");
    new.resize(wide(GEO_KEY).len(), 0);
    expected[..new.len()].copy_from_slice(&new);
    assert_eq!(apply(&target, "cn", false).unwrap(), PatchOutcome::Patched);
    assert_eq!(std::fs::read(&target).unwrap(), expected);
    assert_eq!(
        apply(&target, "US", false).unwrap(),
        PatchOutcome::AlreadyPatched
    );
    revert(&target, false).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), before);
}

#[test]
fn patch_then_idempotent() {
    // 构造：前缀 + Geo\0 + Name\0\0 + 后缀
    let mut buf = vec![0xAB; 4];
    buf.extend_from_slice(ANCHOR_GEO);
    buf.extend_from_slice(ORIG_NAME);
    buf.extend_from_slice(&[0xCD; 4]);
    let snapshot_len = buf.len();

    assert_eq!(patch_bytes(&mut buf).unwrap(), PatchOutcome::Patched);
    assert_eq!(buf.len(), snapshot_len, "补丁必须等长，不得移位");
    // Name 已变为 XCN
    let name_at = 4 + ANCHOR_GEO.len();
    assert_eq!(&buf[name_at..name_at + PATCHED_NAME.len()], PATCHED_NAME);
    // 再次执行应识别为已打补丁
    assert_eq!(patch_bytes(&mut buf).unwrap(), PatchOutcome::AlreadyPatched);
}

/// 用未入库的厂商 DLL 验证真实 PcContinuity 版本。
///
/// 运行时设置 `MIPCM_PCC_FIXTURE` 为 `micont_rtm.dll` 路径，并加 `--ignored`。
#[test]
#[ignore = "requires MIPCM_PCC_FIXTURE pointing to a real PcContinuity micont_rtm.dll"]
fn patches_real_pc_continuity_fixture() {
    let path = std::env::var_os("MIPCM_PCC_FIXTURE")
        .map(std::path::PathBuf::from)
        .expect("MIPCM_PCC_FIXTURE must point to micont_rtm.dll");
    let original = std::fs::read(&path).expect("failed to read PcContinuity fixture");
    let mut patched = original.clone();

    assert_eq!(patch_bytes(&mut patched).unwrap(), PatchOutcome::Patched);
    assert_eq!(patched.len(), original.len());
    assert_eq!(
        original
            .iter()
            .zip(&patched)
            .filter(|(before, after)| before != after)
            .count(),
        4,
        "PcContinuity 样本应只改写 Name -> XCN 的 4 个非零字节"
    );
    assert_eq!(
        patch_bytes(&mut patched).unwrap(),
        PatchOutcome::AlreadyPatched
    );
}

use super::settings::{SYSTEM, USER};
use crate::infra::registry::{Hive, Value};
use std::fs;

fn set(target: Value, value: &str) {
    let mut setup = Batch::default();
    setup.stage(target, target.read().unwrap(), Some(value.into()));
    setup.commit_with(|| Ok(())).unwrap();
}

#[test]
fn v6_registry_and_file_rollback_together_when_system_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let before = original_v6();
    let target = v6_target(dir.path(), &before);
    set(USER, "US");
    registry::fail_next_write(Hive::Users);
    let error = apply(&target, "cn", true).unwrap_err();
    assert!(format!("{error:#}").contains("拒绝写入"));
    assert_eq!(fs::read(&target).unwrap(), before);
    assert_eq!(USER.read().unwrap().as_deref(), Some("US"));
    assert_eq!(SYSTEM.read().unwrap(), None);
    assert_eq!(current_state(&target).unwrap().state, PatchState::Original);
    apply(&target, "cn", true).unwrap();
    assert_eq!(current_state(&target).unwrap().state, PatchState::Applied);
    let patched = fs::read(&target).unwrap();
    registry::fail_next_write(Hive::Users);
    assert!(revert(&target, true).is_err());
    assert_eq!(fs::read(&target).unwrap(), patched);
    assert_eq!(USER.read().unwrap().as_deref(), Some("CN"));
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("CN"));
    revert(&target, true).unwrap();
    assert_eq!(USER.read().unwrap().as_deref(), Some("US"));
    assert_eq!(SYSTEM.read().unwrap(), None);
}

#[test]
fn changing_v6_region_keeps_windows_geo_and_restores_both_initial_values() {
    let dir = tempfile::tempdir().unwrap();
    let target = v6_target(dir.path(), &original_v6());
    let windows = Value {
        hive: Hive::CurrentUser,
        key: GEO_KEY,
        name: "Name",
    };
    set(windows, "DE");
    set(USER, "US|previous");
    set(SYSTEM, "");
    apply(&target, "cn", true).unwrap();
    assert_eq!(USER.read().unwrap().as_deref(), Some("CN"));
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("CN"));
    assert!(!plan_apply(&target, "CN", true).unwrap().changed());
    let patched = fs::read(&target).unwrap();
    assert_eq!(
        apply(&target, "jp", true).unwrap(),
        PatchOutcome::AlreadyPatched
    );
    assert_eq!(fs::read(&target).unwrap(), patched);
    assert_eq!(USER.read().unwrap().as_deref(), Some("JP"));
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("JP"));
    assert_eq!(windows.read().unwrap().as_deref(), Some("DE"));
    revert(&target, true).unwrap();
    assert_eq!(USER.read().unwrap().as_deref(), Some("US|previous"));
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some(""));
    assert_eq!(windows.read().unwrap().as_deref(), Some("DE"));
    revert(&target, true).unwrap();
    assert_eq!(USER.read().unwrap().as_deref(), Some("US|previous"));
}

#[test]
fn external_registry_edits_are_not_overwritten_on_reapply_or_restore() {
    let dir = tempfile::tempdir().unwrap();
    let target = v6_target(dir.path(), &original_v6());
    apply(&target, "CN", true).unwrap();
    let after = fs::read(&target).unwrap();
    set(SYSTEM, "CA");
    let status = current_state(&target).unwrap();
    assert_eq!(status.state, PatchState::External);
    assert!(status.detail.contains("外部修改"));
    assert!(apply(&target, "JP", true).is_err());
    assert!(revert(&target, true).is_err());
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("CA"));
    assert_eq!(USER.read().unwrap().as_deref(), Some("CN"));
    assert_eq!(fs::read(&target).unwrap(), after);
    revert(&target, false).unwrap();
    assert_eq!(fs::read(&target).unwrap(), original_v6());
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("CA"));
}

#[test]
fn region_only_update_rechecks_original_before_writing_settings() {
    let dir = tempfile::tempdir().unwrap();
    let target = v6_target(dir.path(), &original_v6());
    apply(&target, "JP", true).unwrap();
    let plan = plan_apply(&target, "CN", true).unwrap();
    assert!(!plan.files.changed());
    fs::write(install::backup_path(&target), b"replaced externally").unwrap();
    assert!(plan.commit_with(|| Ok(())).is_err());
    assert_eq!(USER.read().unwrap().as_deref(), Some("JP"));
    assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("JP"));
    assert_eq!(current_state(&target).unwrap().state, PatchState::External);
}

#[test]
fn failed_service_restart_undoes_both_scopes_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let original = original_v6();
    let target = v6_target(dir.path(), &original);
    set(USER, "FR");
    let plan = plan_apply(&target, "CN", true).unwrap();
    let error = plan
        .commit_with(|| -> Result<()> {
            assert_ne!(fs::read(&target).unwrap(), original);
            assert_eq!(USER.read().unwrap().as_deref(), Some("CN"));
            assert_eq!(SYSTEM.read().unwrap().as_deref(), Some("CN"));
            anyhow::bail!("服务启动失败")
        })
        .unwrap_err();
    assert!(error.to_string().contains("服务启动失败"));
    assert_eq!(fs::read(&target).unwrap(), original);
    assert_eq!(USER.read().unwrap().as_deref(), Some("FR"));
    assert_eq!(SYSTEM.read().unwrap(), None);
    assert_eq!(current_state(&target).unwrap().state, PatchState::Original);
}

#[test]
fn patched_copy_is_not_an_original_backup() {
    let dir = tempfile::tempdir().unwrap();
    let mut patched = original_v6();
    patch_override(&mut patched).unwrap();
    let target = v6_target(dir.path(), &patched);
    fs::write(install::backup_path(&target), &patched).unwrap();
    assert_eq!(
        current_state(&target).unwrap().state,
        PatchState::NeedsRecovery
    );
    assert!(apply(&target, "CN", true).is_err());
    assert!(revert(&target, true).is_err());
    assert_eq!(USER.read().unwrap(), None);
    assert_eq!(SYSTEM.read().unwrap(), None);
    assert_eq!(fs::read(&target).unwrap(), patched);
}

#[test]
fn legacy_v6_must_be_restored_before_the_new_scheme() {
    let dir = tempfile::tempdir().unwrap();
    let original = original_v6();
    let mut legacy = original.clone();
    patch_bytes(&mut legacy).unwrap();
    let target = v6_target(dir.path(), &legacy);
    fs::write(install::backup_path(&target), &original).unwrap();
    set_registry("cn").unwrap();
    assert_eq!(current_state(&target).unwrap().strategy, Strategy::Legacy);
    assert!(
        apply(&target, "JP", true)
            .unwrap_err()
            .to_string()
            .contains("XCN")
    );
    assert_eq!(fs::read(&target).unwrap(), legacy);
    revert(&target, true).unwrap();
    assert_eq!(fs::read(&target).unwrap(), original);
    assert_eq!(registry::get_hkcu_string(GEO_KEY, SPOOF_VALUE_NAME), None);
    apply(&target, "JP", true).unwrap();
    assert_eq!(
        current_state(&target).unwrap().strategy,
        Strategy::GeoOverride
    );
    assert_eq!(USER.read().unwrap().as_deref(), Some("JP"));
}

#[test]
fn invalid_or_ambiguous_input_never_creates_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let original = original_v6();
    let target = v6_target(dir.path(), &original);
    for bad in ["", "C", "CN1", "01", "中", "C\\"] {
        assert!(apply(&target, bad, true).is_err());
    }
    for bad in [
        vec![],
        [original.clone(), original.clone()].concat(),
        [original.clone(), wide(OVERRIDE_KEY)].concat(),
        [wide(OVERRIDE_KEY), vec![1, 2]].concat(),
    ] {
        fs::write(&target, &bad).unwrap();
        assert!(apply(&target, "CN", true).is_err());
        assert_eq!(fs::read(&target).unwrap(), bad);
        assert!(!install::backup_path(&target).exists());
        assert_eq!(USER.read().unwrap(), None);
        assert_eq!(SYSTEM.read().unwrap(), None);
    }
}

#[test]
fn no_registry_is_respected_on_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let target = v6_target(dir.path(), &original_v6());
    apply(&target, "CN", false).unwrap();
    assert_eq!(USER.read().unwrap(), None);
    assert_eq!(SYSTEM.read().unwrap(), None);
    assert_eq!(current_state(&target).unwrap().state, PatchState::Partial);
    apply(&target, "US", true).unwrap();
    revert(&target, false).unwrap();
    assert_eq!(USER.read().unwrap().as_deref(), Some("US"));
    assert_eq!(current_state(&target).unwrap().state, PatchState::Partial);
    revert(&target, true).unwrap();
    assert_eq!(USER.read().unwrap(), None);
    assert_eq!(SYSTEM.read().unwrap(), None);
}
