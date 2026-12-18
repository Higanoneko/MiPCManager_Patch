//! 6.0 设置页。只在已识别的机型表达式外加括号，不改设备属性或调用设置接口。
//! main.js 与快捷键共用首次备份。还原只移除此处生成的括号和标记。

mod rules;
#[cfg(test)]
mod tests;

use super::{
    CheckStatus, FileChange, FileSnapshot, PatchOutcome, PatchState, Report, Selection, Source,
    Status,
};
use crate::infra::bytes::{find_bytes, offsets, read_js_ident};
use anyhow::{Context, Result, ensure};
use std::{ops::Range, path::Path};

const MARK: &[u8] = b"/*MiPCM:settings:1*/(";

struct Group {
    key: &'static str,
    requires: &'static [&'static [u8]],
    gates: &'static [Gate],
}

struct Gate {
    before: &'static str,
    expr: &'static str,
    after: &'static str,
    suffix: &'static [u8],
}

struct Site {
    expr: Range<usize>,
    suffix: &'static [u8],
    applied: bool,
}

struct Entry {
    key: &'static str,
    sites: Vec<Site>,
}

struct Scan {
    entries: Vec<Entry>,
    skipped: Vec<String>,
}

/// 固定字面量之间只能出现一个 JS 标识符。返回完整匹配的长度。
fn consume(input: &[u8], pattern: &str) -> Option<usize> {
    let mut parts = pattern.split('#');
    let mut rest = input.strip_prefix(parts.next()?.as_bytes())?;
    for part in parts {
        let (_, len) = read_js_ident(rest)?;
        rest = rest[len..].strip_prefix(part.as_bytes())?;
    }
    Some(input.len() - rest.len())
}

impl Gate {
    fn at(&self, data: &[u8], offset: usize) -> Option<Site> {
        let at = offset + consume(&data[offset..], self.before)?;
        let applied = data[at..].starts_with(MARK);
        let start = if applied { at + MARK.len() } else { at };
        let end = start + consume(&data[start..], self.expr)?;
        let rest = &data[end..];
        let tail = if applied {
            rest.strip_prefix(self.suffix)?
        } else {
            rest
        };
        consume(tail, self.after)?;
        Some(Site {
            expr: start..end,
            suffix: self.suffix,
            applied,
        })
    }

    fn site(&self, data: &[u8]) -> Result<Site> {
        let anchor = self.before.split('#').next().unwrap_or_default();
        let mut found = offsets(data, anchor.as_bytes()).filter_map(|at| self.at(data, at));
        let site = found.next().context("未识别机型条件")?;
        ensure!(found.next().is_none(), "机型条件不唯一");
        Ok(site)
    }
}

impl Group {
    fn inspect(&self, data: &[u8]) -> Result<Entry> {
        ensure!(
            self.requires
                .iter()
                .all(|needle| find_bytes(data, needle).is_some()),
            "缺少对应页面或接口"
        );
        let sites = self
            .gates
            .iter()
            .map(|gate| gate.site(data))
            .collect::<Result<Vec<_>>>()?;
        Ok(Entry {
            key: self.key,
            sites,
        })
    }
}

impl Scan {
    fn read(data: &[u8]) -> Result<Self> {
        let mut entries = Vec::new();
        let mut skipped = Vec::new();
        for group in rules::GROUPS {
            match group.inspect(data) {
                Ok(entry) => entries.push(entry),
                Err(e) => skipped.push(format!("{}（{e}）", group.key)),
            }
        }
        let sites = entries.iter().flat_map(|entry| &entry.sites);
        ensure!(
            offsets(data, b"/*MiPCM:settings:").count()
                == sites.filter(|site| site.applied).count(),
            "main.js 中存在无法识别的设置页补丁标记"
        );
        Ok(Self { entries, skipped })
    }

