//! 当前用户的单动作登录任务。注册时只允许创建；删除前复核任务归属。
mod identity;
use super::com::with_mta;
use anyhow::{Context, Result, ensure};
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, VARIANT_FALSE, VARIANT_TRUE},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            TaskScheduler::*,
            Variant::VARIANT,
        },
    },
    core::{BSTR, Interface},
};

pub(crate) struct LogonTask<'a> {
    pub name: &'a str,
    pub description: String,
    pub program: &'a Path,
    pub arguments: &'a str,
    pub previous_arguments: &'a str,
    pub delay: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Missing,
    Matching,
    Other,
}

pub(crate) struct Scheduler {
    service: ITaskService,
    folder: ITaskFolder,
    sid: String,
}

pub(crate) fn with_scheduler<T: Send>(
    action: impl FnOnce(&Scheduler) -> Result<T> + Send,
) -> Result<T> {
    with_mta(|| {
        // SAFETY: 只连接本机计划任务服务，不传入外部凭据。COM 引用均在本线程释放。
        let scheduler = unsafe {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let empty = VARIANT::default();
            service
                .Connect(&empty, &empty, &empty, &empty)
                .context("连接任务计划程序失败")?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            Scheduler {
                service,
                folder,
                sid: identity::current()?,
            }
        };
        action(&scheduler)
    })
}

fn get<T: Default>(
    read: impl FnOnce(*mut T) -> windows::core::Result<()>,
) -> windows::core::Result<T> {
    let mut value = T::default();
    read(&mut value)?;
    Ok(value)
}

impl Scheduler {
    pub fn status(&self, task: &LogonTask<'_>) -> Result<Status> {
        // SAFETY: 在同一 MTA 内只读指定任务。访问失败与任务不存在必须区分。
        unsafe {
            let registered = match self.folder.GetTask(&BSTR::from(task.name)) {
                Ok(value) => value,
                Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {
                    return Ok(Status::Missing);
                }
                Err(e) => return Err(e).context("读取计划任务失败"),
            };
            Ok(
                if registered.Enabled()? == VARIANT_TRUE
                    && self.matches(&registered.Definition()?, task)?
                {
                    Status::Matching
                } else {
                    Status::Other
                },
            )
        }
    }

    fn matches(&self, definition: &ITaskDefinition, task: &LogonTask<'_>) -> Result<bool> {
        // SAFETY: 所有 getter 通过 get 写入初始化过的同类型对象。集合下标从 1 开始。
        unsafe {
            let info = definition.RegistrationInfo()?;
            let actions = definition.Actions()?;
            let triggers = definition.Triggers()?;
            if !get(|p| info.Description(p))?
                .to_string()
                .eq_ignore_ascii_case(&task.description)
                || get(|p| actions.Count(p))? != 1
                || get(|p| triggers.Count(p))? != 1
            {
                return Ok(false);
            }
            let action = actions.get_Item(1)?;
            let trigger = triggers.get_Item(1)?;
            if get(|p| action.Type(p))? != TASK_ACTION_EXEC
                || get(|p| trigger.Type(p))? != TASK_TRIGGER_LOGON
                || get(|p| trigger.Enabled(p))? != VARIANT_TRUE
            {
                return Ok(false);
            }
            let exec: IExecAction = action.cast()?;
            let logon: ILogonTrigger = trigger.cast()?;
            let principal = definition.Principal()?;
            let settings = definition.Settings()?;
            let args = get(|p| exec.Arguments(p))?.to_string().replace('\r', "");
            let path = get(|p| exec.Path(p))?.to_string();
            Ok(task.program.as_os_str().eq_ignore_ascii_case(&path)
                && (args == task.arguments || args == task.previous_arguments)
                && get(|p| exec.WorkingDirectory(p))?.is_empty()
                && get(|p| logon.Delay(p))? == task.delay
                && identity::matches(&get(|p| logon.UserId(p))?.to_string(), &self.sid)
                && identity::matches(&get(|p| principal.UserId(p))?.to_string(), &self.sid)
                && get(|p| principal.LogonType(p))? == TASK_LOGON_INTERACTIVE_TOKEN
                && get(|p| principal.RunLevel(p))? == TASK_RUNLEVEL_HIGHEST
                && get(|p| settings.MultipleInstances(p))? == TASK_INSTANCES_IGNORE_NEW)
        }
    }

