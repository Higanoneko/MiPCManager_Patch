//! 只观察安装进程。引导程序可以先退出，安装后启动的常驻应用不属于安装任务。
use super::{InstallerFamily, diagnostics};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    collections::HashSet,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    },
};

/// 启动器只返回 PID。拿到句柄后始终观察同一进程，即使 PID 随后被复用。
/// 返回引导进程的退出码。若拿到 PID 时进程已经结束，保留未知状态。
pub(crate) fn wait_for_manager(pid: u32) -> Result<Option<u32>> {
    diagnostics::record(
        "process.started",
        json!({"pid": pid, "family": InstallerFamily::Manager}),
    );
    // SAFETY: 仅请求等待和查询权限。非空返回值转交 OwnedHandle 负责关闭。
    let raw = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    let handle = if raw.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32) {
            return Err(error).context("无法观察安装程序的退出状态");
        }
        // 引导程序可能已退出，仍须查找其安装子进程。
        None
    } else {
        Some(unsafe { OwnedHandle::from_raw_handle(raw) })
    };
    let code = wait_for_tree(pid, InstallerFamily::Manager, || {
        let Some(handle) = &handle else {
            return Ok(Some(None));
        };
        let raw = handle.as_raw_handle();
        // SAFETY: 句柄在整个查询期间有效。进程退出后才能读取终态退出码。
        match unsafe { WaitForSingleObject(raw, 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(raw, &mut code) } == 0 {
                    return Err(std::io::Error::last_os_error()).context("无法获取安装器退出码");
                }
                Ok(Some(Some(code)))
            }
            _ => Err(std::io::Error::last_os_error()).context("等待安装器退出时出错"),
        }
    })?;
    diagnostics::record("process.completed", json!({"pid": pid, "exit_code": code}));
    if let Some(code) = code {
        ensure!(
            matches!(code, 0 | 1641 | 3010),
            "安装程序已取消或未成功完成（退出码 {code}）"
        );
    }
    Ok(code)
}

fn product_roots(family: InstallerFamily) -> Vec<PathBuf> {
    let (defaults, detected): (&[&str], _) = match family {
        InstallerFamily::Xiaoai => (
            &[super::DEFAULT_XIAOAI_ROOT],
            vec![super::find_xiaoai_root()],
        ),
        InstallerFamily::Manager => (
            &[
                super::DEFAULT_INSTALL_ROOT,
                super::DEFAULT_PC_CONTINUITY_ROOT,
                super::DEFAULT_HYPERCONNECT_ROOT,
            ],
            vec![super::find_install_root(), super::find_pc_continuity_root()],
        ),
    };
    let mut roots: Vec<_> = detected.into_iter().flatten().collect();
    for root in defaults {
        roots.push(PathBuf::from(root));
        if let (Some(dir), Some(name)) = (
            std::env::var_os("ProgramFiles"),
            Path::new(root).file_name(),
        ) {
            roots.push(PathBuf::from(dir).join("MI").join(name));
        }
    }
    roots
}

fn normalized(path: &Path) -> PathBuf {
    PathBuf::from(
        path.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .to_ascii_lowercase(),
    )
}

struct InstallerTree {
    known: HashSet<Pid>,
    roots: Vec<PathBuf>,
    quiet: u8,
}

impl InstallerTree {
    fn new(pid: Pid, roots: Vec<PathBuf>) -> Self {
        Self {
            known: HashSet::from([pid]),
            roots: roots.iter().map(|path| normalized(path)).collect(),
            quiet: 0,
        }
    }

    // 快照不保证父子顺序。保留已退出父进程的 ID，直到交接完成。
    fn observe<'a>(
        &mut self,
        processes: impl Iterator<Item = (Pid, Pid, Option<&'a Path>)> + Clone,
        root_exited: bool,
    ) -> bool {
        let mut running = false;
        loop {
            let before = self.known.len();
            for (pid, parent, exe) in processes.clone() {
                if self.known.contains(&pid) {
                    running = true;
                } else if self.known.contains(&parent)
                    && !exe.is_some_and(|path| {
                        let path = normalized(path);
                        self.roots.iter().any(|root| path.starts_with(root))
                    })
                {
                    self.known.insert(pid);
                    running = true;
                }
            }
            if before == self.known.len() {
                break;
            }
        }
        self.quiet = if root_exited && !running {
            self.quiet + 1
        } else {
            0
        };
        self.quiet >= 3
    }
}

