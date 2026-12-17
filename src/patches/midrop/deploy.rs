//! 只管理本工具的包身份。旧版另有卸载入口，厂商 DLL 与菜单注册原样保留。
use super::{
    Certificate, Status, Trust, detect_client,
    payload::{self, EMBEDDED, Payload},
};
use crate::{
    infra::{
        appx::{self, Package, Packages},
        certificate::{trust_person, trusted_signer},
        lock, registry,
    },
    install::write_file_atomic,
    patches::PatchOutcome,
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const NAME: &str = "Higanoneko.MIPCPlus.MiDropExt";
const PREVIOUS: &str = "Higanoneko.MiPCM.MiDropExt";
const PUBLISHER: &str = "CN=Higanoneko";
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".0");
const LEGACY: &str = "5f71dad9-3e77-4ada-9fad-12c2e761288f";
// 保持与改名前的进程互斥，避免两代工具同时改注册。
const LOCK: &str = r"Local\MiPCM.MiDropExt.Deployment";

trait Host {
    fn package(&self) -> Result<Option<Package>>;
    fn previous(&self) -> Result<Option<Package>>;
    fn trusted(&self, payload: Payload) -> Result<bool>;
    fn install(&self, path: &Path) -> Result<()>;
    fn remove(&self, full_name: &str) -> Result<()>;
}

impl Host for Packages {
    fn package(&self) -> Result<Option<Package>> {
        self.query(NAME, PUBLISHER)
    }
    fn previous(&self) -> Result<Option<Package>> {
        self.query(PREVIOUS, PUBLISHER)
    }
    fn trusted(&self, payload: Payload) -> Result<bool> {
        trusted_signer(payload.der, payload.self_signed)
    }
    fn install(&self, path: &Path) -> Result<()> {
        Packages::install(self, path)
    }
    fn remove(&self, full_name: &str) -> Result<()> {
        Packages::remove(self, full_name)
    }
}

fn previous_root() -> Result<PathBuf> {
    let dir = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").context("未找到当前用户的本地应用数据目录")?,
    );
    ensure!(dir.is_absolute() && dir.is_dir(), "无效的本地应用数据目录");
    Ok(dir.join(PREVIOUS))
}

fn supported() -> Result<bool> {
    use windows_sys::Win32::System::SystemInformation::{
        GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_AMD64, SYSTEM_INFO,
    };
    let mut info = SYSTEM_INFO::default();
    // SAFETY: Windows 填充系统架构。仿真运行的 x64 程序不能给 ARM64 Explorer 加载 x64 DLL。
    let arch = unsafe {
        GetNativeSystemInfo(&mut info);
        info.Anonymous.Anonymous.wProcessorArchitecture
    };
    let build = registry::machine_string(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    )?
    .and_then(|s| s.parse::<u32>().ok())
    .unwrap_or_default();
    Ok(build >= 22000 && arch == PROCESSOR_ARCHITECTURE_AMD64)
}

pub(crate) fn certificate() -> Option<Certificate> {
    let payload = EMBEDDED?;
    Some(Certificate {
        sha256: format!("{:X}", Sha256::digest(payload.der)),
        expires: payload.expires,
        self_signed: payload.self_signed,
        trust: match payload
            .verify()
            .and_then(|_| trusted_signer(payload.der, payload.self_signed))
        {
            Ok(true) => Trust::Trusted,
            Ok(false) => Trust::NeedsConsent,
            Err(error) => Trust::Blocked(format!("{error:#}")),
        },
    })
}

/// 只接受确认时显示的指纹，证书始终来自当前二进制里的签名包。
pub(crate) fn trust_certificate(confirmed_sha256: &str) -> Result<PatchOutcome> {
    lock::exclusive(LOCK, || {
        let payload = EMBEDDED.context("未内嵌 MiDropExt 签名包")?;
        payload.verify()?;
        ensure!(payload.self_signed, "仅支持安装内嵌的自签名证书");
        ensure!(
            format!("{:X}", Sha256::digest(payload.der)) == confirmed_sha256,
            "待安装证书与确认时的指纹不一致"
        );
        Ok(if trust_person(payload.der)? {
            PatchOutcome::Patched
        } else {
            PatchOutcome::AlreadyPatched
        })
    })
}

fn inspect(host: &Packages, root: &Path) -> Result<Status> {
    let package = host.package()?;
    let previous = host.previous()?;
    let legacy = host.query(LEGACY, "CN=cnbluefire")?.is_some();
    let healthy = package.as_ref().is_some_and(|item| {
        !item.development && item.healthy && (EMBEDDED.is_none() || same(item))
    });
    Ok(Status {
        installed: package.map(|item| item.version),
        previous: previous.as_ref().map(|item| item.version.clone()),
        healthy,
        legacy,
        supported: supported()?,
        client: detect_client(),
        certificate: certificate(),
        pending_cleanup: previous.is_some_and(|p| p.development) || payload::pending(root)?,
    })
}

