#![cfg(windows)]

use mipcplus::{
    infra::{
        dotnet,
        pe::{PeImage, dir},
    },
    install, ops,
    patches::{PatchOutcome, PatchState, control_center as control},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// 只编译测试源码，不加载或执行待修改的 DLL。
fn fixture(dir: &Path, platform: &str, define: Option<&str>) -> PathBuf {
    let target = dir.join(control::TARGET_DLL);
    let csc = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"Microsoft.NET\Framework64\v4.0.30319\csc.exe");
    let mut compiler = Command::new(csc);
    compiler
        .current_dir(dir)
        .args([
            "/nologo",
            "/target:library",
            "/optimize+",
            "/debug-",
            "/out:XiaomiPCManager.dll",
        ])
        .arg(format!("/platform:{platform}"));
    if let Some(name) = define {
        compiler.arg(format!("/define:{name}"));
    }
    fs::write(
        dir.join("ControlCenter.cs"),
        include_bytes!("fixtures/ControlCenter.cs"),
    )
    .unwrap();
    let output = compiler.arg("ControlCenter.cs").output().unwrap();
    assert!(output.status.success(), "C# fixture failed: {output:?}");
    target
}

#[test]
fn both_managed_formats_support_six_features_and_leave_unknowns_untouched() {
    for platform in ["anycpu", "x64"] {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture(temp.path(), platform, None);
        let before = fs::read(&path).unwrap();
        let bak = install::backup_path(&path);
        let status = control::current_state(&path).unwrap();
        assert_eq!(status.state, PatchState::Original);
        assert_eq!(status.checks.len(), 6);
        assert_eq!(status.applied(), 0);
        assert_eq!(status.skipped.len(), 3);
        assert!(!bak.exists());
        let report = control::apply(&path).unwrap();
        assert_eq!(report.outcome, PatchOutcome::Patched);
        assert!(
            report
                .changed
                .iter()
                .any(|name| name == "IsNfcShareSupported")
        );
        assert_eq!(report.changed.len(), 6);
        let after = fs::read(&path).unwrap();
        assert_ne!(before, after);
        assert_eq!(before.len(), after.len());
        let pe = PeImage::parse_managed(before.clone()).unwrap();
        let mut expected = before.clone();
        let class = dotnet::methods(&pe, "DeviceModelConfig").unwrap();
        for method in class.methods {
            let start = pe.rva_to_offset(method.location.body_rva).unwrap();
            let range = dotnet::MethodHeader::parse(&before, start).unwrap().code;
            if [
                "IsSubtitleTranscriptionSupported",
                "IsNoiseReductionSupported",
                "IsSmartTrackSupported",
                "IsTouchpadInstallationGuideSupported",
                "IsPortraitCenterSupported",
                "IsNfcShareSupported",
            ]
            .contains(&method.name)
            {
                expected[range.clone()].fill(0);
                expected[range.end - 2..range.end].copy_from_slice(&[0x17, 0x2a]);
            }
        }
        assert!(expected == after, "变动必须限制在 6 个目标方法的 IL 范围内");
        assert_eq!(fs::read(&bak).unwrap(), before);
        assert_eq!(
            control::current_state(&path).unwrap().state,
            PatchState::Applied
        );
        assert_eq!(
            control::apply(&path).unwrap().outcome,
            PatchOutcome::AlreadyPatched
        );
        assert_eq!(fs::read(&path).unwrap(), after);
        control::revert(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn exact_driver_and_performance_controls_follow_the_device_but_not_notifications() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), "x64", Some("DEVICE_CONTROLS"));
    let original = fs::read(&path).unwrap();
    let report = control::apply(&path).unwrap();
    let after = fs::read(&path).unwrap();
    let status = ops::control_center_status(Some(path)).unwrap().join("\n");
    let pe = PeImage::parse_managed(original.clone()).unwrap();
    let class = dotnet::methods(&pe, "DeviceModelConfig").unwrap();
    for name in [
        "IsDriverScanSupported",
        "IsDriverManagementSupported",
        "IsBiosUpdateSupported",
        "IsBatteryPerformanceSupported",
        "IsPerformanceModeSupported",
        "IsSceneSmartPowerSavingSupported",
        "IsTurboEngineSupported",
    ] {
        let method = class.methods.iter().find(|m| m.name == name).unwrap();
        let start = pe.rva_to_offset(method.location.body_rva).unwrap();
        let range = dotnet::MethodHeader::parse(&original, start).unwrap().code;
        assert_eq!(original[range.clone()], after[range], "{name}");
        assert!(
            status.contains(&format!("{name}（随设备显示）")),
            "{status}"
        );
    }
    assert!(
        report
            .changed
            .iter()
            .any(|s| s == "IsLowBatteryReminderSupported")
    );
    assert!(
        report
            .changed
            .iter()
            .any(|s| s == "IsPowerNotificationSupported")
    );
}

