//! 通用文件格式和 Windows 基础设施。
//!
//! [`pe`] 和 [`dotnet`] 解析 PE 映像与托管元数据，[`bytes`] 负责字节定位。
//! Windows 支持包括注册表、应用包、网络、计划任务和服务管理。

pub mod bytes;
pub mod dotnet;
pub mod pe;
pub mod registry;

#[cfg(windows)]
pub(crate) mod appx;
#[cfg(windows)]
pub(crate) mod certificate;
#[cfg(windows)]
pub(crate) mod com;
#[cfg(windows)]
pub(crate) mod http;
pub(crate) mod lock;
#[cfg(windows)]
pub(crate) mod network;
#[cfg(windows)]
pub(crate) mod scheduler;
pub(crate) mod service;
#[cfg(windows)]
pub(crate) mod system;
