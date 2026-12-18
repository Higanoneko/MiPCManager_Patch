//! 通过 Windows 自带的 StandardCimv2 网络提供程序操作 IPv4 配置。
//! IP Helper 的运行时路由不等于持久路由。只有持久存储中精确匹配的条目可以还原。
use super::com::with_mta;
use anyhow::{Context, Result, ensure};
use std::net::Ipv4Addr;
use windows::{
    Win32::System::{Com::*, Variant::VARIANT, Wmi::*},
    core::{BSTR, PCWSTR, w},
};
use windows_sys::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};

struct Network(IWbemServices);

impl Network {
    fn connect() -> Result<Self> {
        // SAFETY: 在独立的 MTA 中访问本机，不设置远程主机、用户名或密码。
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let empty = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\StandardCimv2"),
                    &empty,
                    &empty,
                    &empty,
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &empty,
                    None,
                )
                .context("无法连接 Windows 网络管理服务")?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Self(services))
        }
    }

    fn query(&self, query: &str, context: Option<&IWbemContext>) -> Result<Vec<Row>> {
        // SAFETY: 同步枚举单个对象，返回计数与 HRESULT 同时检查，超时不能当作空表。
        unsafe {
            let rows = self.0.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_ENSURE_LOCATABLE,
                context,
            )?;
            let mut result = Vec::new();
            loop {
                let mut slot = [None];
                let mut count = 0;
                let status = rows.Next(15_000, &mut slot, &mut count);
                status.ok()?;
                ensure!(status.0 != WBEM_S_TIMEDOUT.0, "读取 Windows 网络配置超时");
                if count == 0 {
                    ensure!(status.0 == WBEM_S_FALSE.0, "未能确认网络配置查询结果");
                    break;
                }
                result.push(Row(slot[0].take().context("网络提供程序返回空记录")?));
            }
            Ok(result)
        }
    }

    fn addresses(&self) -> Result<Vec<WifiAddress>> {
        // 71 为 IEEE 802.11，接口状态 1 为 Up。仅从物理无线网卡选择 Preferred 地址。
        let adapters = self.query(
            "SELECT InterfaceIndex FROM MSFT_NetAdapter WHERE HardwareInterface = TRUE \
             AND InterfaceType = 71 AND InterfaceOperationalStatus = 1",
            None,
        )?;
        let mut result = Vec::new();
        for adapter in adapters {
            let index = adapter.number(w!("InterfaceIndex"))?;
            let interfaces = self.query(
                &format!(
                    "SELECT InterfaceMetric FROM MSFT_NetIPInterface \
                          WHERE AddressFamily = 2 AND InterfaceIndex = {index}"
                ),
                None,
            )?;
            let Some(interface) = interfaces.first() else {
                continue;
            };
            let metric = interface.number(w!("InterfaceMetric"))?;
            for ip in self.query(
                &format!(
                    "SELECT IPAddress, PrefixLength FROM MSFT_NetIPAddress \
                          WHERE AddressFamily = 2 AND AddressState = 4 AND InterfaceIndex = {index}"
                ),
                None,
            )? {
                result.push(WifiAddress {
                    index,
                    metric,
                    address: ip.text(w!("IPAddress"))?.parse()?,
                    prefix: ip.number(w!("PrefixLength"))?.try_into()?,
                });
            }
        }
        Ok(result)
    }

    fn route_input(&self, route: &Route<'_>) -> Result<IWbemClassObject> {
        // SAFETY: 由本机提供程序返回方法签名，填充内存中的参数对象，不在此处写网络配置。
        unsafe {
            let mut class = None;
            self.0.GetObject(
                &BSTR::from("MSFT_NetRoute"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                Some(&mut class),
                None,
            )?;
            let mut input = None;
            let mut output = None;
            class.context("缺少 MSFT_NetRoute")?.GetMethod(
                w!("Create"),
                0,
                &mut input,
                &mut output,
            )?;
            let args = input.context("缺少路由创建参数")?.SpawnInstance(0)?;
            // CIM 的 UInt16 与 UInt32 在 WMI 自动化接口均映射为 VT_I4。
            for (key, value) in [
                (
                    w!("InterfaceIndex"),
                    VARIANT::from(i32::try_from(route.index)?),
                ),
                (w!("DestinationPrefix"), VARIANT::from(route.prefix)),
                (w!("NextHop"), VARIANT::from("0.0.0.0")),
                (w!("RouteMetric"), VARIANT::from(i32::from(route.metric))),
            ] {
                args.Put(key, 0, &value, 0)?;
            }
            Ok(args)
        }
    }

    fn create(&self, route: &Route<'_>) -> Result<()> {
        let input = self.route_input(route)?;
        let mut output = None;
        // SAFETY: 只调用标准路由类的 Create，默认同时写入活动和持久存储。
        unsafe {
            self.0.ExecMethod(
                &BSTR::from("MSFT_NetRoute"),
                &BSTR::from("Create"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                &input,
                Some(&mut output),
                None,
            )?;
        }
        let result =
            Row(output.context("路由提供程序未返回创建结果")?).number(w!("ReturnValue"))?;
        ensure!(result == 0, "Windows 创建路由失败（返回码 {result}）");
        Ok(())
    }

    fn lookup(&self, route: &Route<'_>, store: &IWbemContext) -> Result<Option<BSTR>> {
        // 只有数字索引和跃点参与 WQL，不插入状态文件中的字符串。
        let query = format!(
            "SELECT * FROM MSFT_NetRoute WHERE AddressFamily = 2 AND InterfaceIndex = {} AND NextHop = '0.0.0.0' AND RouteMetric = {}",
            route.index, route.metric
        );
        let mut path = None;
        for item in self.query(&query, Some(store))? {
            ensure!(item.number(w!("Store"))? == 0, "网络提供程序未返回持久路由");
            if item.text(w!("DestinationPrefix"))? == route.prefix {
                ensure!(path.is_none(), "发现重复的持久路由，已取消修改");
                path = Some(BSTR::try_from(&item.get(w!("__RELPATH"))?)?);
            }
        }
        Ok(path)
    }
}

struct Row(IWbemClassObject);
impl Row {
    fn get(&self, name: PCWSTR) -> Result<VARIANT> {
        let mut value = VARIANT::default();
        // SAFETY: 调用处均使用静态空终止属性名，返回的 VARIANT 拥有自己的数据。
        unsafe { self.0.Get(name, 0, &mut value, None, None)? };
        Ok(value)
    }
    fn number(&self, name: PCWSTR) -> Result<u32> {
        Ok(u32::try_from(&self.get(name)?)?)
    }
    fn text(&self, name: PCWSTR) -> Result<String> {
        Ok(BSTR::try_from(&self.get(name)?)?.to_string())
    }
}

fn persistent_store() -> Result<IWbemContext> {
    // SAFETY: IWbemContext 复制选项，查询与删除复用相同的存储上下文。
    unsafe {
        let context: IWbemContext = CoCreateInstance(&WbemContext, None, CLSCTX_INPROC_SERVER)?;
        context.SetValue(w!("PolicyStore"), 0, &VARIANT::from("PersistentStore"))?;
        Ok(context)
    }
}

pub(crate) struct WifiAddress {
    pub index: u32,
    pub metric: u32,
    pub address: Ipv4Addr,
    pub prefix: u8,
}

pub(crate) fn wifi_addresses() -> Result<Vec<WifiAddress>> {
    with_mta(|| Network::connect()?.addresses())
}

pub(crate) struct Route<'a> {
    pub index: u32,
    pub prefix: &'a str,
    pub metric: u16,
}
impl Route<'_> {
    pub(crate) fn add(&self) -> Result<bool> {
        with_mta(|| {
            let net = Network::connect()?;
            if net.lookup(self, &persistent_store()?)?.is_some() {
                return Ok(false);
            }
            net.create(self)?;
            Ok(true)
        })
    }
    pub(crate) fn remove(&self) -> Result<()> {
        with_mta(|| {
            let net = Network::connect()?;
            let store = persistent_store()?;
            if let Some(path) = net.lookup(self, &store)? {
                // SAFETY: 只删除刚从同一持久存储查出的、精确匹配的实例。
                unsafe {
                    net.0
                        .DeleteInstance(&path, WBEM_FLAG_RETURN_WBEM_COMPLETE, &store, None)?
                };
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "只读本机网络提供程序，检查查询、存储选择和内存中的方法参数"]
    fn local_network_schema_and_routes() {
        with_mta(|| {
            let network = Network::connect()?;
            let _ = network.addresses()?;
            let route = Route {
                index: 7,
                metric: 1,
                prefix: "192.0.2.0/24",
            };
            let input = Row(network.route_input(&route)?);
            assert_eq!(input.number(w!("InterfaceIndex"))?, route.index);
            assert_eq!(input.text(w!("DestinationPrefix"))?, route.prefix);
            assert_eq!(input.number(w!("RouteMetric"))?, u32::from(route.metric));
            let store = persistent_store()?;
            let _ = network.lookup(&route, &store)?;
            let query = "SELECT * FROM MSFT_NetRoute WHERE AddressFamily = 2";
            for (ctx, expected) in [(None, 1), (Some(&store), 0)] {
                for row in network.query(query, ctx)? {
                    assert_eq!(row.number(w!("Store"))?, expected);
                    assert!(row.text(w!("__RELPATH"))?.starts_with("MSFT_NetRoute."));
                }
            }
            Ok(())
        })
        .unwrap()
    }
}