pub(super) fn wait_for_tree<T>(
    pid: u32,
    family: InstallerFamily,
    mut poll: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    let mut tree = InstallerTree::new(Pid::from_u32(pid), product_roots(family));
    let mut system = System::new();
    let mut status = None;
    let start = Instant::now();
    let mut last_active = Vec::new();
    loop {
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        if status.is_none() {
            status = poll()?;
            if status.is_some() {
                diagnostics::record(
                    "process.root_exited",
                    json!({
                        "pid": pid, "elapsed_ms": start.elapsed().as_millis() as u64,
                    }),
                );
            }
        }
        let processes = system
            .processes()
            .iter()
            .filter_map(|(&pid, p)| Some((pid, p.parent()?, p.exe())));
        let done = tree.observe(processes, status.is_some());
        // 只记录安装进程树的变化，排除系统中其它进程及其命令行。
        let mut active: Vec<_> = tree
            .known
            .iter()
            .filter(|id| id.as_u32() != pid && system.process(**id).is_some())
            .map(|id| id.as_u32())
            .collect();
        active.sort_unstable();
        if last_active != active {
            diagnostics::record(
                "process.children",
                json!({
                    "pid": pid,
                    "active_descendants": active,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            );
            last_active = active;
        }
        if done && let Some(result) = status {
            return Ok(result);
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_waits_for_grandchildren_but_not_installed_apps() {
        let [root, child, grandchild, app] = [1, 2, 3, 4].map(Pid::from_u32);
        let mut tree = InstallerTree::new(root, vec![r"C:\MI\XiaomiPCManager".into()]);
        let installed = (
            app,
            child,
            Some(Path::new(r"c:\mi\XiaomiPCManager\6.0\Manager.exe")),
        );
        assert!(!tree.observe(std::iter::empty(), false));
        assert!(!tree.observe(std::iter::empty(), true));
        assert!(
            !tree.observe(
                [
                    (grandchild, child, None),
                    (
                        child,
                        root,
                        Some(Path::new(r"C:\MI\XiaomiPCManagerSetup\setup.exe"))
                    ),
                    installed
                ]
                .into_iter(),
                true
            )
        );
        for _ in 0..4 {
            assert!(!tree.observe([(grandchild, child, None), installed].into_iter(), true));
        }
        for done in [false, false, true] {
            assert_eq!(tree.observe([installed].into_iter(), true), done);
        }
    }

    #[test]
    fn waits_for_a_real_child_after_its_launcher_exits() {
        use std::{fs, os::windows::process::CommandExt, process::Command};
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        // 复用测试程序扮演引导器和后续进程，不运行任何产品安装包。
        let spawn = |role: &str, dir: &Path| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "install::wait::tests::waits_for_a_real_child_after_its_launcher_exits",
                ])
                .current_dir(dir)
                .env("MIPC_WAIT_TEST_ROLE", role)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap()
        };
        match std::env::var("MIPC_WAIT_TEST_ROLE").as_deref() {
            Ok("worker") => {
                thread::sleep(Duration::from_millis(1400));
                fs::write("finished", b"done").unwrap();
            }
            Ok("launcher") => {
                // 必须在子进程结束前退出，模拟安装器交接。
                drop(spawn("worker", Path::new(".")));
            }
            _ => {
                let dir = tempfile::tempdir().unwrap();
                let mut launcher = spawn("launcher", dir.path());
                assert!(launcher.wait().unwrap().success());
                wait_for_manager(launcher.id()).unwrap();
                assert!(dir.path().join("finished").is_file());
                let events = wait_events(dir.path(), launcher.id());
                assert!(events.iter().any(|entry| {
                    entry["event"] == "process.children"
                        && !entry["data"]["active_descendants"]
                            .as_array()
                            .unwrap()
                            .is_empty()
                }));
                assert!(
                    events
                        .iter()
                        .any(|entry| entry["event"] == "process.root_exited")
                );
                assert_eq!(events.last().unwrap()["event"], "process.completed");
            }
        }
    }

    fn wait_events(dir: &Path, pid: u32) -> Vec<serde_json::Value> {
        let path = dir.join("process.json");
        diagnostics::export(&path).unwrap();
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        report["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["data"]["pid"] == pid)
            .cloned()
            .collect()
    }

    #[test]
    fn observes_nonzero_exit_of_a_regular_process() {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "exit 23"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let result = wait_for_manager(child.id());
        child.wait().unwrap();
        assert!(result.unwrap_err().to_string().contains("23"));
        let dir = tempfile::tempdir().unwrap();
        let events = wait_events(dir.path(), child.id());
        assert_eq!(events[0]["event"], "process.started");
        assert_eq!(events.last().unwrap()["data"]["exit_code"], 23);
    }
}
