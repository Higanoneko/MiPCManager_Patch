//! 部署测试只使用内存包清单和独立临时目录。

use super::*;
use std::{
    cell::{Cell, RefCell},
    fs,
};

const SIGNED: Payload = Payload {
    msix: b"signed msix",
    der: b"test signer",
    pair: "6F93D197FAEB6D751A9B92C0CAC187329E5F17D007CAC5E7081165B739C044C6",
    expires: "2099-01-01",
    self_signed: true,
};

#[derive(Default)]
struct Fake {
    installed: RefCell<Option<Package>>,
    calls: Cell<usize>,
    fail_install: Cell<bool>,
    revoked: Cell<bool>,
    last_file: RefCell<PathBuf>,
    stuck: Cell<bool>,
}

impl Host for Fake {
    fn package(&self) -> Result<Option<Package>> {
        Ok(self.installed.borrow().clone())
    }
    fn trusted(&self, payload: Payload) -> Result<bool> {
        Ok(!self.revoked.get() && payload.der == SIGNED.der)
    }
    fn install(&self, path: &Path) -> Result<()> {
        self.last_file.replace(path.into());
        assert_eq!(fs::read(path)?, SIGNED.msix);
        self.calls.set(self.calls.get() + 1);
        if self.fail_install.get() {
            bail!("mock failure");
        }
        self.installed.replace(Some(Package {
            full_name: "owned package".into(),
            version: VERSION.into(),
            development: false,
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
        certificate: Some(Certificate {
            sha256: "ABCD".into(),
            trust: Trust::Trusted,
            self_signed: true,
            expires: SIGNED.expires,
        }),
        pending_cleanup: false,
        client: Some(super::super::Client {
            launcher: "fixture".into(),
            receivers: vec![],
            native_menu: false,
        }),
    }
}

#[test]
fn signed_package_is_transient_and_registration_is_idempotent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let host = Fake::default();
    assert_eq!(
        install(&host, &ready(), Some(SIGNED))?,
        PatchOutcome::Patched
    );
    assert!(!host.last_file.borrow().exists());
    assert_eq!(
        install(&host, &ready(), Some(SIGNED))?,
        PatchOutcome::AlreadyPatched
    );
    assert_eq!(host.calls.get(), 1);
    assert!(remove(&host, dir.path())?);
    assert!(!remove(&host, dir.path())?);
    host.fail_install.set(true);
    assert!(install(&host, &ready(), Some(SIGNED)).is_err());
    assert!(!host.last_file.borrow().exists());
    Ok(())
}

#[test]
fn developer_mode_must_not_bypass_trust() {
    let host = Fake::default();
    let mut status = ready();
    status.certificate.as_mut().unwrap().trust = Trust::NeedsConsent;
    let error = install(&host, &status, Some(SIGNED)).unwrap_err();
    assert!(error.to_string().contains("ABCD"));
    assert_eq!(host.calls.get(), 0);
}

#[test]
fn signed_payload_without_a_pinned_certificate_cannot_be_deployed() {
    let host = Fake::default();
    for status in [
        Status {
            certificate: None,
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
            supported: false,
            ..ready()
        },
    ] {
        assert!(install(&host, &status, Some(SIGNED)).is_err());
    }
    let mut blocked = ready();
    blocked.certificate.as_mut().unwrap().trust = Trust::Blocked("expired".into());
    assert!(install(&host, &blocked, Some(SIGNED)).is_err());
    assert!(install(&host, &ready(), None).is_err());
    assert_eq!(host.calls.get(), 0);
}

#[test]
fn changed_package_cannot_be_staged_even_if_the_original_certificate_is_trusted() {
    let host = Fake::default();
    let changed = Payload {
        msix: b"modified msix",
        ..SIGNED
    };
    assert!(install(&host, &ready(), Some(changed)).is_err());
    assert!(host.last_file.borrow().as_os_str().is_empty());
}

#[test]
fn stale_trust_or_different_signer_cannot_release_a_package() {
    let host = Fake::default();
    let other = Payload {
        der: b"other signer",
        ..SIGNED
    };
    assert!(install(&host, &ready(), Some(other)).is_err());
    host.revoked.set(true);
    assert!(install(&host, &ready(), Some(SIGNED)).is_err());
    assert_eq!(host.calls.get(), 0);
}

#[test]
fn legacy_development_registration_can_only_be_restored_in_its_own_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Mi Drop #中文");
    fs::create_dir(&root)?;
    let hash = format!("{:x}\n", Sha256::digest(b"original"));
    fs::write(root.join("MiPCM.sha256"), hash.repeat(6))?;
    fs::write(root.join(MANIFEST), b"original")?;
    fs::write(root.join("MiDropShare.exe"), b"changed")?;
    fs::write(root.join("external"), b"preserve")?;
    let host = Fake::default();
    host.installed.replace(Some(Package {
        full_name: "owned package".into(),
        version: VERSION.into(),
        development: true,
        healthy: true,
        path: root.clone(),
    }));
    assert!(install(&host, &ready(), Some(SIGNED)).is_err());
    assert!(remove(&host, dir.path()).is_err());
    assert_eq!(host.calls.get(), 0);
    host.stuck.set(true);
    assert!(remove(&host, &root).is_err());
    assert!(root.join(MANIFEST).exists());
    host.stuck.set(false);
    assert!(remove(&host, &root).is_err());
    assert!(root.join(MANIFEST).exists());
    assert_eq!(fs::read(root.join("MiDropShare.exe"))?, b"changed");
    fs::write(root.join("MiDropShare.exe"), b"original")?;
    assert!(remove(&host, &root)?);
    assert!(!root.join(MANIFEST).exists());
    assert_eq!(fs::read(root.join("external"))?, b"preserve");
    assert!(!remove(&host, &root)?);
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
        "<Logo>Logo.png</Logo>",
        r#"Square44x44Logo="Logo.png""#,
        r#"Square150x150Logo="Logo.png""#,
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
}
