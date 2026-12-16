//! 在每次发送时重新定位客户端，版本更新后不依赖旧路径。
use crate::{infra::registry, install};
use std::path::{Path, PathBuf};

const SHELL_CLASS: &str =
    r"Software\Classes\CLSID\{504d69c0-cb52-48df-b5b5-7161829fabc8}\InprocServer32";
const LEGACY_CLASS: &str =
    r"Software\Classes\CLSID\{1bca9901-05c3-4d01-8ad4-78da2eac9b3f}\InprocServer32";
const FILE_MENU: &str = r"Software\Classes\*\shell\MiDropExtMenu";
const FOLDER_MENU: &str = r"Software\Classes\Directory\shell\MiDropExtMenu";

/// 只把安装目录中已知的可执行文件视为接收者。窗口类名本身不足以确认身份。
#[derive(Debug)]
pub struct Client {
    pub launcher: PathBuf,
    pub receivers: Vec<PathBuf>,
    pub native_menu: bool,
}

impl Client {
    /// 小米在文件和文件夹上注册的原生 Explorer 命令。与本项目的 CLSID 相互独立。
    pub const COMMAND: &'static str = "{504d69c0-cb52-48df-b5b5-7161829fabc8}";
}

fn registered_handler(component: &Path) -> bool {
    let handler = component.join("MiDropShellExt.dll");
    if !handler.is_file() || !matches!(registry::try_get_hkcu_string(SHELL_CLASS, ""), Ok(None)) {
        return false;
    }
    let Some(path) = registry::machine_string(SHELL_CLASS, "").ok().flatten() else {
        return false;
    };
    let Some(expected) = handler.to_str() else {
        return false;
    };
    path.trim_matches('"').eq_ignore_ascii_case(expected)
        && [FILE_MENU, FOLDER_MENU].into_iter().all(|key| {
            registry::machine_string(key, "ExplorerCommandHandler")
                .ok()
                .flatten()
                .is_some_and(|id| id.eq_ignore_ascii_case(Client::COMMAND))
        })
}

fn from_version(version: &Path, manager: bool) -> Option<Client> {
    let names: &[&str] = if manager {
        &["XiaomiPCManager.exe"]
    } else {
        &["HyperConnect.exe", "MiPcContinuity.exe"]
    };
    from_layout(version, &install::component_dir(version), names)
}

fn from_layout(version: &Path, component: &Path, names: &[&str]) -> Option<Client> {
    let launcher = names
        .iter()
        .map(|name| version.join(name))
        .find(|exe| exe.is_file())?;
    let mut receivers = vec![launcher.clone()];
    let host = component.join("MiSmartShareHost.exe");
    if host.is_file() {
        receivers.push(host);
    }
    Some(Client {
        launcher,
        receivers,
        native_menu: registered_handler(component),
    })
}

/// 只从 COM 路径推导客户端目录，不执行注册表命令或加载该路径指向的 DLL。
fn registered_path(value: &str) -> Option<&Path> {
    let dll = Path::new(value.trim().trim_matches('"'));
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        // 注册项只用于定位本地安装，不探测网络共享或设备路径。
        if !matches!(dll.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return None;
        }
    }
    (dll.is_absolute() && dll.extension()?.eq_ignore_ascii_case("dll")).then_some(dll)
}

fn from_component(dir: &Path) -> Option<Client> {
    let named = |path: &Path, name: &str| {
        path.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
    };
    if let Some(native) = dir.ancestors().find(|p| named(p, "native-interconnect")) {
        // 不同版本在 native-interconnect 下的层级不同，原生组件与启动器不在一处。
        return native
            .ancestors()
            .take_while(|p| p.parent().is_some())
            .find_map(|root| from_layout(root, dir, &["HyperConnect.exe"]));
    }
    let root = if named(dir, install::MISMART_SHARE_REL) {
        dir.parent()?
    } else {
        dir
    };
    from_layout(
        root,
        dir,
        &[
            "HyperConnect.exe",
            "XiaomiPCManager.exe",
            "MiPcContinuity.exe",
        ],
    )
}

