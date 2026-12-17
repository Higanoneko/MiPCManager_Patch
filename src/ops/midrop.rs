//! 三端共用的 MiDropExt 操作。仅修改当前用户包注册，不结束资源管理器。
use super::{PatchOp, run_patch};
use crate::patches::{
    PatchOutcome,
    midrop::{self, Distribution, Status},
};
use anyhow::Result;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MiDropSupport {
    #[default]
    Hidden,
    Available,
    NeedsDeveloperMode,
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
            Self::NeedsDeveloperMode => "patch.midrop.dev",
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
        match status.distribution {
            Distribution::Missing => MiDropSupport::MissingPayload,
            Distribution::Development if !status.developer_mode => {
                MiDropSupport::NeedsDeveloperMode
            }
            Distribution::Signed
                if status
                    .local_certificate
                    .as_ref()
                    .is_some_and(|c| !c.trusted) =>
            {
                MiDropSupport::NeedsCertificate
            }
            _ => MiDropSupport::Available,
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
        MiDropSupport::NeedsDeveloperMode => "开发包需开启开发者模式或使用签名版",
        MiDropSupport::NeedsCertificate => "本机尚未信任随包证书，请查看状态并核对指纹",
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
    let distribution = match status.distribution {
        Distribution::Development => {
            if status.developer_mode {
                "开发注册（系统已允许）"
            } else {
                "开发注册（系统未开启开发者模式）"
            }
        }
        Distribution::Signed if status.local_certificate.is_some() => "自签名 MSIX",
        Distribution::Signed => "签名 MSIX",
        Distribution::Missing => "未内嵌，请使用 midrop/Build.ps1 构建",
    };
    lines.push(format!("  内嵌方式：{distribution}"));
    if let Some(cert) = &status.local_certificate {
        lines.push(format!("  MiDropExt.cer SHA-256：{}", cert.sha256));
        lines.push(if cert.trusted {
            "  已在本地计算机的「受信任的人」中找到匹配的证书。".into()
        } else {
            "  未找到匹配证书。确认来源和指纹后可手动导入「本地计算机 → 受信任的人」，然后刷新。"
                .into()
        });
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
