//! 三端共用的 MiDropExt 操作。按用户部署扩展。整机证书信任需要独立确认。
use super::{PatchOp, run_patch};
use crate::patches::{
    PatchOutcome,
    midrop::{self, Status, Trust},
};
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MiDropSupport {
    #[default]
    Hidden,
    Available,
    Migrate,
    InvalidCertificate,
    NeedsCertificate,
    Legacy,
    MissingPayload,
    Restore,
}

/// GUI 与 TUI 的互传行只展示当前可以执行的一项操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiDropAction {
    Trust,
    Add,
    Migrate,
    Remove,
}

impl MiDropAction {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Trust => "btn.midrop.trust",
            Self::Add => "btn.midrop.add",
            Self::Migrate => "btn.midrop.migrate",
            Self::Remove => "btn.midrop.remove",
        }
    }
}

impl MiDropSupport {
    pub fn action(self) -> Option<MiDropAction> {
        match self {
            Self::NeedsCertificate => Some(MiDropAction::Trust),
            Self::Available => Some(MiDropAction::Add),
            Self::Migrate => Some(MiDropAction::Migrate),
            Self::Restore => Some(MiDropAction::Remove),
            Self::Hidden | Self::Legacy | Self::InvalidCertificate | Self::MissingPayload => None,
        }
    }

    pub fn hint_key(self) -> &'static str {
        match self {
            Self::Legacy => "patch.midrop.legacy",
            Self::MissingPayload => "patch.midrop.missing",
            Self::InvalidCertificate => "patch.midrop.invalid",
            Self::NeedsCertificate => "patch.midrop.certificate",
            Self::Restore => "patch.midrop.restore",
            Self::Migrate => "patch.midrop.migrate",
            Self::Hidden | Self::Available => "patch.midrop.desc",
        }
    }
}

pub(super) fn availability(status: &Status) -> MiDropSupport {
    use MiDropSupport::*;
    let migrating = status.previous.is_some();
    // 新包已注册但旧包清理失败时，仍需提供「迁移入口」以便安全重试。
    if status.pending_cleanup || (status.installed.is_some() && (!migrating || !status.healthy)) {
        return Restore;
    }
    if !status.supported || status.client.is_none() {
        return if migrating { Restore } else { Hidden };
    }
    if status.legacy {
        return Legacy;
    }
    match status.certificate.as_ref().map(|cert| &cert.trust) {
        None if migrating => Restore,
        None => MissingPayload,
        Some(Trust::NeedsConsent) => NeedsCertificate,
        Some(Trust::Blocked(_)) => InvalidCertificate,
        Some(Trust::Trusted) if migrating => Migrate,
        Some(Trust::Trusted) => Available,
    }
}

fn summary(status: &Status) -> String {
    let state = match availability(status) {
        MiDropSupport::Restore if status.pending_cleanup => "请先移除 MiPCM 开发版入口",
        MiDropSupport::Restore if status.installed.is_none() => "已添加 MiPCM 入口",
        MiDropSupport::Restore if !status.healthy => "文件异常或版本不同，请先移除入口",
        MiDropSupport::Restore => "已添加入口",
        MiDropSupport::Legacy => "已安装旧版，请先在卸载区单独移除",
        MiDropSupport::Available => "未添加入口",
        MiDropSupport::Migrate => "可将 MiPCM 的互传入口迁移到 MIPCPlus",
        MiDropSupport::MissingPayload => "当前构建未内嵌扩展",
        MiDropSupport::InvalidCertificate => "签名证书验证失败，请查看状态",
        MiDropSupport::NeedsCertificate => "需核对指纹并安装内嵌证书",
        MiDropSupport::Hidden if !status.supported => "需要 Windows 11 x64",
        MiDropSupport::Hidden => "未找到小米互联客户端",
    };
    format!("MiDropExt · 小米互传：{state}")
}

pub(super) fn probe() -> Result<(MiDropSupport, Vec<String>)> {
    let status = midrop::current_state()?;
    Ok((availability(&status), describe(&status)))
}

pub fn midrop_status() -> Result<Vec<String>> {
    probe().map(|(_, lines)| lines)
}

fn describe(status: &Status) -> Vec<String> {
    let mut lines = vec![summary(status)];
    if let Some(cert) = &status.certificate {
        let kind = if cert.self_signed {
            "自签名 MSIX"
        } else {
            "签名 MSIX"
        };
        lines.push(format!(
            "  内嵌方式：{kind}，证书有效期至 {} UTC",
            cert.expires
        ));
        lines.push(format!("  签名证书 SHA-256：{}", cert.sha256));
        lines.push(match &cert.trust {
            Trust::Trusted => "  Windows 已信任内嵌签名证书。".into(),
            Trust::NeedsConsent => {
                "  请核对发布来源与指纹，选择「安装证书」或运行 midrop trust 并确认。".into()
            }
            Trust::Blocked(reason) => format!("  无法使用此签名证书。{reason}"),
        });
    } else {
        lines.push("  未内嵌签名包，请使用 midrop/Build.ps1 构建。".into());
    }
    if let Some(version) = &status.installed {
        lines.push(format!("  当前用户的扩展版本：{version}"));
    }
    if let Some(version) = &status.previous {
        lines.push(format!(
            "  MiPCM 互传扩展：{version}。迁移时先注册新版，再移除旧入口。"
        ));
    }
    if status.legacy {
        lines.push("  检测到旧版 MiDrop Ext，本功能不会卸载它。".into());
    }
    if let Some(client) = &status.client {
        lines.push(format!("  客户端：{}", client.launcher.display()));
        lines.push(if client.native_menu {
            "  发送方式：原生互传菜单命令优先".into()
        } else {
            "  发送方式：兼容窗口消息".into()
        });
    } else {
        lines.push("  未检测到客户端，仍可移除已注册的入口。".into());
    }
    lines
}