#[test]
fn rejects_ambiguous_types_and_external_changes_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), "anycpu", Some("DUPLICATE"));
    let before = fs::read(&path).unwrap();
    assert!(control::apply(&path).is_err());
    assert!(!install::backup_path(&path).exists());
    assert_eq!(fs::read(&path).unwrap(), before);

    let path = fixture(temp.path(), "anycpu", None);
    control::apply(&path).unwrap();
    let mut changed = fs::read(&path).unwrap();
    changed.extend_from_slice(b"another change");
    fs::write(&path, &changed).unwrap();
    assert_eq!(
        control::current_state(&path).unwrap().state,
        PatchState::External
    );
    assert!(control::revert(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn non_il_and_ready_to_run_images_are_never_modified() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), "x64", None);
    let pe = PeImage::parse_managed(fs::read(&path).unwrap()).unwrap();
    let cli = pe.rva_to_offset(pe.data_directory(dir::CLR).0).unwrap();
    for (offset, value) in [(16, 0), (64, 1)] {
        let mut incompatible = pe.data.clone();
        incompatible[cli + offset] = value;
        fs::write(&path, &incompatible).unwrap();
        assert_eq!(
            control::current_state(&path).unwrap().state,
            PatchState::Incompatible
        );
        assert!(control::apply(&path).is_err());
        assert!(!install::backup_path(&path).exists());
        assert_eq!(fs::read(&path).unwrap(), incompatible);
    }
}

#[test]
fn ops_respects_the_version_root_and_missing_or_foreign_backups() {
    let temp = tempfile::tempdir().unwrap();
    let version = temp.path().join("6.0.2.30");
    fs::create_dir_all(&version).unwrap();
    let path = fixture(&version, "anycpu", None);
    let original = fs::read(&path).unwrap();
    let foreign = path.with_extension("dll.bak");
    fs::write(&foreign, b"do not claim").unwrap();
    let existing_proxy = version.join("msimg32.dll");
    fs::write(&existing_proxy, b"unrelated file").unwrap();
    assert!(
        ops::control_center_status(Some(path.clone()))
            .unwrap()
            .join("\n")
            .contains("0/6")
    );
    ops::apply_control_center(Some(path.clone()), true).unwrap();
    let patched = fs::read(&path).unwrap();
    assert_eq!(fs::read(&existing_proxy).unwrap(), b"unrelated file");
    fs::remove_file(install::backup_path(&path)).unwrap();
    ops::apply_control_center(Some(path.clone()), true).unwrap();
    assert_eq!(
        control::current_state(&path).unwrap().state,
        PatchState::NeedsRecovery
    );
    assert!(ops::revert_control_center(Some(path.clone()), true).is_err());
    assert!(!install::backup_path(&path).exists());
    assert_eq!(fs::read(&path).unwrap(), patched);
    assert_eq!(fs::read(&foreign).unwrap(), b"do not claim");
    fs::write(install::backup_path(&path), &original).unwrap();
    ops::revert_control_center(Some(path.clone()), true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read(&existing_proxy).unwrap(), b"unrelated file");
    assert!(!install::backup_path(&existing_proxy).exists());
    let old = temp.path().join("5.8.0.95");
    fs::create_dir(&old).unwrap();
    let old_file = old.join(control::TARGET_DLL);
    fs::write(&old_file, &original).unwrap();
    assert!(ops::apply_control_center(Some(old_file), true).is_err());
}

