#[cfg(windows)]
use crate::infra::network::{self, Route, WifiAddress};
use crate::install;
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

// ── Wi-Fi 本地子网路由（原 audio_wifi_route）─────────────────────

const WIFI_ROUTE_STATE_FILE: &str = ".mipcm_audio_wifi_route";
#[cfg(windows)]
const WIFI_ROUTE_METRIC: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
struct WifiSubnet {
    interface_index: u32,
    prefix: String,
}

type RouteState = WifiSubnet;

/// 应用由本工具管理的 Wi-Fi 本地子网路由。
///
/// 返回值含义：
/// - `Some(true)`：本次新建路由；
/// - `Some(false)`：此前已有相同路由；
/// - `None`：当前没有可用于媒体会话的 Wi-Fi IPv4 接口，因此未更改网络配置。
pub fn apply_wifi_route(version_dir: &Path) -> Result<Option<bool>> {
    let Some(subnet) = discover_wifi_subnet()? else {
        return Ok(None);
    };
    update_route(
        &wifi_route_state_path(version_dir),
        &subnet,
        add_route,
        remove_route,
    )
    .map(Some)
}

/// 在替换旧路由之前先确认新路由可用。状态无法保存时撤回本次新建路由。
fn update_route(
    state_path: &Path,
    subnet: &WifiSubnet,
    add: impl Fn(&WifiSubnet) -> Result<bool>,
    remove: impl Fn(&RouteState) -> Result<()>,
) -> Result<bool> {
    let previous = read_wifi_route_state(state_path)?;
    let created = add(subnet)?;
    if previous.as_ref() == Some(subnet) {
        return Ok(created);
    }

    let mut removed = false;
    let result = (|| {
        if let Some(old) = &previous {
            remove(old)?;
            removed = true;
        }
        if created {
            write_wifi_route_state(state_path, subnet)?;
        } else {
            // 已存在的路由不归本工具所有。
            remove_state_file(state_path)?;
        }
        Ok(created)
    })();

    result.map_err(|mut error: anyhow::Error| {
        if removed
            && let Some(old) = &previous
            && let Err(e) = add(old)
        {
            error = error.context(format!("恢复原路由 {} 失败：{e:#}", old.prefix));
        }
        if created && let Err(e) = remove(subnet) {
            error = error.context(format!("撤销新路由 {} 失败：{e:#}", subnet.prefix));
        }
        error
    })
}

/// 仅删除本工具此前创建并记录的路由，不会触碰用户已有路由。
pub fn revert_wifi_route(version_dir: &Path) -> Result<bool> {
    let path = wifi_route_state_path(version_dir);
    let Some(state) = read_wifi_route_state(&path)? else {
        return Ok(false);
    };
    remove_route(&state)?;
    remove_state_file(&path)?;
    Ok(true)
}

/// 返回 Wi-Fi 路由状态的展示文本。
pub fn wifi_route_state(version_dir: &Path) -> String {
    match read_wifi_route_state(&wifi_route_state_path(version_dir)) {
        Ok(Some(route)) => format!(
            "已固定 Wi-Fi 本地路由（{}，接口 {}）",
            route.prefix, route.interface_index
        ),
        Ok(None) => "未配置".to_string(),
        Err(error) => format!("状态不可读（{error}）"),
    }
}

#[cfg(windows)]
fn discover_wifi_subnet() -> Result<Option<WifiSubnet>> {
    select_wifi_subnet(network::wifi_addresses().context("查询 Wi-Fi IPv4 接口失败")?)
}

#[cfg(windows)]
fn select_wifi_subnet(addresses: Vec<WifiAddress>) -> Result<Option<WifiSubnet>> {
    addresses
        .into_iter()
        .filter(|ip| {
            ip.index != 0
                && (1..32).contains(&ip.prefix)
                && !ip.address.is_loopback()
                && !ip.address.is_link_local()
                && !ip.address.is_unspecified()
                && !ip.address.is_multicast()
        })
        .min_by_key(|ip| (ip.metric, ip.index))
        .map(|ip| {
            Ok(WifiSubnet {
                interface_index: ip.index,
                prefix: ipv4_prefix(ip.address, ip.prefix)?,
            })
        })
        .transpose()
}

#[cfg(windows)]
impl WifiSubnet {
    fn route(&self) -> Route<'_> {
        Route {
            index: self.interface_index,
            prefix: &self.prefix,
            metric: WIFI_ROUTE_METRIC,
        }
    }
}

fn add_route(route: &WifiSubnet) -> Result<bool> {
    #[cfg(windows)]
    return route
        .route()
        .add()
        .with_context(|| format!("添加 Wi-Fi 本地路由 {} 失败", route.prefix));
    #[cfg(not(windows))]
    bail!("仅支持 Windows 路由：{}", route.prefix)
}

fn remove_route(route: &RouteState) -> Result<()> {
    #[cfg(windows)]
    return route
        .route()
        .remove()
        .with_context(|| format!("删除 Wi-Fi 本地路由 {} 失败", route.prefix));
    #[cfg(not(windows))]
    bail!("仅支持 Windows 路由：{}", route.prefix)
}

