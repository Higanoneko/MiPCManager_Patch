use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Start {
    Auto,
    Manual,
    Disabled,
}

/// 启动类型和延迟标志分别由 SCM 的两个接口管理。即使当前不是自动启动也保留标志。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub start: Start,
    pub delayed: bool,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub config: Config,
    /// 仅在服务稳定运行时存在。
    pub pid: Option<u32>,
}

impl Config {
    pub fn depends_on(&self, service: &str) -> bool {
        self.dependencies
            .iter()
            .any(|dep| dep.eq_ignore_ascii_case(service))
    }

    /// 先清除延迟标志再切回手动；转为自动后再启用延迟。每一步只调用一个写接口。
    pub fn steps_to(&self, target: &Self) -> Vec<Self> {
        let mut steps = Vec::with_capacity(2);
        if self.delayed && !target.delayed {
            steps.push(Self {
                delayed: false,
                ..self.clone()
            });
        }
        if self.start != target.start || self.dependencies != target.dependencies {
            steps.push(Self {
                delayed: self.delayed && target.delayed,
                ..target.clone()
            });
        }
        if !self.delayed && target.delayed {
            steps.push(target.clone());
        }
        steps
    }

    pub fn validate(&self) -> Result<()> {
        for dep in &self.dependencies {
            ensure!(
                !dep.is_empty()
                    && dep.encode_utf16().count() <= 256
                    && !dep.contains(['\0', '/', '\\', '\r', '\n']),
                "服务依赖名称无效"
            );
        }
        ensure!(
            self.dependencies
                .iter()
                .map(|d| d.encode_utf16().count() + 1)
                .sum::<usize>()
                < 4096,
            "服务依赖列表过长"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_step_writes_can_be_reversed_at_every_intermediate_state() {
        let before = Config {
            start: Start::Manual,
            delayed: false,
            dependencies: vec!["+group name".into()],
        };
        let after = Config {
            start: Start::Auto,
            delayed: true,
            dependencies: vec!["+group name".into(), "Sso".into()],
        };
        let intermediate = Config {
            delayed: false,
            ..after.clone()
        };
        assert_eq!(
            before.steps_to(&after),
            [intermediate.clone(), after.clone()]
        );
        assert_eq!(
            after.steps_to(&before),
            [intermediate.clone(), before.clone()]
        );
        assert_eq!(
            intermediate.steps_to(&before),
            std::slice::from_ref(&before)
        );
        assert!(before.steps_to(&before).is_empty());
        assert!(before.validate().is_ok());
        assert!(
            Config {
                dependencies: vec!["Not\0one".into()],
                ..before
            }
            .validate()
            .is_err()
        );
    }
}