#[test]
fn selected_features_are_independent_and_restore_exact_originals() {
    use mipcplus::patches::hotkey;
    let root = tempfile::tempdir().unwrap();
    let version = root.path().join("6.0.2.47");
    let js = version.join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(js.parent().unwrap()).unwrap();
    let dll = fixture(&version, "x64", None);
    let original = fs::read(&dll).unwrap();
    let script = include_bytes!("fixtures/Settings.js");
    fs::write(&js, script).unwrap();
    let edit = |keys: &[&str], apply| {
        let selected = keys.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        ops::update_selected_features(Some(dll.clone()), true, &selected, apply)
    };
    let a = "IsNfcShareSupported";
    let b = "IsNoiseReductionSupported";
    let meeting = "MeetingAssistant";
    let files = "RemoteFileManager";
    for invalid in [&[][..], &[a, "Unknown"], &[files, "IsDriverScanSupported"]] {
        assert!(edit(invalid, true).is_err());
    }
    assert!(!install::backup_path(&js).exists() && !install::backup_path(&dll).exists());
    edit(&[a, a], true).unwrap();
    let first = fs::read(&dll).unwrap();
    assert_ne!(first, original);
    assert_eq!(
        control::current_state(&dll).unwrap().state,
        PatchState::Partial
    );
    assert!(!install::backup_path(&js).exists());
    // 丢失或损坏原始备份时，不能将部分修改过的文件作为新的原件。
    let backup = install::backup_path(&dll);
    fs::remove_file(&backup).unwrap();
    assert_eq!(
        control::current_state(&dll).unwrap().state,
        PatchState::NeedsRecovery
    );
    assert!(edit(&[b, files], true).is_err());
    assert!(!backup.exists());
    let mut corrupt = original.clone();
    let end = first
        .iter()
        .zip(&original)
        .rposition(|(x, y)| x != y)
        .unwrap()
        + 1;
    assert_eq!(corrupt[end], 0x2a);
    corrupt[end] = 0;
    fs::write(&backup, corrupt).unwrap();
    assert!(edit(&[a], false).is_err());
    assert_eq!(
        control::current_state(&dll).unwrap().state,
        PatchState::External
    );
    assert_eq!(fs::read(&dll).unwrap(), first);
    fs::write(backup, &original).unwrap();
    hotkey::apply(&js).unwrap();
    let hotkeys = fs::read(&js).unwrap();
    edit(&[meeting], true).unwrap();
    let meetings = fs::read(&js).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&meetings)
            .matches("/*MiPCM:settings:")
            .count(),
        3
    );
    edit(&[b, files], true).unwrap();
    let both = fs::read(&dll).unwrap();
    assert_eq!(control::current_state(&dll).unwrap().applied(), 2);
    edit(&[b, files], true).unwrap();
    assert_eq!(fs::read(&dll).unwrap(), both);
    edit(&[b, files], false).unwrap();
    assert_eq!(fs::read(&dll).unwrap(), first);
    assert_eq!(fs::read(&js).unwrap(), meetings);
    edit(&[a, meeting], false).unwrap();
    assert_eq!(fs::read(&dll).unwrap(), original);
    assert_eq!(fs::read(&js).unwrap(), hotkeys);
    hotkey::revert(&js).unwrap();
    assert_eq!(fs::read(&js).unwrap(), script);
    edit(&[b], true).unwrap();
    let mut tampered = fs::read(&dll).unwrap();
    tampered.push(0);
    fs::write(&dll, &tampered).unwrap();
    assert!(edit(&[files, b], false).is_err());
    assert!(edit(&[files, a], true).is_err());
    assert_eq!(fs::read(&js).unwrap(), script);
    assert_eq!(fs::read(&dll).unwrap(), tampered);
    edit(&[files], true).unwrap();
    assert_eq!(fs::read(&dll).unwrap(), tampered);
    edit(&[files], false).unwrap();
    fs::write(&dll, original).unwrap();
    fs::remove_file(&js).unwrap();
    assert!(edit(&[a, files], true).is_err());
    assert_eq!(control::current_state(&dll).unwrap().applied(), 0);
}

