//! 同步 WinHTTP 下载。由调用方持有临时文件，成功后再发布到目标路径。
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    io::{self, Write},
    ptr,
};
use windows_sys::{Win32::Networking::WinHttp::*, core::w};

struct Handle(*mut c_void);
impl Handle {
    fn checked(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 每个非空 WinHTTP 句柄只有一个所有者，按请求、连接、会话的顺序释放。
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn checked(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Url {
    host: Vec<u16>,
    port: u16,
    resource: Vec<u16>,
    secure: bool,
}

impl Url {
    fn parse(url: &str) -> Result<Self> {
        ensure!(!url.chars().any(char::is_control), "下载地址包含控制字符");
        let url = url.split('#').next().unwrap_or_default();
        let wide: Vec<_> = url.encode_utf16().chain([0]).collect();
        let mut parts = URL_COMPONENTS {
            dwStructSize: size_of::<URL_COMPONENTS>() as u32,
            dwHostNameLength: u32::MAX,
            dwUrlPathLength: u32::MAX,
            dwExtraInfoLength: u32::MAX,
            dwUserNameLength: u32::MAX,
            dwPasswordLength: u32::MAX,
            ..Default::default()
        };
        // SAFETY: wide 在复制各段之前一直有效，所有返回的非空字符串都是其子串。
        unsafe {
            checked(WinHttpCrackUrl(wide.as_ptr(), 0, 0, &mut parts))
                .context("无法解析下载地址")?;
            ensure!(
                matches!(
                    parts.nScheme,
                    WINHTTP_INTERNET_SCHEME_HTTP | WINHTTP_INTERNET_SCHEME_HTTPS
                ) && parts.dwHostNameLength > 0
                    && parts.nPort != 0,
                "下载地址必须指向 HTTP(S) 主机"
            );
            ensure!(
                parts.dwUserNameLength == 0 && parts.dwPasswordLength == 0,
                "下载地址不能包含用户名或密码"
            );
            let mut host =
                std::slice::from_raw_parts(parts.lpszHostName, parts.dwHostNameLength as usize)
                    .to_vec();
            host.push(0);
            let mut resource = if parts.dwUrlPathLength == 0 {
                vec![b'/' as u16]
            } else {
                std::slice::from_raw_parts(parts.lpszUrlPath, parts.dwUrlPathLength as usize)
                    .to_vec()
            };
            if parts.dwExtraInfoLength != 0 {
                resource.extend_from_slice(std::slice::from_raw_parts(
                    parts.lpszExtraInfo,
                    parts.dwExtraInfoLength as usize,
                ));
            }
            resource.push(0);
            Ok(Self {
                host,
                port: parts.nPort,
                resource,
                secure: parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS,
            })
        }
    }
}

fn header_number(request: &Handle, query: u32) -> io::Result<u64> {
    let mut value = 0_u64;
    // WinHTTP 只允许用 DWORD 查询状态码。文件长度可以超过 4 GiB。
    let (flag, mut size) = if query == WINHTTP_QUERY_STATUS_CODE {
        (WINHTTP_QUERY_FLAG_NUMBER, size_of::<u32>() as u32)
    } else {
        (WINHTTP_QUERY_FLAG_NUMBER64, size_of::<u64>() as u32)
    };
    // SAFETY: 8 字节对齐缓冲区容纳两种返回类型，DWORD 只写小端低 4 字节。
    unsafe {
        checked(WinHttpQueryHeaders(
            request.0,
            query | flag,
            ptr::null(),
            ptr::from_mut(&mut value).cast(),
            &mut size,
            ptr::null_mut(),
        ))?;
    }
    Ok(value)
}

pub(crate) fn download(url: &str, output: &mut impl Write) -> Result<u64> {
    let url = Url::parse(url)?;
    // SAFETY: 同步会话不持有异步回调。参数字符串以 NUL 结尾，所有父句柄活到下载结束。
    unsafe {
        let session = Handle::checked(WinHttpOpen(
            w!("MIPCPlus"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        ))
        .context("初始化 WinHTTP 失败")?;
        checked(WinHttpSetTimeouts(
            session.0, 15_000, 30_000, 30_000, 60_000,
        ))?;
        let connection = Handle::checked(WinHttpConnect(session.0, url.host.as_ptr(), url.port, 0))
            .context("连接下载服务器失败")?;
        let flags = if url.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = Handle::checked(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            url.resource.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            flags,
        ))
        .context("建立下载请求失败")?;
        checked(WinHttpSendRequest(
            request.0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            0,
            0,
        ))
        .context("发送下载请求失败")?;
        checked(WinHttpReceiveResponse(request.0, ptr::null_mut())).context("未收到下载响应")?;
        let status = header_number(&request, WINHTTP_QUERY_STATUS_CODE)?;
        ensure!(status == 200, "下载失败（HTTP {status}）");
        let expected = match header_number(&request, WINHTTP_QUERY_CONTENT_LENGTH) {
            Ok(size) => Some(size),
            Err(e) if e.raw_os_error() == Some(ERROR_WINHTTP_HEADER_NOT_FOUND as i32) => None,
            Err(e) => return Err(e).context("读取下载长度失败"),
        };
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut total = 0;
        loop {
            let mut count = 0;
            checked(WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut count,
            ))
            .context("下载中断")?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count as usize])?;
            total += u64::from(count);
        }
        ensure!(
            total > 0 && expected.is_none_or(|n| n == total),
            "下载内容为空或不完整"
        );
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_query_and_port_without_credentials_or_fragment() {
        let url = Url::parse("https://example.org:8443/a%20b.exe?x=1&y=%23#frag").unwrap();
        assert_eq!(String::from_utf16_lossy(&url.host), "example.org\0");
        assert_eq!(url.port, 8443);
        assert!(url.secure);
        assert_eq!(
            String::from_utf16_lossy(&url.resource),
            "/a%20b.exe?x=1&y=%23\0"
        );
        let root = Url::parse("http://example.org?q=a").unwrap();
        assert_eq!(String::from_utf16_lossy(&root.resource), "/?q=a\0");
        assert!(!root.secure);
        for bad in [
            "https://x:y@example.org/",
            "https://host/\0x",
            "file:///c:/x",
            "http://",
        ] {
            assert!(Url::parse(bad).is_err(), "{bad}");
        }
    }
}