/// 确认时捕获证书指纹，后续操作不能改用任意文件或证书。
#[derive(Debug)]
pub struct MiDropTrustPlan {
    sha256: String,
    expires: &'static str,
}

impl MiDropTrustPlan {
    pub fn description(&self, lang: crate::i18n::Lang) -> String {
        let (left, right) = self.sha256.split_at(32);
        crate::i18n::tr("midrop.trust.description", lang)
            .replace("{sha256}", &format!("{left}\n{right}"))
            .replace("{expires}", self.expires)
    }
}

/// 已信任时无需重复确认或写入。检查失败与缺少信任分开处理。
pub fn prepare_midrop_trust() -> Result<Option<MiDropTrustPlan>> {
    let cert = midrop::certificate().context("未内嵌 MiDropExt 签名证书")?;
    match cert.trust {
        Trust::Trusted => Ok(None),
        Trust::Blocked(reason) => bail!("证书无法安装。{reason}"),
        Trust::NeedsConsent => {
            ensure!(cert.self_signed, "仅允许安装内嵌自签名证书");
            Ok(Some(MiDropTrustPlan {
                sha256: cert.sha256,
                expires: cert.expires,
            }))
        }
    }
}

pub fn trust_midrop_certificate(plan: MiDropTrustPlan) -> Result<Vec<String>> {
    let mut log = Vec::new();
    run_patch(
        &PatchOp::new(&[], true),
        &mut log,
        || midrop::trust_certificate(&plan.sha256),
        |outcome| {
            vec![
                match outcome {
                    PatchOutcome::Patched => {
                        "✓ 已将内嵌证书添加到本地计算机的「受信任的人」".into()
                    }
                    PatchOutcome::AlreadyPatched => "本机已信任该证书，无需重复添加".into(),
                },
                format!("SHA-256：{}", plan.sha256),
                "尚未释放扩展。选择「添加入口」或「迁移入口」，也可运行 midrop apply。".into(),
            ]
        },
    )?;
    Ok(log)
}

fn operation(action: impl Fn() -> Result<&'static str>) -> Result<Vec<String>> {
    let mut log = Vec::new();
    run_patch(&PatchOp::new(&[], true), &mut log, action, |message| {
        vec![
            (*message).into(),
            "未关闭资源管理器。菜单未刷新时请手动重启资源管理器或重新登录。".into(),
        ]
    })?;
    Ok(log)
}

pub fn apply_midrop() -> Result<Vec<String>> {
    operation(|| {
        Ok(match midrop::apply()? {
            PatchOutcome::Patched => "✓ 已为当前用户注册小米互传右键菜单和系统分享入口",
            PatchOutcome::AlreadyPatched => "MiDropExt 已注册，无需重复应用",
        })
    })
}

pub fn revert_midrop() -> Result<Vec<String>> {
    operation(|| {
        Ok(if midrop::revert()? {
            "✓ 已移除本工具添加的右键菜单和分享入口，小米自带菜单未改动"
        } else {
            "当前用户没有需要还原的 MiDropExt"
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use midrop::{Certificate, Client};

    #[test]
    fn migration_tracks_registration_trust_and_recovery_separately() {
        use MiDropSupport::*;
        let mut status = Status {
            installed: None,
            previous: Some("3.0.1.0".into()),
            healthy: false,
            legacy: false,
            supported: true,
            client: Some(Client {
                launcher: "fixture".into(),
                receivers: vec![],
                native_menu: false,
            }),
            certificate: None,
            pending_cleanup: false,
        };
        assert_eq!(availability(&status), Restore);
        status.certificate = Some(Certificate {
            sha256: String::new(),
            expires: "2099-01-01",
            self_signed: true,
            trust: Trust::NeedsConsent,
        });
        assert_eq!(availability(&status), NeedsCertificate);
        status.certificate.as_mut().unwrap().trust = Trust::Trusted;
        assert_eq!(availability(&status), Migrate);
        status.legacy = true;
        assert_eq!(availability(&status), Legacy);
        status.legacy = false;
        status.installed = Some(concat!(env!("CARGO_PKG_VERSION"), ".0").into());
        assert_eq!(availability(&status), Restore);
        status.healthy = true;
        assert_eq!(availability(&status), Migrate);
        status.pending_cleanup = true;
        assert_eq!(availability(&status), Restore);
        status.pending_cleanup = false;
        status.client = None;
        assert_eq!(availability(&status), Restore);
        status.installed = None;
        assert_eq!(availability(&status), Restore);
        status.previous = None;
        assert_eq!(availability(&status), Hidden);
    }
}
