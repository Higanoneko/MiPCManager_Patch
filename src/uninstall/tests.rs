use super::*;
use std::cell::RefCell;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mipcm_uninstall_{label}_{}_{}",
        std::process::id(),
        nonce
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct MockUninstallHost {
    program_data_mi: PathBuf,
    local_appdata: PathBuf,
    main_removed: bool,
    main_exit_err: bool,
    removed_services: RefCell<Vec<String>>,
    removed_checks: RefCell<Vec<PathBuf>>,
}

impl UninstallHost for MockUninstallHost {
    fn run_uninstaller(&self, _exe: &Path) -> Result<bool> {
        if self.main_exit_err {
            bail!("user cancelled");
        }
        Ok(self.main_removed)
    }

    fn remove_service(&self, name: &str) -> Result<bool> {
        self.removed_services.borrow_mut().push(name.to_string());
        Ok(true)
    }

    fn remove_logon_check(&self, root: &Path) -> Result<bool> {
        self.removed_checks.borrow_mut().push(root.to_path_buf());
        Ok(true)
    }

    fn program_data_mi_dir(&self) -> PathBuf {
        self.program_data_mi.clone()
    }

    fn local_appdata_dir(&self) -> Option<PathBuf> {
        Some(self.local_appdata.clone())
    }

    fn sleep_post_uninstall(&self) {}
}

