//! MiDrop Ext MSIX 包卸载、产品卸载（MiPCManager / PcContinuity）、服务清理、文件清理。
//!
//! 卸载为不可逆操作，调用方需在执行前获取用户确认。

use crate::infra::powershell::{decode_console_bytes, run_powershell, system32_tool_path};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// MiDrop Ext MSIX 包名称。
const MSIX_PACKAGE_NAME: &str = "5f71dad9-3e77-4ada-9fad-12c2e761288f";

/// PcContinuity 相关服务。
const PC_CONTINUITY_SERVICES: &[&str] = &["micont_service", "MiPcContinuityService"];

/// MiPCManager 主程序自身服务（不含可选子产品 AIService / MiService）。
const MIPC_MANAGER_CORE_SERVICES: &[&str] = &[
    "MAFSvr",
    "MiDeviceService",
    "MiPlayCastService",
    "micont_service",
    "dist_service",
    "DistributedService",
    "handoff_service",
];

const AI_SERVICE_ROOT: &str = r"C:\Program Files\MI\AIService";
const MI_SERVICE_ROOT: &str = r"C:\Program Files (x86)\Timi Personal Computing\MiService";

const MANAGER_PROGRAM_DATA_SUBDIRS: &[&str] = &[
    "XiaomiPcManager",
    "PCManager",
    "Lyra",
    "AIoT",
    "MiDeviceService",
    "Miplay",
    "MiPlayCastService",
    "XiaomiPcHost",
    "SvrCModule",
    "privacy",
];

const CONTINUITY_PROGRAM_DATA_SUBDIRS: &[&str] =
    &["Lyra", "PcContinuity", "HyperConnect", "MiContinuity"];

// ── MSIX 包检测与卸载 ──

/// 检测 MiDrop Ext MSIX 包是否已安装。
/// 返回 `Some(PackageFullName)` 或 `None`。
#[cfg(windows)]
pub fn detect_msix() -> Result<Option<String>> {
    let script = format!(
        "Get-AppxPackage -Name '{MSIX_PACKAGE_NAME}' | Select-Object -ExpandProperty PackageFullName"
    );
    let output = run_powershell(&script)?;
    let name = output.trim().to_string();
    if name.is_empty() {
        Ok(None)
    } else {
        Ok(Some(name))
    }
}

/// 按 PackageFullName 卸载 MSIX 包。
pub fn remove_msix(package_full_name: &str) -> Result<()> {
    let script = format!("Remove-AppxPackage -Package '{package_full_name}'");
    run_powershell(&script)?;
    Ok(())
}

// ── 资源管理器重启 ──

/// 重启 Windows 资源管理器（explorer.exe）。
#[cfg(windows)]
pub fn restart_explorer() -> Result<()> {
    Command::new("taskkill")
        .args(["/f", "/im", "explorer.exe"])
        .status()
        .context("无法结束 explorer.exe")?;
    // 短暂等待确保进程退出
    std::thread::sleep(std::time::Duration::from_millis(500));
    Command::new("explorer.exe")
        .spawn()
        .context("无法启动 explorer.exe")?;
    Ok(())
}

#[cfg(not(windows))]
pub fn restart_explorer() -> Result<()> {
    bail!("资源管理器重启仅支持 Windows")
}

// ── 服务管理（经由 System32\sc.exe，兼容 PowerShell 5.1 环境） ──

fn validate_service_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        bail!("非法服务名：{name}");
    }
    Ok(())
}

/// 检查 Windows 服务是否存在。
pub fn service_exists(name: &str) -> Result<bool> {
    validate_service_name(name)?;
    let sc = system32_tool_path("sc.exe")?;
    let out = Command::new(&sc)
        .args(["query", name])
        .output()
        .with_context(|| format!("调用 sc.exe query {name} 失败"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1060) => Ok(false),
        other => {
            let stdout = decode_console_bytes(&out.stdout);
            let stderr = decode_console_bytes(&out.stderr);
            let detail = format!("{stdout}\n{stderr}").trim().to_string();
            bail!("查询服务 {name} 状态失败（退出码 {other:?}）：{detail}");
        }
    }
}

