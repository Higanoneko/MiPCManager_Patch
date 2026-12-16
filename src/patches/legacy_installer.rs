//! 旧版安装兼容流程，仅由产品操作在明确识别旧版时调用。
//! 6.0 和版本未知的安装包由 install 层直接启动。

use crate::{
    infra::{
        bytes::find_bytes,
        pe::{off_to_rva, parse_pe_sections},
    },
    install::pc_manager_installer::legacy_installer,
};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 在安装包同目录释放内嵌 `msimg32.dll`。
fn prepare_installer(installer: &Path) -> Result<PathBuf> {
    if !installer.is_file() {
        bail!("指定的安装包不存在：{}", installer.display());
    }
    let is_exe = installer
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    if !is_exe {
        bail!("安装包必须是 .exe 文件：{}", installer.display());
    }
    if !legacy_installer(installer) {
        bail!("6.0 和版本未知的电脑管家安装包无需设备伪装");
    }
    let parent = installer.parent().context("无法确定安装包所在目录")?;
    crate::patches::device::deploy_proxy(parent)
}

pub(crate) fn launch_installer(installer: &Path) -> Result<u32> {
    let installer = installer
        .canonicalize()
        .with_context(|| format!("无法解析安装包路径 {}", installer.display()))?;
    let parent = installer.parent().context("无法确定安装包所在目录")?;
    if !installer.is_file()
        || !installer
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        bail!("请选择有效的 .exe 安装包");
    }
    if !legacy_installer(&installer) {
        bail!("仅明确识别的旧版安装包可以使用旧版兼容流程");
    }
    let proxy = parent.join(crate::patches::device::PROXY_DLL_NAME);
    let previous_proxy = match fs::read(&proxy) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context(format!("无法读取 {}", proxy.display())),
    };
    let backup = crate::install::backup_path(&proxy);
    let backup_existed = backup.try_exists()?;
    if let Err(error) = prepare_installer(&installer) {
        let deploy_error = error.context(format!("无法为安装包部署 {}", proxy.display()));
        return Err(rollback_after_error(
            deploy_error,
            &proxy,
            previous_proxy.as_deref(),
            &backup,
            backup_existed,
            None,
        ));
    }
    let previous_spoof = match crate::patches::device::try_current_spoof_model() {
        Ok(prev) => prev,
        Err(error) => {
            let reg_error = error.context("无法读取原有 SpoofDevice 注册表状态");
            return Err(rollback_after_error(
                reg_error,
                &proxy,
                previous_proxy.as_deref(),
                &backup,
                backup_existed,
                None,
            ));
        }
    };
    let default_model = crate::devicelist::default_code();
    if let Err(error) = crate::patches::device::ensure_spoof_model(default_model) {
        let reg_error = error.context("无法写入 SpoofDevice 伪装机型");
        return Err(rollback_after_error(
            reg_error,
            &proxy,
            previous_proxy.as_deref(),
            &backup,
            backup_existed,
            Some(previous_spoof.as_deref()),
        ));
    }

    let proxy_canon = match proxy
        .canonicalize()
        .with_context(|| format!("无法解析代理路径 {}", proxy.display()))
    {
        Ok(p) => p,
        Err(err) => {
            return Err(rollback_after_error(
                err,
                &proxy,
                previous_proxy.as_deref(),
                &backup,
                backup_existed,
                Some(previous_spoof.as_deref()),
            ));
        }
    };

    match launch_suspended_inject_and_patch(&installer, parent, &proxy_canon) {
        Ok(pid) => Ok(pid),
        Err(error) => {
            let launch_error =
                error.context(format!("无法启动并处理安装包 {}", installer.display()));
            Err(rollback_after_error(
                launch_error,
                &proxy,
                previous_proxy.as_deref(),
                &backup,
                backup_existed,
                Some(previous_spoof.as_deref()),
            ))
        }
    }
}

/// 旁路补丁：函数入口改为 `mov al,1; ret`（MatchProduct / WinVersionMatch）。
const MATCH_BYPASS_PATCH: [u8; 3] = [0xB0, 0x01, 0xC3];

