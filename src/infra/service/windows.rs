use super::{Config, Service, Snapshot, Start};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io, ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE},
    Storage::FileSystem::DELETE,
    System::Services::*,
};

pub(super) struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Handle 只持有成功打开且唯一拥有的 SCM 或服务句柄。
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl Handle {
    pub(super) fn open(name: &str) -> Result<Option<Self>> {
        Self::open_with(name, SERVICE_QUERY_STATUS | SERVICE_STOP | SERVICE_START)
    }

    fn open_with(name: &str, access: u32) -> Result<Option<Self>> {
        // SAFETY: 两个空参数表示本机默认的服务控制管理器。
        let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(io::Error::last_os_error()).context("无法连接服务管理器");
        }
        let manager = Handle(manager);
        ensure!(!name.is_empty() && !name.contains('\0'), "服务名无效");
        let name = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: manager 存活，服务名是 NUL 结尾的 UTF-16 字符串。
        let service = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
        if service.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) {
                return Ok(None);
            }
            return Err(error).context("无法打开 Windows 服务");
        }
        Ok(Some(Self(service)))
    }

    fn stable_state(&self) -> Result<u32> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut info = SERVICE_STATUS::default();
            // SAFETY: 句柄有效，输出指针指向可写的 SERVICE_STATUS。
            if unsafe { QueryServiceStatus(self.0, &mut info) } == 0 {
                return Err(io::Error::last_os_error()).context("查询服务状态失败");
            }
            match info.dwCurrentState {
                SERVICE_RUNNING | SERVICE_STOPPED => return Ok(info.dwCurrentState),
                SERVICE_START_PENDING | SERVICE_STOP_PENDING => {
                    ensure!(Instant::now() < deadline, "等待服务状态稳定超时");
                    std::thread::sleep(Duration::from_millis(150));
                }
                state => bail!("服务状态为 {state}，请先手动确认服务状态"),
            }
        }
    }
}

impl Service for Handle {
    fn running(&self) -> Result<bool> {
        Ok(self.stable_state()? == SERVICE_RUNNING)
    }
    fn stop(&self) -> Result<()> {
        let mut info = SERVICE_STATUS::default();
        // SAFETY: 服务句柄有效，状态缓冲区在调用期间可写。
        if unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut info) } == 0 {
            return Err(io::Error::last_os_error()).context("停止互联服务失败");
        }
        ensure!(!self.running()?, "互联服务仍在运行");
        Ok(())
    }
    fn start(&self) -> Result<()> {
        if self.running()? {
            return Ok(());
        }
        // SAFETY: 有效服务句柄，不传递启动参数。
        if unsafe { StartServiceW(self.0, 0, ptr::null()) } == 0 {
            return Err(io::Error::last_os_error()).context("启动互联服务失败");
        }
        ensure!(self.running()?, "互联服务未能启动");
        Ok(())
    }
}

const CONFIG_BYTES: usize = 8192;

fn dependencies(mut data: &[u16]) -> Result<Vec<String>> {
    let mut result = Vec::new();
    while let Some(len) = data.iter().position(|&unit| unit == 0) {
        if len == 0 {
            return Ok(result);
        }
        result.push(String::from_utf16(&data[..len]).context("依赖名称不是有效的 UTF-16")?);
        data = &data[len + 1..];
    }
    bail!("服务依赖列表未终止")
}

fn multi_sz(names: &[String]) -> Vec<u16> {
    let mut data: Vec<_> = names
        .iter()
        .flat_map(|name| name.encode_utf16().chain([0]))
        .collect();
    if data.is_empty() {
        data.push(0);
    }
    data.push(0);
    data
}

impl Handle {
    fn config(&self) -> Result<Config> {
        // QueryServiceConfigW 上限 8 KiB。用对齐的缓冲区同时容纳结构体和结尾的字符串。
        let mut buffer = [0u64; CONFIG_BYTES / 8];
        let raw = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        let mut needed = 0;
        // SAFETY: 缓冲区满足结构体的对齐要求，字节数与实际容量一致。
        if unsafe { QueryServiceConfigW(self.0, raw, CONFIG_BYTES as u32, &mut needed) } == 0 {
            return Err(io::Error::last_os_error()).context("读取服务配置失败");
        }
        // SAFETY: 上面的调用成功，所有字符串均只在 buffer 存活期间读取。
        let info = unsafe { &*raw };
        ensure!(
            info.dwServiceType & SERVICE_WIN32 != 0,
            "只支持 Windows 用户态服务"
        );
        let start = match info.dwStartType {
            SERVICE_AUTO_START => Start::Auto,
            SERVICE_DEMAND_START => Start::Manual,
            SERVICE_DISABLED => Start::Disabled,
            _ => bail!("服务启动类型不受支持"),
        };
        let deps = info.lpDependencies;
        let dependencies = if deps.is_null() {
            Vec::new()
        } else {
            let base = raw as usize;
            let end = base + CONFIG_BYTES;
            let addr = deps as usize;
            ensure!(
                addr >= base + size_of::<QUERY_SERVICE_CONFIGW>()
                    && addr < end
                    && deps.is_aligned(),
                "服务依赖指针越界"
            );
            // SAFETY: 上面已验证地址和对齐；按剩余字节数限制 MULTI_SZ，不读缓冲区外的数据。
            dependencies(unsafe { std::slice::from_raw_parts(deps, (end - addr) / 2) })?
        };
        let mut flag = SERVICE_DELAYED_AUTO_START_INFO::default();
        // SAFETY: 查询的是与输出结构体对应的配置项，已提供完整的可写缓冲区。
        if unsafe {
            QueryServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                ptr::from_mut(&mut flag).cast(),
                size_of_val(&flag) as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("读取服务延迟启动标志失败");
        }
        let config = Config {
            start,
            delayed: flag.fDelayedAutostart != 0,
            dependencies,
        };
        config.validate()?;
        Ok(config)
    }

