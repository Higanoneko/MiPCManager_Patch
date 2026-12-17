//! Windows 11 资源管理器和共享面板中的小米互传。客户端仍负责选择设备和传输。

mod client;
pub use client::{Client, detect_client};
#[cfg(windows)]
mod deploy;
#[cfg(windows)]
mod payload;
#[cfg(windows)]
pub use deploy::{apply, current_state, revert};

#[cfg(not(windows))]
use super::PatchOutcome;
#[cfg(not(windows))]
use anyhow::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribution {
    Missing,
    Development,
    Signed,
}

#[derive(Debug)]
pub struct LocalCertificate {
    pub sha256: String,
    pub trusted: bool,
}

/// 包注册与客户端可用性独立，卸载管家后仍能撤销菜单。
#[derive(Debug)]
pub struct Status {
    pub installed: Option<String>,
    pub healthy: bool,
    pub legacy: bool,
    pub supported: bool,
    pub developer_mode: bool,
    pub distribution: Distribution,
    pub local_certificate: Option<LocalCertificate>,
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