/// 以 CREATE_SUSPENDED 启动 → 注入代理 DLL → 旁路机型/Win11 门闸 → ResumeThread。
#[cfg(windows)]
fn launch_suspended_inject_and_patch(
    installer: &Path,
    work_dir: &Path,
    proxy_dll: &Path,
) -> Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE,
        VirtualAllocEx, VirtualFreeEx, VirtualProtectEx,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, CreateRemoteThread, GetExitCodeThread,
        PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, WaitForSingleObject,
    };

    // 先在文件里定位补丁点（避免进程起来后才发现特征不匹配）。
    let pe_bytes =
        fs::read(installer).with_context(|| format!("无法读取安装包 {}", installer.display()))?;
    let patch_rvas = find_match_product_patch_rvas(&pe_bytes)?;

    let app_path: Vec<u16> = installer.as_os_str().encode_wide().chain(Some(0)).collect();
    let cwd: Vec<u16> = work_dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let dll_path: Vec<u16> = proxy_dll.as_os_str().encode_wide().chain(Some(0)).collect();
    let dll_bytes = dll_path.len() * 2;

    let mut si = unsafe { std::mem::zeroed::<STARTUPINFOW>() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi = unsafe { std::mem::zeroed::<PROCESS_INFORMATION>() };

    // SAFETY: 路径缓冲以 NUL 结尾；CREATE_SUSPENDED 使主线程在入口处暂停。
    let ok = unsafe {
        CreateProcessW(
            app_path.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            CREATE_SUSPENDED,
            std::ptr::null_mut(),
            cwd.as_ptr(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() } as i32;
        let err = std::io::Error::from_raw_os_error(code);
        if code == 740 {
            return Err(err).context(
                "CreateProcessW 需要管理员权限（安装包要求提升）。请用管理员身份运行本工具后重试",
            );
        }
        return Err(err).context("CreateProcessW(CREATE_SUSPENDED) 失败");
    }

    let pid = pi.dwProcessId;
    let cleanup_handles = || unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    };

    let inject_result = (|| -> Result<()> {
        let kernel32_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
        // SAFETY: kernel32 在会话内基址对各进程一致，可用本进程地址作远程线程入口。
        let kernel32 = unsafe { GetModuleHandleW(kernel32_name.as_ptr()) };
        if kernel32.is_null() {
            bail!("GetModuleHandleW(kernel32) 失败");
        }
        let load_library =
            unsafe { GetProcAddress(kernel32, c"LoadLibraryW".as_ptr().cast::<u8>()) };
        let Some(load_library) = load_library else {
            bail!("GetProcAddress(LoadLibraryW) 失败");
        };

        let remote = unsafe {
            VirtualAllocEx(
                pi.hProcess,
                std::ptr::null_mut(),
                dll_bytes,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if remote.is_null() {
            bail!(
                "VirtualAllocEx 失败：{}",
                std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
            );
        }

        let write_ok = unsafe {
            WriteProcessMemory(
                pi.hProcess,
                remote,
                dll_path.as_ptr() as *const _,
                dll_bytes,
                std::ptr::null_mut(),
            )
        };
        if write_ok == 0 {
            unsafe {
                VirtualFreeEx(pi.hProcess, remote, 0, MEM_RELEASE);
            }
            bail!(
                "WriteProcessMemory 失败：{}",
                std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
            );
        }

        let thread = unsafe {
            CreateRemoteThread(
                pi.hProcess,
                std::ptr::null_mut(),
                0,
                Some(std::mem::transmute::<
                    *const (),
                    unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
                >(load_library as *const ())),
                remote,
                0,
                std::ptr::null_mut(),
            )
        };
        if thread.is_null() {
            unsafe {
                VirtualFreeEx(pi.hProcess, remote, 0, MEM_RELEASE);
            }
            bail!(
                "CreateRemoteThread(LoadLibraryW) 失败：{}",
                std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
            );
        }

        let wait = unsafe { WaitForSingleObject(thread, 15_000) };
        let mut exit_code = 0u32;
        let got_exit = unsafe { GetExitCodeThread(thread, &mut exit_code) };
        unsafe {
            CloseHandle(thread);
            VirtualFreeEx(pi.hProcess, remote, 0, MEM_RELEASE);
        }
        if wait != WAIT_OBJECT_0 {
            bail!("等待 LoadLibraryW 远程线程超时或失败（wait={wait}）");
        }
        if got_exit == 0 || exit_code == 0 {
            bail!(
                "LoadLibraryW 注入失败（远程线程返回 0）。代理 DLL 可能未能加载：{}",
                proxy_dll.display()
            );
        }

        // 旁路 MatchProduct* + WinVersionMatch（Win11 build>=22000）。
        let image_base = remote_main_image_base(pid)?;
        for patch_rva in &patch_rvas {
            let remote_patch = (image_base as u64)
                .checked_add(u64::from(*patch_rva))
                .context("补丁地址溢出")?;
            let mut old_protect = 0u32;
            let protect_ok = unsafe {
                VirtualProtectEx(
                    pi.hProcess,
                    remote_patch as *mut _,
                    MATCH_BYPASS_PATCH.len(),
                    PAGE_EXECUTE_READWRITE,
                    &mut old_protect,
                )
            };
            if protect_ok == 0 {
                bail!(
                    "VirtualProtectEx(RVA {patch_rva:#x}) 失败：{}",
                    std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
                );
            }
            let write_ok = unsafe {
                WriteProcessMemory(
                    pi.hProcess,
                    remote_patch as *mut _,
                    MATCH_BYPASS_PATCH.as_ptr() as *const _,
                    MATCH_BYPASS_PATCH.len(),
                    std::ptr::null_mut(),
                )
            };
            let _ = unsafe {
                VirtualProtectEx(
                    pi.hProcess,
                    remote_patch as *mut _,
                    MATCH_BYPASS_PATCH.len(),
                    old_protect,
                    &mut old_protect,
                )
            };
            if write_ok == 0 {
                bail!(
                    "写入旁路失败 (RVA {patch_rva:#x})：{}",
                    std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
                );
            }
        }

        let resumed = unsafe { ResumeThread(pi.hThread) };
        if resumed == u32::MAX {
            bail!(
                "ResumeThread 失败：{}",
                std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
            );
        }
        Ok(())
    })();

    match inject_result {
        Ok(()) => {
            cleanup_handles();
            Ok(pid)
        }
        Err(error) => {
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(pi.hProcess, 1);
            }
            cleanup_handles();
            Err(error)
        }
    }
}

/// 读取挂起进程主模块基址（ASLR）。
#[cfg(windows)]
fn remote_main_image_base(pid: u32) -> Result<usize> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
        TH32CS_SNAPMODULE32,
    };

    // SAFETY: Toolhelp 快照句柄按文档 CloseHandle 释放。
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
    if snap == INVALID_HANDLE_VALUE {
        bail!(
            "CreateToolhelp32Snapshot 失败：{}",
            std::io::Error::last_os_error()
        );
    }
    let mut entry = unsafe { std::mem::zeroed::<MODULEENTRY32W>() };
    entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
    let ok = unsafe { Module32FirstW(snap, &mut entry) };
    if ok == 0 {
        unsafe {
            CloseHandle(snap);
        }
        bail!("Module32FirstW 失败：{}", std::io::Error::last_os_error());
    }
    // 主模块通常是快照中的第一项；再核对路径以免拿错。
    let mut base = entry.modBaseAddr as usize;
    loop {
        let name = String::from_utf16_lossy(
            &entry.szModule[..entry
                .szModule
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szModule.len())],
        );
        if name.to_ascii_lowercase().ends_with(".exe") {
            base = entry.modBaseAddr as usize;
            break;
        }
        if unsafe { Module32NextW(snap, &mut entry) } == 0 {
            break;
        }
    }
    unsafe {
        CloseHandle(snap);
    }
    if base == 0 {
        bail!("无法确定安装进程映像基址");
    }
    Ok(base)
}

