//! 部署测试只使用内存包清单和独立临时目录。

use super::*;
use std::{
    cell::{Cell, RefCell},
    fs,
};

const DEV: Payload = Payload {
    mode: Distribution::Development,
    data: &[b"manifest", b"dll", b"exe", b"icon", b"logo", b"notice"],
};
const SIGNED: Payload = Payload {
    mode: Distribution::Signed,
    data: &[b"signed msix"],
};

#[derive(Default)]
struct Fake {
    installed: RefCell<Option<Package>>,
    calls: Cell<usize>,
    fail_install: Cell<bool>,
    stuck: Cell<bool>,
}

impl Host for Fake {
    fn package(&self) -> Result<Option<Package>> {
        Ok(self.installed.borrow().clone())
    }
    fn install(&self, path: &Path, development: bool) -> Result<()> {
        self.calls.set(self.calls.get() + 1);
        if self.fail_install.get() {
            bail!("mock failure");
        }
        let payload = if development { DEV } else { SIGNED };
        assert_eq!(fs::read(path)?, payload.data[0]);
        self.installed.replace(Some(Package {
            full_name: "owned package".into(),
            version: VERSION.into(),
            development,
            healthy: true,
            path: path.parent().unwrap().into(),
        }));
        Ok(())
    }
    fn remove(&self, name: &str) -> Result<()> {
        assert_eq!(name, "owned package");
        self.calls.set(self.calls.get() + 1);
        if !self.stuck.get() {
            self.installed.take();
        }
        Ok(())
    }
}

fn ready() -> Status {
    Status {
        installed: None,
        healthy: true,
        legacy: false,
        supported: true,
        developer_mode: true,
        distribution: Distribution::Development,
        local_certificate: None,
        pending_cleanup: false,
        client: Some(super::super::Client {
            launcher: "fixture".into(),
            receivers: vec![],
            native_menu: false,
        }),
    }
}

#[test]
fn development_registration_is_idempotent_and_removal_only_cleans_our_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Mi Drop #中文");
    let host = Fake::default();
    assert_eq!(install(&host, &root, &ready(), DEV)?, PatchOutcome::Patched);
    assert_eq!(
        install(&host, &root, &ready(), DEV)?,
        PatchOutcome::AlreadyPatched
    );
    assert_eq!(host.calls.get(), 1);
    let extra = root.join("external");
    fs::write(&extra, b"preserve")?;
    host.stuck.set(true);
    assert!(remove(&host, &root).is_err());
    assert!(payload::matches(&root, DEV)?);
    host.stuck.set(false);
    assert!(remove(&host, &root)?);
    assert!(!remove(&host, &root)?);
    assert_eq!(fs::read(extra)?, b"preserve");
    assert!(!root.join(MANIFEST).exists());
    Ok(())
}

#[test]
fn disabled_development_mode_legacy_or_missing_client_do_not_stage_any_files() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let root = parent.path().join("absent");
    let host = Fake::default();
    for status in [
        Status {
            developer_mode: false,
            ..ready()
        },
        Status {
            legacy: true,
            ..ready()
        },
        Status {
            client: None,
            ..ready()
        },
        Status {
            distribution: Distribution::Missing,
            ..ready()
        },
        Status {
            supported: false,
            ..ready()
        },
    ] {
        assert!(install(&host, &root, &status, DEV).is_err());
        assert!(!root.exists());
    }
    assert_eq!(host.calls.get(), 0);
    let status = Status {
        developer_mode: false,
        distribution: Distribution::Signed,
        ..ready()
    };
    install(&host, &root, &status, SIGNED)?;
    assert!(!host.package()?.unwrap().path.exists());
    assert!(!root.exists());
    assert!(remove(&host, &root)?);
    Ok(())
}

#[test]
fn self_signed_release_needs_its_exact_certificate_even_with_developer_mode() -> Result<()> {
    use super::super::LocalCertificate;
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("MiDropExt");
    let host = Fake::default();
    let mut status = Status {
        distribution: Distribution::Signed,
        local_certificate: Some(LocalCertificate {
            sha256: "ABCD".into(),
            trusted: false,
        }),
        ..ready()
    };
    let error = install(&host, &root, &status, SIGNED).unwrap_err();
    assert!(error.to_string().contains("ABCD"));
    assert_eq!(host.calls.get(), 0);
    assert!(!root.exists());
    status.developer_mode = false;
    status.local_certificate.as_mut().unwrap().trusted = true;
    assert_eq!(
        install(&host, &root, &status, SIGNED)?,
        PatchOutcome::Patched
    );
    assert!(!root.exists());
    assert!(remove(&host, &root)?);
    Ok(())
}

#[test]
fn failed_registration_rolls_back_new_files_but_keeps_prior_or_external_content() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let root = parent.path().join("layout");
    let host = Fake::default();
    host.fail_install.set(true);
    assert!(install(&host, &root, &ready(), DEV).is_err());
    assert!(!root.exists());
    payload::stage(&root, DEV)?;
    assert!(install(&host, &root, &ready(), DEV).is_err());
    assert!(payload::matches(&root, DEV)?);
    fs::write(root.join("MiDropShare.exe"), b"external")?;
    assert!(remove(&host, &root).is_err());
    assert_eq!(fs::read(root.join(MANIFEST))?, b"manifest");
    assert_eq!(fs::read(root.join("MiDropShare.exe"))?, b"external");
    assert!(install(&host, &root, &ready(), DEV).is_err());
    assert_eq!(host.calls.get(), 2);
    Ok(())
}

#[test]
fn unrelated_install_location_is_never_adopted_or_removed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = Fake::default();
    install(&host, &dir.path().join("other"), &ready(), DEV)?;
    let root = dir.path().join("expected");
    assert!(install(&host, &root, &ready(), DEV).is_err());
    assert!(remove(&host, &root).is_err());
    assert_eq!(host.calls.get(), 1);
    Ok(())
}

#[test]
fn sdk_manifest_binds_our_identity_and_never_reuses_the_legacy_class() {
    let manifest = include_str!("../../../../midrop/AppxManifest.xml");
    for part in [
        NAME,
        PUBLISHER,
        VERSION,
        "windows.fileExplorerContextMenus",
        "windows.shareTarget",
        "StorageItems",
    ] {
        assert!(manifest.contains(part), "missing {part}");
    }
    assert!(!manifest.contains(LEGACY));
    assert!(
        !manifest
            .to_ascii_lowercase()
            .contains(super::super::Client::COMMAND.trim_matches(['{', '}']))
    );
    #[cfg(midrop_layout)]
    {
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path().join("emb");
        payload::stage(&root, EMBEDDED).unwrap();
        assert_eq!(fs::read(root.join(MANIFEST)).unwrap(), manifest.as_bytes());
        for file in ["MiDropShare.exe", "mipcm_midrop.dll"] {
            assert!(fs::read(root.join(file)).unwrap().starts_with(b"MZ"));
        }
        assert!(payload::clean(&root).unwrap());
    }
}
