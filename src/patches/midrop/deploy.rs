//! 只管理本工具的包身份。旧版另有卸载入口，厂商 DLL 与菜单注册原样保留。
use super::{
    Distribution, Status, detect_client,
    payload::{self, EMBEDDED, MANIFEST, Payload},
};
use crate::{
    infra::{
        appx::{self, Package, Packages},
        lock, registry,
    },
    install::write_file_atomic,
    patches::PatchOutcome,
};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

const NAME: &str = "Higanoneko.MiPCM.MiDropExt";
const PUBLISHER: &str = "CN=Higanoneko";
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), ".0");
const LEGACY: &str = "5f71dad9-3e77-4ada-9fad-12c2e761288f";
const LOCK: &str = r"Local\MiPCM.MiDropExt.Deployment";

trait Host {
    fn package(&self) -> Result<Option<Package>>;
    fn install(&self, path: &Path, development: bool) -> Result<()>;
    fn remove(&self, full_name: &str) -> Result<()>;
}

impl Host for Packages {
    fn package(&self) -> Result<Option<Package>> {
        self.query(NAME, PUBLISHER)
    }
    fn install(&self, path: &Path, development: bool) -> Result<()> {
        Packages::install(self, path, development)
    }
    fn remove(&self, full_name: &str) -> Result<()> {
        Packages::remove(self, full_name)
    }
}

fn root() -> Result<PathBuf> {
    let dir = PathBuf::from(
        std::env::var_os("LOCALAPPDATA").context("未找到当前用户的本地应用数据目录")?,
    );
    ensure!(dir.is_absolute() && dir.is_dir(), "无效的本地应用数据目录");
    Ok(dir.join(NAME))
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

fn local_certificate() -> Option<super::LocalCertificate> {
    #[cfg(midrop_local_certificate)]
    {
        use sha2::{Digest, Sha256};
        const DER: &[u8] = include_bytes!(env!("MIPCM_MIDROP_DER"));
        Some(super::LocalCertificate {
            sha256: format!("{:X}", Sha256::digest(DER)),
            trusted: appx::trusted_people_contains(DER),
        })
    }
    #[cfg(not(midrop_local_certificate))]
    None
}

fn inspect(host: &Packages, root: &Path) -> Result<Status> {
    let package = host.package()?;
    let legacy = host.query(LEGACY, "CN=cnbluefire")?.is_some();
    let mut healthy = package.as_ref().is_some_and(|item| {
        item.healthy && (EMBEDDED.mode == Distribution::Missing || same(item, root, EMBEDDED))
    });
    if let Some(item) = &package
        && item.development
    {
        healthy &= item.path == root && item.path.join(MANIFEST).is_file();
        if EMBEDDED.mode == Distribution::Development {
            healthy &= payload::matches(root, EMBEDDED).unwrap_or(false);
        }
    }
    Ok(Status {
        installed: package.as_ref().map(|item| item.version.clone()),
        healthy,
        legacy,
        supported: supported()?,
        developer_mode: registry::machine_dword(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
            "AllowDevelopmentWithoutDevLicense",
        )? == Some(1),
        distribution: EMBEDDED.mode,
        local_certificate: local_certificate(),
        client: detect_client(),
        pending_cleanup: package.is_none() && payload::pending(root)?,
    })
}

pub fn current_state() -> Result<Status> {
    appx::with_manager(|host| inspect(host, &root()?))
}

fn preflight(status: &Status) -> Result<()> {
    ensure!(status.supported, "新版互传菜单需要 Windows 11 x64");
    ensure!(
        status.client.is_some(),
        "未找到小米电脑管家或小米互联客户端"
    );
    ensure!(
        !status.legacy,
        "旧版 MiDrop Ext 仍在使用中。为避免重复菜单，请先在卸载区单独移除旧版"
    );
    match status.distribution {
        Distribution::Missing => {
            bail!("此构建未内嵌 MiDropExt，请使用完整构建或运行 midrop/Build.ps1 构建")
        }
        Distribution::Development => ensure!(
            status.developer_mode,
            "此构建使用开发注册，需要系统已开启开发者模式，或改用内嵌签名 MSIX 的版本。未改变系统设置"
        ),
        Distribution::Signed => {
            if let Some(cert) = &status.local_certificate {
                ensure!(
                    cert.trusted,
                    "未在本地计算机的「受信任的人」中找到随包证书，请先核对 MiDropExt.cer 的 SHA-256（{}）。工具不会自动安装证书。",
                    cert.sha256
                );
            }
        }
    }
    Ok(())
}

fn same(package: &Package, root: &Path, payload: Payload) -> bool {
    package.version == VERSION
        && package.development == (payload.mode == Distribution::Development)
        && (!package.development || package.path == root)
}

fn install(
    host: &dyn Host,
    root: &Path,
    status: &Status,
    payload: Payload,
) -> Result<PatchOutcome> {
    if let Some(registered) = host.package()? {
        ensure!(
            same(&registered, root, payload) && registered.healthy && status.healthy,
            "已注册的 MiDropExt 与当前构建不同或文件不完整，请先还原后再应用"
        );
        return Ok(PatchOutcome::AlreadyPatched);
    }
    preflight(status)?;
    let temporary;
    let dev = payload.mode == Distribution::Development;
    let (path, created) = if dev {
        (root.join(MANIFEST), payload::stage(root, payload)?)
    } else {
        temporary = tempfile::tempdir()?;
        let path = temporary.path().join("MiDropExt.msix");
        write_file_atomic(&path, payload.data[0])?;
        (path, false)
    };
    let registered = host.install(&path, dev);
    // 部署操作可能已生效而回读失败。此时保留文件，禁止删掉已注册的 COM 服务器。
    let current = host
        .package()
        .context("无法复查扩展包，请先查看状态再重试")?;
    if let Some(pkg) = current {
        ensure!(
            same(&pkg, root, payload) && pkg.healthy,
            "注册结果不匹配，已保留现有扩展文件，请先检查状态"
        );
        registered?;
        return Ok(PatchOutcome::Patched);
    }
    if created {
        payload::clean(root).context("注册失败且暂存文件未清理，请再次还原")?;
    }
    registered?;
    bail!("Windows 未返回已注册的 MiDropExt 包")
}

pub fn apply() -> Result<PatchOutcome> {
    appx::with_manager(|host| {
        lock::exclusive(LOCK, || {
            let root = root()?;
            let status = inspect(host, &root)?;
            install(host, &root, &status, EMBEDDED)
        })
    })
}

fn remove(host: &dyn Host, root: &Path) -> Result<bool> {
    let installed = host.package()?;
    if let Some(pkg) = &installed {
        ensure!(
            !pkg.development || pkg.path == root,
            "同名开发包位于其他目录，未修改其注册"
        );
        host.remove(&pkg.full_name)?;
        ensure!(
            host.package()?.is_none(),
            "Windows 仍注册着扩展，已保留文件"
        );
    }
    let cleaned = payload::clean(root)?;
    Ok(installed.is_some() || cleaned)
}

pub fn revert() -> Result<bool> {
    appx::with_manager(|host| lock::exclusive(LOCK, || remove(host, &root()?)))
}

#[cfg(test)]
mod tests;
