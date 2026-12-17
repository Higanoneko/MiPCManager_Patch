//! 原子保存首次配置和最近的目标值。进行中的事务另存本轮差异，不把半写入误判为外部修改。
use super::*;
use crate::install;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

const FILE: &str = ".mipcm_continuity_services";
const LIMIT: u64 = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    version: u8,
    pub state: State,
    pub attempt: Option<Attempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attempt {
    pub changes: Vec<Record>,
    pub guard_before: bool,
    pub guard_after: bool,
}

impl Journal {
    pub fn stable(state: State) -> Self {
        Self {
            version: 3,
            state,
            attempt: None,
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.version == 3, "无法识别互联状态版本");
        validate_records(&self.state.records, false)?;
        if let Some(attempt) = &self.attempt {
            validate_records(&attempt.changes, true)?;
        }
        let mut seen = Vec::new();
        for pending in &self.state.pending {
            ensure!(
                pending.pid != 0 && !seen.contains(&pending.member),
                "重启记录无效"
            );
            seen.push(pending.member);
        }
        Ok(())
    }
}

fn validate_records(records: &[Record], changing: bool) -> Result<()> {
    let mut seen = Vec::new();
    for record in records {
        let Record {
            member,
            original,
            applied,
        } = record;
        ensure!(!seen.contains(member), "服务记录重复");
        seen.push(*member);
        original.validate()?;
        applied.validate()?;
        let owned = |from: &Config, to: &Config| {
            [false, true]
                .into_iter()
                .any(|sso| plan::target(*member, from, sso) == *to)
        };
        ensure!(
            owned(original, applied) || (changing && owned(applied, original)),
            "{} 的状态记录与本工具的写入范围不符",
            member.name()
        );
    }
    Ok(())
}

pub(super) fn read(root: &Path, live: &Inventory) -> Result<Option<Journal>> {
    let path = root.join(FILE);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(meta) => ensure!(
            meta.is_file() && meta.len() <= LIMIT,
            "互联状态文件类型或大小不正确"
        ),
    }
    let mut content = String::new();
    fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_string(&mut content)?;
    ensure!(content.len() as u64 <= LIMIT, "互联状态文件过大");
    decode(&content, live)
        .with_context(|| format!("无法读取互联恢复记录，请保留 {}", path.display()))
        .map(Some)
}

pub(super) fn save(root: &Path, journal: &Journal) -> Result<()> {
    journal.validate()?;
    if journal.attempt.is_none() && journal.state == State::default() {
        return remove(root).map(drop);
    }
    let bytes = serde_json::to_vec_pretty(journal)?;
    ensure!(bytes.len() as u64 <= LIMIT, "互联恢复记录过大");
    install::write_file_atomic(&root.join(FILE), &bytes)
}

pub(super) fn remove(root: &Path) -> Result<bool> {
    match fs::remove_file(root.join(FILE)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn decode(content: &str, live: &Inventory) -> Result<Journal> {
    let journal = if content.trim_start().starts_with("version=") {
        legacy(content, live)?
    } else {
        serde_json::from_str(content)?
    };
    journal.validate()?;
    Ok(journal)
}

// PR #18 旧记录只用于精确比对。没有写入值的 v1 仅推导本工具能产生的配置。
fn legacy(content: &str, live: &Inventory) -> Result<Journal> {
    let mut lines = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    ensure!(
        matches!(lines.next(), Some("version=1" | "version=2")),
        "互联旧记录版本不支持"
    );
    let member_of = |name: &str| {
        Member::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
            .context("互联旧记录含未知服务")
    };
    let mut state = State::default();
    for line in lines {
        let (key, value) = line.split_once('=').context("互联旧记录缺少字段")?;
        match key {
            "service" | "conflict" => {
                let fields: Vec<_> = value.split('|').collect();
                ensure!(matches!(fields.len(), 3 | 5), "互联旧记录列数无效");
                let member = member_of(fields[0])?;
                let original = legacy_config(fields[1], fields[2])?;
                let applied = if fields.len() == 5 {
                    legacy_config(fields[3], fields[4])?
                } else {
                    let has_sso = live
                        .services
                        .get(&member)
                        .is_some_and(|s| s.config.depends_on(SSO));
                    plan::target(member, &original, has_sso)
                };
                state.records.push(Record {
                    member,
                    original,
                    applied,
                });
            }
            "pending_restart" => {
                let member = member_of(value)?;
                if let Some(pid) = live.services.get(&member).and_then(|s| s.pid) {
                    state.pending.push(Pending { member, pid });
                }
            }
            "started_disabled" => {
                member_of(value)?;
            }
            "task"
                if matches!(value, PREVIOUS_LOGON_TASK_NAME | LOGON_TASK_NAME) && !state.guard =>
            {
                state.guard = true
            }
            _ => bail!("无法识别的互联旧记录"),
        }
    }
    ensure!(state != State::default(), "互联旧记录为空");
    Ok(Journal::stable(state))
}

fn legacy_config(mode: &str, deps: &str) -> Result<Config> {
    let start = match mode {
        "auto" | "delayed-auto" => Start::Auto,
        "demand" => Start::Manual,
        "disabled" => Start::Disabled,
        _ => bail!("无法识别旧启动类型"),
    };
    let dependencies = if deps.is_empty() {
        vec![]
    } else {
        deps.split('/').map(str::to_owned).collect()
    };
    Ok(Config {
        start,
        delayed: mode == "delayed-auto",
        dependencies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_states_validate_the_actual_transition_and_round_trip_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let live = Inventory::default();
        for input in [
            "version=1\nservice=dist_service|demand|RpcSs\n",
            "version=2\nconflict=micont_service|auto|RpcSs|delayed-auto|RpcSs/MiService\ntask=\\MiPCM_ContinuityLogonGuard\n",
            "version=2\ntask=\\MIPCPlus_ContinuityLogonGuard\n",
        ] {
            let journal = decode(input, &live).unwrap();
            save(tmp.path(), &journal).unwrap();
            assert_eq!(read(tmp.path(), &live).unwrap().unwrap(), journal);
            save(tmp.path(), &Journal::stable(State::default())).unwrap();
            assert!(read(tmp.path(), &live).unwrap().is_none());
        }
    }

    #[test]
    fn reject_unknown_services_arbitrary_dependency_edits_duplicates_and_malformed_state() {
        for input in [
            "version=1\nservice=MiService|auto|",
            "version=2\nservice=dist_service|demand|Added|delayed-auto|micont_service",
            "version=2\nservice=dist_service|auto|\nconflict=DIST_SERVICE|auto|",
            "version=2\ntask=SomeOtherTask",
            "version=2\ntask=\\MiPCM_ContinuityLogonGuard\ntask=\\MIPCPlus_ContinuityLogonGuard",
            "version=3\nservice=micont_service|auto|",
            "{}",
            "",
            "{",
        ] {
            assert!(decode(input, &Inventory::default()).is_err(), "{input}");
        }
    }
}