#[cfg(not(windows))]
fn launch_suspended_inject_and_patch(
    _installer: &Path,
    _work_dir: &Path,
    _proxy_dll: &Path,
) -> Result<u32> {
    bail!("安装包注入启动仅支持 Windows")
}

/// 在 PE 中定位需旁路的函数入口 RVA：
/// - `BI_MatchProductModelPreload` / `BI_MatchProductModel`（机型白名单）
/// - `CSetupHandler::WinVersionMatch`（要求 CurrentBuildNumber >= 22000，即 Win11）
fn find_match_product_patch_rvas(pe: &[u8]) -> Result<Vec<u32>> {
    let (sections, _image_base) = parse_pe_sections(pe)?;
    let (text_rva, text_off, text_size) = sections
        .iter()
        .find(|(name, ..)| name.starts_with(b".text"))
        .map(|(_, va, _, rawptr, rawsize)| (*va, *rawptr, *rawsize))
        .context("PE 中无 .text 节")?;
    let text = pe
        .get(text_off..text_off + text_size)
        .context(".text 节超出文件范围")?;

    // (签名前缀, 期望序言)
    let targets: &[(&[u8], &[u8])] = &[
        (
            b"bool __cdecl BI_MatchProductModelPreload",
            &[0x40, 0x56, 0x48, 0x83, 0xEC, 0x40],
        ),
        (
            b"bool __cdecl BI_MatchProductModel(",
            &[0x40, 0x56, 0x48, 0x83, 0xEC, 0x40],
        ),
        // Win11 门闸：CurrentBuildNumber >= 22000
        (
            b"bool __cdecl CSetupHandler::WinVersionMatch(void)",
            &[0x4C, 0x8B, 0xDC],
        ),
    ];

    let mut rvas = Vec::new();
    for (sig, prologue) in targets {
        let Some(sig_off) = find_bytes(pe, sig) else {
            continue;
        };
        let sig_rva = off_to_rva(&sections, sig_off)
            .with_context(|| format!("签名不在任何节中：{}", String::from_utf8_lossy(sig)))?;

        let lea = find_lea_to_rva(text, text_rva, sig_rva).with_context(|| {
            format!(
                "未找到对 {} 的代码引用",
                String::from_utf8_lossy(&sig[..sig.len().min(48)])
            )
        })?;

        let func_off_in_text = find_func_start_before(text, lea, prologue).with_context(|| {
            format!(
                "无法回溯到函数入口：{}",
                String::from_utf8_lossy(&sig[..sig.len().min(48)])
            )
        })?;
        let file_off = text_off + func_off_in_text;
        let actual = pe
            .get(file_off..file_off + prologue.len())
            .context("函数入口超出文件范围")?;
        if actual != *prologue {
            bail!(
                "函数序言不符（{} off={file_off:#x}）：{:02X?}",
                String::from_utf8_lossy(&sig[..sig.len().min(40)]),
                actual
            );
        }
        let rva = off_to_rva(&sections, file_off).context("函数入口 RVA 计算失败")?;
        if !rvas.contains(&rva) {
            rvas.push(rva);
        }
    }

    if rvas.is_empty() {
        bail!("安装包中未找到 MatchProduct / WinVersionMatch");
    }
    Ok(rvas)
}