#[test]
fn uninstaller_aborts_on_nonzero_exit_while_exe_remains() {
    let dir = fixture_dir("abort_nonzero");
    let exe = dir.join("uninstall.exe");
    fs::write(&exe, b"stub").unwrap();

    let err =
        run_product_uninstaller_with(&exe, Duration::from_millis(50), |_| Ok(Some(1))).unwrap_err();
    assert!(format!("{err:#}").contains("取消"));
    assert!(exe.is_file());

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn manager_uninstall_uses_the_registered_version_even_with_a_newer_leftover() {
    use crate::infra::registry::{Batch, Hive, Value};
    let root = tempfile::tempdir().unwrap();
    let manager = root.path().join("XiaomiPCManager");
    let active = manager.join("6.0.0.39");
    let leftover = manager.join("6.0.2.30");
    for version in [&active, &leftover] {
        fs::create_dir_all(version).unwrap();
        fs::write(version.join("XiaomiPCManager.dll"), b"stub").unwrap();
        fs::write(version.join("uninstall.exe"), b"stub").unwrap();
    }
    let mut registry = Batch::default();
    registry.stage(
        Value {
            hive: Hive::Machine,
            key: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\XiaomiPCManager",
            name: "UninstallString",
        },
        None,
        Some(format!("\"{}\" /S", active.join("uninstall.exe").display())),
    );
    registry.commit_with(|| Ok(())).unwrap();
    assert_eq!(
        crate::install::manager_version_dir(&manager).unwrap(),
        active
    );

    let host = MockUninstallHost {
        program_data_mi: root.path().join("ProgramData"),
        local_appdata: root.path().join("LocalAppData"),
        main_removed: false,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    let error = UninstallPlan::from_roots(Some(&manager), None)
        .unwrap()
        .execute_with(
            &root.path().join("AIService"),
            &root.path().join("MiService"),
            &host,
        )
        .unwrap_err();
    assert!(error.to_string().contains("6.0.0.39"), "{error:#}");
    assert!(host.removed_services.borrow().is_empty());
    assert!(host.removed_checks.borrow().is_empty());
}

#[test]
fn aborted_main_uninstaller_does_not_delete_services_or_data() {
    let root = fixture_dir("cancel_cleanup");
    let install_root = root.join("XiaomiPCManager");
    let ver_dir = install_root.join("6.0.0.39");
    let program_data_mi = root.join("ProgramData").join("MI");
    let local_appdata = root.join("LocalAppData");
    fs::create_dir_all(&ver_dir).unwrap();
    fs::write(ver_dir.join("uninstall.exe"), b"stub").unwrap();
    fs::create_dir_all(program_data_mi.join("Lyra")).unwrap();
    fs::create_dir_all(program_data_mi.join("XiaoaiAgent")).unwrap();

    let host = MockUninstallHost {
        program_data_mi: program_data_mi.clone(),
        local_appdata,
        main_removed: false,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    let err = UninstallPlan::from_roots(Some(&install_root), None)
        .unwrap()
        .execute_with(&root.join("AIService"), &root.join("MiService"), &host)
        .unwrap_err();
    assert!(format!("{err:#}").contains("未确认完成"));
    assert!(host.removed_services.borrow().is_empty());
    assert!(host.removed_checks.borrow().is_empty());
    assert!(program_data_mi.join("Lyra").is_dir());
    assert!(program_data_mi.join("XiaoaiAgent").is_dir());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn confirmed_uninstall_preserves_unrelated_mi_data_and_nonempty_parent_temp() {
    let root = fixture_dir("scoped_cleanup");
    let install_root = root.join("XiaomiPCManager");
    let ver_dir = install_root.join("6.0.0.39");
    let program_data_mi = root.join("ProgramData").join("MI");
    let local_appdata = root.join("LocalAppData");
    let timi_temp = local_appdata.join("Temp").join("Timi Personal Computing");

    fs::create_dir_all(&ver_dir).unwrap();
    fs::write(ver_dir.join("uninstall.exe"), b"stub").unwrap();
    fs::create_dir_all(program_data_mi.join("Lyra")).unwrap();
    fs::create_dir_all(program_data_mi.join("XiaoaiAgent")).unwrap();
    fs::create_dir_all(timi_temp.join("XiaomiPCManagerTMPX")).unwrap();
    fs::create_dir_all(timi_temp.join("OtherTimiAppTMPX")).unwrap();

    let host = MockUninstallHost {
        program_data_mi: program_data_mi.clone(),
        local_appdata,
        main_removed: true,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    UninstallPlan::from_roots(Some(&install_root), None)
        .unwrap()
        .execute_with(&root.join("AIService"), &root.join("MiService"), &host)
        .unwrap();

    assert_eq!(
        &*host.removed_checks.borrow(),
        std::slice::from_ref(&install_root)
    );
    let services = host.removed_services.borrow();
    let position = |name: &str| services.iter().position(|s| s == name).unwrap();
    assert!(position("handoff_service") < position("micont_service"));
    assert!(position("micont_service") < position("MiService"));
    assert!(!program_data_mi.join("Lyra").exists());
    assert!(
        program_data_mi.join("XiaoaiAgent").is_dir(),
        "必须保留非小米电脑管家的兄弟产品数据目录"
    );
    assert!(!timi_temp.join("XiaomiPCManagerTMPX").exists());
    assert!(
        timi_temp.join("OtherTimiAppTMPX").is_dir(),
        "非空父目录 Timi Personal Computing 不应被误删"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nonzero_selfdelete_cleanup_failure_and_cancelled_subproduct_checks() {
    // 1. 退出码非 0 且自删仍必须判定失败，不得放行破坏性清理
    let dir1 = fixture_dir("r2_nonzero_selfdel");
    let exe1 = dir1.join("uninstall.exe");
    fs::write(&exe1, b"stub").unwrap();
    let res1 = run_product_uninstaller_with(&exe1, Duration::ZERO, |p| {
        fs::remove_file(p)?;
        Ok(Some(1))
    });
    assert!(res1.is_err());
    fs::remove_dir_all(dir1).unwrap();

    // 2. 服务删除失败时必须返回错误
    struct FailingCleanupHost {
        temp: PathBuf,
        removed: RefCell<Vec<String>>,
        fail_cleanup: bool,
    }
    impl UninstallHost for FailingCleanupHost {
        fn run_uninstaller(&self, exe: &Path) -> Result<bool> {
            if exe.starts_with(self.temp.join("AIService")) {
                return Ok(false);
            }
            run_product_uninstaller_with(exe, Duration::ZERO, |p| {
                fs::remove_file(p)?;
                Ok(Some(0))
            })
        }
        fn remove_service(&self, name: &str) -> Result<bool> {
            self.removed.borrow_mut().push(name.to_owned());
            if self.fail_cleanup {
                bail!("simulated service cleanup failure")
            }
            Ok(true)
        }
        fn remove_logon_check(&self, _root: &Path) -> Result<bool> {
            if self.fail_cleanup {
                bail!("simulated logon task failure");
            }
            Ok(true)
        }

        fn program_data_mi_dir(&self) -> PathBuf {
            self.temp.join("ProgramData").join("MI")
        }
        fn local_appdata_dir(&self) -> Option<PathBuf> {
            Some(self.temp.join("AppData"))
        }
        fn sleep_post_uninstall(&self) {}
    }

    let temp2 = fixture_dir("r2_cleanup_fail");
    for root in ["XiaomiPCManager", "AIService"] {
        let ver = temp2.join(root).join("6.0.0.39");
        fs::create_dir_all(&ver).unwrap();
        fs::write(ver.join("uninstall.exe"), b"stub").unwrap();
    }
    let host2 = FailingCleanupHost {
        temp: temp2.clone(),
        removed: RefCell::new(Vec::new()),
        fail_cleanup: true,
    };
    let recovery = temp2
        .join("XiaomiPCManager")
        .join(".mipcm_continuity_services");
    fs::write(&recovery, "version=1\nservice=micont_service|auto|").unwrap();
    let res2 = UninstallPlan::from_roots(Some(&temp2.join("XiaomiPCManager")), None)
        .unwrap()
        .execute_with(&temp2.join("AIService"), &temp2.join("MiService"), &host2);
    let err = format!("{:#}", res2.unwrap_err());
    assert!(err.contains("service cleanup failure") && err.contains("logon task failure"));
    assert!(recovery.is_file(), "清理失败时不得删除互联恢复数据");
    fs::remove_dir_all(temp2).unwrap();

    // 3. AIService 卸载取消时必须保留 AIService 数据、服务与 AIServiceTMPX
    let temp3 = fixture_dir("r2_cancel_sub");
    for root in ["XiaomiPCManager", "AIService"] {
        let ver = temp3.join(root).join("6.0.0.39");
        fs::create_dir_all(&ver).unwrap();
        fs::write(ver.join("uninstall.exe"), b"stub").unwrap();
    }
    for folder in [
        "ProgramData/MI/Lyra",
        "ProgramData/MI/AIService",
        "AppData/Temp/Timi Personal Computing/AIServiceTMPX",
    ] {
        let p = temp3.join(folder);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("file"), b"sample").unwrap();
    }
    let host3 = FailingCleanupHost {
        temp: temp3.clone(),
        removed: RefCell::new(Vec::new()),
        fail_cleanup: false,
    };
    UninstallPlan::from_roots(Some(&temp3.join("XiaomiPCManager")), None)
        .unwrap()
        .execute_with(&temp3.join("AIService"), &temp3.join("MiService"), &host3)
        .unwrap();
    assert!(temp3.join("ProgramData/MI/AIService/file").is_file());
    assert!(
        temp3
            .join("AppData/Temp/Timi Personal Computing/AIServiceTMPX/file")
            .is_file()
    );
    assert!(!host3.removed.borrow().iter().any(|n| n == "AIService"));
    fs::remove_dir_all(temp3).unwrap();
}

#[test]
fn continuity_cleanup_keeps_manager_services_and_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("PcContinuity");
    let version = root.join("2.0.0.1");
    let host = MockUninstallHost {
        program_data_mi: temp.path().join("ProgramData"),
        local_appdata: temp.path().join("LocalAppData"),
        main_removed: true,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("uninstall.exe"), b"fixture").unwrap();
    for name in ["PcContinuity", "AIService", "MiService", "XiaomiPcManager"] {
        fs::create_dir_all(host.program_data_mi.join(name)).unwrap();
    }
    let recovery = root.join(".mipcm_continuity_services");
    fs::write(&recovery, "version=1\nservice=micont_service|auto|").unwrap();
    let plan = UninstallPlan::from_roots(None, Some(&root)).unwrap();
    assert!(plan.description().contains("2.0.0.1"));
    assert!(!plan.description().contains("AIService"));
    plan.execute_with(&temp.path().join("ai"), &temp.path().join("mi"), &host)
        .unwrap();
    assert_eq!(&*host.removed_services.borrow(), PC_CONTINUITY_SERVICES);
    assert_eq!(&*host.removed_checks.borrow(), std::slice::from_ref(&root));
    assert!(!recovery.exists());
    assert!(!host.program_data_mi.join("PcContinuity").exists());
    for name in ["AIService", "MiService", "XiaomiPcManager"] {
        assert!(host.program_data_mi.join(name).is_dir());
    }
}

#[test]
fn confirmation_expires_if_the_product_folder_or_version_changes() {
    let temp = tempfile::tempdir().unwrap();
    let manager = temp.path().join("manager");
    let other = temp.path().join("other");
    let add_version = |root: &Path, number: &str| {
        let version = root.join(number);
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join("uninstall.exe"), b"fixture").unwrap();
    };
    for dir in [&manager, &other] {
        add_version(dir, "6.0.0.39");
    }
    let prepare = || UninstallPlan::from_roots(Some(&manager), None);
    assert!(prepare().unwrap().revalidate(prepare()).is_ok());
    for other_target in [
        UninstallPlan::from_roots(None, Some(&manager)),
        UninstallPlan::from_roots(Some(&other), None),
        UninstallPlan::from_roots(None, None),
        UninstallPlan::from_roots(Some(&manager), Some(&other)),
    ] {
        let error = prepare().unwrap().revalidate(other_target).unwrap_err();
        assert!(error.to_string().contains("重新确认"));
    }

    let confirmed = prepare().unwrap();
    assert!(confirmed.description().contains("6.0.0.39"));
    add_version(&manager, "6.0.2.47");
    let error = confirmed.revalidate(prepare()).unwrap_err();
    assert!(error.to_string().contains("重新确认"));
    fs::remove_file(manager.join("6.0.2.47/uninstall.exe")).unwrap();
    assert!(prepare().unwrap_err().to_string().contains("uninstall.exe"));
}

#[test]
fn file_cleanup_errors_are_reported_even_after_main_uninstall_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("PcContinuity");
    let version = root.join("2.0.0.1");
    let host = MockUninstallHost {
        program_data_mi: temp.path().join("ProgramData"),
        local_appdata: temp.path().join("LocalAppData"),
        main_removed: true,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("uninstall.exe"), b"fixture").unwrap();
    fs::create_dir_all(host.program_data_mi.join("PcContinuity")).unwrap();
    let unexpected_file = host.program_data_mi.join("Lyra");
    fs::write(&unexpected_file, b"keep").unwrap();
    let err = UninstallPlan::from_roots(None, Some(&root))
        .unwrap()
        .execute_with(&temp.path().join("ai"), &temp.path().join("mi"), &host)
        .unwrap_err();
    assert!(err.to_string().contains("主程序已卸载"));
    assert!(err.to_string().contains("Lyra"));
    assert_eq!(fs::read(unexpected_file).unwrap(), b"keep");
    assert!(!host.program_data_mi.join("PcContinuity").exists());
}

#[test]
fn unreadable_component_layout_preserves_its_service_and_data() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("XiaomiPCManager");
    let version = root.join("6.0.0.39");
    let host = MockUninstallHost {
        program_data_mi: temp.path().join("ProgramData"),
        local_appdata: temp.path().join("LocalAppData"),
        main_removed: true,
        main_exit_err: false,
        removed_services: RefCell::new(Vec::new()),
        removed_checks: RefCell::default(),
    };
    let ai = temp.path().join("AIService");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("uninstall.exe"), b"fixture").unwrap();
    fs::write(&ai, b"unexpected").unwrap();
    fs::create_dir_all(host.program_data_mi.join("AIService")).unwrap();
    let log = UninstallPlan::from_roots(Some(&root), None)
        .unwrap()
        .execute_with(&ai, &temp.path().join("mi"), &host)
        .unwrap();
    assert!(log.iter().any(|line| line.contains("已保留其服务和数据")));
    assert!(host.program_data_mi.join("AIService").is_dir());
    assert!(
        !host
            .removed_services
            .borrow()
            .iter()
            .any(|name| name == "AIService")
    );
}
