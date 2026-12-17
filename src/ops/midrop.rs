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
    InvalidCertificate,
    NeedsCertificate,
    Legacy,
    MissingPayload,
    Restore,
}

impl MiDropSupport {
    pub fn hint_key(self) -> &'static str {
        match self {
            Self::Legacy => "patch.midrop.legacy",
            Self::MissingPayload => "patch.midrop.missing",
            Self::InvalidCertificate => "patch.midrop.invalid",
            Self::NeedsCertificate => "patch.midrop.certificate",
            Self::Restore => "patch.midrop.restore",
            Self::Hidden | Self::Available => "patch.midrop.desc",
        }
    }
}

pub(super) fn availability(status: &Status) -> MiDropSupport {
    if status.installed.is_some() || status.pending_cleanup {
        MiDropSupport::Restore
    } else if !status.supported || status.client.is_none() {
        MiDropSupport::Hidden
    } else if status.legacy {
        MiDropSupport::Legacy
    } else {
        match status.certificate.as_ref().map(|cert| &cert.trust) {
            None => MiDropSupport::MissingPayload,
            Some(Trust::NeedsConsent) => MiDropSupport::NeedsCertificate,
            Some(Trust::Blocked(_)) => MiDropSupport::InvalidCertificate,
            Some(Trust::Trusted) => MiDropSupport::Available,
        }
    }
}

fn summary(status: &Status) -> String {
    let state = match availability(status) {
        MiDropSupport::Restore if status.pending_cleanup => "包已移除，请再次还原清理开发文件",
        MiDropSupport::Restore if !status.healthy => "文件异常或版本不同，请先还原",
        MiDropSupport::Restore => "已注册",
        MiDropSupport::Legacy => "已安装旧版，请先在卸载区单独移除",
        MiDropSupport::Available => "未应用",
        MiDropSupport::MissingPayload => "当前构建未内嵌扩展",
        MiDropSupport::InvalidCertificate => "签名证书验证失败，请查看状态",
        MiDropSupport::NeedsCertificate => "需核对指纹并安装内嵌证书",
        MiDropSupport::Hidden if !status.supported => "需要 Windows 11 x64",
        MiDropSupport::Hidden => "未找到小米互联客户端",
    };
    format!("MiDropExt · 小米互传：{state}")
}

pub(super) fn probe() -> Result<(MiDropSupport, String)> {
    let status = midrop::current_state()?;
    Ok((availability(&status), summary(&status)))
}

pub fn midrop_status() -> Result<Vec<String>> {
    let status = midrop::current_state()?;
    let mut lines = vec![summary(&status)];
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
    if let Some(version) = status.installed {
        lines.push(format!("  当前用户的扩展版本：{version}"));
    }
    if status.legacy {
        lines.push("  检测到旧版 MiDrop Ext，本功能不会卸载它。".into());
    }
    if let Some(client) = status.client {
        lines.push(format!("  客户端：{}", client.launcher.display()));
        lines.push(if client.native_menu {
            "  发送方式：原生互传菜单命令优先".into()
        } else {
            "  发送方式：兼容窗口消息".into()
        });
    } else {
        lines.push("  未检测到客户端，仍可还原已注册的扩展。".into());
    }
    Ok(lines)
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
                "尚未释放扩展。选择「应用」或运行 midrop apply 即可注册。".into(),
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
            "✓ 已还原 MiDropExt，保留小米原生菜单和旧版扩展"
        } else {
            "当前用户没有需要还原的 MiDropExt"
        })
    })
}