    fn pid(&self) -> Result<Option<u32>> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: SC_STATUS_PROCESS_INFO 输出到同类型的结构体，未保存任何外部指针。
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                ptr::from_mut(&mut status).cast(),
                size_of_val(&status) as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("读取服务进程状态失败");
        }
        match status.dwCurrentState {
            SERVICE_RUNNING if status.dwProcessId != 0 => Ok(Some(status.dwProcessId)),
            SERVICE_STOPPED => Ok(None),
            _ => bail!("服务正处于过渡或暂停状态，请稍后重试"),
        }
    }
}

pub(crate) fn exists(name: &str) -> Result<bool> {
    Ok(Handle::open_with(name, SERVICE_QUERY_STATUS)?.is_some())
}

/// 卸载阶段尽力等待停止。SCM 对仍在使用的服务先标记删除，最后一个句柄关闭后生效。
pub(crate) fn remove(name: &str) -> Result<bool> {
    fn pending(e: &anyhow::Error) -> bool {
        e.downcast_ref::<io::Error>()
            .and_then(io::Error::raw_os_error)
            == Some(ERROR_SERVICE_MARKED_FOR_DELETE as i32)
    }
    let handle = match Handle::open_with(name, DELETE) {
        Ok(Some(handle)) => handle,
        Ok(None) => return Ok(false),
        Err(e) if pending(&e) => return Ok(true),
        Err(e) => return Err(e),
    };
    if let Ok(Some(control)) = Handle::open_with(name, SERVICE_STOP | SERVICE_QUERY_STATUS) {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: 两次 SCM 调用都持有控制句柄及对应的可写状态缓冲区。
        unsafe {
            if ControlService(control.0, SERVICE_CONTROL_STOP, &mut status) != 0 {
                let until = Instant::now() + Duration::from_secs(3);
                while Instant::now() < until
                    && QueryServiceStatus(control.0, &mut status) != 0
                    && status.dwCurrentState != SERVICE_STOPPED
                {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    // SAFETY: 此句柄专用于请求删除，持有 DELETE 访问权。
    if unsafe { DeleteService(handle.0) } == 0 {
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_SERVICE_MARKED_FOR_DELETE) => return Ok(true),
            Some(ERROR_SERVICE_DOES_NOT_EXIST) => return Ok(false),
            _ => return Err(error).context("删除 Windows 服务失败"),
        }
    }
    Ok(true)
}

pub(crate) fn query(name: &str) -> Result<Option<Snapshot>> {
    Handle::open_with(name, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS)?
        .map(|handle| {
            Ok(Snapshot {
                config: handle.config()?,
                pid: handle.pid()?,
            })
        })
        .transpose()
}

pub(crate) fn stop(name: &str, expected_pid: u32) -> Result<()> {
    let handle = Handle::open(name)?.context("要停止的服务不存在")?;
    ensure!(handle.pid()? == Some(expected_pid), "服务进程已变化");
    handle.stop()
}

pub(crate) fn start(name: &str) -> Result<()> {
    Handle::open(name)?.context("要恢复的服务不存在")?.start()
}

pub(crate) fn write_step(name: &str, before: &Config, after: &Config) -> Result<()> {
    after.validate()?;
    ensure!(
        before.steps_to(after).len() == 1,
        "每步只允许修改一类服务配置"
    );
    let handle = Handle::open_with(name, SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG)?
        .context("要修改的服务已不存在")?;
    ensure!(handle.config()? == *before, "服务配置在操作期间发生变化");
    let ok = if before.delayed != after.delayed {
        let flag = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: after.delayed.into(),
        };
        // SAFETY: 只提交与指定配置项对应的延迟启动标志。
        unsafe {
            ChangeServiceConfig2W(
                handle.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                ptr::from_ref(&flag).cast(),
            )
        }
    } else {
        let start = match after.start {
            Start::Auto => SERVICE_AUTO_START,
            Start::Manual => SERVICE_DEMAND_START,
            Start::Disabled => SERVICE_DISABLED,
        };
        let deps = multi_sz(&after.dependencies);
        let dependencies = if before.dependencies == after.dependencies {
            ptr::null()
        } else {
            deps.as_ptr()
        };
        // SAFETY: 依赖列表是双 NUL 结尾，未修改的参数均传 NO_CHANGE 或空指针。
        unsafe {
            ChangeServiceConfigW(
                handle.0,
                SERVICE_NO_CHANGE,
                start,
                SERVICE_NO_CHANGE,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                dependencies,
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error()).context("写入服务配置失败");
    }
    ensure!(handle.config()? == *after, "写入后的服务配置与预期不一致");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dependency_buffers_support_empty_lists_groups_and_non_ascii_names() {
        assert_eq!(multi_sz(&[]), [0, 0]);
        let names = vec!["RpcSs".into(), "+网络 服务".into()];
        assert_eq!(dependencies(&multi_sz(&names)).unwrap(), names);
        assert!(dependencies(&[65, 66]).is_err());
        assert!(dependencies(&[65, 0]).is_err());
        assert!(dependencies(&[0xd800, 0, 0]).is_err());
    }
}
