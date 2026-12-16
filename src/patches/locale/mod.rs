//! 地区兼容。5.x 与独立互联仅改值名，完整版 6.0 改读专用路径。
//! 6.0 思路源自 Gosoki（MIT），见 THIRD_PARTY_NOTICES.md。

mod settings;

pub use super::PatchOutcome;
use super::PatchState;
use crate::{
    infra::{
        bytes::{find_bytes, unique_offset, utf16z},
        registry::{self, Batch},
    },
    install::{self, FilePlan, FileSnapshot},
};
use anyhow::{Result, bail, ensure};
use std::path::Path;

pub const TARGET_DLL: &str = "micont_rtm.dll";
const GEO_KEY: &str = r"Control Panel\International\Geo";
const OVERRIDE_KEY: &str = r"Software\MI\micont\GeoOverride";
const SPOOF_VALUE_NAME: &str = "XCN";

const ANCHOR_GEO: &[u8] = &[0x47, 0, 0x65, 0, 0x6f, 0, 0, 0];
const ORIG_NAME: &[u8] = &[0x4e, 0, 0x61, 0, 0x6d, 0, 0x65, 0, 0, 0];
const PATCHED_NAME: &[u8] = &[0x58, 0, 0x43, 0, 0x4e, 0, 0, 0, 0, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Legacy,
    GeoOverride,
}

impl Strategy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "旧版 XCN",
            Self::GeoOverride => "6.0 剪贴板地区覆盖",
        }
    }

    fn patch(self, data: &mut [u8]) -> Result<PatchOutcome> {
        match self {
            Self::Legacy => patch_bytes(data),
            Self::GeoOverride => patch_override(data),
        }
    }
}

fn v6_layout(path: &Path) -> bool {
    let Some(component) = path.parent() else {
        return false;
    };
    component
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(install::MISMART_SHARE_REL))
        && component.parent().is_some_and(install::is_manager_60)
}

fn strategy(path: &Path, data: &[u8]) -> Strategy {
    if find_bytes(data, &utf16z(OVERRIDE_KEY)).is_some()
        || (v6_layout(path) && find_bytes(data, &[ANCHOR_GEO, PATCHED_NAME].concat()).is_none())
    {
        Strategy::GeoOverride
    } else {
        Strategy::Legacy
    }
}

fn replace(data: &mut [u8], before: &[u8], after: &[u8]) -> Result<PatchOutcome> {
    ensure!(after.len() <= before.len(), "目标字符串空间不足");
    match (unique_offset(data, before)?, unique_offset(data, after)?) {
        (Some(at), None) => {
            data[at..at + before.len()].fill(0);
            data[at..at + after.len()].copy_from_slice(after);
            Ok(PatchOutcome::Patched)
        }
        (None, Some(at)) => {
            ensure!(
                data.get(at + after.len()..at + before.len())
                    .is_some_and(|pad| pad.iter().all(|&b| b == 0)),
                "替换字符串后填充异常"
            );
            Ok(PatchOutcome::AlreadyPatched)
        }
        (Some(_), Some(_)) => bail!("同时存在新旧地区特征，已中止修改"),
        (None, None) => bail!("未识别 {TARGET_DLL} 中的地区特征，可能版本结构已变更"),
    }
}

/// 保留旧版纯字节 API，适用于 PcContinuity、HyperConnect 和管家 5.x。
pub fn patch_bytes(data: &mut [u8]) -> Result<PatchOutcome> {
    replace(
        data,
        &[ANCHOR_GEO, ORIG_NAME].concat(),
        &[ANCHOR_GEO, PATCHED_NAME].concat(),
    )
}

fn patch_override(data: &mut [u8]) -> Result<PatchOutcome> {
    let before = utf16z(GEO_KEY);
    let after = utf16z(OVERRIDE_KEY);
    ensure!(
        find_bytes(data, &[ANCHOR_GEO, PATCHED_NAME].concat()).is_none(),
        "检测到旧版 XCN 补丁，请先还原"
    );
    if let Some(at) = find_bytes(data, &after) {
        ensure!(
            data.get(at + before.len()..)
                .is_none_or(|tail| !tail.starts_with(PATCHED_NAME)),
            "检测到新旧补丁叠加，已中止修改"
        );
    }
    replace(data, &before, &after)
}

pub fn normalize_region(region: &str) -> Result<String> {
    let region = region.trim();
    ensure!(
        region.len() == 2 && region.bytes().all(|c| c.is_ascii_alphabetic()),
        "地区代码必须是两位英文字母，例如 CN、US"
    );
    Ok(region.to_ascii_uppercase())
}

