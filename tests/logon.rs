//! 离线验证便携版登录检查。只装载函数，用内存对象替换所有服务和日志操作。
#![cfg(windows)]
use std::{os::windows::process::CommandExt, process::Command};
use windows_sys::Win32::{
    System::SystemInformation::GetWindowsDirectoryW, System::Threading::CREATE_NO_WINDOW,
};

#[test]
fn fixed_logon_check_rechecks_signals_and_restores_service_order() {
    let (functions, _) = include_str!("../src/patches/continuity/logon.ps1")
        .split_once("# Task entry")
        .unwrap();
    let fixture = include_str!("../src/patches/continuity/tests/logon_mock.ps1");
    let signals = r#"
$null = [scriptblock]::Create($env:MIPCPLUS_TEST_ACTION)
foreach ($text in @(
    'MiAccountImpl::RefreshAccountRegion: get account region timeout',
    'SetAdvertisingConfig set account_id=0000,',
    'SetAdvertisingConfig set account_id=00001',
    ('this_account_id=[0000]' + [char]10 + 'MiAccountBase::OnAccountLogin'),
    ('MiAccountBase::OnAccountLogout' + [char]10 + 'this_account_id=[0000]'),
    'no marker'
)) { Test-ContinuitySignal $text }
"#;
    let mut directory = vec![0u16; 32768];
    // SAFETY: 传入 Windows 系统目录的可写缓冲区和准确容量。
    let len =
        unsafe { GetWindowsDirectoryW(directory.as_mut_ptr(), directory.len() as u32) } as usize;
    assert!((1..directory.len()).contains(&len));
    let system = std::path::PathBuf::from(String::from_utf16(&directory[..len]).unwrap());
    let result = Command::new(system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "& ([ScriptBlock]::Create($env:MIPCPLUS_TEST_FIXTURE))",
        ])
        .env(
            "MIPCPLUS_TEST_ACTION",
            include_str!("../src/patches/continuity/logon.ps1"),
        )
        .env(
            "MIPCPLUS_TEST_FIXTURE",
            format!("{functions}\n{signals}\n{fixture}"),
        )
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .collect::<Vec<_>>(),
        [
            "True",
            "True",
            "False",
            "False",
            "False",
            "False",
            "StopService dist_service,StopService micont_service,StartService micont_service,StartService dist_service",
        ]
    );
}
