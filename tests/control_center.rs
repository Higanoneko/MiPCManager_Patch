#![cfg(windows)]

use mipcmanager_patch::{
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

/// 仅用调试版 CLI 和临时样本；发行版带有管理员清单，不参与子进程测试。
#[cfg(all(feature = "cli", debug_assertions))]
mod cli {
    use super::*;

    fn run(target: &Path, feature: &str, action: &str, extra: &[&str], success: bool) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_MiPCM_CLI"));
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
        let geo = mipcmanager_patch::infra::bytes::utf16z(r"Control Panel\International\Geo");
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
