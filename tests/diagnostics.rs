//! 只在临时目录制造候选和错误，不运行真实安装器。
use mipcplus::{i18n::Lang, install, ops};
use serde_json::Value;
use std::{fs, path::Path};

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn event<'a>(report: &'a Value, kind: &str) -> &'a Value {
    &report["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"] == kind)
        .unwrap_or_else(|| panic!("缺少事件 {kind}"))["data"]
}

#[test]
fn recognition_and_install_errors_survive_export_without_recording_urls() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("诊断 记录.json");
    let agent = tmp.path().join("vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe");
    let manager = tmp
        .path()
        .join("GBkP_XiaomiPCManager_main_6.0.2.47_7b3e0968.exe");
    for item in [
        &agent,
        &manager,
        &tmp.path().join("setup.exe"),
        &tmp.path().join("private.txt"),
    ] {
        fs::write(item, b"fixture").unwrap();
    }
    ops::clear_debug_log();
    assert_eq!(install::discover_installers(tmp.path()).unwrap().len(), 2);
    let versions = tmp.path().join("versions");
    for name in ["6.0.2.9", "6.0.2.47", "not-a-version"] {
        fs::create_dir_all(versions.join(name)).unwrap();
    }
    assert_eq!(
        install::latest_version_dir(&versions).unwrap(),
        versions.join("6.0.2.47")
    );
    ops::record_installer_selection(ops::InstallerFamily::Xiaoai, &Ok(None));
    // 目标已存在，下载必定在本地停止。
    let url = format!(
        "https://alice:secret@example.invalid/{}?token=test-token#private-fragment",
        manager.file_name().unwrap().to_str().unwrap()
    );
    assert!(
        ops::InstallerFamily::Manager
            .download(&url, tmp.path())
            .is_err()
    );
    assert!(ops::install_from_path(&agent).is_err());
    assert!(!path.exists());
    ops::export_debug_log(&path, Lang::Zh).unwrap();
    let report = read(&path);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["app_version"], env!("CARGO_PKG_VERSION"));
    let scan = event(&report, "discovery.completed");
    assert_eq!(scan["matched"], 2);
    let selected = event(&report, "detection.versions");
    assert_eq!(selected["source"], "directory");
    assert_eq!(selected["candidates"].as_array().unwrap().len(), 2);
    assert!(selected["selected"].as_str().unwrap().ends_with("6.0.2.47"));
    assert_eq!(event(&report, "install.selection")["outcome"], "cancelled");
    assert!(
        report["events"]
            .as_array()
            .unwrap()
            .windows(2)
            .all(|pair| pair[0]["seq"].as_u64().unwrap() + 1 == pair[1]["seq"].as_u64().unwrap())
    );
    assert!(
        scan["executables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "setup.exe" && e["matches"].as_array().unwrap().is_empty())
    );
    assert_eq!(event(&report, "download.finished")["ok"], false);
    assert_eq!(event(&report, "install.request")["family"], "manager");
    assert_eq!(event(&report, "install.request")["size_bytes"], 7);
    assert_eq!(event(&report, "install.finished")["ok"], false);
    assert!(
        event(&report, "install.finished")["error"]["chain"][0]
            .as_str()
            .unwrap()
            .contains("超级小爱")
    );
    let json = fs::read_to_string(&path).unwrap();
    for needle in [
        "secret",
        "example.invalid",
        "test-token",
        "private-fragment",
        "private.txt",
        "fixture",
    ] {
        assert!(!json.contains(needle), "导出包含 {needle}");
    }
    assert!(json.contains("XiaomiPCManager_main_6.0.2.47"));
    assert!(json.contains("XiaoaiAgent_3.0.4.289"));
    assert!(ops::export_debug_log(&path, Lang::Zh).is_err());
    assert_eq!(read(&path), report);
    ops::clear_debug_log();
    let cleared = tmp.path().join("cleared.json");
    ops::export_debug_log(&cleared, Lang::Zh).unwrap();
    assert!(read(&cleared)["events"].as_array().unwrap().is_empty());
}

#[cfg(all(feature = "cli", debug_assertions))]
#[test]
fn cli_writes_machine_readable_data_even_when_setup_fails() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_MIPCPlus_CLI"))
            .env("MIPCM_NO_ELEVATE", "1")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&[
        "install",
        "--installer",
        "missing.exe",
        "--debug-log",
        "failure.json",
    ]);
    assert!(!output.status.success());
    let report = read(&dir.path().join("failure.json"));
    assert_eq!(event(&report, "install.selection")["outcome"], "selected");
    assert!(event(&report, "install.before").is_object());
    assert!(event(&report, "install.after").is_object());
    assert_eq!(event(&report, "install.finished")["ok"], false);
    assert!(event(&report, "install.finished")["error"]["os_code"].is_number());
    assert!(event(&report, "detection.roots").is_object());
    let failed = run(&[
        "xiaoai",
        "install",
        "--installer",
        "未找到 XiaoaiAgent.exe",
        "--debug-log",
        "小爱.json",
    ]);
    assert!(!failed.status.success());
    let agent = read(&dir.path().join("小爱.json"));
    assert_eq!(event(&agent, "install.request")["family"], "xiaoai");
    assert_eq!(event(&agent, "install.request")["matches_xiaoai"], true);
    assert_eq!(event(&agent, "install.finished")["ok"], false);
    let output = run(&["status", "--debug-log", "status.json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = read(&dir.path().join("status.json"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("status.json"));
    assert!(event(&status, "detection.completed")["features"].is_object());
    assert!(
        status["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["event"] != "install.request")
    );
    assert!(
        !run(&["status", "--debug-log", "status.json"])
            .status
            .success()
    );
    assert_eq!(read(&dir.path().join("status.json")), status);
}
