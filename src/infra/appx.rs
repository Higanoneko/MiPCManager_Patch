//! 当前用户的 Windows 应用包注册。应用名称和发布者由调用方明确给出。
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use windows::{
    Foundation::Uri,
    Management::Deployment::{DeploymentOptions, DeploymentResult, PackageManager},
    Win32::{
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        UI::Shell::UrlCreateFromPathW,
    },
    core::{HSTRING, PWSTR},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Package {
    pub full_name: String,
    pub version: String,
    pub path: PathBuf,
    pub development: bool,
    pub healthy: bool,
}

/// 部署的异步操作需要在 MTA 等待，不更改 GUI 调用线程原有的 COM 模型。
pub(crate) fn with_manager<T: Send + 'static>(
    action: impl FnOnce(&Packages) -> Result<T> + Send + 'static,
) -> Result<T> {
    std::thread::Builder::new()
        .spawn(move || {
            unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
            let result = PackageManager::new()
                .map_err(anyhow::Error::from)
                .and_then(|manager| action(&Packages(manager)));
            unsafe { RoUninitialize() };
            result
        })?
        .join()
        .map_err(|_| anyhow::anyhow!("Windows 应用包管理线程异常结束"))?
}

pub(crate) struct Packages(PackageManager);

/// 只读检查本机「受信任的人」中的完整 DER 内容。Windows 部署时仍会独立验证签名。
#[cfg(any(midrop_local_certificate, test))]
pub(crate) fn trusted_people_contains(der: &[u8]) -> bool {
    use windows_sys::Win32::Security::Cryptography::{
        CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG,
        CERT_SYSTEM_STORE_LOCAL_MACHINE, CertCloseStore, CertEnumCertificatesInStore,
        CertFreeCertificateContext, CertOpenStore,
    };
    // SAFETY: 不创建证书库。枚举会释放上一次返回的上下文，提前退出时自行释放。
    // 比较借用的证书字节只在当前上下文仍然存活时进行。
    unsafe {
        let store = CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            0,
            0,
            CERT_SYSTEM_STORE_LOCAL_MACHINE
                | CERT_STORE_READONLY_FLAG
                | CERT_STORE_OPEN_EXISTING_FLAG,
            windows_sys::core::w!("TrustedPeople").cast(),
        );
        if store.is_null() {
            return false;
        }
        let mut current = CertEnumCertificatesInStore(store, std::ptr::null());
        while let Some(cert) = current.as_ref() {
            if !cert.pbCertEncoded.is_null()
                && cert.cbCertEncoded as usize == der.len()
                && std::slice::from_raw_parts(cert.pbCertEncoded, der.len()) == der
            {
                CertFreeCertificateContext(current);
                break;
            }
            current = CertEnumCertificatesInStore(store, current);
        }
        CertCloseStore(store, 0);
        !current.is_null()
    }
}

impl Packages {
    pub fn query(&self, name: &str, publisher: &str) -> Result<Option<Package>> {
        let packages = self.0.FindPackagesByUserSecurityIdNamePublisher(
            &HSTRING::new(),
            &HSTRING::from(name),
            &HSTRING::from(publisher),
        )?;
        let it = packages.First()?;
        let mut result = None;
        while it.HasCurrent()? {
            let package = it.Current()?;
            if !package.IsResourcePackage()? && !package.IsBundle()? {
                ensure!(
                    result.is_none(),
                    "同一用户存在多个 {name} 包，请先在系统设置中确认"
                );
                let id = package.Id()?;
                let version = id.Version()?;
                result = Some(Package {
                    full_name: id.FullName()?.to_string_lossy(),
                    version: format!(
                        "{}.{}.{}.{}",
                        version.Major, version.Minor, version.Build, version.Revision
                    ),
                    path: package.InstalledPath()?.to_os_string().into(),
                    development: package.IsDevelopmentMode()?,
                    healthy: package.Status()?.VerifyIsOK()?,
                });
            }
            it.MoveNext()?;
        }
        Ok(result)
    }

    pub fn install(&self, path: &Path, development: bool) -> Result<()> {
        let uri = file_uri(path)?;
        let pending = if development {
            self.0
                .RegisterPackageAsync(&uri, None, DeploymentOptions::DevelopmentMode)?
        } else {
            self.0
                .AddPackageAsync(&uri, None, DeploymentOptions::None)?
        };
        check(
            pending
                .join()
                .context("Windows 无法注册扩展，请检查签名、开发者模式和应用包策略")?,
        )
    }

    pub fn remove(&self, full_name: &str) -> Result<()> {
        let pending = self.0.RemovePackageAsync(&HSTRING::from(full_name))?;
        check(pending.join().context("Windows 无法移除当前用户的扩展")?)
    }
}

fn check(result: DeploymentResult) -> Result<()> {
    let code = result.ExtendedErrorCode()?;
    ensure!(
        code.is_ok(),
        "Windows 应用包操作失败 {code:?} · {}",
        result.ErrorText()?
    );
    Ok(())
}

fn file_uri(path: &Path) -> Result<Uri> {
    ensure!(path.is_absolute(), "应用包路径必须是绝对路径");
    let path = HSTRING::from(path.as_os_str());
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: 传入有效的源路径和可写的 UTF-16 缓冲区。由系统处理空格及 # 等字符。
    unsafe { UrlCreateFromPathW(&path, PWSTR(buffer.as_mut_ptr()), &mut len, 0)? };
    ensure!((len as usize) < buffer.len(), "应用包路径过长");
    Ok(Uri::CreateUri(&HSTRING::from_wide(
        &buffer[..len as usize],
    ))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_data_does_not_match_a_trusted_certificate() {
        assert!(!trusted_people_contains(b"invalid certificate"));
    }

    #[test]
    fn escaped_file_uri_keeps_unicode_and_fragment_characters() {
        with_manager(|_| {
            let uri = file_uri(Path::new(r"C:\中文 dir\a#b\AppxManifest.xml"))?;
            assert_eq!(uri.SchemeName()?.to_string_lossy(), "file");
            assert!(uri.Fragment()?.is_empty());
            assert!(uri.Path()?.to_string_lossy().ends_with("/AppxManifest.xml"));
            Ok(())
        })
        .unwrap();
    }
}
