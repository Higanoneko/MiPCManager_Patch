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
const PC_CONTINUITY_SERVICES: &[&str] = &["MiPcContinuityService", "micont_service"];

/// MiPCManager 主程序自身服务（不含可选子产品 AIService / MiService）。
const MIPC_MANAGER_CORE_SERVICES: &[&str] = &[
    "MAFSvr",
    "MiDeviceService",
    "MiPlayCastService",
    "handoff_service",
    "DistributedService",
    "dist_service",
    "micont_service",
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

fn directory_exists(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => bail!("目标不是普通目录，已保留：{}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("无法访问目录 {}", path.display())),
    }
}

/// 递归删除目录（若存在）。返回 `Ok(true)` 表示已删除，`Ok(false)` 表示不存在。
///
/// 在卸载流程中，子产品卸载程序可能异步释放文件句柄，因此在移除目录失败时
/// 会重试一次（等待 1 秒后），以规避文件锁冲突。
pub fn remove_dir_if_exists(path: &Path) -> Result<bool> {
    if !directory_exists(path)? {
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
    if !directory_exists(path)? {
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
    fn remove_logon_check(&self, root: &Path) -> Result<bool>;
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

    fn remove_logon_check(&self, root: &Path) -> Result<bool> {
        crate::patches::continuity::remove_owned_guard(root)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Product {
    Manager,
    Continuity,
}

impl Product {
    fn label(self) -> &'static str {
        match self {
            Self::Manager => "小米电脑管家",
            Self::Continuity => "小米互联 / 互联互通（HyperConnect / PcContinuity）",
        }
    }
}

/// 产品、版本和卸载目录统一解析，前端只接触描述和确认操作。
#[derive(Debug, PartialEq, Eq)]
pub struct UninstallPlan {
    product: Product,
    version: PathBuf,
}

impl UninstallPlan {
    pub(crate) fn detect() -> Result<Self> {
        Self::from_roots(
            crate::install::find_install_root().as_deref(),
            crate::install::find_pc_continuity_root().as_deref(),
        )
    }

    fn from_roots(manager: Option<&Path>, continuity: Option<&Path>) -> Result<Self> {
        let (product, version) = match (manager, continuity) {
            (Some(_), Some(_)) => bail!("同时检测到小米电脑管家和小米互联，请逐一卸载。"),
            (Some(root), None) => (Product::Manager, crate::install::manager_version_dir(root)?),
            (None, Some(root)) => (
                Product::Continuity,
                crate::install::latest_version_dir(root)?,
            ),
            (None, None) => bail!("未检测到已安装的小米电脑管家或小米互联"),
        };
        let exe = version.join("uninstall.exe");
        if !exe.is_file() {
            bail!("未找到卸载程序：{}", exe.display());
        }
        Ok(Self { product, version })
    }

    pub fn description(&self) -> String {
        let components = match self.product {
            Product::Manager => "\n包含主程序、AIService 和 MiService",
            Product::Continuity => "",
        };
        format!(
            "将卸载{}\n\n版本目录：{}{}\n将清理相关服务、临时文件和本工具为该安装创建的登录检查。\n\n此操作不可逆！",
            self.product.label(),
            self.version.display(),
            components
        )
    }

    fn revalidate(self, current: Result<Self>) -> Result<Self> {
        let current = current.context("无法核对卸载目标，请刷新后重新确认")?;
        if current != self {
            bail!("产品或版本目录已变化，未执行卸载。请刷新后重新确认。");
        }
        Ok(self)
    }

    pub(crate) fn execute(self) -> Result<Vec<String>> {
        // 重新探测只用于判断用户看到的计划是否仍然有效，不能替换目标。
        self.revalidate(Self::detect())?.execute_with(
            Path::new(AI_SERVICE_ROOT),
            Path::new(MI_SERVICE_ROOT),
            &WindowsUninstallHost,
        )
    }

    fn execute_with(
        self,
        ai_root: &Path,
        mi_root: &Path,
        host: &dyn UninstallHost,
    ) -> Result<Vec<String>> {
        let label = self.product.label();
        let root = self.version.parent().context("无法确定产品安装根目录")?;
        let exe = self.version.join("uninstall.exe");
        let mut log = vec![
            format!("开始卸载{label}：{}", self.version.display()),
            format!("  正在运行卸载程序：{}", exe.display()),
        ];
        if !host.run_uninstaller(&exe)? {
            bail!(
                "主程序卸载未确认完成（卸载程序仍存在，可能已取消）：{}",
                exe.display()
            );
        }
        log.push("  ✓ 主程序卸载完成".into());

        let cleanup = match self.product {
            Product::Manager => Cleanup {
                product: self.product,
                ai: uninstall_sub_product(&mut log, ai_root, "AIService", host)
                    != SubUninstallOutcome::Aborted,
                mi: uninstall_sub_product(&mut log, mi_root, "MiService", host)
                    != SubUninstallOutcome::Aborted,
            },
            Product::Continuity => Cleanup {
                product: self.product,
                ai: false,
                mi: false,
            },
        };
        cleanup.run(root, &mut log, host)?;
        log.push(format!("✓ {label}卸载完成"));
        Ok(log)
    }
}

/// 子产品取消卸载时，服务和数据应一起保留。
struct Cleanup {
    product: Product,
    ai: bool,
    mi: bool,
}

impl Cleanup {
    fn run(&self, root: &Path, log: &mut Vec<String>, host: &dyn UninstallHost) -> Result<()> {
        log.push("  正在移除服务…".into());
        let mut services = Vec::new();
        if self.ai {
            services.push("AIService");
        }
        services.extend_from_slice(match self.product {
            Product::Manager => MIPC_MANAGER_CORE_SERVICES,
            Product::Continuity => PC_CONTINUITY_SERVICES,
        });
        // 先移除依赖方，最后才轮到核心服务依赖的 MiService。
        if self.mi {
            services.push("MiService");
        }
        let mut report = CleanupReport {
            log,
            failures: Vec::new(),
        };
        report.record("局域网互联登录检查".into(), host.remove_logon_check(root));
        for name in services {
            report.record(format!("服务 {name}"), host.remove_service(name));
        }
        host.sleep_post_uninstall();
        report.log.push("  正在清理文件…".into());
        self.cleanup_directories(&mut report, host);
        if report.failures.is_empty() {
            report.record(
                "局域网互联恢复记录".into(),
                crate::patches::continuity::remove_recovery_file(root),
            );
        }
        if !report.failures.is_empty() {
            bail!(
                "主程序已卸载，以下项目清理失败：\n{}",
                report.failures.join("\n")
            );
        }
        Ok(())
    }
}

/// 继续处理彼此独立的残留项，最后一起给出失败原因。
struct CleanupReport<'a> {
    log: &'a mut Vec<String>,
    failures: Vec<String>,
}

impl CleanupReport<'_> {
    fn record(&mut self, label: String, result: Result<bool>) {
        match result {
            Ok(true) => self.log.push(format!("    ✓ 已删除{label}")),
            Ok(false) => {}
            Err(e) => self.failures.push(format!("{label}：{e:#}")),
        }
    }

    fn remove_child(&mut self, path: &Path) {
        self.record(
            format!("目录 {}", path.display()),
            remove_dir_if_exists(path),
        );
    }

    fn remove_children(&mut self, path: &Path, names: &[&str]) {
        match directory_exists(path) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                self.failures.push(format!("{e:#}"));
                return;
            }
        }
        for name in names {
            self.remove_child(&path.join(name));
        }
        self.record(
            format!("空目录 {}", path.display()),
            remove_empty_dir_if_exists(path),
        );
    }
}