#[test]
fn version_root_combines_settings_and_control_without_touching_hotkeys() {
    use mipcplus::patches::hotkey;

    for (hotkey_first, undo_hotkey_first) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let root = tempfile::tempdir().unwrap();
        let version = root.path().join("6.0.2.47");
        let parent = if hotkey_first {
            version.join("MiSmartShare")
        } else {
            version.clone()
        };
        let js = parent.join(hotkey::TARGET_RELATIVE_PATH);
        fs::create_dir_all(js.parent().unwrap()).unwrap();
        let dll = fixture(&version, "x64", Some("EXTRA_CONTROL"));
        let original = fs::read(&dll).unwrap();
        let script = include_bytes!("fixtures/Settings.js");
        fs::write(&js, script).unwrap();
        let status = ops::control_center_status(Some(dll.clone()))
            .unwrap()
            .join("\n");
        assert!(status.contains("0/7") && status.contains("0/9"), "{status}");
        assert!(!install::backup_path(&js).exists());
        if hotkey_first {
            hotkey::apply(&js).unwrap();
        }
        let log = ops::apply_control_center(Some(dll.clone()), true)
            .unwrap()
            .join("\n");
        for feature in [
            "文件服务",
            "会议助手",
            "异常修复",
            "磁盘空间不足提醒",
            "触控板",
            "网络模组",
            "AI 屏幕亮度",
            "屏幕触控",
            "NumLock",
        ] {
            assert!(log.contains(feature), "{feature}: {log}");
        }
        if !hotkey_first {
            hotkey::apply(&js).unwrap();
        }
        let state = ops::control_center_status(Some(dll.clone()))
            .unwrap()
            .join("\n");
        assert!(state.contains("7/7") && state.contains("9/9"), "{state}");
        let applied = fs::read(&js).unwrap();
        ops::apply_control_center(Some(dll.clone()), true).unwrap();
        assert_eq!(fs::read(&js).unwrap(), applied);
        assert_eq!(fs::read(install::backup_path(&js)).unwrap(), script);
        if undo_hotkey_first {
            hotkey::revert(&js).unwrap();
            assert!(
                ops::control_center_status(Some(dll.clone()))
                    .unwrap()
                    .join("\n")
                    .contains("9/9")
            );
        }
        ops::revert_control_center(Some(dll.clone()), true).unwrap();
        if !undo_hotkey_first {
            assert_eq!(
                hotkey::current_state(&js).unwrap(),
                hotkey::PatchState::Patched
            );
            hotkey::revert(&js).unwrap();
        }
        assert_eq!(fs::read(&js).unwrap(), script);
        assert_eq!(fs::read(&dll).unwrap(), original);
    }
}

#[test]
fn settings_lock_rolls_back_dll_and_changed_marker_blocks_the_whole_revert() {
    use mipcplus::patches::hotkey;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let root = tempfile::tempdir().unwrap();
    let version = root.path().join("6.0.2.47");
    let js = version.join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(js.parent().unwrap()).unwrap();
    let dll = fixture(&version, "x64", None);
    let original_dll = fs::read(&dll).unwrap();
    let original_js = include_bytes!("fixtures/Settings.js");
    fs::write(&js, original_js).unwrap();
    hotkey::apply(&js).unwrap();
    let hotkey_only = fs::read(&js).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&js)
        .unwrap();
    assert!(ops::apply_control_center(Some(dll.clone()), true).is_err());
    assert_eq!(fs::read(&dll).unwrap(), original_dll);
    assert_eq!(fs::read(&js).unwrap(), hotkey_only);
    assert_eq!(fs::read(install::backup_path(&js)).unwrap(), original_js);
    drop(lock);
    ops::apply_control_center(Some(dll.clone()), true).unwrap();
    let applied = fs::read(&dll).unwrap();
    assert_ne!(applied, original_dll);
    let tampered = fs::read_to_string(&js).unwrap().replacen(
        "/*MiPCM:settings:1*/",
        "/*MiPCM:settings:2*/",
        1,
    );
    fs::write(&js, &tampered).unwrap();
    assert!(ops::revert_control_center(Some(dll.clone()), true).is_err());
    assert_eq!(fs::read(&dll).unwrap(), applied);
    assert_eq!(fs::read_to_string(&js).unwrap(), tampered);
}

#[test]
fn incompatible_settings_do_not_block_dll_and_external_dll_is_not_claimed() {
    use mipcplus::patches::hotkey;
    let temp = tempfile::tempdir().unwrap();
    let version = temp.path().join("6.0.2.47");
    let js = version.join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(js.parent().unwrap()).unwrap();
    let dll = fixture(&version, "x64", None);
    fs::write(&js, "unknown settings").unwrap();
    let report = ops::apply_control_center(Some(dll.clone()), true).unwrap();
    assert!(report.iter().any(|s| s.contains("跳过")));
    assert_eq!(
        control::current_state(&dll).unwrap().state,
        PatchState::Applied
    );
    assert!(!install::backup_path(&js).exists());
    assert_eq!(fs::read_to_string(&js).unwrap(), "unknown settings");

    fs::remove_file(install::backup_path(&dll)).unwrap();
    let patched = fs::read(&dll).unwrap();
    let sample = include_bytes!("fixtures/Settings.js");
    fs::write(&js, sample).unwrap();
    ops::apply_control_center(Some(dll.clone()), true).unwrap();
    assert_ne!(fs::read(&js).unwrap(), sample);
    assert!(!install::backup_path(&dll).exists());
    let log = ops::revert_control_center(Some(dll.clone()), true).unwrap();
    assert!(log.iter().any(|s| s.contains("保留 DLL")));
    assert_eq!(fs::read(&dll).unwrap(), patched);
    assert_eq!(fs::read(&js).unwrap(), sample);
    assert!(!install::backup_path(&dll).exists());
}

