//! Explorer 仅负责获取当前选择，把数据交给普通用户权限的短生命周期进程。
use crate::selection::Selection;
use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL,
            E_POINTER, HMODULE, S_FALSE, S_OK,
        },
        Globalization::GetUserDefaultUILanguage,
        System::{
            Com::{CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl},
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                GetModuleHandleExW,
            },
            SystemServices::SFGAO_FILESYSTEM,
        },
        UI::Shell::{
            ECS_ENABLED, ECS_HIDDEN, IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl,
            IShellItemArray, SHStrDupW, SIATTRIBFLAGS_AND, SIGDN_FILESYSPATH,
        },
    },
    core::{
        BOOL, GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement, w,
    },
};

const CLSID: GUID = GUID::from_u128(0x0a4d891b_df01_4a96_9a3c_652afbb97a54);
static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);

struct Live;
impl Live {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::Release);
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::Acquire) == 0 && LOCKS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM 的输出槽由调用方提供，先置空，失败时不返回悬空对象。
    unsafe { out.write(std::ptr::null_mut()) };
    if class.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM 在本次调用期间持有 CLSID 和 IID。
    if unsafe { *class } != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory { _live: Live::new() }.into();
    unsafe { factory.query(iid, out) }
}

#[implement(IClassFactory)]
struct Factory {
    _live: Live,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: COM 为当前调用提供可写的接口槽。query 成功时为调用方增加引用。
        unsafe { out.write(std::ptr::null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = SendCommand { _live: Live::new() }.into();
        unsafe { command.query(iid, out).ok() }
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            LOCKS.fetch_add(1, Ordering::Relaxed);
        } else {
            LOCKS
                .try_update(Ordering::Release, Ordering::Relaxed, |n| n.checked_sub(1))
                .map_err(|_| E_FAIL)?;
        }
        Ok(())
    }
}

/// COM 代理进程自己的工作目录、主程序路径均不是扩展安装目录。
fn sibling(name: &str) -> Result<PathBuf> {
    let mut module = HMODULE::default();
    let mut path = vec![0u16; 32768];
    // SAFETY: FROM_ADDRESS 使用当前 DLL 内的函数地址，借用的句柄只在调用期间使用。
    let length = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(DllGetClassObject as *const () as *const u16),
            &mut module,
        )?;
        GetModuleFileNameW(Some(module), &mut path) as usize
    };
    if length == 0 || length >= path.len() {
        return Err(E_FAIL.into());
    }
    let dll = PathBuf::from(OsString::from_wide(&path[..length]));
    Ok(dll.with_file_name(name))
}

fn selection(items: &IShellItemArray) -> Result<Selection> {
    let mut paths = Vec::new();
    // SAFETY: 每个 Shell 分配的路径都复制到 Rust 容器并用 CoTaskMemFree 归还。
    for index in 0..unsafe { items.GetCount()? } {
        let path = unsafe { items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH)? };
        if path.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            paths.push(OsString::from_wide(path.as_wide()));
            CoTaskMemFree(Some(path.as_ptr().cast()));
        }
    }
    Selection::from_paths(paths).map_err(|_| E_INVALIDARG.into())
}

#[implement(IExplorerCommand)]
struct SendCommand {
    _live: Live,
}

impl IExplorerCommand_Impl for SendCommand_Impl {
    fn GetTitle(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        // SAFETY: SHStrDupW 分配的字符串由 Explorer 释放。
        unsafe {
            if GetUserDefaultUILanguage() & 0x3ff == 4 {
                SHStrDupW(w!("使用小米互传发送"))
            } else {
                SHStrDupW(w!("Send with Xiaomi Share"))
            }
        }
    }

    fn GetIcon(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        let icon = sibling("MiDrop.ico")?;
        unsafe { SHStrDupW(&HSTRING::from(icon.as_os_str())) }
    }

    fn GetToolTip(&self, _: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID)
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _: BOOL) -> Result<u32> {
        // 菜单构建期间不启动客户端、不读取注册表或文件内容。
        let valid = items.as_ref().is_some_and(|items| unsafe {
            items.GetCount().is_ok_and(|n| n > 0)
                && items
                    .GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FILESYSTEM)
                    .is_ok_and(|a| a.contains(SFGAO_FILESYSTEM))
        });
        Ok(if valid { ECS_ENABLED } else { ECS_HIDDEN }.0 as u32)
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _: Ref<IBindCtx>) -> Result<()> {
        let files = selection(items.ok()?)?;
        let helper = sibling("MiDropShare.exe")?;
        let mut child = Command::new(helper)
            .arg("--selection")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| E_FAIL)?;
        // Windows 关闭进程句柄即可。不要阻塞资源管理器等待用户完成传输。
        files
            .write_to(child.stdin.take().ok_or(E_FAIL)?)
            .map_err(|_| E_FAIL.into())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(0)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        IShellItem, SHCreateItemFromParsingName, SHCreateShellItemArrayFromShellItem,
    };

    #[test]
    fn com_factory_owns_references_and_accepts_real_shell_items() -> anyhow::Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            assert_eq!(DllCanUnloadNow(), S_OK);
            let mut ptr = std::ptr::null_mut();
            assert_eq!(
                DllGetClassObject(&GUID::zeroed(), &IClassFactory::IID, &mut ptr),
                CLASS_E_CLASSNOTAVAILABLE
            );
            assert!(ptr.is_null());
            DllGetClassObject(&CLSID, &IClassFactory::IID, &mut ptr).ok()?;
            let factory = IClassFactory::from_raw(ptr);
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            factory.LockServer(true)?;
            factory.LockServer(false)?;
            let command: IExplorerCommand = factory.CreateInstance(None)?;
            drop(factory);
            assert_eq!(DllCanUnloadNow(), S_FALSE);
            assert_eq!(command.GetCanonicalName()?, CLSID);
            assert_eq!(command.GetState(None, false)?, ECS_HIDDEN.0 as u32);
            let dir = tempfile::tempdir()?;
            let file = dir.path().join("中文 & (test).txt");
            std::fs::write(&file, [])?;
            for path in [dir.path(), file.as_path()] {
                let item: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
                let array: IShellItemArray = SHCreateShellItemArrayFromShellItem(&item)?;
                assert_eq!(command.GetState(&array, false)?, ECS_ENABLED.0 as u32);
                // Windows Shell 会把临时目录的 8.3 短名（如 RUNNER~1）展开为长名。
                let selected = selection(&array)?;
                let mut items = selected.paths();
                assert_eq!(items.next().unwrap().canonicalize()?, path.canonicalize()?);
                assert!(items.next().is_none());
                for value in [command.GetTitle(&array)?, command.GetIcon(&array)?] {
                    assert!(!value.as_wide().is_empty());
                    CoTaskMemFree(Some(value.as_ptr().cast()));
                }
            }
            drop(command);
            assert_eq!(DllCanUnloadNow(), S_OK);
            CoUninitialize();
        }
        Ok(())
    }
}
