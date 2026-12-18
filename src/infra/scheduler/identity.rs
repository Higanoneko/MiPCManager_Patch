//! 计划任务可能将用户写成 SID 或解析后的本地账户名。始终按 SID 核对。
use anyhow::{Context, Result};
use std::{io, ptr};
use windows::core::PWSTR;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{Authorization::ConvertSidToStringSidW, *},
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

#[repr(C)]
struct UserBuffer {
    user: TOKEN_USER,
    data: [u8; SECURITY_MAX_SID_SIZE as usize],
}

pub(super) fn current() -> Result<String> {
    let mut token = ptr::null_mut();
    let mut size = 0;
    let mut buffer = UserBuffer {
        user: TOKEN_USER::default(),
        data: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    // SAFETY: UserBuffer 保证 TOKEN_USER 对齐，尾部足够容纳任意有效 SID。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error()).context("读取当前用户令牌失败");
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            ptr::from_mut(&mut buffer).cast(),
            size_of::<UserBuffer>() as u32,
            &mut size,
        );
        let result = (ok == 0).then(io::Error::last_os_error);
        CloseHandle(token);
        if let Some(error) = result {
            return Err(error).context("读取当前用户 SID 失败");
        }
        as_string(buffer.user.User.Sid)
    }
}

unsafe fn as_string(sid: PSID) -> Result<String> {
    let mut value = ptr::null_mut();
    // SAFETY: 调用方提供 Win32 返回的有效 SID。字符串由系统分配并用 LocalFree 释放。
    unsafe {
        if ConvertSidToStringSidW(sid, &mut value) == 0 {
            return Err(io::Error::last_os_error()).context("转换 SID 失败");
        }
        let result = PWSTR(value).to_string();
        LocalFree(value.cast());
        Ok(result?)
    }
}

pub(super) fn matches(id: &str, sid: &str) -> bool {
    if id.eq_ignore_ascii_case(sid) {
        return true;
    }
    if id.is_empty() || id.contains('\0') || id.starts_with("S-1-") {
        return false;
    }
    let account: Vec<_> = id.encode_utf16().chain([0]).collect();
    let mut domain = [0u16; 256];
    let mut domain_size = domain.len() as u32;
    let mut data = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
    let mut size = size_of_val(&data) as u32;
    let mut kind = 0;
    // SAFETY: 两个缓冲区分别按字节和 UTF-16 单元传递容量，只在查询成功时转换。
    unsafe {
        LookupAccountNameW(
            ptr::null(),
            account.as_ptr(),
            data.as_mut_ptr().cast(),
            &mut size,
            domain.as_mut_ptr(),
            &mut domain_size,
            &mut kind,
        ) != 0
            && kind == SidTypeUser
            && as_string(data.as_mut_ptr().cast()).is_ok_and(|actual| actual == sid)
    }
}