/// 仅从已安装目录读取两份样本。所有改动和 JS 语法检查均在临时副本上完成。
#[test]
#[ignore = "requires MIPCM_SETTINGS_FIXTURE pointing to the 6.0.2.47 version directory and Node.js"]
fn settings_on_manager_60247_and_existing_dll_patch() {
    use mipcplus::patches::hotkey;
    let source = PathBuf::from(std::env::var_os("MIPCM_SETTINGS_FIXTURE").unwrap());
    let read_original = |file: &Path| {
        let backup = install::backup_path(file);
        fs::read(if backup.is_file() {
            backup.as_path()
        } else {
            file
        })
        .unwrap()
    };
    let original_dll = read_original(&source.join(control::TARGET_DLL));
    let original_js = read_original(&source.join(hotkey::TARGET_RELATIVE_PATH));
    let temp = tempfile::tempdir().unwrap();
    let version = temp.path().join("6.0.2.47");
    let dll = version.join(control::TARGET_DLL);
    let js = version.join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(js.parent().unwrap()).unwrap();
    fs::write(&dll, &original_dll).unwrap();
    fs::write(&js, &original_js).unwrap();

    let state = || {
        ops::control_center_status(Some(dll.clone()))
            .unwrap()
            .join("\n")
    };
    let before = state();
    assert!(before.contains("0/7") && before.contains("0/9"), "{before}");
    // 在临时副本上逐项验证选择互不影响，最后回到逐字节相同的原件。
    let mut keys: Vec<_> = control::current_state(&dll)
        .unwrap()
        .checks
        .into_iter()
        .map(|c| c.method)
        .collect();
    keys.extend(
        [
            "RemoteFileManager",
            "MeetingAssistant",
            "AnomalyRepair",
            "DiskSpaceReminder",
            "Touchpad",
            "XiaomiNetworkModule",
            "AiBrightness",
            "ScreenTouch",
            "OsdNumLock",
        ]
        .map(String::from),
    );
    assert_eq!(keys.len(), 16);
    for (i, key) in keys.iter().enumerate() {
        ops::update_selected_features(Some(dll.clone()), true, std::slice::from_ref(key), true)
            .unwrap();
        let after = state();
        let methods = (i + 1).min(7);
        let groups = (i + 1).saturating_sub(7);
        assert!(
            after.contains(&format!("（{methods}/7 ")) && after.contains(&format!("（{groups}/9 ")),
            "{key}: {after}"
        );
    }
    for key in &keys {
        ops::update_selected_features(Some(dll.clone()), true, std::slice::from_ref(key), false)
            .unwrap();
    }
    assert!(fs::read(&js).unwrap() == original_js);
    assert!(fs::read(&dll).unwrap() == original_dll);
    // 模拟由之前只支持 DLL 的版本升级。
    control::apply(&dll).unwrap();
    let dll_only = fs::read(&dll).unwrap();
    hotkey::apply(&js).unwrap();
    let hotkey_only = fs::read(&js).unwrap();
    for _ in 0..2 {
        let log = ops::apply_control_center(Some(dll.clone()), true).unwrap();
        let after = state();
        assert!(
            after.contains("7/7") && after.contains("9/9"),
            "{after} {log:?}"
        );
        assert!(fs::read(&dll).unwrap() == dll_only);
        assert!(fs::read(install::backup_path(&dll)).unwrap() == original_dll);
        assert!(fs::read(install::backup_path(&js)).unwrap() == original_js);
    }
    let check = Command::new("node")
        .env_remove("NODE_OPTIONS")
        .arg("--check")
        .arg(&js)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    ops::revert_control_center(Some(dll.clone()), true).unwrap();
    assert!(fs::read(&js).unwrap() == hotkey_only);
    hotkey::revert(&js).unwrap();
    assert!(fs::read(&js).unwrap() == original_js);
    assert!(fs::read(&dll).unwrap() == original_dll);
}