fn resolve_client(defaults: impl FnOnce() -> Option<Client>) -> Option<Client> {
    use registry::{Hive, Value};
    // 旧版读取合并的 ClassesRoot。优先完整的本机安装，用户注册只提供路径线索。
    let mut fallback = None;
    for hive in [Hive::Machine, Hive::CurrentUser] {
        for key in [SHELL_CLASS, LEGACY_CLASS] {
            let entry = Value {
                hive,
                key,
                name: "",
            };
            let Ok(Some(value)) = entry.read() else {
                continue;
            };
            let Some(dll) = registered_path(&value) else {
                continue;
            };
            let Some(mut client) = dll.parent().and_then(from_component) else {
                continue;
            };
            if dll.is_file() {
                client.native_menu &= hive == Hive::Machine;
                return Some(client);
            }
            // 原生菜单文件被移除时，已确认的启动器仍可走旧协议。先找其他有效安装。
            client.native_menu = false;
            fallback.get_or_insert(client);
        }
    }
    defaults().or(fallback)
}

pub fn detect_client() -> Option<Client> {
    resolve_client(default_client)
}

fn default_client() -> Option<Client> {
    let manager = install::find_install_root();
    let standalone = install::find_pc_continuity_root();
    [(manager, true), (standalone, false)]
        .into_iter()
        .find_map(|(root, manager)| {
            let root = root?;
            let version = if manager {
                install::manager_version_dir(&root)
            } else {
                install::latest_version_dir(&root)
            };
            version
                .ok()
                .and_then(|dir| from_version(&dir, manager))
                .or_else(|| from_version(&root, manager))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn registered_client() -> Option<Client> {
        resolve_client(|| None)
    }

    fn machine(key: &'static str, name: &'static str, value: &str) {
        use registry::{Batch, Hive, Value};
        let mut batch = Batch::default();
        let field = Value {
            hive: Hive::Machine,
            key,
            name,
        };
        batch.stage(field, field.read().unwrap(), Some(value.into()));
        batch.commit_with(|| Ok(())).unwrap();
    }

    #[test]
    fn registered_v4_v5_v6_and_hyperconnect_resolve_custom_locations() {
        let temp = tempfile::tempdir().unwrap();
        for (key, folder, nested, name) in [
            (LEGACY_CLASS, "4.2", "", "XiaomiPCManager.exe"),
            (SHELL_CLASS, "5.8.0.95", "", "XiaomiPCManager.exe"),
            (
                SHELL_CLASS,
                "6.0.2.47",
                "MiSmartShare",
                "XiaomiPCManager.exe",
            ),
            (
                SHELL_CLASS,
                "2.0.1",
                install::HYPERCONNECT_NATIVE_REL,
                "HyperConnect.exe",
            ),
            (SHELL_CLASS, "1.5.3", "", "MiPcContinuity.exe"),
        ] {
            let dir = temp.path().join("自定义 安装").join(folder);
            let component = dir.join(nested);
            fs::create_dir_all(&component).unwrap();
            let path = component.join("MiDropShellExt.dll");
            let launcher = dir.join(name);
            fs::write(&path, []).unwrap();
            fs::write(&launcher, []).unwrap();
            machine(key, "", &format!("\"{}\"", path.display()));
            assert_eq!(registered_client().unwrap().launcher, launcher);
            assert!(!registered_client().unwrap().native_menu);
        }
        machine(FILE_MENU, "ExplorerCommandHandler", Client::COMMAND);
        machine(FOLDER_MENU, "ExplorerCommandHandler", Client::COMMAND);
        assert!(registered_client().unwrap().native_menu);
        registry::set_hkcu_string(SHELL_CLASS, "", "other.dll").unwrap();
        assert!(!registered_client().unwrap().native_menu);
        machine(SHELL_CLASS, "", "stale.dll");
        assert!(
            registered_client()
                .unwrap()
                .launcher
                .ends_with("4.2/XiaomiPCManager.exe")
        );
    }

    #[test]
    fn legacy_menu_path_is_a_last_resort_when_only_the_client_still_exists() {
        let temp = tempfile::tempdir().unwrap();
        let version = temp.path().join("管家 4.0");
        fs::create_dir(&version).unwrap();
        let dll = version.join("MiDropShellExt.dll");
        let launcher = version.join("XiaomiPCManager.exe");
        machine(LEGACY_CLASS, "", dll.to_str().unwrap());
        assert!(registered_client().is_none());
        fs::write(&launcher, []).unwrap();
        let client = registered_client().unwrap();
        assert_eq!(client.launcher, launcher);
        assert!(!client.native_menu);

        let regular = temp.path().join("HyperConnect.exe");
        fs::write(&regular, []).unwrap();
        assert_eq!(
            resolve_client(|| from_version(temp.path(), false))
                .unwrap()
                .launcher,
            regular
        );
        fs::remove_file(&regular).unwrap();

        // 本机旧项已缺少 DLL 时，不能遮住当前用户仍有效的独立客户端。
        let other = temp.path().join("MiPcContinuity.exe");
        let other_dll = temp.path().join("MiDropShellExt.dll");
        fs::write(&other, []).unwrap();
        fs::write(&other_dll, []).unwrap();
        registry::set_hkcu_string(SHELL_CLASS, "", other_dll.to_str().unwrap()).unwrap();
        assert_eq!(registered_client().unwrap().launcher, other);
    }

    #[test]
    fn current_user_legacy_registration_can_locate_a_custom_client_but_not_a_native_command() {
        let temp = tempfile::tempdir().unwrap();
        let version = temp.path().join("小米互联 旧版本");
        fs::create_dir_all(&version).unwrap();
        let dll = version.join("MiDropShellExt.dll");
        let launcher = version.join("MiPcContinuity.exe");
        fs::write(&dll, []).unwrap();
        fs::write(&launcher, []).unwrap();
        machine(LEGACY_CLASS, "", "stale.dll");
        registry::set_hkcu_string(LEGACY_CLASS, "", dll.to_str().unwrap()).unwrap();
        let client = registered_client().unwrap();
        assert_eq!(client.launcher, launcher);
        assert!(!client.native_menu);
    }

    #[test]
    fn hyperconnect_resolves_a_nested_native_component_without_a_fixed_depth() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("HyperConnect").join("2.1.3");
        let native = dir.join("resources").join("Native-Interconnect");
        let component = native.join("x64").join("shell");
        fs::create_dir_all(&component).unwrap();
        let dll = component.join("MiDropShellExt.dll");
        let launcher = dir.join("HyperConnect.exe");
        let host = component.join("MiSmartShareHost.exe");
        fs::write(&dll, []).unwrap();
        fs::write(&launcher, []).unwrap();
        fs::write(&host, []).unwrap();
        machine(SHELL_CLASS, "", dll.to_str().unwrap());
        let client = registered_client().unwrap();
        assert_eq!(client.launcher, launcher);
        assert_eq!(client.receivers, [launcher, host]);
        assert!(!client.native_menu);
    }

    #[test]
    fn host_lives_inside_the_v6_component_but_launcher_is_in_version_root() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join("6.0.2.47");
        let component = version.join("MiSmartShare");
        fs::create_dir_all(&component).unwrap();
        let host = component.join("MiSmartShareHost.exe");
        fs::write(&host, []).unwrap();
        assert!(from_version(&version, true).is_none());
        let exe = version.join("XiaomiPCManager.exe");
        fs::write(&exe, []).unwrap();
        let client = from_version(&version, true).unwrap();
        assert_eq!(client.launcher, exe);
        assert_eq!(client.receivers, [exe, host]);
        assert!(!client.native_menu);
    }

    #[test]
    fn standalone_clients_do_not_require_the_manager_or_extension_dll() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["MiPcContinuity.exe", "HyperConnect.exe"] {
            let path = dir.path().join(name);
            fs::write(&path, []).unwrap();
            assert_eq!(from_version(dir.path(), false).unwrap().launcher, path);
            assert!(from_version(dir.path(), true).is_none());
        }
    }
}