fn find_lea_to_rva(text: &[u8], text_rva: u32, target_rva: u32) -> Option<usize> {
    let mut i = 0;
    while i + 7 <= text.len() {
        let rex = text[i];
        if matches!(rex, 0x48 | 0x4C) && text[i + 1] == 0x8D && text[i + 2] & 0xC7 == 0x05 {
            let disp = i32::from_le_bytes(text[i + 3..i + 7].try_into().unwrap());
            let instr_rva = i64::from(text_rva) + i as i64;
            let target = instr_rva + 7 + i64::from(disp);
            if target == i64::from(target_rva) {
                return Some(i);
            }
            i += 7;
            continue;
        }
        i += 1;
    }
    None
}

fn find_func_start_before(text: &[u8], lea_off: usize, prologue: &[u8]) -> Option<usize> {
    let start = lea_off.saturating_sub(0x400);
    let plen = prologue.len();
    for i in (start..=lea_off).rev() {
        if i + plen > text.len() {
            continue;
        }
        if &text[i..i + plen] != prologue {
            continue;
        }
        if i > 0 && matches!(text[i - 1], 0xCC | 0xC3) {
            return Some(i);
        }
    }
    // 回退：窗口内直接匹配序言
    for i in (start..=lea_off).rev() {
        if i + plen <= text.len() && &text[i..i + plen] == prologue {
            return Some(i);
        }
    }
    None
}

fn rollback_after_error(
    error: anyhow::Error,
    proxy: &Path,
    previous: Option<&[u8]>,
    backup: &Path,
    backup_existed: bool,
    previous_spoof: Option<Option<&str>>,
) -> anyhow::Error {
    match rollback_proxy(proxy, previous, backup, backup_existed, previous_spoof) {
        Ok(()) => error,
        Err(rollback_error) => error.context(format!(
            "回滚 {} 也失败：{rollback_error:#}",
            proxy.display()
        )),
    }
}

