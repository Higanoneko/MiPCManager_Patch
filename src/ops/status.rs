//! 只读探测。状态查询不负责关闭或启动任何进程。

use super::hotkey_file_for_version;
use crate::{
    install::{self, diagnostics, xiaoai_installer},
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
    pub midrop: super::MiDropSupport,
    pub continuity: bool,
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
            midrop: super::MiDropSupport::Hidden,
            manager: true,
            continuity: false,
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
    pub controls: Vec<super::ControlFeature>,
    pub features: Features,
    pub installers: Vec<install::InstallerCandidate>,
    pub lines: Vec<String>,
}

pub fn status_lines() -> Vec<String> {
    installation_status().lines
}

pub fn installation_status() -> InstallationStatus {
    let start = std::time::Instant::now();
    let status = detect_installation();
    let features = status.features;
    diagnostics::record(
        "detection.completed",
        serde_json::json!({
            "elapsed_ms": start.elapsed().as_millis() as u64,
            "features": {
                "manager": features.manager, "continuity": features.continuity,
                "xiaoai": features.xiaoai, "camera": features.camera,
                "control_center": features.control_center,
                "device": format!("{:?}", features.device),
                "midrop": format!("{:?}", features.midrop),
            },
            "controls": status.controls,
            "installers": status.installers.iter().map(|entry| serde_json::json!({
                "family": entry.family, "path": entry.path.to_string_lossy(),
            })).collect::<Vec<_>>(),
        }),
    );
    status
}

