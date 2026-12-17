//! 动态加载本次编译的 DLL，在临时目录中用测试进程接收选择，无需注册系统菜单。
#![windows_subsystem = "windows"]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use mipcm_midrop::selection::Selection;
    use mipcmanager_patch::infra::bytes::find_bytes;
    use std::{
        ffi::c_void,
        fs,
        os::windows::ffi::OsStringExt,
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::FreeLibrary,
            System::{
                Com::{
                    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                    IClassFactory,
                },
                LibraryLoader::{
                    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
                    LoadLibraryExW,
                },
            },
            UI::Shell::IExplorerCommand,
        },
        core::{GUID, HRESULT, HSTRING, Interface, s},
    };

    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("找不到测试目录")?;
    let samples = |root: &std::path::Path| {
        let folder = root.join("文件夹📁");
        let name = "小米分享 & (1).txt";
        [folder.join(name), root.join(name), folder]
    };
    if std::env::args_os().nth(1).as_deref() == Some("--selection".as_ref()) {
        let selected = Selection::read_from(std::io::stdin().lock())?;
        ensure!(selected.paths().collect::<Vec<_>>() == samples(dir));
        fs::write(dir.join("received"), b"ok")?;
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let dll = temp.path().join("mipcm_midrop.dll");
    fs::copy(dir.join("mipcm_midrop.dll"), &dll)?;
    fs::write(
        temp.path().join("MiDrop.ico"),
        include_bytes!("../../assets/MiDrop.ico"),
    )?;
    fs::copy(&exe, temp.path().join("MiDropShare.exe"))?;
    let paths = samples(temp.path());
    fs::create_dir(&paths[2])?;
    fs::write(&paths[0], b"second")?;
    fs::write(&paths[1], b"first")?;
    let selection = Selection::from_paths(paths)?;
    let id = GUID::try_from(
        include_str!("../AppxManifest.xml")
            .split_once("<com:Class Id=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap(),
    )?;
    type Factory = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
    type CanUnload = unsafe extern "system" fn() -> HRESULT;
    // SAFETY: 只加载本测试构建的本地 DLL。所有 COM 对象都在 FreeLibrary 前释放。
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let module = LoadLibraryExW(
            &HSTRING::from(dll.as_os_str()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        let factory: Factory = std::mem::transmute(
            GetProcAddress(module, s!("DllGetClassObject")).context("缺少类工厂")?,
        );
        let unload: CanUnload = std::mem::transmute(
            GetProcAddress(module, s!("DllCanUnloadNow")).context("缺少卸载入口")?,
        );
        {
            let mut ptr = std::ptr::null_mut();
            factory(&id, &IClassFactory::IID, &mut ptr).ok()?;
            let class = IClassFactory::from_raw(ptr);
            let command: IExplorerCommand = class.CreateInstance(None)?;
            let array = selection.shell_items()?;
            ensure!(array.GetCount()? == 3);
            ensure!(command.GetCanonicalName()? == id);
            ensure!(command.GetState(&array, false)? == 0);
            let value = command.GetIcon(&array)?;
            ensure!(!value.is_null());
            let location = std::ffi::OsString::from_wide(value.as_wide());
            CoTaskMemFree(Some(value.as_ptr().cast()));
            ensure!(std::path::Path::new(&location) == temp.path().join("MiDrop.ico"));
            ensure!(
                find_bytes(
                    &fs::read(location)?,
                    include_bytes!("../../assets/MiDrop.png")
                )
                .is_some(),
                "系统分享图标应直接取自右键菜单的互传 ICO"
            );
            command.Invoke(&array, None)?;
        }
        ensure!(unload().0 == 0);
        FreeLibrary(module)?;
        CoUninitialize();
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    while fs::read(temp.path().join("received")).ok().as_deref() != Some(b"ok") {
        ensure!(Instant::now() < deadline, "未收到通过管道传递的选择");
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("Explorer COM → 子进程 → 跨目录同名文件和文件夹多选管道通过");
    Ok(())
}