/// 删除 Windows 服务。返回 `Ok(true)` 表示已删除或已标记待删除，`Ok(false)` 表示服务不存在。
pub fn remove_service(name: &str) -> Result<bool> {
    validate_service_name(name)?;
    if !service_exists(name)? {
        return Ok(false);
    }
    let sc = system32_tool_path("sc.exe")?;
    // 先尝试停止服务（1062 表示服务尚未运行，可忽略）。
    let _ = Command::new(&sc).args(["stop", name]).output();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let q = Command::new(&sc).args(["query", name]).output();
        if let Ok(out) = q {
            let text = decode_console_bytes(&out.stdout);
            if text.contains("STOPPED") || out.status.code() == Some(1060) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    let del = Command::new(&sc)
        .args(["delete", name])
        .output()
        .with_context(|| format!("调用 sc.exe delete {name} 失败"))?;
    match del.status.code() {
        Some(0) | Some(1072) => Ok(true),
        Some(1060) => Ok(false),
        other => {
            let stdout = decode_console_bytes(&del.stdout);
            let stderr = decode_console_bytes(&del.stderr);
            let detail = format!("{stdout}\n{stderr}").trim().to_string();
            bail!("删除服务 {name} 失败（退出码 {other:?}）：{detail}");
        }
    }
}

// ── 产品卸载 ──

/// 运行产品自带的 uninstall.exe，校验退出码并等待其完成自删除。
/// 返回 `Ok(true)` 表示退出码为 0 且 uninstall.exe 已被删除（卸载确认完成）；
/// 返回 `Ok(false)` 表示退出码为 0 但超时后卸载程序仍未自删；
/// 退出码非 0 一律返回 `Err`（即使卸载程序自删也绝不放行后续破坏性清理）。
pub fn run_product_uninstaller(uninstall_exe: &Path) -> Result<bool> {
    run_product_uninstaller_with(uninstall_exe, Duration::from_secs(30), |exe| {
        let status = Command::new(exe)
            .spawn()
            .with_context(|| format!("无法启动卸载程序：{}", exe.display()))?
            .wait()
            .context("等待卸载程序退出时出错")?;
        Ok(status.code())
    })
}

fn run_product_uninstaller_with<F>(
    uninstall_exe: &Path,
    wait_timeout: Duration,
    run_exe: F,
) -> Result<bool>
where
    F: FnOnce(&Path) -> Result<Option<i32>>,
{
    if !uninstall_exe.is_file() {
        bail!("未找到卸载程序：{}", uninstall_exe.display());
    }
    let exit_code = run_exe(uninstall_exe)?;
    if exit_code != Some(0) {
        bail!(
            "卸载程序未正常完成（退出码 {exit_code:?}），用户可能已取消或卸载失败，已中止后续清理：{}",
            uninstall_exe.display()
        );
    }

    if !uninstall_exe.try_exists()? {
        return Ok(true);
    }

    let deadline = Instant::now() + wait_timeout;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        if !uninstall_exe.try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 递归删除目录（若存在）。返回 `Ok(true)` 表示已删除，`Ok(false)` 表示不存在。
///
/// 在卸载流程中，子产品卸载程序可能异步释放文件句柄，因此在移除目录失败时
/// 会重试一次（等待 1 秒后），以规避文件锁冲突。
pub fn remove_dir_if_exists(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    if std::fs::remove_dir_all(path).is_ok() {
        return Ok(true);
    }
    std::thread::sleep(Duration::from_secs(1));
    std::fs::remove_dir_all(path)
        .with_context(|| format!("无法删除目录（已重试）：{}", path.display()))?;
    Ok(true)
}

/// 仅在目录为空时删除该目录；若包含任何其它文件或子目录，保留原目录并返回 `Ok(false)`。
pub fn remove_empty_dir_if_exists(path: &Path) -> Result<bool> {
    if !path.is_dir() {
        return Ok(false);
    }
    match std::fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(err) => {
            if std::fs::read_dir(path)
                .ok()
                .and_then(|mut it| it.next())
                .is_some()
            {
                return Ok(false);
            }
            Err(err).with_context(|| format!("删除空目录失败：{}", path.display()))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubUninstallOutcome {
    NotInstalled,
    Removed,
    Aborted,
}

trait UninstallHost {
    fn run_uninstaller(&self, exe: &Path) -> Result<bool>;
    fn remove_service(&self, name: &str) -> Result<bool>;
    fn program_data_mi_dir(&self) -> PathBuf;
    fn local_appdata_dir(&self) -> Option<PathBuf>;
    fn sleep_post_uninstall(&self);
}

struct WindowsUninstallHost;

impl UninstallHost for WindowsUninstallHost {
    fn run_uninstaller(&self, exe: &Path) -> Result<bool> {
        run_product_uninstaller(exe)
    }

    fn remove_service(&self, name: &str) -> Result<bool> {
        remove_service(name)
    }

    fn program_data_mi_dir(&self) -> PathBuf {
        PathBuf::from(r"C:\ProgramData\MI")
    }

    fn local_appdata_dir(&self) -> Option<PathBuf> {
        std::env::var("LOCALAPPDATA")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    fn sleep_post_uninstall(&self) {
        std::thread::sleep(Duration::from_secs(2));
    }
}

// ── 完整卸载流程 ──

/// 卸载小米电脑管家（完整流程）。
pub fn uninstall_xiaomi_pc_manager(root: &Path, log: &mut Vec<String>) -> Result<()> {
    let host = WindowsUninstallHost;
    uninstall_xiaomi_pc_manager_with(
        root,
        Path::new(AI_SERVICE_ROOT),
        Path::new(MI_SERVICE_ROOT),
        log,
        &host,
    )
}

fn uninstall_xiaomi_pc_manager_with(
    root: &Path,
    ai_service_root: &Path,
    mi_service_root: &Path,
    log: &mut Vec<String>,
    host: &dyn UninstallHost,
) -> Result<()> {
    log.push(format!("开始卸载小米电脑管家：{}", root.display()));

    // 1. 找到版本目录并运行 uninstall.exe；若未确认完成或用户取消，立即中止，绝不破坏任何数据。
    // 与状态和补丁入口保持一致，避免选中升级后遗留的未注册版本。
    let version = crate::install::manager_version_dir(root)?;
    let uninstall_exe = version.join("uninstall.exe");
    log.push(format!("  正在运行卸载程序：{}", uninstall_exe.display()));
    let removed = host.run_uninstaller(&uninstall_exe)?;
    if !removed {
        bail!(
            "主程序卸载未确认完成（卸载程序仍存在，可能已取消）：{}",
            uninstall_exe.display()
        );
    }
    log.push("  ✓ 主程序卸载完成".to_string());

    let mut cleanup_failures = Vec::new();

    // 2. 卸载 AIService / MiService
    let ai_outcome = uninstall_sub_product(log, ai_service_root, "AIService", host);
    let mi_outcome = uninstall_sub_product(log, mi_service_root, "MiService", host);

    // 3. 删除服务（若对应子产品被用户中止卸载，则保留该子产品服务）
    log.push("  正在移除服务…".to_string());
    let mut services: Vec<&str> = Vec::new();
    if ai_outcome != SubUninstallOutcome::Aborted {
        services.push("AIService");
    }
    if mi_outcome != SubUninstallOutcome::Aborted {
        services.push("MiService");
    }
    services.extend_from_slice(MIPC_MANAGER_CORE_SERVICES);
    for name in services {
        match host.remove_service(name) {
            Ok(true) => log.push(format!("    ✓ 已删除服务：{name}")),
            Ok(false) => {}
            Err(e) => {
                let msg = format!("删除服务 {name} 失败：{e}");
                log.push(format!("    ⚠ {msg}"));
                cleanup_failures.push(msg);
            }
        }
    }

    host.sleep_post_uninstall();

    // 4. 清理目录（仅删除当前产品归属子目录，不整目录删除 C:\ProgramData\MI）
    log.push("  正在清理文件…".to_string());
    cleanup_product_directories_with(
        log,
        true,
        ai_outcome != SubUninstallOutcome::Aborted,
        mi_outcome != SubUninstallOutcome::Aborted,
        host,
    );

    if !cleanup_failures.is_empty() {
        log.push(format!(
            "⚠ 小米电脑管家残余清理未完全成功（失败 {} 项）",
            cleanup_failures.len()
        ));
        bail!("卸载后部分服务清理失败：\n{}", cleanup_failures.join("\n"));
    }

    log.push("✓ 小米电脑管家卸载完成".to_string());
    Ok(())
}

/// 卸载小米互联 / 互联互通（PcContinuity / HyperConnect，完整流程）。
pub fn uninstall_pc_continuity(root: &Path, log: &mut Vec<String>) -> Result<()> {
    let host = WindowsUninstallHost;
    uninstall_pc_continuity_with(root, log, &host)
}

fn uninstall_pc_continuity_with(
    root: &Path,
    log: &mut Vec<String>,
    host: &dyn UninstallHost,
) -> Result<()> {
    log.push(format!(
        "开始卸载小米互联 / 互联互通（HyperConnect / PcContinuity）：{}",
        root.display()
    ));

    // 1. 找到版本目录并运行 uninstall.exe；若未确认完成或用户取消，立即中止。
    let version = crate::install::latest_version_dir(root)?;
    let uninstall_exe = version.join("uninstall.exe");
    log.push(format!("  正在运行卸载程序：{}", uninstall_exe.display()));
    let removed = host.run_uninstaller(&uninstall_exe)?;
    if !removed {
        bail!(
            "主程序卸载未确认完成（卸载程序仍存在，可能已取消）：{}",
            uninstall_exe.display()
        );
    }
    log.push("  ✓ 主程序卸载完成".to_string());

    let mut cleanup_failures = Vec::new();

    // 2. 删除服务
    log.push("  正在移除服务…".to_string());
    for name in PC_CONTINUITY_SERVICES {
        match host.remove_service(name) {
            Ok(true) => log.push(format!("    ✓ 已删除服务：{name}")),
            Ok(false) => {}
            Err(e) => {
                let msg = format!("删除服务 {name} 失败：{e}");
                log.push(format!("    ⚠ {msg}"));
                cleanup_failures.push(msg);
            }
        }
    }

    host.sleep_post_uninstall();

    // 3. 清理目录
    log.push("  正在清理文件…".to_string());
    cleanup_product_directories_with(log, false, false, false, host);

    if !cleanup_failures.is_empty() {
        log.push(format!(
            "⚠ 小米互联残余清理未完全成功（失败 {} 项）",
            cleanup_failures.len()
        ));
        bail!("卸载后部分服务清理失败：\n{}", cleanup_failures.join("\n"));
    }

    log.push("✓ 小米互联 / 互联互通（HyperConnect / PcContinuity）卸载完成".to_string());
    Ok(())
}

/// 卸载子产品（AIService / MiService）。
fn uninstall_sub_product(
    log: &mut Vec<String>,
    root: &Path,
    label: &str,
    host: &dyn UninstallHost,
) -> SubUninstallOutcome {
    if !root.is_dir() {
        log.push(format!("  - {label} 未安装，跳过"));
        return SubUninstallOutcome::NotInstalled;
    }
    match crate::install::latest_version_dir(root) {
        Ok(version) => {
            let exe = version.join("uninstall.exe");
            if exe.is_file() {
                log.push(format!("  正在卸载 {label}：{}", exe.display()));
                match host.run_uninstaller(&exe) {
                    Ok(true) => {
                        log.push(format!("    ✓ {label} 卸载完成"));
                        SubUninstallOutcome::Removed
                    }
                    Ok(false) => {
                        log.push(format!(
                            "    ⚠ {label} 卸载程序未删除自身，已跳过该子产品的残余清理"
                        ));
                        SubUninstallOutcome::Aborted
                    }
                    Err(e) => {
                        log.push(format!("    ⚠ 卸载 {label} 未完成，已跳过残余清理：{e}"));
                        SubUninstallOutcome::Aborted
                    }
                }
            } else {
                log.push(format!("    ⚠ {label} 目录存在但未找到 uninstall.exe"));
                SubUninstallOutcome::Aborted
            }
        }
        Err(_) => {
            log.push(format!("    ⚠ {label} 目录存在但无版本子目录"));
            SubUninstallOutcome::Aborted
        }
    }
}

/// 清理产品相关目录和临时文件（绝不整目录误删可能被其它小米软件共享的父目录）。
fn cleanup_product_directories_with(
    log: &mut Vec<String>,
    is_manager: bool,
    clean_aiservice: bool,
    clean_miservice: bool,
    host: &dyn UninstallHost,
) {
    let program_data_mi = host.program_data_mi_dir();
    cleanup_program_data(
        &program_data_mi,
        is_manager,
        clean_aiservice,
        clean_miservice,
        log,
    );

    if let Some(localappdata) = host.local_appdata_dir() {
        let timi_temp = localappdata.join("Temp").join("Timi Personal Computing");

        let mut subdirs: Vec<&str> = Vec::new();
        if is_manager {
            subdirs.push("XiaomiPCManagerTMPX");
            if clean_aiservice {
                subdirs.push("AIServiceTMPX");
            }
            if clean_miservice {
                subdirs.push("MiServiceTMPX");
            }
        } else {
            subdirs.extend_from_slice(&["PcContinuityTMPX", "HyperConnectTMPX"]);
        }

        for sub in subdirs {
            let dir = timi_temp.join(sub);
            match remove_dir_if_exists(&dir) {
                Ok(true) => log.push(format!("    ✓ 已删除 {}", dir.display())),
                Ok(false) => {}
                Err(e) => log.push(format!("    ⚠ 清理 {} 失败：{e}", dir.display())),
            }
        }

        // 仅当父目录为空时移除，防止误删其它产品或组件临时目录。
        match remove_empty_dir_if_exists(&timi_temp) {
            Ok(true) => log.push(format!("    ✓ 已删除空目录 {}", timi_temp.display())),
            Ok(false) => {}
            Err(e) => log.push(format!("    ⚠ 清理 {} 失败：{e}", timi_temp.display())),
        }

        // 新版 HyperConnect 的更新器缓存目录（Electron app-update）。
        if !is_manager {
            let updater_cache = localappdata.join("miclaw-updater");
            match remove_dir_if_exists(&updater_cache) {
                Ok(true) => log.push(format!("    ✓ 已删除 {}", updater_cache.display())),
                Ok(false) => {}
                Err(e) => log.push(format!("    ⚠ 清理 {} 失败：{e}", updater_cache.display())),
            }
        }
    }
}

fn cleanup_program_data(
    program_data_mi: &Path,
    is_manager: bool,
    clean_aiservice: bool,
    clean_miservice: bool,
    log: &mut Vec<String>,
) {
    if !program_data_mi.is_dir() {
        return;
    }

    let mut targets: Vec<&str> = if is_manager {
        MANAGER_PROGRAM_DATA_SUBDIRS.to_vec()
    } else {
        CONTINUITY_PROGRAM_DATA_SUBDIRS.to_vec()
    };
    if clean_aiservice {
        targets.push("AIService");
    }
    if clean_miservice {
        targets.push("MiService");
    }

    for sub in targets {
        let dir = program_data_mi.join(sub);
        match remove_dir_if_exists(&dir) {
            Ok(true) => log.push(format!("    ✓ 已删除 {}", dir.display())),
            Ok(false) => {}
            Err(e) => log.push(format!("    ⚠ 清理 {} 失败：{e}", dir.display())),
        }
    }

    match remove_empty_dir_if_exists(program_data_mi) {
        Ok(true) => log.push(format!("    ✓ 已删除空目录 {}", program_data_mi.display())),
        Ok(false) => log.push(format!(
            "    • {} 仍包含其他小米组件数据，已保留",
            program_data_mi.display()
        )),
        Err(e) => log.push(format!(
            "    ⚠ 清理 {} 失败：{e}",
            program_data_mi.display()
        )),
    }
}

/// 获取卸载描述文本（用于前端确认提示）。
pub fn uninstall_description() -> Result<String> {
    let manager_root = crate::install::find_install_root();
    let continuity_root = crate::install::find_pc_continuity_root();

    match (manager_root, continuity_root) {
        (Some(_), Some(_)) => {
            bail!("同时检测到小米电脑管家和小米互联。\n当前不支持同时安装，请逐一卸载。")
        }
        (Some(root), None) => Ok(format!(
            "将卸载 小米电脑管家\n\n安装目录：{}\n包含：主程序, AIService, MiService\n将删除所有相关服务与临时文件\n\n此操作不可逆！",
            root.display()
        )),
        (None, Some(root)) => Ok(format!(
            "将卸载 小米互联 / 互联互通（HyperConnect / PcContinuity）\n\n安装目录：{}\n将删除所有相关服务与临时文件\n\n此操作不可逆！",
            root.display()
        )),
        (None, None) => {
            bail!("未检测到已安装的小米电脑管家或小米互联")
        }
    }
}

#[cfg(test)]
mod tests;
