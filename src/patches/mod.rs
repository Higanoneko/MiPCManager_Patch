//! 补丁模块集合。
//!
//! 将各项补丁模块统一收纳至此：
//! - [`ai`]：超级小爱安装 / 运行代理（userenv.dll）
//! - [`locale`]：地区伪装（micont_rtm.dll 字节补丁 + 注册表）
//! - [`camera`]：摄像头弹窗抑制（PcControlCenter.dll .NET 方法体注入）
//! - [`hotkey`]：快捷键设置页鼠标按键支持（dist/static/js/main.js）
//! - [`audio`]：音频流转广播模式（IfType 补丁 + Wi-Fi 本地子网路由）
//! - [`device`]：设备伪装（代理 DLL 释放 + 注册表机型）
//!
//! 内部实现已切换至 [`crate::infra`] 公共工具。

pub mod ai;
pub mod audio;
pub mod camera;
pub mod control_center;
pub mod device;
pub mod hotkey;
pub(crate) mod legacy_installer;
pub mod locale;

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