    fn definition(&self, task: &LogonTask<'_>) -> Result<ITaskDefinition> {
        ensure!(task.program.is_absolute(), "登录任务必须使用绝对路径");
        let program = task
            .program
            .to_str()
            .context("登录任务路径无法表示为 Unicode")?;
        let sid = BSTR::from(self.sid.as_str());
        // SAFETY: 只构造内存中的定义，不注册或启动任务。参数与描述分开设置。
        unsafe {
            let def = self.service.NewTask(0)?;
            def.RegistrationInfo()?
                .SetDescription(&BSTR::from(task.description.as_str()))?;
            let principal = def.Principal()?;
            principal.SetUserId(&sid)?;
            principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
            principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
            let settings = def.Settings()?;
            settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT5M"))?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
            settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
            let trigger: ILogonTrigger = def.Triggers()?.Create(TASK_TRIGGER_LOGON)?.cast()?;
            trigger.SetUserId(&sid)?;
            trigger.SetDelay(&BSTR::from(task.delay))?;
            let action: IExecAction = def.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
            action.SetPath(&BSTR::from(program))?;
            action.SetArguments(&BSTR::from(task.arguments))?;
            Ok(def)
        }
    }

    pub fn create(&self, task: &LogonTask<'_>) -> Result<()> {
        ensure!(task.program.is_file(), "找不到系统登录检查程序");
        let definition = self.definition(task)?;
        // SAFETY: TASK_CREATE 明确拒绝覆盖同名任务，沿用当前用户的交互式登录。
        unsafe {
            self.folder
                .RegisterTaskDefinition(
                    &BSTR::from(task.name),
                    &definition,
                    TASK_CREATE.0,
                    &VARIANT::from(self.sid.as_str()),
                    &VARIANT::default(),
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &VARIANT::default(),
                )
                .context("注册登录检查失败")?;
        }
        Ok(())
    }

    pub fn remove(&self, task: &LogonTask<'_>) -> Result<()> {
        ensure!(
            self.status(task)? == Status::Matching,
            "登录检查已变化，已保留"
        );
        // SAFETY: 名称来自刚刚核实过的任务定义。
        unsafe {
            self.folder
                .DeleteTask(&BSTR::from(task.name), 0)
                .context("移除登录检查失败")?
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_in_memory_task_without_registering_or_running_it() {
        with_scheduler(|scheduler| {
            let task = LogonTask {
                name: "TestOnly",
                description: r"MIPCPlus | 中文路径 C:\测试".into(),
                program: Path::new(r"C:\Windows\Example.exe"),
                arguments: "fixed",
                previous_arguments: "previous",
                delay: "PT15S",
            };
            let definition = scheduler.definition(&task)?;
            assert!(scheduler.matches(&definition, &task)?);
            let absent = format!("MIPCPlus_TestOnly_{}", std::process::id());
            assert_eq!(
                scheduler.status(&LogonTask {
                    name: &absent,
                    description: task.description.clone(),
                    ..task
                })?,
                Status::Missing
            );
            // SAFETY: 只修改未注册的内存定义，模拟执行参数、触发器及用户不匹配的情况。
            unsafe {
                let exec: IExecAction = definition.Actions()?.get_Item(1)?.cast()?;
                exec.SetArguments(&BSTR::from("previous"))?;
                assert!(scheduler.matches(&definition, &task)?);
                exec.SetArguments(&BSTR::from("different"))?;
                assert!(!scheduler.matches(&definition, &task)?);
                exec.SetArguments(&BSTR::from("fixed"))?;
                let trigger: ILogonTrigger = definition.Triggers()?.get_Item(1)?.cast()?;
                trigger.SetDelay(&BSTR::from("PT14S"))?;
                assert!(!scheduler.matches(&definition, &task)?);
                trigger.SetDelay(&BSTR::from("PT15S"))?;
                trigger.SetUserId(&BSTR::from("S-1-5-18"))?;
                assert!(!scheduler.matches(&definition, &task)?);
                trigger.SetUserId(&BSTR::from(scheduler.sid.as_str()))?;
                definition
                    .RegistrationInfo()?
                    .SetDescription(&BSTR::from("other"))?;
                assert!(!scheduler.matches(&definition, &task)?);
                definition
                    .RegistrationInfo()?
                    .SetDescription(&BSTR::from(task.description.as_str()))?;
                definition.Triggers()?.Create(TASK_TRIGGER_LOGON)?;
                assert!(!scheduler.matches(&definition, &task)?);
            }
            Ok(())
        })
        .unwrap();
    }
}
