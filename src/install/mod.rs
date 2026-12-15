//! 小米电脑管家安装目录定位、版本目录解析、进程关闭与文件备份/还原。

pub mod pc_manager_installer;
pub mod xiaoai_installer;

use anyhow::{Context, Result, bail};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// 默认安装根目录。
pub const DEFAULT_INSTALL_ROOT: &str = r"C:\Program Files\MI\XiaomiPCManager";
/// 旧版「互联互通」的默认安装根目录（暂时仅支持地区伪装）。
pub const DEFAULT_PC_CONTINUITY_ROOT: &str = r"C:\Program Files\MI\PcContinuity";
/// 新版「互联互通 2.0」的默认安装根目录（HyperConnect）。
pub const DEFAULT_HYPERCONNECT_ROOT: &str = r"C:\Program Files\MI\HyperConnect";
/// 超级小爱的默认安装根目录。
pub const DEFAULT_XIAOAI_ROOT: &str = r"C:\Program Files\MI\XiaoaiAgent";
/// 新版 HyperConnect 的原生互联 DLL 相对版本目录的子路径。
pub const HYPERCONNECT_NATIVE_REL: &str = r"resources\native-interconnect\win32";

/// 6.0 起各功能组件迁入的子目录（相对版本目录）。
pub const MISMART_SHARE_REL: &str = "MiSmartShare";
/// 组件目录迁移的起始版本（major, minor）。
pub const MISMART_SHARE_MIN_VERSION: (u64, u64) = (6, 0);

/// 探测安装根目录。
pub fn find_install_root() -> Option<PathBuf> {
    find_product_root(DEFAULT_INSTALL_ROOT, "XiaomiPCManager")
}

/// 探测小米互联 / 互联互通安装根目录（新版 HyperConnect 2.0 优先，旧版 PcContinuity 兜底）。
pub fn find_pc_continuity_root() -> Option<PathBuf> {
    // HyperConnect 2.0 新路径优先
    if let Some(root) = find_product_root(DEFAULT_HYPERCONNECT_ROOT, "HyperConnect") {
        return Some(root);
    }
    find_product_root(DEFAULT_PC_CONTINUITY_ROOT, "PcContinuity")
}

/// 探测超级小爱安装根目录。
pub fn find_xiaoai_root() -> Option<PathBuf> {
    find_product_root(DEFAULT_XIAOAI_ROOT, "XiaoaiAgent")
}

/// 版本目录下的功能组件目录（`micont_rtm.dll` / 音频组件 / 设置页资源等所在目录）。
///
/// - XiaomiPCManager ≥ 6.0：`<版本目录>\MiSmartShare`
/// - 新版 HyperConnect 2.0：`<版本目录>\resources\native-interconnect\win32`
/// - 旧版 PcContinuity / XiaomiPCManager：版本目录自身
///
/// 目录判定以版本目录名（如 `6.0.2.19`）的数值版本为准，不依赖目录是否已创建。
pub fn component_dir(version_dir: &Path) -> PathBuf {
    let nested = version_dir.join(HYPERCONNECT_NATIVE_REL);
    if nested.is_dir() {
        return nested;
    }
    if is_v6_or_newer(version_dir) {
        version_dir.join(MISMART_SHARE_REL)
    } else {
        version_dir.to_path_buf()
    }
}

/// 兼容旧名：原生互联 DLL 所在目录，语义同 [`component_dir`]。
pub fn runtime_native_dir(version_dir: &Path) -> PathBuf {
    component_dir(version_dir)
}

/// 从版本目录名解析版本号，例如 `C:\...\XiaomiPCManager\6.0.2.19` → `[6, 0, 2, 19]`。
pub fn version_of_dir(version_dir: &Path) -> Option<Vec<u64>> {
    version_dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(parse_version)
}

/// 数值化比较版本号是否 ≥ `major.minor`（缺失的段按 0 处理）。
pub fn version_at_least(parts: &[u64], major: u64, minor: u64) -> bool {
    let head = (
        parts.first().copied().unwrap_or(0),
        parts.get(1).copied().unwrap_or(0),
    );
    head >= (major, minor)
}