/// 仅用调试版 CLI 和临时样本；发行版带有管理员清单，不参与子进程测试。
#[cfg(all(feature = "cli", debug_assertions))]
mod cli {
    use super::*;

    fn run(target: &Path, feature: &str, action: &str, extra: &[&str], success: bool) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_MIPCPlus_CLI"));
        command
            .current_dir(target.parent().unwrap())
            .env("MIPCM_NO_ELEVATE", "1")
            .args([feature, action, "--dll"])
            .arg(target);
        if action != "status" {
            command.arg("--no-kill");
            if feature == "locale" {
                command.arg("--no-registry");
            }
        }
        let output = command.args(extra).output().unwrap();
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.success(), success, "{text}");
        text
    }

    #[test]
    fn v6_control_center_and_region_are_independent_and_reversible() {
        let root = tempfile::tempdir().unwrap();
        let version = root.path().join("含空格的测试 目录").join("6.0.2.47");
        let component = version.join("MiSmartShare");
        fs::create_dir_all(&component).unwrap();
        let control = fixture(&version, "x64", Some("EXTRA_CONTROL"));
        let original = fs::read(&control).unwrap();
        let region = component.join("micont_rtm.dll");
        let geo = mipcplus::infra::bytes::utf16z(r"Control Panel\International\Geo");
        fs::write(&region, &geo).unwrap();

        let initial = run(&control, "control-center", "status", &[], true);
        assert!(initial.contains("0/7"), "{initial}");
        for label in [
            "人像居中",
            "AI 降噪",
            "字幕转录",
            "NFC 分享",
            "触控板安装引导",
            "智能跟踪拾音",
            "控制中心智能跟踪入口",
        ] {
            assert!(initial.contains(label), "{label}: {initial}");
        }
        assert!(initial.contains("IsControlCenterSmartTrackSupported"));
        assert!(initial.contains("IsGuardedSupported"));
        run(
            &control,
            "control-center",
            "apply",
            &["--model", "TM1234"],
            false,
        );
        assert_eq!(fs::read(&control).unwrap(), original);
        assert!(!install::backup_path(&control).exists());
        for invalid in ["", "IsNfcShareSupported,", "Unavailable"] {
            run(
                &control,
                "control-center",
                "apply",
                &["--feature", invalid],
                false,
            );
            assert!(!install::backup_path(&control).exists());
        }
        run(
            &control,
            "control-center",
            "apply",
            &["--feature", "IsNfcShareSupported,IsNoiseReductionSupported"],
            true,
        );
        assert_eq!(control::current_state(&control).unwrap().applied(), 2);
        run(
            &control,
            "control-center",
            "revert",
            &["--feature", "IsNfcShareSupported"],
            true,
        );
        assert_eq!(control::current_state(&control).unwrap().applied(), 1);
        run(
            &control,
            "control-center",
            "revert",
            &[
                "--feature",
                "IsNfcShareSupported",
                "--feature",
                "IsNoiseReductionSupported",
            ],
            true,
        );
        assert_eq!(fs::read(&control).unwrap(), original);
        run(&control, "control-center", "apply", &[], true);
        let patched = fs::read(&control).unwrap();
        assert_ne!(patched, original);
        assert_eq!(fs::read(&region).unwrap(), geo);
        run(&control, "control-center", "apply", &[], true);
        let applied = run(&control, "control-center", "status", &[], true);
        assert!(applied.contains("7/7"));
        assert!(applied.contains("已应用 · 字幕转录"));

        run(&region, "locale", "apply", &["--region", "12"], false);
        assert!(!install::backup_path(&region).exists());
        run(&region, "locale", "apply", &["--region", "cn"], true);
        let region_after = fs::read(&region).unwrap();
        assert_ne!(region_after, geo);
        assert_eq!(fs::read(&control).unwrap(), patched);
        run(&region, "locale", "apply", &["--region", "jp"], true);
        assert_eq!(fs::read(&region).unwrap(), region_after);
        run(&control, "control-center", "revert", &[], true);
        assert_eq!(fs::read(&control).unwrap(), original);
        assert_eq!(fs::read(&region).unwrap(), region_after);
        run(&region, "locale", "revert", &[], true);
        assert_eq!(fs::read(&region).unwrap(), geo);
        assert_eq!(fs::read(install::backup_path(&control)).unwrap(), original);
        assert_eq!(fs::read(install::backup_path(&region)).unwrap(), geo);
        assert!(!version.join("msimg32.dll").exists());
        assert!(!component.join("msimg32.dll").exists());
    }
}
