//! 只读探测。状态查询不负责关闭或启动任何进程。

use super::hotkey_file_for_version;
use crate::{
    install::{self, xiaoai_installer},
    patches::{ai, audio, camera, device, hotkey, locale},
};
use std::path::Path;

// ===================== 探测 / 可用性 =====================

/// 是否探测到完整版小米电脑管家（决定摄像头/音频/设备伪装是否可用）。
pub fn full_features_available() -> bool {
    install::find_install_root().is_some()
}

/// 是否探测到任一版本的超级小爱。
pub fn xiaoai_available() -> bool {
    install::find_xiaoai_root()
        .and_then(|root| xiaoai_installer::latest_version_dir(&root).ok())
        .is_some()
}

// ===================== 状态汇总 =====================

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSupport {
    #[default]
    Unavailable,
    Legacy,
    RestoreOnly,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Features {
    pub manager: bool,
    pub control_center: bool,
    pub camera: bool,
    pub device: DeviceSupport,
    pub xiaoai: bool,
}

impl Features {
    fn for_manager(version: &Path) -> Self {
        let device = if device::supported(version) {
            DeviceSupport::Legacy
        } else if device::proxy_is_current(version) {
            DeviceSupport::RestoreOnly
        } else {
            DeviceSupport::Unavailable
        };
        Self {
            manager: true,
            control_center: install::is_manager_60(version)
                && version
                    .join(crate::patches::control_center::TARGET_DLL)
                    .is_file(),
            camera: install::ManagerSeries::from_dir(version) == install::ManagerSeries::Legacy,
            device,
            xiaoai: false,
        }
    }
}

/// 一次探测同时生成可用操作和状态文本，避免在前端刷新途中选中不同版本。
#[derive(Default)]
pub struct InstallationStatus {
    pub features: Features,
    pub lines: Vec<String>,
}

pub fn status_lines() -> Vec<String> {
    installation_status().lines
}

pub fn installation_status() -> InstallationStatus {
    let mut status = InstallationStatus::default();
    let out = &mut status.lines;
    out.push("== 小米电脑管家 / 超级小爱补丁状态 ==".to_string());
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    let xiaoai_root = install::find_xiaoai_root();
    if manager_root.is_none() && continuity_root.is_none() && xiaoai_root.is_none() {
        out.push("未探测到安装目录（可用 --dll/--dir 手动指定）。".to_string());
        return status;
    }
    if let Some(root) = manager_root {
        out.push(String::new());
        out.push("-- XiaomiPCManager (全功能)--".to_string());
        push_full_installation_status(&root, out, &mut status.features);
    }
    if let Some(root) = continuity_root {
        out.push(String::new());
        out.push("-- 小米互联 / 互联互通（HyperConnect / PcContinuity，仅地区伪装）--".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match install::latest_version_dir(&root) {
            Ok(version) => {
                out.push(format!("最新版本目录：{}", version.display()));
                let component = install::component_dir(&version);
                out.push(format!("组件目录：{}", component.display()));
                push_locale_status(&component.join(locale::TARGET_DLL), out);
                out.push("  其他功能：当前产品仅支持地区伪装".to_string());
            }
            Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
        }
    }
    if let Some(root) = xiaoai_root {
        out.push(String::new());
        out.push("-- 超级小爱 --".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match xiaoai_installer::latest_version_dir(&root) {
            Ok(version) => {
                status.features.xiaoai = true;
                out.push(format!("最新版本目录：{}", version.display()));
                out.push(format!(
                    "  {}: {}",
                    ai::PROXY_DLL_NAME,
                    if ai::current_state(&version) {
                        "已就位"
                    } else {
                        "未就位"
                    }
                ));
            }
            Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
        }
    }
    status
}

fn push_full_installation_status(root: &Path, out: &mut Vec<String>, features: &mut Features) {
    out.push(format!("安装根目录：{}", root.display()));
    match install::manager_version_dir(root) {
        Ok(version) => {
            *features = Features::for_manager(&version);
            let is_v6 = install::is_v6_or_newer(&version);
            let component = install::component_dir(&version);
            out.push(format!("当前版本目录：{}", version.display()));
            out.push(format!(
                "组件目录：{}（{}）",
                component.display(),
                if is_v6 {
                    "6.0+ MiSmartShare 布局"
                } else {
                    "旧版布局"
                }
            ));
            push_locale_status(&component.join(locale::TARGET_DLL), out);
            if install::is_manager_60(&version) {
                let path = version.join(crate::patches::control_center::TARGET_DLL);
                match super::describe_control_center(&path, false) {
                    Ok(lines) => out.extend(lines),
                    Err(e) => out.push(format!("  控制中心读取失败：{e:#}")),
                }
            }
            if is_v6 {
                out.push("  摄像头弹窗补丁：6.0 及以上版本不再需要".to_string());
            } else {
                let state = camera::current_state(&component.join(camera::TARGET_DLL))
                    .map(|s| s.label().to_owned())
                    .unwrap_or_else(|e| format!("读取失败：{e}"));
                out.push(format!("  摄像头弹窗补丁：{state}"));
            }
            let hotkey_state = if let Some(hotkey_path) = hotkey_file_for_version(&version) {
                hotkey::current_state(&hotkey_path)
                    .map(|state| state.label().to_string())
                    .unwrap_or_else(|error| format!("读取失败：{error}"))
            } else {
                "目标文件不存在".to_string()
            };
            out.push(format!("  鼠标快捷键: {hotkey_state}"));
            out.push("  -- 音频流转广播模式 --".to_string());
            for (file, state) in audio::current_state(&component) {
                out.push(format!("     {file}: {state}"));
            }
            out.push(format!(
                "     Wi-Fi 本地路由: {}",
                audio::wifi_route_state(&component)
            ));
            if features.device != DeviceSupport::Legacy {
                if features.device == DeviceSupport::RestoreOnly {
                    out.push("  检测到旧机型代理，可用 device revert 还原。".into());
                }
                return;
            }
            out.push("  -- 设备伪装（版本目录） --".to_string());
            let (dll_ok, model) = device::current_state(&version);
            out.push(format!(
                "     msimg32.dll: {} | 注册表机型: {}",
                if dll_ok { "已就位" } else { "未就位" },
                model.unwrap_or_else(|| "未设置".to_string())
            ));
        }
        Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
    }
}

fn push_locale_status(path: &Path, out: &mut Vec<String>) {
    out.push(
        super::describe_locale(path).unwrap_or_else(|error| format!("  地区状态不可读：{error:#}")),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn version_and_files_determine_visible_actions() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("5.8.0.74");
        let new = dir.path().join("6.0.2.30");
        let future = dir.path().join("6.1.0.0");
        for path in [&old, &new, &future] {
            fs::create_dir(path).unwrap();
        }
        // 旧版也可能包含同名 DLL。版本选择不应受这个文件是否存在影响。
        fs::write(old.join("XiaomiPCManager.dll"), b"legacy").unwrap();
        let legacy = Features::for_manager(&old);
        assert!(legacy.camera);
        assert_eq!(legacy.device, DeviceSupport::Legacy);
        assert!(!legacy.control_center);
        assert!(!Features::for_manager(&new).control_center);
        for path in [&new, &future] {
            fs::write(path.join("XiaomiPCManager.dll"), b"fixture").unwrap();
            fs::write(path.join(device::PROXY_DLL_NAME), b"unrelated").unwrap();
            let features = Features::for_manager(path);
            assert_eq!(features.control_center, path == &new);
            assert!(!features.camera);
            assert_eq!(features.device, DeviceSupport::Unavailable);
        }
    }
}
