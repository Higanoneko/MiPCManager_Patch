use super::*;
use crate::install::{FilePlan, backup_path};
use std::{fs, process::Command};

const SAMPLE: &str = include_str!("../../../../tests/fixtures/Settings.js");

fn update(path: &Path, apply: bool) -> Result<Report> {
    let (file, report) = prepare(path, apply)?;
    FilePlan::new(file.into_iter().collect::<Vec<_>>(), report).commit()
}

#[test]
fn only_known_unique_groups_with_real_consumers_are_changed() {
    let root = tempfile::tempdir().unwrap();
    let js = root.path().join("main.js");
    let input = SAMPLE
        .replace("voiceprint_record_start", "unknown")
        .replace("smartshare.appSetting.setRemoteFileManagement", "unknown")
        .replace(
            "!restricted&&(d||hardware)",
            "!restricted&&(d||hardware||extra)",
        )
        + "\nconst duplicate=Object(react.useMemo)((()=>![Mi.M56,Mi.M57].includes(m)),[m]);";
    fs::write(&js, &input).unwrap();
    let report = update(&js, true).unwrap();
    assert_eq!(report.changed.len(), rules::GROUPS.len() - 3);
    let output = fs::read_to_string(&js).unwrap();
    assert!(output.contains("voice=has(Section.MeetingAssistant,Options.SmartNoiseCanceling),"));
    assert!(
        output.contains("allowed=Object(react.useMemo)((()=>![Mi.M56,Mi.M57].includes(m)),[m])")
    );
    assert!(output.contains("h=Boolean("));
    assert!(output.contains("!restricted&&(d||hardware||extra)"));
    assert_eq!(
        update(&js, true).unwrap().outcome,
        PatchOutcome::AlreadyPatched
    );
    assert_eq!(current_state(&js).unwrap().state, PatchState::Applied);
    update(&js, false).unwrap();
    assert_eq!(fs::read_to_string(&js).unwrap(), input);
}

#[test]
fn shared_backup_preserves_unrelated_edits_but_never_replaces_changed_gates() {
    let root = tempfile::tempdir().unwrap();
    let js = root.path().join("main.js");
    fs::write(&js, SAMPLE).unwrap();
    update(&js, true).unwrap();
    let patched = fs::read_to_string(&js).unwrap();
    assert_eq!(offsets(patched.as_bytes(), MARK).count(), 14);
    let custom = "\n/* another tool */";
    fs::write(&js, format!("{patched}{custom}")).unwrap();
    update(&js, false).unwrap();
    assert_eq!(
        fs::read_to_string(&js).unwrap(),
        format!("{SAMPLE}{custom}")
    );
    assert_eq!(fs::read_to_string(backup_path(&js)).unwrap(), SAMPLE);
    assert_eq!(
        update(&js, false).unwrap().outcome,
        PatchOutcome::AlreadyPatched
    );

    for modified in [
        patched.replace("Device.RemoteFileManager", "Other.RemoteFileManager"),
        patched.replacen("||!0)", "||!1)", 1),
        format!("{patched}/*MiPCM:settings:2*/"),
    ] {
        fs::write(&js, &modified).unwrap();
        assert_eq!(current_state(&js).unwrap().state, PatchState::External);
        assert!(update(&js, true).is_err());
        assert!(update(&js, false).is_err());
        assert_eq!(fs::read_to_string(&js).unwrap(), modified);
    }
}

#[test]
fn incomplete_or_missing_backup_is_not_recreated_from_patched_script() {
    let root = tempfile::tempdir().unwrap();
    let js = root.path().join("main.js");
    fs::write(&js, SAMPLE).unwrap();
    update(&js, true).unwrap();
    let patched = fs::read(&js).unwrap();
    let backup = backup_path(&js);
    fs::remove_file(&backup).unwrap();
    assert_eq!(current_state(&js).unwrap().state, PatchState::NeedsRecovery);
    assert!(update(&js, true).is_err());
    assert!(update(&js, false).is_err());
    assert!(!backup.exists());
    for invalid in [&patched[..], b"unrelated".as_slice()] {
        fs::write(&backup, invalid).unwrap();
        assert_eq!(current_state(&js).unwrap().state, PatchState::External);
        assert!(update(&js, false).is_err());
        assert_eq!(fs::read(&js).unwrap(), patched);
    }
}

#[test]
fn unsupported_script_is_not_written_or_backed_up() {
    let root = tempfile::tempdir().unwrap();
    let js = root.path().join("main.js");
    fs::write(&js, b"function unrelated(){}").unwrap();
    assert_eq!(current_state(&js).unwrap().state, PatchState::Incompatible);
    assert_eq!(
        update(&js, true).unwrap().skipped.len(),
        rules::GROUPS.len()
    );
    assert!(!backup_path(&js).exists());
    assert_eq!(fs::read(&js).unwrap(), b"function unrelated(){}");
}

/// 只运行仓库里的合成设置页和模拟回调，绝不加载用户提供的 main.js。
#[test]
#[ignore = "requires Node.js to run the synthetic settings fixture"]
fn synthetic_settings_keep_user_switches_hardware_checks_and_camera_permission() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("main.js");
    fs::write(&script, SAMPLE).unwrap();
    let (change, _) = prepare(&script, true).unwrap();
    let modified = String::from_utf8(change.unwrap().after).unwrap();
    let harness = include_str!("../../../../tests/fixtures/SettingsProbe.cjs");
    let test = root.path().join("probe.cjs");
    for (source, applied) in [(SAMPLE, false), (modified.as_str(), true)] {
        let program = harness.replace("/*fixture*/", source);
        fs::write(&test, program).unwrap();
        let result = Command::new("node")
            .env_remove("NODE_OPTIONS")
            .arg(&test)
            .arg(applied.to_string())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
