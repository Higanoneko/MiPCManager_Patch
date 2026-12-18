use super::*;
use crate::install::{self, pc_manager_installer};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "mipcm_ops_{label}_{}_{}",
        std::process::id(),
        nonce
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn locale_auto_resolution_uses_pc_continuity() {
    let continuity_root = fixture_root("locale_continuity");
    let version = continuity_root.join("1.1.2.36");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join(locale::TARGET_DLL), b"fixture").unwrap();

    let resolved = resolve_locale_dll_from_roots(None, Some(&continuity_root)).unwrap();

    assert_eq!(resolved, version.join(locale::TARGET_DLL));
    fs::remove_dir_all(continuity_root).unwrap();
}

#[test]
fn locale_auto_resolution_uses_hyperconnect_nested_layout() {
    let hyperconnect_root = fixture_root("locale_hyperconnect");
    let win32 = hyperconnect_root
        .join("2.0.0.429")
        .join("resources")
        .join("native-interconnect")
        .join("win32");
    fs::create_dir_all(&win32).unwrap();
    fs::write(win32.join(locale::TARGET_DLL), b"fixture").unwrap();

    let resolved = resolve_locale_dll_from_roots(None, Some(&hyperconnect_root)).unwrap();

    assert_eq!(resolved, win32.join(locale::TARGET_DLL));
    fs::remove_dir_all(hyperconnect_root).unwrap();
}

#[test]
fn full_features_are_unavailable_for_pc_continuity_only() {
    let continuity_root = fixture_root("full_feature_continuity");
    fs::create_dir_all(continuity_root.join("1.1.2.36")).unwrap();

    let error = resolve_full_version_dir_from_roots(None, Some(&continuity_root))
        .unwrap_err()
        .to_string();

    assert!(error.contains("暂时仅支持地区伪装"));
    fs::remove_dir_all(continuity_root).unwrap();
}

#[test]
fn explicit_full_feature_path_inside_pc_continuity_is_rejected() {
    let continuity_root = fixture_root("explicit_continuity");
    let version = continuity_root.join("1.1.2.36");
    fs::create_dir_all(&version).unwrap();

    let error = ensure_full_feature_path_supported(&version, Some(&continuity_root))
        .unwrap_err()
        .to_string();

    assert!(error.contains("暂时仅支持地区伪装"));
    fs::remove_dir_all(continuity_root).unwrap();
}

