//! 两类安装包共享命名规则和下载流程。先下载到目标目录中的临时文件，完整接收后再发布。
use super::InstallerFamily;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

fn valid_executable_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("exe")
        || stem.trim_matches('.').is_empty()
        || name.len() > 255
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
    {
        return false;
    }
    // Windows 按首个点前的名称匹配保留设备名，例如 NUL.backup.exe。
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(
        base.as_bytes(),
        b"CON"
            | b"PRN"
            | b"AUX"
            | b"NUL"
            | [b'C', b'O', b'M', b'0'..=b'9']
            | [b'L', b'P', b'T', b'0'..=b'9']
    )
}

pub(super) fn filename(family: InstallerFamily, url: &str) -> Result<&str> {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let (scheme, rest) = path
        .split_once("://")
        .context("下载地址必须使用 http:// 或 https://")?;
    ensure!(
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"),
        "下载地址必须使用 http:// 或 https://"
    );
    let (host, resource) = rest.split_once('/').unwrap_or((rest, ""));
    ensure!(!host.is_empty(), "下载地址缺少主机名");
    Ok(resource
        .rsplit('/')
        .next()
        .filter(|name| valid_executable_name(name))
        .unwrap_or(match family {
            InstallerFamily::Manager => "XiaomiPCManagerInstaller.exe",
            InstallerFamily::Xiaoai => "XiaoaiAgent_Setup.exe",
        }))
}

pub(super) fn save(family: InstallerFamily, url: &str, target_dir: &Path) -> Result<PathBuf> {
    let filename = filename(family, url)?;
    let target = target_dir.join(filename);
    if target.try_exists()? {
        bail!("下载目标已存在，为避免覆盖已取消：{}", target.display());
    }
    #[cfg(windows)]
    {
        let mut temporary = tempfile::Builder::new()
            .prefix(".mipcplus-")
            .suffix(".download.tmp")
            .tempfile_in(target_dir)
            .context("创建临时下载文件失败")?;
        let result = crate::infra::http::download(url, temporary.as_file_mut());
        super::diagnostics::record(
            "download.exit",
            serde_json::json!({
                "transport": "WinHTTP", "success": result.is_ok(), "bytes": result.as_ref().ok(),
            }),
        );
        result?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(&target)
            .with_context(|| format!("无法保存安装包，未覆盖现有目标 {}", target.display()))?;
        Ok(target)
    }
    #[cfg(not(windows))]
    bail!("下载安装包仅支持 Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::pc_manager_installer::{download_filename, download_installer};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn installer_names_respect_family_and_exclude_device_names() {
        assert_eq!(
            download_filename(
                "https://example.com/releases/NeR5_XiaomiPCManager_5.8.0.74.exe?file=1"
            )
            .unwrap(),
            "NeR5_XiaomiPCManager_5.8.0.74.exe"
        );
        for unsafe_name in [
            "NUL.exe",
            "con.txt.exe",
            "COM1.exe",
            "lpt9.EXE",
            ".exe",
            "bad:name.exe",
            r"sub\setup.exe",
        ] {
            let url = format!("https://example.org/{unsafe_name}");
            assert_eq!(
                download_filename(&url).unwrap(),
                "XiaomiPCManagerInstaller.exe"
            );
        }
        assert_eq!(
            filename(InstallerFamily::Xiaoai, "https://example.exe").unwrap(),
            "XiaoaiAgent_Setup.exe"
        );
        assert_eq!(
            download_filename("https://example.com/download?id=123").unwrap(),
            "XiaomiPCManagerInstaller.exe"
        );
        assert!(download_filename("ftp://example.com/setup.exe").is_err());
        assert!(download_filename("http:///setup.exe").is_err());
    }

    #[cfg(windows)]
    fn serve_once(
        response: &'static str,
        on_request: impl FnOnce(&str) + Send + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            while !request.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut request).unwrap() > 0);
            }
            on_request(&request);
            reader.get_mut().write_all(response.as_bytes()).unwrap();
        });
        (format!("http://{address}"), server)
    }

    #[cfg(windows)]
    #[test]
    fn downloads_installer_over_loopback() {
        let dir = tempfile::tempdir().unwrap();
        let (host, server) = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload",
            |_| {},
        );
        let url = format!("{host}/Test_XiaomiPCManager_feature_5.8.0.74.exe");
        let downloaded = download_installer(&url, dir.path()).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(downloaded).unwrap(), b"payload");
    }

    #[cfg(windows)]
    #[test]
    fn chunked_download_preserves_query_and_publishes_the_xiaoai_name_once() {
        let dir = tempfile::tempdir().unwrap();
        let (host, server) = serve_once(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nfoo\r\n3\r\nbar\r\n0\r\n\r\n",
            |request| assert!(request.starts_with("GET /download?file=test%20package&n=2 HTTP/")),
        );
        let url = format!("{host}/download?file=test%20package&n=2#skip");
        let path = crate::install::xiaoai_installer::download_installer(&url, dir.path()).unwrap();
        server.join().unwrap();
        assert_eq!(path, dir.path().join("XiaoaiAgent_Setup.exe"));
        assert_eq!(fs::read(path).unwrap(), b"foobar");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn destination_created_during_download_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("installer.exe");
        let competing_path = target.clone();
        let (host, server) = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata",
            move |_| fs::write(competing_path, b"other").unwrap(),
        );
        let result = download_installer(&format!("{host}/installer.exe"), dir.path());
        server.join().unwrap();
        assert!(result.unwrap_err().to_string().contains("未覆盖现有目标"));
        assert_eq!(fs::read(target).unwrap(), b"other");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn failures_never_publish_partial_packages_or_replace_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("installer.exe");
        for response in [
            "HTTP/1.1 404 Not Found\r\nContent-Length: 5\r\nConnection: close\r\n\r\nerror",
            "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nshort",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ] {
            let (host, server) = serve_once(response, |_| {});
            let url = format!("{host}/installer.exe");
            let result = download_installer(&url, dir.path());
            server.join().unwrap();
            let error = result.unwrap_err();
            if response.starts_with("HTTP/1.1 404") {
                assert!(error.to_string().contains("HTTP 404"), "{error:#}");
            } else {
                assert!(error.to_string().contains("下载"), "{error:#}");
            }
            assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
        }
        fs::write(&target, b"original").unwrap();
        assert!(download_installer("http://127.0.0.1/installer.exe", dir.path()).is_err());
        assert_eq!(fs::read(target).unwrap(), b"original");
    }
}
