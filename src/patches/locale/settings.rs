//! 每个作用域单独保存首次原值和最近写入值，避免切换地区后丢失原配置。
//! 仅操作明确命名的值，不删除注册表键，不更改 Windows 的 Geo\Name。

use super::{GEO_KEY, OVERRIDE_KEY, SPOOF_VALUE_NAME, Strategy, normalize_region};
use crate::infra::registry::{Batch, Hive, Value};
use crate::patches::PatchState;
use anyhow::{Result, ensure};

const LEGACY: Value = Value {
    hive: Hive::CurrentUser,
    key: GEO_KEY,
    name: SPOOF_VALUE_NAME,
};
pub(super) const USER: Value = Value {
    hive: Hive::CurrentUser,
    key: OVERRIDE_KEY,
    name: "Name",
};
pub(super) const SYSTEM: Value = Value {
    hive: Hive::Users,
    key: r"S-1-5-18\Software\MI\micont\GeoOverride",
    name: "Name",
};

fn targets(kind: Strategy) -> &'static [Value] {
    match kind {
        Strategy::Legacy => &[LEGACY],
        Strategy::GeoOverride => &[USER, SYSTEM],
    }
}

fn state_key(target: Value) -> Value {
    if target == LEGACY {
        Value {
            hive: Hive::CurrentUser,
            key: r"Software\MI\micont",
            name: "MiPCMPatch.XCN.State",
        }
    } else {
        Value {
            name: "MiPCMPatch.Name.State",
            ..target
        }
    }
}

/// 不存在的原值编码为 v1|CN，已有的空字符串编码为 v1|CN|。
fn original(record: &str, current: Option<&str>) -> Result<Option<String>> {
    let mut parts = record.splitn(3, '|');
    ensure!(parts.next() == Some("v1"), "无法识别已有的地区还原记录");
    let last = parts.next().unwrap_or_default();
    ensure!(
        normalize_region(last).is_ok() && Some(last) == current,
        "地区值已被外部修改，保留现有配置"
    );
    Ok(parts.next().map(str::to_owned))
}

pub(super) fn plan(kind: Strategy, region: Option<&str>, was_patched: bool) -> Result<Batch> {
    let mut batch = Batch::default();
    for &target in targets(kind) {
        let key = state_key(target);
        let current = target.read()?;
        let saved = key.read()?;
        let old = match saved.as_deref() {
            Some(record) => original(record, current.as_deref())?,
            // 2.x 的 XCN 没有还原记录。仅在确认还原了旧补丁时清理该专用值。
            None if region.is_none() && was_patched && kind == Strategy::Legacy => None,
            None => current.clone(),
        };
        if let Some(region) = region {
            let record = match old {
                Some(value) => format!("v1|{region}|{value}"),
                None => format!("v1|{region}"),
            };
            batch.stage(key, saved, Some(record));
            batch.stage(target, current, Some(region.into()));
        } else {
            batch.stage(target, current, old);
            batch.stage(key, saved, None);
        }
    }
    Ok(batch)
}

pub(super) fn describe(kind: Strategy, applied: bool) -> Result<(PatchState, String)> {
    let mut managed = false;
    let mut values = Vec::new();
    for &target in targets(kind) {
        let current = target.read()?;
        if let Some(record) = state_key(target).read()? {
            managed = true;
            if let Err(error) = original(&record, current.as_deref()) {
                return Ok((PatchState::External, error.to_string()));
            }
        }
        values.push(current);
    }
    let configured = values[0]
        .as_deref()
        .is_some_and(|s| normalize_region(s).is_ok())
        && values.iter().all(|v| v == &values[0]);
    let label = |index: usize| values[index].as_deref().unwrap_or("未设置");
    let detail = match kind {
        Strategy::Legacy => format!("XCN={}", label(0)),
        Strategy::GeoOverride => format!("当前用户={}，系统服务={}", label(0), label(1)),
    };
    let state = if applied && configured {
        PatchState::Applied
    } else if applied || managed {
        PatchState::Partial
    } else {
        PatchState::Original
    };
    Ok((state, detail))
}