fn detect_installation() -> InstallationStatus {
    let mut status = InstallationStatus::default();
    match super::patcher_dir()
        .and_then(|dir| install::discover_installers(&dir))
        .inspect_err(|e| diagnostics::detection_error("installers", e))
    {
        Ok(candidates) => status.installers = candidates,
        Err(error) => status
            .lines
            .push(format!("读取同目录安装包失败：{error:#}")),
    }
    let out = &mut status.lines;
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    let xiaoai_root = install::find_xiaoai_root();
    diagnostics::record(
        "detection.roots",
        serde_json::json!({
            "manager": manager_root.as_deref().map(Path::to_string_lossy),
            "continuity": continuity_root.as_deref().map(Path::to_string_lossy),
            "xiaoai": xiaoai_root.as_deref().map(Path::to_string_lossy),
        }),
    );
    // 同一次探测提供摘要和详情。摘要置顶，不让长指纹和路径挤走版本与功能状态。
    let mut midrop_details = Vec::new();
    match super::midrop::probe().inspect_err(|e| diagnostics::detection_error("midrop", e)) {
        Ok((support, lines)) if support != super::MiDropSupport::Hidden => {
            status.features.midrop = support;
            let mut lines = lines.into_iter();
            out.extend(lines.next());
            midrop_details.extend(lines);
        }
        Ok(_) => {}
        Err(error) => out.push(format!("MiDropExt：无法读取扩展状态（{error:#}）")),
    }
    if manager_root.is_none() && continuity_root.is_none() && xiaoai_root.is_none() {
        out.extend(midrop_details);
        out.push("未探测到安装目录（可用 --dll/--dir 手动指定）。".to_string());
        return status;
    }
    let network_root =
        super::continuity_root(None, manager_root.as_deref(), continuity_root.as_deref());
    let has_product = manager_root.is_some() || continuity_root.is_some();
    if let Some(root) = manager_root {
        push_full_installation_status(&root, out, &mut status.features, &mut status.controls);
    }
    if let Some(root) = continuity_root {
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push("-- 小米互联 / 互联互通（HyperConnect / PcContinuity）--".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match install::latest_version_dir(&root)
            .inspect_err(|e| diagnostics::detection_error("continuity.version", e))
        {
            Ok(version) => {
                out.push(format!("最新版本目录：{}", version.display()));
                let component = install::component_dir(&version);
                out.push(format!("组件目录：{}", component.display()));
                push_locale_status(&component.join(locale::TARGET_DLL), out);
            }
            Err(error) => out.push(format!("（无法确定版本目录：{error}）")),
        }
    }
    if has_product {
        out.push(String::new());
        match network_root
            .and_then(|root| crate::patches::continuity::current_state(&root))
            .inspect_err(|e| diagnostics::detection_error("continuity.state", e))
        {
            Ok(network) => {
                status.features.continuity = network.available;
                out.extend(network.lines);
            }
            Err(error) => out.push(format!("局域网互联：无法读取状态（{error:#}）")),
        }
    }
    if let Some(root) = xiaoai_root {
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push("-- 超级小爱 --".to_string());
        out.push(format!("安装根目录：{}", root.display()));
        match xiaoai_installer::latest_version_dir(&root)
            .inspect_err(|e| diagnostics::detection_error("xiaoai.version", e))
        {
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
    if !midrop_details.is_empty() {
        out.push(String::new());
        out.push("-- 小米互传详情 --".into());
        out.extend(midrop_details);
    }
    status
}

fn push_full_installation_status(
    root: &Path,
    out: &mut Vec<String>,
    features: &mut Features,
    controls: &mut Vec<super::ControlFeature>,
) {
    let version = match install::manager_version_dir(root) {
        Ok(path) => path,
        Err(error) => {
            diagnostics::detection_error("manager.version", &error);
            out.push(format!("小米电脑管家版本不可用：{error}"));
            out.push(format!("安装根目录：{}", root.display()));
            return;
        }
    };
    *features = Features {
        midrop: features.midrop,
        ..Features::for_manager(&version)
    };
    let series = install::ManagerSeries::from_dir(&version);
    let component = install::component_dir(&version);
    let hotkey_path = hotkey_file_for_version(&version);
    diagnostics::record(
        "detection.manager",
        serde_json::json!({
            "version_dir": version.to_string_lossy(), "series": format!("{series:?}"),
            "component_dir": component.to_string_lossy(),
            "component_exists": component.is_dir(),
            "settings_file": hotkey_path.as_deref().map(Path::to_string_lossy),
        }),
    );
    let number = version.file_name().unwrap_or_default().to_string_lossy();
    out.push(format!("XiaomiPCManager {number}"));
    push_locale_status(&component.join(locale::TARGET_DLL), out);
    if series == install::ManagerSeries::V6_0 {
        let path = version.join(crate::patches::control_center::TARGET_DLL);
        match super::describe_control_center(&path, false) {
            Ok((lines, choices)) => {
                out.extend(lines);
                *controls = choices;
            }
            Err(e) => out.push(format!("  控制中心读取失败：{e:#}")),
        }
    }
    if features.camera {
        let state = camera::current_state(&component.join(camera::TARGET_DLL))
            .map(|s| s.label().to_owned())
            .unwrap_or_else(|e| format!("读取失败：{e}"));
        out.push(format!("  摄像头弹窗补丁：{state}"));
    }
    let hotkey_state = if let Some(hotkey_path) = hotkey_path {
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
    match features.device {
        DeviceSupport::Legacy => {
            let (dll_ok, model) = device::current_state(&version);
            out.push(format!(
                "  设备伪装：{} | 注册表机型：{}",
                if dll_ok { "已就位" } else { "未就位" },
                model.unwrap_or_else(|| "未设置".to_string())
            ));
        }
        DeviceSupport::RestoreOnly => {
            out.push("  检测到旧机型代理，可用 device revert 还原。".into())
        }
        DeviceSupport::Unavailable => {}
    }
    if series == install::ManagerSeries::Unknown {
        out.push("  该版本尚未确认机型和控制中心的兼容性。".into());
    }
    out.push(format!("安装根目录：{}", root.display()));
    out.push(format!("当前版本目录：{}", version.display()));
    if component != version {
        out.push(format!("组件目录：{}", component.display()));
    }
}

fn push_locale_status(path: &Path, out: &mut Vec<String>) {
    match super::describe_locale(path) {
        Ok(lines) => out.extend(lines),
        Err(error) => out.push(format!("  地区状态不可读：{error:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn v6_status_puts_version_and_both_features_before_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("XiaomiPCManager");
        let version = root.join("6.0.2.47");
        let component = version.join(install::MISMART_SHARE_REL);
        fs::create_dir_all(&component).unwrap();
        fs::write(version.join("XiaomiPCManager.dll"), b"unknown format").unwrap();
        let mut out = Vec::new();
        let mut features = Features::default();
        push_full_installation_status(&root, &mut out, &mut features, &mut Vec::new());
        assert!(out[0].contains("6.0.2.47"));
        assert!(out[1].contains("地区"));
        let control = out.iter().take(4).find(|l| l.contains("控制中心")).unwrap();
        assert!(control.contains("不兼容") && !control.contains("0/0"));
        assert!(
            out.iter()
                .any(|line| line.contains(&version.display().to_string()))
        );
        assert!(
            out.iter()
                .any(|line| line.contains(&component.display().to_string()))
        );
        assert_eq!(features.device, DeviceSupport::Unavailable);
        assert!(!features.camera);
    }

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