pub(crate) struct Plan {
    pub files: FilePlan<PatchOutcome>,
    pub settings: Batch,
    pub strategy: Strategy,
    pub v6: bool,
}

impl Plan {
    pub fn changed(&self) -> bool {
        self.files.changed() || self.settings.changed()
    }

    pub fn commit_with<T>(&self, finish: impl FnOnce() -> Result<T>) -> Result<T> {
        self.files.commit_with(|| self.settings.commit_with(finish))
    }
}

pub(crate) fn plan_apply(path: &Path, region: &str, write_registry: bool) -> Result<Plan> {
    let region = normalize_region(region)?;
    let snapshot = FileSnapshot::read(path)?;
    let kind = strategy(path, snapshot.bytes());
    ensure!(
        !v6_layout(path) || kind != Strategy::Legacy,
        "检测到旧版 XCN 地区补丁，请先使用 locale revert 还原，再应用 6.0 新方案"
    );
    snapshot.validate_backup(|bytes| kind.patch(bytes))?;
    let mut file = snapshot.edit();
    let outcome = kind.patch(&mut file.after)?;
    let settings = if write_registry {
        if outcome == PatchOutcome::AlreadyPatched {
            ensure!(
                file.before.has_distinct_backup(),
                "缺少本工具的原始备份，请先用原工具还原地区补丁"
            );
        }
        settings::plan(kind, Some(&region), false)?
    } else {
        Batch::default()
    };
    Ok(Plan {
        files: FilePlan::new([file], outcome),
        settings,
        strategy: kind,
        v6: v6_layout(path),
    })
}

pub(crate) fn plan_revert(path: &Path, remove_registry: bool) -> Result<Plan> {
    let snapshot = FileSnapshot::read(path)?;
    let kind = strategy(path, snapshot.bytes());
    ensure!(
        snapshot.check_original(|bytes| kind.patch(bytes))? == PatchOutcome::Patched,
        "地区备份已经是补丁状态，不能当作原版还原"
    );
    let was_patched = snapshot.has_distinct_backup();
    let file = snapshot.restore()?;
    let settings = if remove_registry {
        settings::plan(kind, None, was_patched)?
    } else {
        Batch::default()
    };
    Ok(Plan {
        files: FilePlan::new([file], PatchOutcome::Patched),
        settings,
        strategy: kind,
        v6: v6_layout(path),
    })
}

pub fn apply(path: &Path, region: &str, write_registry: bool) -> Result<PatchOutcome> {
    let plan = plan_apply(path, region, write_registry)?;
    plan.commit_with(|| Ok(plan.files.outcome))
}

pub fn revert(path: &Path, remove_registry: bool) -> Result<()> {
    plan_revert(path, remove_registry)?.commit_with(|| Ok(()))
}

pub fn set_registry(region: &str) -> Result<()> {
    registry::set_hkcu_string(GEO_KEY, SPOOF_VALUE_NAME, &normalize_region(region)?)
}

pub struct Status {
    pub strategy: Strategy,
    pub state: PatchState,
    pub detail: String,
}

pub fn current_state(path: &Path) -> Result<Status> {
    if !path.try_exists()? {
        let state = if install::backup_path(path).try_exists()? {
            PatchState::NeedsRecovery
        } else {
            PatchState::Missing
        };
        return Ok(Status {
            state,
            strategy: if v6_layout(path) {
                Strategy::GeoOverride
            } else {
                Strategy::Legacy
            },
            detail: String::new(),
        });
    }
    let snapshot = FileSnapshot::read(path)?;
    let kind = strategy(path, snapshot.bytes());
    let mut result = Status {
        strategy: kind,
        state: PatchState::Original,
        detail: String::new(),
    };
    if snapshot.validate_backup(|bytes| kind.patch(bytes)).is_err() {
        result.state = PatchState::External;
        return Ok(result);
    }
    let has_original = snapshot.has_distinct_backup();
    let applied = match kind.patch(&mut snapshot.into_bytes()) {
        Ok(PatchOutcome::AlreadyPatched) => true,
        Ok(PatchOutcome::Patched) => false,
        Err(e) => {
            result.state = PatchState::Incompatible;
            result.detail = e.to_string();
            return Ok(result);
        }
    };
    if applied && !has_original {
        result.state = PatchState::NeedsRecovery;
        result.detail = "缺少可用于还原的原始备份".into();
    } else {
        (result.state, result.detail) = settings::describe(kind, applied)?;
    }
    if kind == Strategy::Legacy && v6_layout(path) {
        result.detail.push_str("，请先还原再应用 6.0 方案");
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
