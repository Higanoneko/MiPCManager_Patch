//! 按功能组织补丁，通用文件和字节处理由 [`crate::install`] 与 [`crate::infra`] 提供。
//!
//! - [`continuity`] 配置局域网互联服务的启动顺序与登录检查。
//! - [`control_center`] 解锁管家 6.0 的控制中心功能，保留真实机型。
//! - [`phone_drive`] 解锁管家 6.0 的手机盘运行时门控，保留真实机型。
//! - [`locale`] 处理管家 6.0、旧版管家和独立互联的地区设置。
//! - [`midrop`] 为小米互传提供 Windows 11 右键菜单和系统分享入口。
//! - [`device`] 提供安装阶段设备代理和全版本运行期设备伪装。
//! - `installer_launcher` 是管家/互联安装包的唯一启动通道，负责部署代理并启动。
//! - [`camera`] 处理旧版管家的摄像头误报。
//! - [`hotkey`] 支持在快捷键设置页使用鼠标按键。
//! - [`audio`] 管理音频流转广播模式与 Wi-Fi 本地子网路由。
//! - [`ai`] 维护超级小爱的安装与运行组件。

pub mod ai;
pub mod audio;
pub mod camera;
pub mod continuity;
pub mod control_center;
pub mod device;
pub mod hotkey;
pub(crate) mod installer_launcher;
pub mod locale;
pub mod midrop;
pub mod phone_drive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Patched,
    AlreadyPatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchState {
    Missing,
    Original,
    Applied,
    Partial,
    Incompatible,
    External,
    NeedsRecovery,
}

impl PatchState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "未安装",
            Self::Original => "未应用",
            Self::Applied => "已应用",
            Self::Partial => "部分应用",
            Self::Incompatible => "版本不兼容",
            Self::External => "外部修改或备份不匹配",
            Self::NeedsRecovery => "需恢复（原件缺失或不可用）",
        }
    }
}