/// 卸载子产品（AIService / MiService）。
fn uninstall_sub_product(
    log: &mut Vec<String>,
    root: &Path,
    label: &str,
    host: &dyn UninstallHost,
) -> SubUninstallOutcome {
    match directory_exists(root) {
        Ok(true) => {}
        Ok(false) => {
            log.push(format!("  - {label} 未安装，跳过"));
            return SubUninstallOutcome::NotInstalled;
        }
        Err(e) => {
            log.push(format!("    ⚠ 无法检查 {label}，已保留其服务和数据：{e:#}"));
            return SubUninstallOutcome::Aborted;
        }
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

impl Cleanup {
    /// 仅清理所属子目录，保留其它小米产品的文件。
    fn cleanup_directories(&self, report: &mut CleanupReport<'_>, host: &dyn UninstallHost) {
        let data_root = host.program_data_mi_dir();
        let mut data = match self.product {
            Product::Manager => MANAGER_PROGRAM_DATA_SUBDIRS.to_vec(),
            Product::Continuity => CONTINUITY_PROGRAM_DATA_SUBDIRS.to_vec(),
        };
        let mut temp = match self.product {
            Product::Manager => vec!["XiaomiPCManagerTMPX"],
            Product::Continuity => vec!["PcContinuityTMPX", "HyperConnectTMPX"],
        };
        if self.ai {
            data.push("AIService");
            temp.push("AIServiceTMPX");
        }
        if self.mi {
            data.push("MiService");
            temp.push("MiServiceTMPX");
        }

        report.remove_children(&data_root, &data);

        if let Some(local) = host.local_appdata_dir() {
            let temp_root = local.join("Temp").join("Timi Personal Computing");
            report.remove_children(&temp_root, &temp);
            if self.product == Product::Continuity {
                report.remove_child(&local.join("miclaw-updater"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