#[test]
fn manager_rejects_xiaoai_before_preparing_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe");
    fs::write(&path, b"fixture").unwrap();
    let error = install_from_path(&path).unwrap_err();
    assert!(error.to_string().contains("超级小爱"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn install_gating_rejects_coexisting_products() {
    use pc_manager_installer::InstallerKind;
    let manager_root = Path::new(r"C:\Program Files\MI\XiaomiPCManager");
    let continuity_root = Path::new(r"C:\Program Files\MI\PcContinuity");

    // 全新环境：两种产品都可安装。
    assert!(ensure_install_allowed(InstallerKind::XiaomiPcManager, None, None).is_ok());
    assert!(ensure_install_allowed(InstallerKind::PcContinuity, None, None).is_ok());

    // 已装小米互联：可继续安装/升级小米互联，但不允许再装小米电脑管家。
    assert!(
        ensure_install_allowed(InstallerKind::PcContinuity, None, Some(continuity_root)).is_ok()
    );
    let error = ensure_install_allowed(InstallerKind::XiaomiPcManager, None, Some(continuity_root))
        .unwrap_err()
        .to_string();
    assert!(error.contains("已安装小米互联"));

    // 已装小米电脑管家：可继续安装/升级，但不允许再装小米互联。
    assert!(
        ensure_install_allowed(InstallerKind::XiaomiPcManager, Some(manager_root), None).is_ok()
    );
    let error = ensure_install_allowed(InstallerKind::PcContinuity, Some(manager_root), None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("已安装小米电脑管家"));
}

#[test]
fn v6_patches_use_mismartshare_component_dir() {
    let root = fixture_root("v6_component");
    let version = root.join("6.0.2.19");
    let component = version.join(install::MISMART_SHARE_REL);
    fs::create_dir_all(&component).unwrap();
    fs::write(component.join(locale::TARGET_DLL), b"fixture").unwrap();

    let resolved = resolve_locale_dll_from_roots(Some(&root), None).unwrap();
    assert_eq!(resolved, component.join(locale::TARGET_DLL));
    let dir = resolve_component_dir_or(Some(version.clone())).unwrap();
    assert_eq!(dir, component);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_patches_stay_in_version_dir() {
    let root = fixture_root("legacy_component");
    let version = root.join("5.8.0.95");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join(locale::TARGET_DLL), b"fixture").unwrap();

    let resolved = resolve_locale_dll_from_roots(Some(&root), None).unwrap();
    assert_eq!(resolved, version.join(locale::TARGET_DLL));
    let dir = resolve_component_dir_or(Some(version.clone())).unwrap();
    assert_eq!(dir, version);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_component_dir_is_accepted() {
    let root = fixture_root("explicit_component");
    let component = root.join("6.0.2.19").join(install::MISMART_SHARE_REL);
    fs::create_dir_all(&component).unwrap();

    let dir = resolve_component_dir_or(Some(component.clone())).unwrap();
    assert_eq!(dir, component);

    fs::remove_dir_all(root).unwrap();
}
#[test]
fn hotkey_resolution_handles_version_root_and_mismartshare() {
    let root_direct = fixture_root("hotkey_direct");
    let v_direct = root_direct.join("6.0.0.39");
    let direct_js = v_direct.join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(direct_js.parent().unwrap()).unwrap();
    fs::write(&direct_js, b"js").unwrap();
    assert_eq!(hotkey_file_for_version(&v_direct), Some(direct_js));
    fs::remove_dir_all(root_direct).unwrap();

    let root_nested = fixture_root("hotkey_nested");
    let v_nested = root_nested.join("6.0.2.19");
    let nested_js = v_nested
        .join(install::MISMART_SHARE_REL)
        .join(hotkey::TARGET_RELATIVE_PATH);
    fs::create_dir_all(nested_js.parent().unwrap()).unwrap();
    fs::write(&nested_js, b"js").unwrap();
    assert_eq!(hotkey_file_for_version(&v_nested), Some(nested_js));
    fs::remove_dir_all(root_nested).unwrap();
}

#[test]
fn all_manager_versions_accept_device_spoof_and_components_do_not() {
    let root = tempfile::tempdir().unwrap();
    let version = root.path().join("6.0.0.39");
    let component = version.join(install::MISMART_SHARE_REL);
    let nested = component.join("bin").join("6.0.0.39");
    fs::create_dir_all(&nested).unwrap();
    let numeric = root.path().join("2026");
    fs::create_dir(&numeric).unwrap();
    let legacy = root.path().join("5.8.0.74");
    let future = root.path().join("7.0.0.1");
    fs::create_dir(&legacy).unwrap();
    fs::create_dir(&future).unwrap();
    for dir in [&version, &legacy, &future] {
        assert!(device::supported(dir), "{}", dir.display());
    }
    let previous = device::try_current_spoof_model().unwrap();
    for dir in [root.path(), &component, &nested, &numeric] {
        assert!(!device::supported(dir), "{}", dir.display());
        let err = apply_device("TM2430", Some(dir.to_owned()), true).unwrap_err();
        assert!(format!("{err:#}").contains("版本目录"));
        assert!(!dir.join(device::PROXY_DLL_NAME).exists());
    }
    assert_eq!(device::try_current_spoof_model().unwrap(), previous);
    for dir in [&version, &legacy, &future] {
        apply_device("TM2430", Some(dir.clone()), true).unwrap();
        assert!(device::proxy_is_current(dir), "{}", dir.display());
        assert_eq!(
            device::try_current_spoof_model().unwrap().as_deref(),
            Some("TM2430")
        );
    }
    device::restore_spoof_model(previous.as_deref()).unwrap();
}

#[test]
fn locale_restores_service_after_rolling_back_a_failed_restart() {
    let root = tempfile::tempdir().unwrap();
    let component = root
        .path()
        .join("6.0.0.39")
        .join(install::MISMART_SHARE_REL);
    fs::create_dir_all(&component).unwrap();
    let file = component.join(locale::TARGET_DLL);
    let before = crate::infra::bytes::utf16z(r"Control Panel\International\Geo");
    fs::write(&file, &before).unwrap();
    crate::infra::service::simulate_failed_restart(|| {
        // 手动管理进程时不应消耗服务的第一次启动。
        apply_locale(Some(file.clone()), "JP", true, true).unwrap();
        let before_change = fs::read(&file).unwrap();
        let err = revert_locale(Some(file.clone()), true, false).unwrap_err();
        assert!(format!("{err:#}").contains("模拟启动失败"));
        assert_eq!(fs::read(&file).unwrap(), before_change);
        let status = locale::current_state(&file).unwrap();
        assert_eq!(status.state, crate::patches::PatchState::Applied);
        assert!(status.detail.contains("当前用户=JP，系统服务=JP"));
    });
    revert_locale(Some(file.clone()), true, true).unwrap();
    assert_eq!(fs::read(&file).unwrap(), before);
}
