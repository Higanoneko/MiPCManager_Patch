//! 只检查当前服务进程的最新一份日志。结果不包含原始行、账号或路径。
use std::{fs, io::Read, path::Path};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Health {
    Unknown,
    SignedOut,
    Healthy,
    Stuck,
}

impl Health {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "无明确诊断",
            Self::SignedOut => "已主动退出登录",
            Self::Healthy => "已收到登录成功信号",
            Self::Stuck => "检测到登录初始化超时或未就绪",
        }
    }

    fn observe(self, line: &str) -> Self {
        if line.contains("MiAccountBase::OnAccountLogin") {
            return Self::Healthy;
        }
        if line.contains("MiAccountBase::OnAccountLogout") {
            return Self::SignedOut;
        }
        if self == Self::SignedOut {
            return self;
        }
        if line.contains("SetAdvertisingConfig")
            && let Some((_, rest)) = line.split_once("set account_id=")
        {
            let rest = rest.trim_start();
            let zeroes = rest.trim_start_matches('0');
            if zeroes.len() < rest.len()
                && (zeroes.is_empty() || zeroes.starts_with([' ', '\t', ',', ';', ']', ')']))
            {
                return Self::Stuck;
            }
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                return Self::Healthy;
            }
        }
        if self != Self::Healthy
            && ((line.contains("RefreshAccountRegion")
                && line.contains("get account region timeout"))
                || (line.contains("UserInfo::GetRegionCode")
                    && line.contains("can not get user token"))
                || line.contains("this_account_id=[0000]"))
        {
            return Self::Stuck;
        }
        self
    }
}

pub(super) fn latest(dir: &Path, pid: Option<u32>) -> Health {
    let Some(pid) = pid.filter(|&pid| pid > 0) else {
        return Health::Unknown;
    };
    read(dir, pid).unwrap_or(Health::Unknown)
}

fn read(dir: &Path, pid: u32) -> Option<Health> {
    let tag = format!("_{pid:06}_");
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("micont_service_micont_")
            && name.ends_with(".log")
            && name.contains(&tag)
        {
            let meta = entry.metadata().ok()?;
            if meta.is_file() {
                files.push((meta.modified().ok()?, name, entry.path()));
            }
        }
    }
    let (_, _, path) = files.into_iter().max()?;
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_BYTES).then(|| text.lines().fold(Health::Unknown, Health::observe))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: &str = "MiAccountImpl::RefreshAccountRegion: get account region timeout";

    #[test]
    fn later_login_or_explicit_logout_suppresses_repair() {
        for signal in [
            TIMEOUT,
            "this_account_id=[0000]",
            "SetAdvertisingConfig set account_id=0000,",
            "UserInfo::GetRegionCode can not get user token",
        ] {
            let stuck = Health::Unknown.observe(signal);
            assert_eq!(stuck, Health::Stuck);
            assert_eq!(
                stuck.observe("MiAccountBase::OnAccountLogin"),
                Health::Healthy
            );
            assert_eq!(
                stuck
                    .observe("MiAccountBase::OnAccountLogout")
                    .observe(signal),
                Health::SignedOut
            );
        }
        assert_eq!(
            Health::Stuck.observe("SetAdvertisingConfig set account_id=00001"),
            Health::Healthy
        );
        assert_eq!(Health::Healthy.observe(TIMEOUT), Health::Healthy);
    }

    #[test]
    fn never_fall_back_to_a_stale_or_oversized_log() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join("micont_service_micont_000042_01.log"), TIMEOUT).unwrap();
        assert_eq!(latest(dir, None), Health::Unknown);
        assert_eq!(latest(dir, Some(41)), Health::Unknown);
        assert_eq!(latest(dir, Some(42)), Health::Stuck);
        let new = dir.join("micont_service_micont_000042_02.log");
        fs::write(&new, "MiAccountBase::OnAccountLogin").unwrap();
        assert_eq!(latest(dir, Some(42)), Health::Healthy);
        fs::File::create(&new)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert_eq!(latest(dir, Some(42)), Health::Unknown);
    }
}