/// 版本目录是否为 6.0 及以上（组件位于 `MiSmartShare` 的版本）。
pub fn is_v6_or_newer(version_dir: &Path) -> bool {
    version_of_dir(version_dir).is_some_and(|version| {
        version_at_least(
            &version,
            MISMART_SHARE_MIN_VERSION.0,
            MISMART_SHARE_MIN_VERSION.1,
        )
    })
}

fn find_product_root(default_root: &str, product_dir: &str) -> Option<PathBuf> {
    let default = PathBuf::from(default_root);
    if default.is_dir() {
        return Some(default);
    }
    // 退而求其次：%ProgramFiles%\MI\<product_dir>
    if let Ok(pf) = std::env::var("ProgramFiles") {
        let p = Path::new(&pf).join("MI").join(product_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

/// 在安装根目录下找出版本号最高的版本目录（形如 `5.8.0.14`）。
pub fn latest_version_dir(root: &Path) -> Result<PathBuf> {
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for entry in fs::read_dir(root).with_context(|| format!("无法读取目录 {}", root.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(ver) = parse_version(&name) {
            let take = match &best {
                Some((b, _)) => &ver > b,
                None => true,
            };
            if take {
                best = Some((ver, entry.path()));
            }
        }
    }
    best.map(|(_, p)| p)
        .with_context(|| format!("在 {} 下未找到任何版本目录", root.display()))
}

/// 解析形如 `5.8.0.14` / `6.0.2.19` 的版本号为数字数组；非纯版本号返回 None。
pub fn parse_version(s: &str) -> Option<Vec<u64>> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<u64> = s
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<_>>()?;
    if parts.is_empty() { None } else { Some(parts) }
}

/// 关闭小米电脑管家相关进程。
///
/// 优先关闭安装目录内运行的进程，再用已知进程名兜底，避免版本更新新增子进程后漏关。
#[cfg(windows)]
pub fn kill_mipcmanager_processes(known_names: &[&str]) -> usize {
    // 启动时全量关闭严格限定在各产品根目录内，
    // 避免两个产品共用 micont_service 等进程名时误伤对方。
    let mut roots = Vec::new();
    if let Some(root) = find_install_root() {
        roots.push(root);
    }
    if let Some(root) = find_pc_continuity_root() {
        roots.push(root);
    }
    if roots.is_empty() {
        return 0;
    }
    kill_processes(known_names, &roots, false)
}

#[cfg(not(windows))]
pub fn kill_mipcmanager_processes(_known_names: &[&str]) -> usize {
    0
}

/// 按进程名（不含扩展名，大小写不敏感）结束进程。返回被结束的进程数。
#[cfg(windows)]
pub fn kill_by_names(names: &[&str]) -> usize {
    kill_processes(names, &[], true)
}

#[cfg(windows)]
fn kill_processes(
    names: &[&str],
    install_roots: &[PathBuf],
    allow_global_name_match: bool,
) -> usize {
    use sysinfo::System;

    let mut sys = System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let current_pid = sysinfo::get_current_pid().ok();
    let mut killed = 0;
    for proc in sys.processes().values() {
        if Some(proc.pid()) == current_pid {
            continue;
        }
        let pname = proc.name().to_string_lossy();
        let stem = pname.strip_suffix(".exe").unwrap_or(&pname);
        let known_name = names.iter().any(|n| n.eq_ignore_ascii_case(stem));
        let in_install_root = proc
            .exe()
            .is_some_and(|exe| install_roots.iter().any(|root| path_is_under(exe, root)));
        if (in_install_root || allow_global_name_match && known_name) && proc.kill() {
            killed += 1;
        }
    }
    killed
}

#[cfg(windows)]
fn path_is_under(path: &Path, root: &Path) -> bool {
    let path = normalize_process_path(path);
    let root = normalize_process_path(root);
    path == root || path.starts_with(&format!("{root}\\"))
}

#[cfg(windows)]
fn normalize_process_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(not(windows))]
pub fn kill_by_names(_names: &[&str]) -> usize {
    0
}

/// 按进程名关闭并等待进程退出。返回关闭数量与最终仍在运行的进程名。
#[cfg(windows)]
pub fn kill_by_names_until_gone(
    names: &[&str],
    timeout: std::time::Duration,
) -> (usize, Vec<String>) {
    let deadline = std::time::Instant::now() + timeout;
    let mut killed = 0;
    loop {
        killed += kill_by_names(names);
        let running = running_by_names(names);
        if running.is_empty() || std::time::Instant::now() >= deadline {
            return (killed, running);
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

#[cfg(not(windows))]
pub fn kill_by_names_until_gone(
    _names: &[&str],
    _timeout: std::time::Duration,
) -> (usize, Vec<String>) {
    (0, Vec::new())
}

/// 返回仍在运行的指定进程名（不含扩展名，大小写不敏感）。
#[cfg(windows)]
pub fn running_by_names(names: &[&str]) -> Vec<String> {
    use sysinfo::System;

    let mut sys = System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let current_pid = sysinfo::get_current_pid().ok();
    let mut running = Vec::new();
    for proc in sys.processes().values() {
        if Some(proc.pid()) == current_pid {
            continue;
        }
        let pname = proc.name().to_string_lossy();
        let stem = pname.strip_suffix(".exe").unwrap_or(&pname);
        if names.iter().any(|n| n.eq_ignore_ascii_case(stem)) {
            running.push(format!("{stem}.exe"));
        }
    }
    running.sort();
    running.dedup();
    running
}

#[cfg(not(windows))]
pub fn running_by_names(_names: &[&str]) -> Vec<String> {
    Vec::new()
}

/// 为目标文件创建备份 `<file>.orig.bak`。若备份已存在则保留（视其为最初的原始文件）。
pub fn ensure_backup(file: &Path) -> Result<PathBuf> {
    let bak = backup_path(file);
    if !bak.exists() {
        fs::copy(file, &bak)
            .with_context(|| format!("备份失败 {} -> {}", file.display(), bak.display()))?;
    }
    Ok(bak)
}

/// 从备份还原目标文件（原子替换写入）。
pub fn restore_backup(file: &Path) -> Result<()> {
    let bak = backup_path(file);
    if !bak.exists() {
        bail!("未找到备份文件 {}", bak.display());
    }
    let bytes = fs::read(&bak)
        .with_context(|| format!("读取备份文件失败 {} -> {}", bak.display(), file.display()))?;
    write_file_atomic(file, &bytes)
        .with_context(|| format!("还原失败 {} -> {}", bak.display(), file.display()))?;
    Ok(())
}

/// 备份文件路径：在原文件名后追加 `.orig.bak`。
pub fn backup_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(".orig.bak");
    PathBuf::from(s)
}

/// 原子写回：先写到同目录唯一临时文件并刷盘，再通过系统原子替换覆盖目标（失败时保留原文件完好）。
pub fn write_file_atomic(file: &Path, data: &[u8]) -> Result<()> {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = {
        let mut s = file.as_os_str().to_os_string();
        s.push(format!(".{}.{seq}.patch.tmp", std::process::id()));
        PathBuf::from(s)
    };

    let write_res = (|| -> Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .with_context(|| format!("创建临时文件失败 {}", tmp.display()))?;
        f.write_all(data)
            .with_context(|| format!("写入临时文件失败 {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("刷盘临时文件失败 {}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = replace_file_same_volume(&tmp, file) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(windows)]
fn replace_file_same_volume(tmp: &Path, dst: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReplaceFileW(
            lp_replaced_file_name: *const u16,
            lp_replacement_file_name: *const u16,
            lp_backup_file_name: *const u16,
            dw_replace_flags: u32,
            lp_exclude: *mut core::ffi::c_void,
            lp_reserved: *mut core::ffi::c_void,
        ) -> i32;
        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
        fn GetLastError() -> u32;
    }

    const REPLACEFILE_WRITE_THROUGH: u32 = 0x0000_0001;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_NOT_SUPPORTED: u32 = 50;
    const ERROR_UNABLE_TO_MOVE_REPLACEMENT: u32 = 1176;
    const ERROR_UNABLE_TO_MOVE_REPLACEMENT_2: u32 = 1177;

    let mut tmp_w: Vec<u16> = tmp.as_os_str().encode_wide().collect();
    tmp_w.push(0);
    let mut dst_w: Vec<u16> = dst.as_os_str().encode_wide().collect();
    dst_w.push(0);

    if dst.exists() {
        let ok = unsafe {
            ReplaceFileW(
                dst_w.as_ptr(),
                tmp_w.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_WRITE_THROUGH,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = unsafe { GetLastError() };
        if !matches!(
            err,
            ERROR_FILE_NOT_FOUND
                | ERROR_NOT_SUPPORTED
                | ERROR_UNABLE_TO_MOVE_REPLACEMENT
                | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2
        ) {
            return Err(anyhow::Error::new(std::io::Error::from_raw_os_error(
                err as i32,
            )))
            .with_context(|| {
                format!(
                    "原子替换目标文件失败（原文件已保留，Win32 error {err}）：{}",
                    dst.display()
                )
            });
        }
    }

    let moved = unsafe {
        MoveFileExW(
            tmp_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        let err = unsafe { GetLastError() };
        return Err(anyhow::Error::new(std::io::Error::from_raw_os_error(
            err as i32,
        )))
        .with_context(|| {
            format!(
                "替换文件失败（Win32 error {err}）：{} -> {}",
                tmp.display(),
                dst.display()
            )
        });
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file_same_volume(tmp: &Path, dst: &Path) -> Result<()> {
    fs::rename(tmp, dst).with_context(|| format!("替换文件失败 {}", dst.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mipcm_install_{label}_{}_{}",
            std::process::id(),
            nonce
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn version_comparison_uses_numeric_parts() {
        assert_eq!(parse_version("6.0.2.19"), Some(vec![6, 0, 2, 19]));
        assert_eq!(parse_version(" 5.8.0.95 "), Some(vec![5, 8, 0, 95]));
        assert_eq!(parse_version("MiSmartShare"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("6.0.x"), None);

        assert!(version_at_least(&[6, 0, 2, 19], 6, 0));
        assert!(version_at_least(&[6], 6, 0));
        assert!(version_at_least(&[6, 1], 6, 0));
        assert!(version_at_least(&[10, 0, 1], 6, 0));
        assert!(!version_at_least(&[5, 9, 9, 9], 6, 0));
        assert!(!version_at_least(&[], 6, 0));
    }

    #[test]
    fn v6_layout_is_detected_from_version_dir_name() {
        let root = fixture_root("v6_detect");
        let v6 = root.join("6.0.2.19");
        let old = root.join("5.8.0.95");
        fs::create_dir_all(&v6).unwrap();
        fs::create_dir_all(&old).unwrap();

        assert!(is_v6_or_newer(&v6));
        assert!(!is_v6_or_newer(&old));
        assert_eq!(component_dir(&v6), v6.join(MISMART_SHARE_REL));
        assert_eq!(component_dir(&old), old);
        assert_eq!(runtime_native_dir(&v6), v6.join(MISMART_SHARE_REL));

        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn review_failed_rename_must_preserve_original() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = fixture_root("atomic_preserve");
        let dst = root.join("target.bin");
        fs::write(&dst, b"original").unwrap();

        let _lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&dst)
            .unwrap();

        let err = write_file_atomic(&dst, b"replacement").unwrap_err();
        drop(_lock);

        assert_eq!(
            fs::read(&dst).unwrap(),
            b"original",
            "替换失败后原文件被丢失: {err:#}"
        );
        let leftovers: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".patch.tmp"))
            .collect();
        assert!(leftovers.is_empty(), "失败后不应残留临时文件");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_backup_writes_atomically() {
        let root = fixture_root("restore_atomic");
        let dst = root.join("config.bin");
        fs::write(&dst, b"factory").unwrap();
        ensure_backup(&dst).unwrap();
        write_file_atomic(&dst, b"modified").unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"modified");

        restore_backup(&dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"factory");
        fs::remove_dir_all(root).unwrap();
    }

}