pub fn current_state() -> Result<Status> {
    appx::with_manager(|host| inspect(host, &previous_root()?))
}

fn preflight(status: &Status) -> Result<()> {
    ensure!(!status.pending_cleanup, "请先还原 MiPCM 的开发版文件");
    ensure!(status.supported, "新版互传菜单需要 Windows 11 x64");
    ensure!(
        status.client.is_some(),
        "未找到小米电脑管家或小米互联客户端"
    );
    ensure!(
        !status.legacy,
        "旧版 MiDrop Ext 仍在使用中。为避免重复菜单，请先在卸载区单独移除旧版"
    );
    let cert = status
        .certificate
        .as_ref()
        .context("缺少扩展签名证书，未释放 MiDropExt")?;
    match &cert.trust {
        Trust::Trusted => Ok(()),
        Trust::NeedsConsent => bail!(
            "签名证书尚未受信任，未释放 MiDropExt。请核对 SHA-256（{}）并运行 midrop trust。",
            cert.sha256
        ),
        Trust::Blocked(reason) => bail!("签名验证失败，未释放 MiDropExt。{reason}"),
    }
}

fn same(package: &Package) -> bool {
    package.version == VERSION && !package.development
}

fn install(host: &dyn Host, status: &Status, payload: Option<Payload>) -> Result<PatchOutcome> {
    let previous = host.previous()?;
    ensure!(
        previous.as_ref().map(|p| &p.version) == status.previous.as_ref()
            && !previous.as_ref().is_some_and(|p| p.development),
        "MiPCM 扩展已变化或为开发版，请刷新状态"
    );
    let current = host.package()?;
    if let Some(registered) = &current {
        ensure!(
            same(registered) && registered.healthy && status.healthy,
            "已注册的 MiDropExt 与当前构建不同或文件不完整，请先还原后再应用"
        );
        if previous.is_none() {
            return Ok(PatchOutcome::AlreadyPatched);
        }
    }
    let payload = payload.context("未内嵌签名的 MiDropExt，请使用完整构建")?;
    preflight(status)?;
    payload.verify()?;
    // 不能依赖界面或上一次探测的缓存。重新核对实际载荷的证书后才允许创建临时目录。
    ensure!(
        host.trusted(payload)?,
        "证书信任已变化，未释放 MiDropExt，请刷新后重试"
    );
    if current.is_none() {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("MiDropExt.msix");
        write_file_atomic(&path, payload.msix)?;
        host.install(&path)?;
    }
    let current = host
        .package()
        .context("无法复查扩展包，请先查看状态再重试")?
        .context("Windows 未返回已注册的 MiDropExt 包")?;
    ensure!(
        same(&current) && current.healthy,
        "注册结果不匹配，请先检查状态"
    );
    // 新旧 CLSID 不同。先验证新入口，再移除同名同发布者的旧包。清理失败可直接重试。
    if let Some(old) = previous {
        ensure!(
            host.previous()?.as_ref() == Some(&old),
            "迁移期间 MiPCM 扩展已变化，请刷新后重试"
        );
        host.remove(&old.full_name)
            .context("MIPCPlus 已注册，移除 MiPCM 失败，请再次迁移")?;
        ensure!(host.previous()?.is_none(), "MiPCM 仍已注册，请再次迁移");
    }
    Ok(PatchOutcome::Patched)
}

pub fn apply() -> Result<PatchOutcome> {
    appx::with_manager(|host| {
        lock::exclusive(LOCK, || {
            let root = previous_root()?;
            let status = inspect(host, &root)?;
            install(host, &status, EMBEDDED)
        })
    })
}

fn remove(host: &dyn Host, root: &Path) -> Result<bool> {
    let installed = host.package()?;
    let previous = host.previous()?;
    if let Some(old) = &previous {
        ensure!(
            !old.development || old.path == root,
            "MiPCM 开发包位于其他目录，未修改其注册"
        );
    }
    if let Some(pkg) = &installed {
        ensure!(!pkg.development, "未接管其他开发目录注册的 MIPCPlus");
        host.remove(&pkg.full_name)?;
        ensure!(
            host.package()?.is_none(),
            "Windows 仍注册着扩展，已保留文件"
        );
    }
    if let Some(old) = &previous {
        host.remove(&old.full_name)?;
        ensure!(host.previous()?.is_none(), "MiPCM 仍已注册，已保留文件");
    }
    let cleaned = payload::clean(root)?;
    Ok(installed.is_some() || previous.is_some() || cleaned)
}

pub fn revert() -> Result<bool> {
    appx::with_manager(|host| lock::exclusive(LOCK, || remove(host, &previous_root()?)))
}

#[cfg(test)]
mod tests;
