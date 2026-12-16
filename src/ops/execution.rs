//! 由 PatchOp 统一管理进程策略和文件占用重试。规划与兼容性检查应先于任何进程操作。

use crate::install::{self, FilePlan};
use anyhow::{Context, Result, bail};
use std::time::Duration;

/// 描述一次补丁操作中关闭进程的策略。
pub struct PatchOp {
    pub procs: &'static [&'static str],
    /// true → 必须关闭（`close_apps_required`）；false → 尽力关闭（`close_apps`）。
    pub required: bool,
    pub no_kill: bool,
}

/// 统一补丁流水线：关闭进程 → 重试执行动作 → 追加成功日志。
///
/// 调用方负责在之后追加 重启提示 与其他业务日志。
pub fn run_patch<T, F>(
    op: &PatchOp,
    log: &mut Vec<String>,
    mut action: F,
    on_success: impl FnOnce(&T) -> Vec<String>,
) -> Result<()>
where
    F: FnMut() -> Result<T>,
{
    if op.procs.is_empty() {
        log.extend(on_success(&action()?));
        return Ok(());
    }
    if op.required {
        close_apps_required(op.procs, op.no_kill, log)?;
    } else {
        close_apps(op.procs, op.no_kill, log);
    }
    let result = retry_patch_after_access_denied(op.procs, op.no_kill, log, action)?;
    log.extend(on_success(&result));
    Ok(())
}

impl PatchOp {
    pub(super) fn new(procs: &'static [&'static str], no_kill: bool) -> Self {
        Self {
            procs,
            no_kill,
            required: false,
        }
    }

    /// 首先完成文件写入和读回验证，再提交关联配置。没有文件变化时无需关闭进程。
    pub(super) fn execute<T>(
        mut self,
        plan: FilePlan<T>,
        mut finish: impl FnMut(&T) -> Result<Vec<String>>,
    ) -> Result<Vec<String>> {
        let mut log = Vec::new();
        if !plan.changed() {
            self.procs = &[];
        }
        run_patch(
            &self,
            &mut log,
            || plan.commit_with(|| finish(&plan.outcome)),
            |lines| lines.clone(),
        )?;
        Ok(log)
    }
}

/// 打补丁前关闭相关进程（软失败：结束不了也继续）。
fn close_apps(procs: &[&str], no_kill: bool, log: &mut Vec<String>) {
    if no_kill {
        return;
    }
    let n = install::kill_by_names(procs);
    if n > 0 {
        log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
    }
}

/// 需要确保进程已退出的补丁操作使用该函数；若仍在运行则拒绝继续 Patch。
fn close_apps_required(procs: &[&str], no_kill: bool, log: &mut Vec<String>) -> Result<()> {
    let (n, running) = if no_kill {
        (0, install::running_by_names(procs))
    } else {
        install::kill_by_names_until_gone(procs, Duration::from_secs(5))
    };
    if n > 0 {
        log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
    }
    if !running.is_empty() {
        bail!(
            "补丁前必须关闭相关进程，但以下进程仍在运行：{}。请手动结束后重试。",
            running.join(", ")
        );
    }
    Ok(())
}

/// 文件被进程占用时，Windows 常返回 access denied / sharing violation；
/// 当未禁用自动杀进程（`no_kill == false`）时，关闭对应进程并重试一次。
fn retry_patch_after_access_denied<T, F>(
    procs: &[&str],
    no_kill: bool,
    log: &mut Vec<String>,
    mut patch: F,
) -> Result<T>
where
    F: FnMut() -> Result<T>,
{
    match patch() {
        Ok(v) => Ok(v),
        Err(e) if is_access_denied(&e) && !no_kill => {
            log.push(format!(
                "遇到拒绝访问，正在关闭相关进程后重试一次：{}",
                procs.join(", ")
            ));
            let (n, running) = install::kill_by_names_until_gone(procs, Duration::from_secs(5));
            if n > 0 {
                log.push(format!("已关闭 {n} 个相关进程：{}", procs.join(", ")));
            }
            if !running.is_empty() {
                log.push(format!(
                    "以下进程仍在运行，将按要求重试一次：{}",
                    running.join(", ")
                ));
            }
            patch()
        }
        Err(e) if is_access_denied(&e) => Err(e).context(format!(
            "目标文件正被占用且已启用 --no-kill，未自动关闭进程（{}）；请手动退出相关程序后重试",
            procs.join(", ")
        )),
        Err(e) => Err(e),
    }
}

fn is_access_denied(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            io.kind() == std::io::ErrorKind::PermissionDenied
                || matches!(io.raw_os_error(), Some(5) | Some(32) | Some(1175))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_kill_skips_retry_on_access_denied() {
        let mut log = Vec::new();
        let mut attempts = 0usize;
        let err =
            retry_patch_after_access_denied::<(), _>(&["NonExistentProc"], true, &mut log, || {
                attempts += 1;
                Err(anyhow::Error::new(std::io::Error::from_raw_os_error(5)))
            })
            .unwrap_err();
        assert_eq!(attempts, 1, "--no-kill 时不应重试杀进程");
        assert!(format!("{err:#}").contains("--no-kill"));
        assert!(log.is_empty());
    }
}