    fn has_edits(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.sites.iter().any(|site| site.applied))
    }

    fn validate(&self, file: &FileSnapshot) -> Result<()> {
        let Some(backup) = file.backup() else {
            ensure!(!self.has_edits(), "main.js 的原始备份缺失，不能安全还原");
            return Ok(());
        };
        if backup == file.bytes() {
            ensure!(!self.has_edits(), "main.js 备份中已有设置页补丁");
            return Ok(());
        }
        let baseline = Self::read(backup).context("设置页备份无法识别")?;
        ensure!(!baseline.has_edits(), "main.js 备份中已有设置页补丁");
        // 比较机型条件本身。快捷键映射或其它无关编辑可以使位置和文件长度不同。
        for entry in &self.entries {
            let original = baseline
                .entries
                .iter()
                .find(|old| old.key == entry.key)
                .context("备份中缺少当前设置页机型条件")?;
            ensure!(
                entry.sites.len() == original.sites.len()
                    && entry
                        .sites
                        .iter()
                        .zip(&original.sites)
                        .all(|(site, before)| {
                            file.bytes()[site.expr.clone()] == backup[before.expr.clone()]
                        }),
                "{} 的机型条件与 main.js 备份不匹配",
                entry.key
            );
        }
        Ok(())
    }

    fn status(self, state: PatchState) -> Status {
        Status {
            state,
            checks: self
                .entries
                .into_iter()
                .map(|entry| CheckStatus {
                    method: entry.key.to_owned(),
                    applied: entry.sites.iter().all(|site| site.applied),
                })
                .collect(),
            skipped: self.skipped,
        }
    }
}

pub(crate) fn current_state(path: &Path) -> Result<Status> {
    let file = FileSnapshot::read(path)?;
    let mut scan = match Scan::read(file.bytes()) {
        Ok(scan) => scan,
        Err(e) => {
            return Ok(Status {
                state: PatchState::External,
                checks: Vec::new(),
                skipped: vec![e.to_string()],
            });
        }
    };
    let state = if scan.entries.is_empty() {
        PatchState::Incompatible
    } else if let Err(e) = scan.validate(&file) {
        scan.skipped.push(e.to_string());
        if file.backup().is_none() {
            PatchState::NeedsRecovery
        } else {
            PatchState::External
        }
    } else if !scan.has_edits() {
        PatchState::Original
    } else if scan
        .entries
        .iter()
        .flat_map(|e| &e.sites)
        .all(|site| site.applied)
    {
        PatchState::Applied
    } else {
        PatchState::Partial
    };
    Ok(scan.status(state))
}

pub(super) fn is_key(key: &str) -> bool {
    rules::GROUPS.iter().any(|g| g.key == key)
}

#[cfg(test)]
fn prepare(path: &Path, apply: bool) -> Result<(Option<FileChange>, Report)> {
    prepare_selected(path, apply, Selection::All)
}

pub(super) fn prepare_selected(
    path: &Path,
    apply: bool,
    selection: Selection<'_>,
) -> Result<(Option<FileChange>, Report)> {
    let file = FileSnapshot::read(path)?;
    let scan = Scan::read(file.bytes())?;
    selection.validate(Source::Settings, |key| {
        scan.entries.iter().any(|e| e.key == key)
    })?;
    let changed: Vec<String> = scan
        .entries
        .iter()
        .filter(|entry| {
            selection.includes(entry.key) && entry.sites.iter().any(|site| site.applied != apply)
        })
        .map(|entry| entry.key.to_owned())
        .collect();
    if apply || scan.has_edits() {
        scan.validate(&file)?;
    }
    if changed.is_empty() {
        return Ok((
            None,
            Report {
                outcome: PatchOutcome::AlreadyPatched,
                changed,
                skipped: scan.skipped,
            },
        ));
    }
    let mut edits: Vec<_> = scan
        .entries
        .iter()
        .filter(|entry| selection.includes(entry.key))
        .flat_map(|entry| &entry.sites)
        .filter(|site| site.applied != apply)
        .collect();
    edits.sort_by_key(|site| site.expr.start);
    let mut file = file.edit();
    // 从后向前改动，避免前一段改变后续位置。已应用的包装在解析时已逐字验证。
    for site in edits.into_iter().rev() {
        let Range { start, end } = site.expr;
        if apply {
            file.after.splice(end..end, site.suffix.iter().copied());
            file.after.splice(start..start, MARK.iter().copied());
        } else {
            file.after.drain(end..end + site.suffix.len());
            file.after.drain(start - MARK.len()..start);
        }
    }
    let after = Scan::read(&file.after)?;
    ensure!(
        after.entries.len() == scan.entries.len()
            && after
                .entries
                .iter()
                .zip(&scan.entries)
                .all(|(new, old)| new.key == old.key
                    && new.sites.len() == old.sites.len()
                    && new.sites.iter().zip(&old.sites).all(|(s, before)| s.applied
                        == if selection.includes(new.key) {
                            apply
                        } else {
                            before.applied
                        })),
        "设置页变更未通过复核，已中止写入"
    );
    Ok((
        Some(file),
        Report {
            outcome: PatchOutcome::Patched,
            changed,
            skipped: scan.skipped,
        },
    ))
}
