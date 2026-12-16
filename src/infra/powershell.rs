//! Windows PowerShell 调用辅助。
//!
//! 为各业务模块提供固定系统路径、统一 UTF-8 输出与本机代码页回退。

#[cfg(windows)]
use anyhow::Context;
use anyhow::{Result, bail};
#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;
#[cfg(windows)]
use windows_sys::Win32::Globalization::{GetOEMCP, MultiByteToWideChar};
#[cfg(windows)]
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;

#[cfg(windows)]
const UTF8_OUTPUT_COMMAND: &str = "$OutputEncoding = [Console]::OutputEncoding = \
    [System.Text.UTF8Encoding]::new($false); \
    & ([ScriptBlock]::Create($env:MIPCM_POWERSHELL_SCRIPT))";

/// 执行 PowerShell 命令并返回 stdout。
///
/// 非零退出码始终上报失败，同时保留标准输出中的诊断信息。
#[cfg(windows)]
pub fn run_powershell(script: &str) -> Result<String> {
    run_with_env(script, &[])
}

/// 参数通过子进程私有环境传入，不拼接 PowerShell 命令。
#[cfg(windows)]
pub(crate) fn run_with_env(script: &str, params: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let powershell = system_powershell_path()?;
    let output = Command::new(&powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            UTF8_OUTPUT_COMMAND,
        ])
        .envs(params.iter().copied())
        .env("MIPCM_POWERSHELL_SCRIPT", script)
        .output()
        .with_context(|| format!("无法启动系统 Windows PowerShell：{}", powershell.display()))?;
    let stdout = decode_powershell_output(&output.stdout);
    if !output.status.success() {
        let trimmed_stdout = stdout.trim();
        let stderr = decode_powershell_output(&output.stderr);
        let trimmed_stderr = stderr.trim();
        let detail = format!("{trimmed_stderr}\n{trimmed_stdout}");
        bail!(
            "PowerShell 执行失败（{}）：{}",
            output.status,
            detail.trim()
        );
    }
    Ok(stdout)
}

/// 返回系统 Windows\System32 目录下的受信任系统工具路径（不依赖 `PATH`）。
#[cfg(windows)]
pub(crate) fn system32_tool_path(rel_path: &str) -> Result<PathBuf> {
    let mut buffer = vec![0_u16; 32_768];
    // SAFETY: buffer 指向可写的 u16 数组，长度以 u32 准确传入。
    let length = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 {
        return Err(std::io::Error::last_os_error()).context("无法获取 Windows 系统目录");
    }
    if length as usize >= buffer.len() {
        bail!("Windows 系统目录路径过长");
    }
    let windows_dir = PathBuf::from(OsString::from_wide(&buffer[..length as usize]));
    let tool = windows_dir.join("System32").join(rel_path);
    if !tool.is_file() {
        bail!("未找到系统工具：{}", tool.display());
    }
    Ok(tool)
}

#[cfg(windows)]
pub(crate) fn decode_console_bytes(bytes: &[u8]) -> String {
    decode_powershell_output(bytes)
}

/// 返回系统自带的 Windows PowerShell 5.1 路径，不依赖 `PATH`，也不会选择 `pwsh.exe`。
#[cfg(windows)]
pub(crate) fn system_powershell_path() -> Result<PathBuf> {
    system32_tool_path(r"WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(windows)]
fn decode_powershell_output(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }

    // Windows PowerShell 5.1 在 UTF-8 前导脚本执行前发生解析错误时，仍可能按
    // 控制台 OEM 代码页写入管道，因此保留本机代码页回退。
    // SAFETY: GetOEMCP 不接收参数，也不要求调用方维持额外不变量。
    let oem_code_page = unsafe { GetOEMCP() };
    decode_windows_code_page(bytes, oem_code_page)
        .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(windows)]
fn decode_windows_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let byte_count = i32::try_from(bytes.len()).ok()?;
    // SAFETY: bytes 在调用期间有效；第一次调用只查询所需 UTF-16 长度。
    let wide_count = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            byte_count,
            std::ptr::null_mut(),
            0,
        )
    };
    if wide_count == 0 {
        return None;
    }

    let mut wide = vec![0_u16; wide_count as usize];
    // SAFETY: wide 已按上一次调用返回的长度分配，两个切片在调用期间均有效。
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            0,
            bytes.as_ptr(),
            byte_count,
            wide.as_mut_ptr(),
            wide_count,
        )
    };
    if written == 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(not(windows))]
pub fn run_powershell(_script: &str) -> Result<String> {
    bail!("PowerShell 仅支持 Windows")
}

#[cfg(not(windows))]
pub(crate) fn system_powershell_path() -> Result<PathBuf> {
    bail!("系统 Windows PowerShell 仅支持 Windows")
}

#[cfg(not(windows))]
pub(crate) fn system32_tool_path(_rel_path: &str) -> Result<PathBuf> {
    bail!("Windows System32 工具仅支持 Windows")
}

#[cfg(not(windows))]
pub(crate) fn decode_console_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(all(test, windows))]
mod tests {
    use super::decode_windows_code_page;

    #[test]
    fn passes_path_as_literal_child_data() {
        let literal = r#"D:\中文 路径\'$(1+1) & test"#;
        let result = super::run_with_env(
            "$env:MIPCM_TEST_VALUE",
            &[("MIPCM_TEST_VALUE", literal.as_ref())],
        )
        .unwrap();
        assert_eq!(result.trim_end(), literal);
    }

    #[test]
    fn decodes_cp936_output() {
        let encoded = [177, 224, 194, 235, 178, 226, 202, 212];
        assert_eq!(
            decode_windows_code_page(&encoded, 936).as_deref(),
            Some("编码测试")
        );
    }
}
