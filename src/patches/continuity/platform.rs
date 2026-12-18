//! 操作系统适配层。任务只运行内嵌的固定检查，不执行来自用户可写目录的程序或脚本。
use super::*;
#[cfg(windows)]
use crate::infra::{
    scheduler::{self, LogonTask, Status as TaskStatus},
    service, system,
};
#[cfg(not(windows))]
use anyhow::bail;
#[cfg(windows)]
use anyhow::ensure;

pub(super) struct System;

// 仅 Windows 登录时运行固定自检。工具本身不创建脚本进程，移动便携版不影响已注册任务。
#[cfg(windows)]
const CHECK: &str = include_str!("logon.ps1");

#[cfg(windows)]
fn arguments(previous: bool) -> String {
    let body = CHECK.replace('\r', "");
    let style = if previous { "" } else { " -WindowStyle Hidden" };
    format!("-NoLogo -NoProfile -NonInteractive{style} -Command \"{body}\"")
}

#[cfg(windows)]
fn classify(current: TaskStatus, previous: TaskStatus) -> Guard {
    use TaskStatus::*;
    match (current, previous) {
        (Missing, Missing) => Guard::Absent,
        (Matching, Missing) | (Missing, Matching) => Guard::Owned,
        _ => Guard::Other,
    }
}

#[cfg(windows)]
fn task(root: &Path, change: Option<bool>) -> Result<Guard> {
    let program = system::windows_dir()?.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let root = std::path::absolute(root)?;
    let args = arguments(false);
    let old_args = arguments(true);
    let definition = |name: &'static str, prefix: &str| LogonTask {
        name: name.trim_start_matches('\\'),
        description: format!(
            "{prefix} | Check Xiaomi continuity after sign-in | {}",
            root.display()
        ),
        program: &program,
        arguments: &args,
        previous_arguments: &old_args,
        delay: "PT15S",
    };
    let current = definition(LOGON_TASK_NAME, "MIPCPlus");
    let previous = definition(PREVIOUS_LOGON_TASK_NAME, "MiPCM Patch 3.0");
    scheduler::with_scheduler(|tasks| {
        let now = tasks.status(&current)?;
        let old = tasks.status(&previous)?;
        let guard = classify(now, old);
        match (change, guard) {
            (Some(true), Guard::Absent) => {
                tasks.create(&current)?;
                Ok(Guard::Owned)
            }
            (Some(false), Guard::Owned) => {
                tasks.remove(if now == TaskStatus::Matching {
                    &current
                } else {
                    &previous
                })?;
                Ok(Guard::Absent)
            }
            _ => Ok(guard),
        }
    })
}

#[cfg(windows)]
impl Host for System {
    fn query(&self, name: &str) -> Result<Option<Snapshot>> {
        service::query(name)
    }
    fn write(&self, member: Member, before: &Config, after: &Config) -> Result<()> {
        service::write_step(member.name(), before, after)
    }
    fn stop(&self, member: Member, pid: u32) -> Result<()> {
        service::stop(member.name(), pid)
    }
    fn start(&self, member: Member) -> Result<()> {
        service::start(member.name())
    }
    fn guard(&self, root: &Path) -> Result<Guard> {
        task(root, None)
    }
    fn set_guard(&self, root: &Path, enable: bool) -> Result<()> {
        let state = task(root, Some(enable))?;
        ensure!(
            state == if enable { Guard::Owned } else { Guard::Absent },
            "未修改其它来源的同名任务"
        );
        Ok(())
    }
    fn health(&self, pid: Option<u32>) -> Health {
        let Some(root) = std::env::var_os("ProgramData") else {
            return Health::Unknown;
        };
        health::latest(&Path::new(&root).join(r"MI\Lyra\Log"), pid)
    }
    fn pause(&self) {
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

#[cfg(not(windows))]
impl Host for System {
    fn query(&self, _: &str) -> Result<Option<Snapshot>> {
        bail!("互联服务仅支持 Windows")
    }
    fn write(&self, _: Member, _: &Config, _: &Config) -> Result<()> {
        bail!("仅支持 Windows")
    }
    fn stop(&self, _: Member, _: u32) -> Result<()> {
        bail!("仅支持 Windows")
    }
    fn start(&self, _: Member) -> Result<()> {
        bail!("仅支持 Windows")
    }
    fn guard(&self, _: &Path) -> Result<Guard> {
        bail!("仅支持 Windows")
    }
    fn set_guard(&self, _: &Path, _: bool) -> Result<()> {
        bail!("仅支持 Windows")
    }
    fn health(&self, _: Option<u32>) -> Health {
        Health::Unknown
    }
    fn pause(&self) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn previous_names_are_not_duplicated_or_taken_over() {
        use TaskStatus::*;
        assert_eq!(classify(Missing, Missing), Guard::Absent);
        for (current, previous) in [(Missing, Matching), (Matching, Missing)] {
            assert_eq!(classify(current, previous), Guard::Owned);
        }
        for (current, previous) in [
            (Matching, Matching),
            (Missing, Other),
            (Other, Missing),
            (Matching, Other),
        ] {
            assert_eq!(classify(current, previous), Guard::Other);
        }
    }

    #[test]
    fn fixed_task_is_portable_and_keeps_the_previous_identity() {
        assert!(CHECK.contains(LOCK));
        assert!(!CHECK.contains('"'));
        let args = arguments(false);
        assert!(args.len() < 8192);
        assert!(args.contains("-WindowStyle Hidden"));
        assert_eq!(args.replace(" -WindowStyle Hidden", ""), arguments(true));
    }
}
