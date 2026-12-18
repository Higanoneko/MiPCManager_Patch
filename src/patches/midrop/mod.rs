//! Windows 11 资源管理器和共享面板中的小米互传。客户端仍负责选择设备和传输。

mod client;
pub use client::{Client, detect_client};
#[cfg(windows)]
pub(crate) const LEGACY_NAME: &str = "5f71dad9-3e77-4ada-9fad-12c2e761288f";
#[cfg(windows)]
pub(crate) const LEGACY_PUBLISHER: &str = "CN=cnbluefire";
#[cfg(windows)]
mod deploy;
#[cfg(windows)]
mod payload;
#[cfg(windows)]
pub use deploy::{apply, current_state, revert};
#[cfg(windows)]
pub(crate) use deploy::{certificate, trust_certificate};

#[cfg(not(windows))]
use super::PatchOutcome;
#[cfg(not(windows))]
use anyhow::Result;

#[derive(Debug, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    NeedsConsent,
    Blocked(String),
}

#[derive(Debug)]
pub struct Certificate {
    pub sha256: String,
    pub expires: &'static str,
    pub self_signed: bool,
    pub trust: Trust,
}

#[cfg(not(windows))]
pub(crate) fn certificate() -> Option<Certificate> {
    None
}
#[cfg(not(windows))]
pub(crate) fn trust_certificate(_sha256: &str) -> Result<PatchOutcome> {
    anyhow::bail!("MiDropExt 仅支持 Windows 11 x64")
}

/// 包注册与客户端可用性独立，卸载管家后仍能撤销菜单。
#[derive(Debug)]
pub struct Status {
    pub installed: Option<String>,
    /// MiPCM Patch 3.0 测试版。与 cnbluefire 的独立扩展分开处理。
    pub previous: Option<String>,
    pub healthy: bool,
    pub legacy: bool,
    pub supported: bool,
    pub certificate: Option<Certificate>,
    pub client: Option<Client>,
    pub pending_cleanup: bool,
}

#[cfg(not(windows))]
pub fn current_state() -> Result<Status> {
    anyhow::bail!("MiDropExt 仅支持 Windows 11 x64")
}
#[cfg(not(windows))]
pub fn apply() -> Result<PatchOutcome> {
    anyhow::bail!("MiDropExt 仅支持 Windows 11 x64")
}
#[cfg(not(windows))]
pub fn revert() -> Result<bool> {
    anyhow::bail!("MiDropExt 仅支持 Windows 11 x64")
}
