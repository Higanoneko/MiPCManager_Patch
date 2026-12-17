//! 操作系统适配层。任务只运行内嵌的固定检查，不执行来自用户可写目录的程序或脚本。
use super::*;
#[cfg(windows)]
use crate::infra::{powershell, service};
use anyhow::{bail, ensure};

pub(super) struct System;

#[cfg(windows)]
const TASK: &str = include_str!("task.ps1");
#[cfg(windows)]
const CHECK: &str = include_str!("logon.ps1");

#[cfg(windows)]
fn arguments() -> String {
    let body = CHECK.replace('\r', "");
    format!("-NoLogo -NoProfile -NonInteractive -Command \"{body}\"")
}

#[cfg(windows)]
fn task(root: &Path, mode: &'static str) -> Result<String> {
    let program = powershell::system_powershell_path()?;
    let root = std::path::absolute(root)?;
    let args = arguments();
    let output = powershell::run_with_env(
        TASK,
        &[
            (
                "MIPCM_GUARD_TASK",
                LOGON_TASK_NAME.trim_start_matches('\\').as_ref(),
            ),
            (
                "MIPCM_GUARD_PREVIOUS",
                PREVIOUS_LOGON_TASK_NAME.trim_start_matches('\\').as_ref(),
            ),
            ("MIPCM_GUARD_PROGRAM", program.as_os_str()),
            ("MIPCM_GUARD_ARGUMENTS", args.as_ref()),
            ("MIPCM_GUARD_ROOT", root.as_os_str()),
            ("MIPCM_GUARD_MODE", mode.as_ref()),
        ],
    )?;
    Ok(output.trim().to_owned())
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
        match task(root, "query")?.as_str() {
            "owned" => Ok(Guard::Owned),
            "other" => Ok(Guard::Other),
            "absent" => Ok(Guard::Absent),
            _ => bail!("登录检查任务状态未知"),
        }
    }
    fn set_guard(&self, root: &Path, enable: bool) -> Result<()> {
        let result = task(root, if enable { "create" } else { "remove" })?;
        ensure!(
            matches!(
                (enable, result.as_str()),
                (true, "owned") | (false, "absent" | "removed")
            ),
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
    fn parse_task_scripts_and_compare_offline_signals_with_rust() {
        // 只解析注册脚本。登录脚本仅定义函数，不进入服务查询、互斥或启停入口。
        let (functions, _) = CHECK.split_once("# Task entry").unwrap();
        assert!(CHECK.contains(LOCK));
        assert!(!CHECK.contains('"'));
        assert!(arguments().len() < 8192);
        let mock = r#"
$null = [System.ServiceProcess.ServiceController]
$null = [System.Management.ManagementObjectSearcher]
$null = [scriptblock]::Create($env:MIPCM_TEST_SCRIPT)
$null = [scriptblock]::Create($env:MIPCM_TEST_ACTION)
foreach ($text in @(
    'MiAccountImpl::RefreshAccountRegion: get account region timeout',
    'SetAdvertisingConfig set account_id=0000,',
    'SetAdvertisingConfig set account_id=00001',
    ('this_account_id=[0000]' + [char]10 + 'MiAccountBase::OnAccountLogin'),
    ('MiAccountBase::OnAccountLogout' + [char]10 + 'this_account_id=[0000]'),
    'no marker'
)) { Test-ContinuitySignal $text }
"#;
        let result = powershell::run_with_env(
            &format!("{functions}\n{mock}"),
            &[
                ("MIPCM_TEST_SCRIPT", TASK.as_ref()),
                ("MIPCM_TEST_ACTION", CHECK.as_ref()),
            ],
        )
        .unwrap();
        assert_eq!(
            result.lines().collect::<Vec<_>>(),
            ["True", "True", "False", "False", "False", "False"]
        );
    }
}
