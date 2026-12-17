//! 离线校验代码签名证书。唯一的写入口只向本地计算机 TrustedPeople 添加叶证书。
use anyhow::{Context, Result, ensure};
use std::{io, mem::size_of, ptr};
use windows_sys::Win32::Security::Cryptography::*;

struct Store(HCERTSTORE);
impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: 只接管成功打开的证书库，枚举上下文不离开 contains。
        unsafe { CertCloseStore(self.0, 0) };
    }
}

impl Store {
    fn trusted_people(read_only: bool) -> Result<Self> {
        let mut flags = CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_OPEN_EXISTING_FLAG;
        if read_only {
            flags |= CERT_STORE_READONLY_FLAG;
        }
        // SAFETY: 证书库和范围为固定值，名称是以 NUL 结尾的常量。
        let store = unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                0,
                0,
                flags,
                windows_sys::core::w!("TrustedPeople").cast(),
            )
        };
        if store.is_null() {
            return Err(io::Error::last_os_error()).context("无法打开本地计算机的「受信任的人」");
        }
        Ok(Self(store))
    }

    fn contains(&self, der: &[u8]) -> Result<bool> {
        // SAFETY: 下一次枚举会释放上次的证书。提前返回时显式释放，不保留借用。
        unsafe {
            let mut current = CertEnumCertificatesInStore(self.0, ptr::null());
            while let Some(cert) = current.as_ref() {
                if !cert.pbCertEncoded.is_null()
                    && cert.cbCertEncoded as usize == der.len()
                    && std::slice::from_raw_parts(cert.pbCertEncoded, der.len()) == der
                {
                    CertFreeCertificateContext(current);
                    return Ok(true);
                }
                current = CertEnumCertificatesInStore(self.0, current);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(windows_sys::Win32::Foundation::CRYPT_E_NOT_FOUND) {
                return Ok(false);
            }
            Err(error).context("无法枚举证书")
        }
    }

    fn add_new(&self, der: &[u8]) -> Result<bool> {
        if self.contains(der)? {
            return Ok(false);
        }
        // SAFETY: 仅提交调用期间有效的 DER 字节，不替换、继承或复制任何私钥属性。
        let added = unsafe {
            CertAddEncodedCertificateToStore(
                self.0,
                X509_ASN_ENCODING,
                der.as_ptr(),
                der.len().try_into()?,
                CERT_STORE_ADD_NEW,
                ptr::null_mut(),
            )
        };
        if added == 0 {
            let error = io::Error::last_os_error();
            if self.contains(der)? {
                return Ok(false);
            }
            return Err(error).context("未能添加证书，请检查管理员权限和组织策略");
        }
        ensure!(self.contains(der)?, "写入后无法读回相同的证书");
        Ok(true)
    }
}

struct ContextHandle(*mut CERT_CONTEXT);
impl Drop for ContextHandle {
    fn drop(&mut self) {
        // SAFETY: 创建时取得一个上下文引用。
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

/// true 表示已受信任。仅当自签叶证书缺少显式信任时才返回 false，其他失败一律阻止导入。
pub(crate) fn trusted_signer(der: &[u8], self_signed: bool) -> Result<bool> {
    // SAFETY: 使用显式大小的 DER 输入，成功后上下文由 ContextHandle 持有。
    let cert = unsafe {
        CertCreateCertificateContext(X509_ASN_ENCODING, der.as_ptr(), der.len().try_into()?)
    };
    ensure!(!cert.is_null(), "签名证书格式无效");
    let cert = ContextHandle(cert);
    // SAFETY: 证书上下文有效，空时间指针指示使用当前时间。显式信任也不能跳过有效期。
    ensure!(
        unsafe { CertVerifyTimeValidity(ptr::null(), (*cert.0).pCertInfo) } == 0,
        "签名证书已过期或尚未生效"
    );
    if self_signed {
        // SAFETY: 使用同一证书的公钥校验其自身签名。显式信任会使 Windows 跳过常规链构建。
        let valid = unsafe {
            CryptVerifyCertificateSignatureEx(
                0,
                X509_ASN_ENCODING,
                CRYPT_VERIFY_CERT_SIGN_SUBJECT_CERT,
                cert.0.cast(),
                CRYPT_VERIFY_CERT_SIGN_ISSUER_CERT,
                cert.0.cast(),
                0,
                ptr::null_mut(),
            )
        };
        ensure!(valid != 0, "内嵌证书的自签名无效");
    }
    let mut usage = szOID_PKIX_KP_CODE_SIGNING.cast_mut();
    let params = CERT_CHAIN_PARA {
        cbSize: size_of::<CERT_CHAIN_PARA>() as u32,
        RequestedUsage: CERT_USAGE_MATCH {
            dwType: USAGE_MATCH_TYPE_AND,
            Usage: CTL_USAGE {
                cUsageIdentifier: 1,
                rgpszUsageIdentifier: &mut usage,
            },
        },
        ..Default::default()
    };
    let flags = CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL
        | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE
        | if self_signed {
            CERT_CHAIN_ENABLE_PEER_TRUST
        } else {
            0
        };
    let mut chain = ptr::null_mut();
    // SAFETY: HCCE_LOCAL_MACHINE 是 wincrypt.h 定义的预设链引擎。用法和证书在调用期间有效。
    let status = unsafe {
        const HCCE_LOCAL_MACHINE: HCERTCHAINENGINE = 1usize as _;
        if CertGetCertificateChain(
            HCCE_LOCAL_MACHINE,
            cert.0,
            ptr::null(),
            ptr::null_mut(),
            &params,
            flags,
            ptr::null(),
            &mut chain,
        ) == 0
        {
            return Err(io::Error::last_os_error()).context("无法检查签名证书链");
        }
        let status = (*chain).TrustStatus.dwErrorStatus;
        CertFreeCertificateChain(chain);
        status
    };
    if self_signed
        && matches!(status, CERT_TRUST_NO_ERROR | CERT_TRUST_IS_UNTRUSTED_ROOT)
        && !Store::trusted_people(true)?.contains(der)?
    {
        return Ok(false);
    }
    ensure!(
        status == CERT_TRUST_NO_ERROR,
        "Windows 未信任代码签名证书（0x{status:08X}）"
    );
    Ok(true)
}

pub(crate) fn trust_person(der: &[u8]) -> Result<bool> {
    if trusted_signer(der, true)? {
        return Ok(false);
    }
    let added = Store::trusted_people(false)?.add_new(der)?;
    ensure!(
        trusted_signer(der, true)?,
        "重新检查证书信任失败，请在 certlm.msc 中核对证书"
    );
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_certificate_cannot_be_trusted() {
        assert!(trusted_signer(b"invalid certificate", true).is_err());
    }

    #[cfg(midrop_self_signed)]
    #[test]
    fn identical_der_is_added_only_once_to_a_memory_store() -> Result<()> {
        let der = include_bytes!(concat!(env!("OUT_DIR"), "/MiDropExt.cer"));
        // SAFETY: 仅使用空的内存证书库，不写入任何系统证书库。
        let raw = unsafe { CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, ptr::null()) };
        assert!(!raw.is_null());
        let store = Store(raw);
        assert!(!store.contains(der)?);
        assert!(store.add_new(der)?);
        assert!(!store.add_new(der)?);
        let mut other = der.to_vec();
        *other.last_mut().unwrap() ^= 1;
        assert!(!store.contains(&other)?);
        assert!(trusted_signer(&other, true).is_err());
        assert!(store.contains(der)?);
        Ok(())
    }
}
