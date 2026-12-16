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

/// 只在旧版管家上提供机型选择。6.0 若残留本工具的旧代理，仅提供还原。
pub fn legacy_device_options() -> (bool, bool) {
    let Ok(dir) = super::resolve_full_version_dir() else {
        return (false, false);
    };
    let supported = device::supported(&dir);
    (supported, !supported && device::proxy_is_current(&dir))
}

/// 是否探测到任一版本的超级小爱。
pub fn xiaoai_available() -> bool {
    install::find_xiaoai_root()
        .and_then(|root| xiaoai_installer::latest_version_dir(&root).ok())
        .is_some()
}

// ===================== 状态汇总 =====================

/// 生成与 CLI `status` 一致的状态文本行。
pub fn status_lines() -> Vec<String> {
    let mut out = Vec::new();
    out.push("== 小米电脑管家 / 超级小爱补丁状态 ==".to_string());
    let manager_root = install::find_install_root();
    let continuity_root = install::find_pc_continuity_root();
    let xiaoai_root = install::find_xiaoai_root();
    if manager_root.is_none() && continuity_root.is_none() && xiaoai_root.is_none() {
        out.push("未探测到安装目录（可用 --dll/--dir 手动指定）。".to_string());
        return out;
    }
    if let Some(root) = manager_root {
        out.push(String::new());
        out.push("-- XiaomiPCManager (全功能)--".to_string());
        push_full_installation_status(&root, &mut out);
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
                push_file_status(&component.join(locale::TARGET_DLL), &mut out);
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
    out
}

fn push_full_installation_status(root: &Path, out: &mut Vec<String>) {
    out.push(format!("安装根目录：{}", root.display()));
    match install::manager_version_dir(root) {
        Ok(version) => {
            // 6.0 起组件迁入 <版本目录>\MiSmartShare；msimg32.dll 仍需与
            // XiaomiPCManager.exe 同目录，因此设备伪装始终检查版本目录本身。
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
            push_file_status(&component.join(locale::TARGET_DLL), out);
            if install::is_manager_60(&version) {
                let path = version.join(crate::patches::control_center::TARGET_DLL);
                match super::describe_control_center(&path) {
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
            if !device::supported(&version) {
                if device::proxy_is_current(&version) {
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

fn push_file_status(path: &Path, out: &mut Vec<String>) {
    let exists = path.exists();
    let bak = install::backup_path(path).exists();
    out.push(format!(
        "  {} | 存在:{} | 备份:{}",
        path.file_name().unwrap().to_string_lossy(),
        if exists { "是" } else { "否" },
        if bak { "有" } else { "无" }
    ));
}