#[cfg(not(windows))]
fn discover_wifi_subnet() -> Result<Option<WifiSubnet>> {
    bail!("仅支持 Windows 路由")
}

fn wifi_route_state_path(version_dir: &Path) -> PathBuf {
    version_dir.join(WIFI_ROUTE_STATE_FILE)
}

fn write_wifi_route_state(path: &Path, state: &RouteState) -> Result<()> {
    let data = format!(
        "version=1\ninterface_index={}\nprefix={}\n",
        state.interface_index, state.prefix
    );
    install::write_file_atomic(path, data.as_bytes())
}

fn read_wifi_route_state(path: &Path) -> Result<Option<RouteState>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("读取路由状态文件失败 {}", path.display()))?;
    let mut interface_index = None;
    let mut prefix = None;
    for line in content.lines() {
        if let Some(value) = line.strip_prefix("interface_index=") {
            interface_index = Some(value.parse::<u32>().context("路由状态中的接口索引无效")?);
        } else if let Some(value) = line.strip_prefix("prefix=") {
            prefix = Some(validate_prefix(value)?.to_string());
        }
    }
    match (interface_index, prefix) {
        (Some(interface_index), Some(prefix)) if interface_index > 0 => Ok(Some(RouteState {
            interface_index,
            prefix,
        })),
        _ => bail!("路由状态文件格式无效 {}", path.display()),
    }
}

fn remove_state_file(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)
            .with_context(|| format!("删除路由状态文件失败 {}", path.display()))?;
    }
    Ok(())
}

fn ipv4_prefix(address: Ipv4Addr, prefix_length: u8) -> Result<String> {
    if prefix_length == 0 || prefix_length >= 32 {
        bail!("Wi-Fi IPv4 前缀长度必须在 1 到 31 之间");
    }
    let mask = u32::MAX << (32 - prefix_length);
    let network = u32::from(address) & mask;
    Ok(format!("{}/{}", Ipv4Addr::from(network), prefix_length))
}

fn validate_prefix(value: &str) -> Result<&str> {
    let (address, prefix_length) = value
        .split_once('/')
        .ok_or_else(|| anyhow!("IPv4 路由前缀无效"))?;
    let address = address.parse::<Ipv4Addr>().context("IPv4 路由地址无效")?;
    let prefix_length = prefix_length
        .parse::<u8>()
        .context("IPv4 路由前缀长度无效")?;
    let normalized = ipv4_prefix(address, prefix_length)?;
    if normalized != value {
        bail!("IPv4 路由前缀必须是网络地址");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwritable_state_undoes_new_route() {
        let root = tempfile::tempdir().unwrap();
        let subnet = WifiSubnet {
            interface_index: 2,
            prefix: "192.168.1.0/24".into(),
        };
        let removed = std::cell::Cell::new(false);
        let path = root.path().join("missing").join("route");
        assert!(
            update_route(
                &path,
                &subnet,
                |_| Ok(true),
                |route| {
                    assert_eq!(route, &subnet);
                    removed.set(true);
                    Ok(())
                }
            )
            .is_err()
        );
        assert!(removed.get());
    }

    #[test]
    fn existing_user_route_is_never_adopted() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        let subnet = WifiSubnet {
            interface_index: 2,
            prefix: "192.168.1.0/24".into(),
        };
        assert!(!update_route(&path, &subnet, |_| Ok(false), |_| panic!()).unwrap());
        assert!(!path.exists());
    }

    #[test]
    fn creates_local_wifi_prefix_without_changing_default_route() {
        assert_eq!(
            ipv4_prefix("192.168.50.123".parse().unwrap(), 24).unwrap(),
            "192.168.50.0/24"
        );
        assert_eq!(
            ipv4_prefix("10.33.42.7".parse().unwrap(), 16).unwrap(),
            "10.33.0.0/16"
        );
    }

    #[cfg(windows)]
    #[test]
    fn selects_the_best_usable_wifi_address_by_metric_then_index() {
        let ip = |index, metric, address: &str, prefix| WifiAddress {
            index,
            metric,
            address: address.parse().unwrap(),
            prefix,
        };
        assert_eq!(
            select_wifi_subnet(vec![
                ip(1, 1, "169.254.0.10", 16),
                ip(2, 1, "127.0.0.1", 8),
                ip(3, 1, "10.0.0.3", 0),
                ip(4, 1, "10.0.0.4", 32),
            ])
            .unwrap(),
            None
        );
        assert_eq!(
            select_wifi_subnet(vec![
                ip(1, 50, "10.0.0.2", 24),
                ip(22, 5, "10.0.1.1", 16),
                ip(13, 5, "192.168.50.123", 24),
            ])
            .unwrap(),
            Some(WifiSubnet {
                interface_index: 13,
                prefix: "192.168.50.0/24".into()
            })
        );
    }

    #[test]
    fn rejects_non_network_or_default_prefixes() {
        assert!(validate_prefix("192.168.50.123/24").is_err());
        assert!(ipv4_prefix("192.168.50.123".parse().unwrap(), 0).is_err());
        assert!(ipv4_prefix("192.168.50.123".parse().unwrap(), 32).is_err());
    }
}