fn rollback_proxy(
    proxy: &Path,
    previous: Option<&[u8]>,
    backup: &Path,
    backup_existed: bool,
    previous_spoof: Option<Option<&str>>,
) -> Result<()> {
    let mut errors = Vec::new();
    if let Some(prev_spoof) = previous_spoof
        && let Err(err) = crate::patches::device::restore_spoof_model(prev_spoof)
    {
        errors.push(format!("无法恢复 SpoofDevice 注册表状态：{err:#}"));
    }
    let restored = match previous {
        Some(bytes) if fs::read(proxy).ok().as_deref() == Some(bytes) => Ok(()),
        Some(bytes) => crate::install::write_file_atomic(proxy, bytes),
        None if proxy.is_file() => fs::remove_file(proxy).map_err(anyhow::Error::from),
        None => Ok(()),
    };
    if let Err(err) = restored {
        errors.push(format!("无法恢复 {}：{err:#}", proxy.display()));
        if backup.is_file() {
            errors.push(format!("已保留备份 {}", backup.display()));
        }
    } else if !backup_existed
        && backup.is_file()
        && let Err(err) = fs::remove_file(backup)
    {
        errors.push(format!("无法移除 {}：{err}", backup.display()));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("{}", errors.join("；"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deploys_proxy_for_pc_continuity_installer_before_launch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let installer = dir.join("小米互联最新版本_1.1.2.36_d887cad6.exe");
        fs::write(&installer, b"not a Windows executable").unwrap();

        // 非法 exe 会导致启动失败，但启动前应已释放 msimg32.dll；失败后回滚删除。
        assert!(launch_installer(&installer).is_err());
        assert_eq!(
            crate::patches::device::try_current_spoof_model().unwrap(),
            None
        );

        let proxy = dir.join(crate::patches::device::PROXY_DLL_NAME);
        assert!(!proxy.exists());
        // 启动失败会回滚代理；验证 prepare 路径对小米互联同样生效。
        let _ = prepare_installer(&installer).unwrap();
        assert!(
            crate::patches::device::proxy_is_current(&dir),
            "小米互联安装包也应释放设备伪装代理"
        );
        assert!(proxy.exists());
    }

    #[test]
    fn prepares_embedded_proxy_next_to_installer() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let installer = dir.join("NeR5_XiaomiPCManager_feature_5.8.0.74.exe");
        fs::write(&installer, b"fixture").unwrap();

        let proxy = prepare_installer(&installer).unwrap();

        assert_eq!(proxy, dir.join(crate::patches::device::PROXY_DLL_NAME));
        assert!(crate::patches::device::proxy_is_current(&dir));
    }

    #[test]
    fn restores_existing_proxy_when_installer_fails_to_launch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let installer = dir.join("Broken_XiaomiPCManager_5.8.0.95_fixture.exe");
        let proxy = dir.join(crate::patches::device::PROXY_DLL_NAME);
        fs::write(&installer, b"not a Windows executable").unwrap();
        fs::write(&proxy, b"original proxy").unwrap();

        crate::patches::device::ensure_spoof_model("previous-model").unwrap();
        assert!(launch_installer(&installer).is_err());
        assert_eq!(
            crate::patches::device::try_current_spoof_model()
                .unwrap()
                .as_deref(),
            Some("previous-model")
        );

        assert_eq!(fs::read(&proxy).unwrap(), b"original proxy");
        assert!(!crate::install::backup_path(&proxy).exists());
    }

    #[test]
    fn restores_existing_proxy_when_proxy_deployment_fails() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let installer = dir.join("Broken_XiaomiPCManager_5.8.0.95_fixture.exe");
        let proxy = dir.join(crate::patches::device::PROXY_DLL_NAME);
        let backup = crate::install::backup_path(&proxy);
        let temporary = dir.join("msimg32.dll.patch.tmp");
        fs::write(&installer, b"not a Windows executable").unwrap();
        fs::write(&proxy, b"original proxy").unwrap();
        // 让 backup 路径成为目录以真实触发 deploy_proxy 在准备阶段失败
        fs::create_dir(&backup).unwrap();
        fs::create_dir(&temporary).unwrap();

        let error = launch_installer(&installer).unwrap_err();
        assert!(format!("{error:#}").contains("备份路径不是文件"));
        assert_eq!(fs::read(&proxy).unwrap(), b"original proxy");
        assert!(backup.is_dir(), "预先存在的 backup 目录不应被移除");
        assert!(temporary.is_dir(), "预先存在的临时路径不应被删除");
    }

    #[test]
    fn rollback_keeps_the_only_backup_if_restore_fails() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let proxy = dir.join(crate::patches::device::PROXY_DLL_NAME);
        let backup = crate::install::backup_path(&proxy);
        let temporary = dir.join("msimg32.dll.patch.tmp");
        // 模拟无法写回原文件，备份是用户原件的唯一副本。
        fs::create_dir(&proxy).unwrap();
        fs::write(&backup, b"previous-bytes").unwrap();
        fs::write(&temporary, b"stale-tmp").unwrap();

        let err =
            rollback_proxy(&proxy, Some(b"previous-bytes"), &backup, false, None).unwrap_err();
        assert!(format!("{err:#}").contains(&proxy.display().to_string()));
        assert_eq!(fs::read(&backup).unwrap(), b"previous-bytes");
        // 原子写入自行清理本次创建的临时文件，旧版本的同名文件不属于本次操作。
        assert_eq!(fs::read(&temporary).unwrap(), b"stale-tmp");
    }

    #[cfg(windows)]
    #[test]
    fn rollback_retains_original_until_locked_file_can_be_restored() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let file = dir.join("locked.dll");
        fs::write(&file, b"original").unwrap();
        let backup = crate::install::ensure_backup(&file).unwrap();
        fs::write(&file, b"replacement").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let restore = || rollback_proxy(&file, Some(b"original"), &backup, false, None);
        let error = restore().unwrap_err();
        assert!(format!("{error:#}").contains(&backup.display().to_string()));
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        drop(lock);
        assert_eq!(fs::read(&file).unwrap(), b"replacement");
        restore().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"original");
        assert!(!backup.exists());
    }

    /// 用本机真实小米互联安装包验证旁路点定位（可选，需显式设置环境变量）。
    #[test]
    #[ignore = "requires MIPCM_PCC_INSTALLER_FIXTURE pointing to the real installer"]
    fn locates_match_product_in_real_pc_continuity_installer() {
        let path = std::env::var_os("MIPCM_PCC_INSTALLER_FIXTURE")
            .map(PathBuf::from)
            .expect("MIPCM_PCC_INSTALLER_FIXTURE must point to the installer");
        let pe = fs::read(&path).unwrap();
        let rvas = find_match_product_patch_rvas(&pe).expect("应能定位旁路点");
        // 1.1.2.36：Preload / Match / WinVersionMatch
        assert!(rvas.contains(&0x000C_9340), "缺少 Preload 入口：{rvas:x?}");
        assert!(
            rvas.contains(&0x000C_9440),
            "缺少 MatchProductModel 入口：{rvas:x?}"
        );
        assert!(
            rvas.contains(&0x000C_CA40),
            "缺少 WinVersionMatch 入口：{rvas:x?}"
        );
        assert_eq!(rvas.len(), 3, "应正好定位 3 个旁路点：{rvas:x?}");
    }

    #[test]
    fn version_six_installer_never_prepares_a_legacy_proxy() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "PC_XiaomiPCManager_stable_6.0.2.30_abc.exe",
            "XiaomiPCManagerInstaller.exe",
            "unknown_5.8.0.74.exe",
            "PC_5.8.0.74_XiaomiPCManager_stable.exe",
            "PC_XiaomiPCManager_6.0_5.8.0.74.exe",
            "HyperConnect_XiaomiPCManager_6.0.0.39.exe",
            "PC_XiaomiPCManager_5.8.0.74_or_6.0.2.30.exe",
            "6.0.0.39_XiaomiPCManager_5.8.0.74.exe",
        ] {
            let installer = dir.path().join(name);
            assert!(!legacy_installer(&installer), "{name}");
            fs::write(&installer, b"not an installer").unwrap();
            assert!(prepare_installer(&installer).is_err());
            assert!(!dir.path().join("msimg32.dll").exists());
            assert_eq!(
                crate::patches::device::try_current_spoof_model().unwrap(),
                None
            );
        }
    }
}
