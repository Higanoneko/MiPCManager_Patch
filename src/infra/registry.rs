//! 字符串注册表值。只有键或值确实缺失时返回 None，保留权限、类型等错误。
//! 单元测试统一走线程隔离的内存实现，绝不读写当前用户的真实配置。

use anyhow::{Context, Result};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Hive {
    CurrentUser,
    Machine,
    Users,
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
            Hive::Users => RegKey::predef(HKEY_USERS),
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

    pub(super) fn machine_dword(key: &str, name: &str) -> Result<Option<u32>> {
        let Some(key) = optional(root(Hive::Machine).open_subkey_with_flags(key, KEY_QUERY_VALUE))?
        else {
            return Ok(None);
        };
        optional(key.get_value(name))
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

#[cfg(all(windows, not(test)))]
pub(crate) fn machine_dword(key: &str, name: &str) -> Result<Option<u32>> {
    backend::machine_dword(key, name)
}

#[cfg(any(not(windows), test))]
pub(crate) fn machine_dword(key: &str, name: &str) -> Result<Option<u32>> {
    machine_string(key, name)?
        .map(|value| Ok(value.parse()?))
        .transpose()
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

/// 一个确定的字符串值。预检和提交均通过它访问注册表，区分读取失败和不存在。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    pub hive: Hive,
    pub key: &'static str,
    pub name: &'static str,
}

impl Value {
    pub fn read(self) -> Result<Option<String>> {
        backend::read(self.hive, self.key, self.name)
            .with_context(|| format!("无法读取 {:?}\\{}\\{}", self.hive, self.key, self.name))
    }

    fn replace(self, value: Option<&str>) -> Result<()> {
        backend::write(self.hive, self.key, self.name, value)
            .with_context(|| format!("无法更新 {:?}\\{}\\{}", self.hive, self.key, self.name))
    }

    fn check(self, expected: Option<&str>) -> Result<()> {
        anyhow::ensure!(
            self.read()?.as_deref() == expected,
            "注册表值已改变：{:?}\\{}\\{}",
            self.hive,
            self.key,
            self.name
        );
        Ok(())
    }
}

struct Edit {
    target: Value,
    before: Option<String>,
    after: Option<String>,
}

#[derive(Default)]
pub(crate) struct Batch(Vec<Edit>);

impl Batch {
    pub fn stage(&mut self, target: Value, before: Option<String>, after: Option<String>) {
        self.0.push(Edit {
            target,
            before,
            after,
        });
    }

    pub fn changed(&self) -> bool {
        self.0.iter().any(|e| e.before != e.after)
    }

    /// 只撤回本次确实写过的值。若又被外部修改，则报告冲突并保留外部值。
    pub fn commit_with<T>(&self, finish: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut written = Vec::new();
        let result = (|| {
            for edit in &self.0 {
                edit.target.check(edit.before.as_deref())?;
                if edit.before != edit.after {
                    edit.target.replace(edit.after.as_deref())?;
                    written.push(edit);
                    edit.target.check(edit.after.as_deref())?;
                }
            }
            finish()
        })();
        result.map_err(|mut error| {
            for edit in written.into_iter().rev() {
                if let Err(e) = edit
                    .target
                    .check(edit.after.as_deref())
                    .and_then(|_| edit.target.replace(edit.before.as_deref()))
                    .and_then(|_| edit.target.check(edit.before.as_deref()))
                {
                    error = error.context(format!("注册表回滚失败：{e:#}"));
                }
            }
            error
        })
    }
}

#[cfg(test)]
pub(crate) fn fail_next_write(hive: Hive) {
    backend::FAIL_ON.with(|fail| fail.set(Some(hive)));
}

#[cfg(test)]
mod backend {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    type Entries = HashMap<(Hive, String, String), String>;
    thread_local! {
        pub(super) static FAIL_ON: std::cell::Cell<Option<Hive>> = const { std::cell::Cell::new(None) };
        static VALUES: RefCell<Entries> = RefCell::default();
    }

    pub(super) fn read(hive: Hive, key: &str, name: &str) -> Result<Option<String>> {
        Ok(VALUES.with_borrow(|map| map.get(&(hive, key.into(), name.into())).cloned()))
    }

    pub(super) fn write(hive: Hive, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        if FAIL_ON.with(|fail| fail.get() == Some(hive)) {
            FAIL_ON.with(|fail| fail.set(None));
            anyhow::bail!("测试模拟注册表拒绝写入");
        }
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
