//! MIPCPlus 核心库，服务于小米电脑管家、小米互联和超级小爱。
//!
//! 命令行、终端菜单和图形界面共用 [`ops`] 的状态查询、补丁计划、安装和卸载入口。
//! 管家 6.0 的控制中心和互联地区可独立操作。旧版机型数据见 [`devicelist`]。

pub mod devicelist;
pub mod i18n;
pub mod infra;
pub mod patches;

pub mod elevate;
pub mod ops;

pub mod install;
pub mod uninstall;
