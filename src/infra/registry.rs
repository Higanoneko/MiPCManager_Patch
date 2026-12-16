//! 字符串注册表值。只有键或值确实缺失时返回 None，保留权限、类型等错误。
//! 单元测试统一走线程隔离的内存实现，绝不读写当前用户的真实配置。

use anyhow::Result;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Hive {
    CurrentUser,
    Machine,
}

#[cfg(all(windows, not(test)))]
mod backend {
    use super::*;
    use std::io::ErrorKind;
    use winreg::{RegKey, enums::*};

    fn root(hive: Hive) -> RegKey {
        match hive {
            Hive::CurrentUser => RegKey::predef(HKEY_CURRENT_USER),
            Hive::Machine => RegKey::predef(HKEY_LOCAL_MACHINE),
        }
    }

    fn optional<T>(result: std::io::Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub(super) fn read(hive: Hive, key: &str, name: &str) -> Result<Option<String>> {
        let Some(key) = optional(root(hive).open_subkey_with_flags(key, KEY_QUERY_VALUE))? else {
            return Ok(None);
        };
        let Some(raw) = optional(key.get_raw_value(name))? else {
            return Ok(None);
        };
        anyhow::ensure!(
            raw.vtype == REG_SZ,
            "注册表值 {name} 不是字符串，已中止修改"
        );
        Ok(Some(winreg::types::FromRegValue::from_reg_value(&raw)?))
    }

    pub(super) fn write(hive: Hive, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        if let Some(value) = value {
            let (key, _) = root(hive).create_subkey_with_flags(key, KEY_SET_VALUE)?;
            key.set_value(name, &value)?;
        } else if let Some(key) = optional(root(hive).open_subkey_with_flags(key, KEY_SET_VALUE))? {
            optional(key.delete_value(name))?;
        }
        Ok(())
    }
}

#[cfg(all(not(windows), not(test)))]
mod backend {
    use super::*;
    pub(super) fn read(_: Hive, _: &str, _: &str) -> Result<Option<String>> {
        Ok(None)
    }
    pub(super) fn write(_: Hive, _: &str, _: &str, _: Option<&str>) -> Result<()> {
        anyhow::bail!("注册表写入仅支持 Windows")
    }
}

pub(crate) fn machine_string(key: &str, name: &str) -> Result<Option<String>> {
    backend::read(Hive::Machine, key, name)
}

pub fn set_hkcu_string(key: &str, name: &str, value: &str) -> Result<()> {
    backend::write(Hive::CurrentUser, key, name, Some(value))
}

pub fn delete_hkcu_value(key: &str, name: &str) -> Result<()> {
    backend::write(Hive::CurrentUser, key, name, None)
}

pub fn try_get_hkcu_string(key: &str, name: &str) -> Result<Option<String>> {
    backend::read(Hive::CurrentUser, key, name)
}

pub fn get_hkcu_string(key: &str, name: &str) -> Option<String> {
    try_get_hkcu_string(key, name).ok().flatten()
}

#[cfg(test)]
mod backend {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    type Entries = HashMap<(Hive, String, String), String>;
    thread_local! {
        static VALUES: RefCell<Entries> = RefCell::default();
    }

    pub(super) fn read(hive: Hive, key: &str, name: &str) -> Result<Option<String>> {
        Ok(VALUES.with_borrow(|map| map.get(&(hive, key.into(), name.into())).cloned()))
    }

    pub(super) fn write(hive: Hive, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        VALUES.with_borrow_mut(|map| {
            let id = (hive, key.into(), name.into());
            match value {
                Some(value) => map.insert(id, value.into()),
                None => map.remove(&id),
            }
        });
        Ok(())
    }
}
