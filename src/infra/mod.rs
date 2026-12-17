//! 通用文件格式和 Windows 基础设施。
//!
//! [`pe`] 和 [`dotnet`] 解析 PE 映像与托管元数据，[`bytes`] 负责字节定位。
//! Windows 支持包括 [`registry`]、[`powershell`] 及内部的服务状态管理。

pub mod bytes;
pub mod dotnet;
pub mod pe;
pub mod powershell;
pub mod registry;

#[cfg(windows)]
pub(crate) mod appx;
#[cfg(windows)]
pub(crate) mod certificate;
pub(crate) mod lock;
pub(crate) mod service;
