//! 仅记录本次进程的安装识别和安装事件。用户要求导出时才写文件。
//! 只传入明确选定的字段，不捕获命令行、环境、下载 URL 或子进程输出。
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const MAX_EVENTS: usize = 512;
const MAX_BYTES: usize = 2 * 1024 * 1024;
static SESSION: LazyLock<Mutex<Journal>> = LazyLock::new(Mutex::default);

pub(crate) fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Serialize)]
struct Entry {
    seq: u64,
    unix_ms: u64,
    event: &'static str,
    data: Value,
    #[serde(skip)]
    bytes: usize,
}

#[derive(Clone, Default, Serialize)]
struct Journal {
    dropped_events: u64,
    events: VecDeque<Entry>,
    #[serde(skip)]
    bytes: usize,
}

impl Journal {
    fn push(&mut self, event: &'static str, data: Value, bytes: usize) {
        while self.events.len() >= MAX_EVENTS || self.bytes + bytes > MAX_BYTES {
            let Some(old) = self.events.pop_front() else {
                break;
            };
            self.bytes -= old.bytes;
            self.dropped_events += 1;
        }
        self.events.push_back(Entry {
            seq: self.dropped_events + self.events.len() as u64 + 1,
            unix_ms: unix_ms(),
            event,
            data,
            bytes,
        });
        self.bytes += bytes;
    }
}

fn journal() -> std::sync::MutexGuard<'static, Journal> {
    SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// 用户有时会把网址粘到文件路径框。错误链也可能回显同一输入。
fn strip_urls(data: &mut Value) {
    match data {
        Value::String(text) if text.contains("://") => *text = "[URL omitted]".into(),
        Value::Array(items) => items.iter_mut().for_each(strip_urls),
        Value::Object(fields) => fields.values_mut().for_each(strip_urls),
        _ => {}
    }
}

pub(crate) fn record(event: &'static str, mut data: Value) {
    strip_urls(&mut data);
    let bytes = data.to_string().len();
    if bytes > MAX_BYTES {
        data = json!({"omitted_bytes": bytes});
        let size = data.to_string().len();
        journal().push(event, data, size);
    } else {
        journal().push(event, data, bytes);
    }
}

pub(crate) fn error_info(error: &anyhow::Error) -> Value {
    let io = error.downcast_ref::<std::io::Error>();
    json!({
        "chain": error.chain().map(ToString::to_string).collect::<Vec<_>>(),
        "os_code": io.and_then(std::io::Error::raw_os_error),
        "io_kind": io.map(|err| format!("{:?}", err.kind())),
    })
}

pub(crate) fn detection_error(stage: &str, error: &anyhow::Error) {
    record(
        "detection.error",
        json!({"stage": stage, "error": error_info(error)}),
    );
}

/// 记录成败后原样返回，诊断信息不能改变原操作的错误或返回值。
pub(crate) fn measure<T>(event: &'static str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = action();
    record(
        event,
        json!({
            "ok": result.is_ok(),
            "elapsed_ms": start.elapsed().as_millis() as u64,
            "error": result.as_ref().err().map(error_info),
        }),
    );
    result
}

pub(crate) fn clear() {
    *journal() = Journal::default();
}

#[derive(Serialize)]
struct Report {
    schema_version: u8,
    app_version: &'static str,
    platform: &'static str,
    arch: &'static str,
    exported_unix_ms: u64,
    #[serde(flatten)]
    session: Journal,
}

pub(crate) fn export(path: &Path) -> Result<()> {
    ensure!(
        !path.try_exists()?,
        "日志文件已存在，请更换文件名：{}",
        path.display()
    );
    // 复制快照后即释放锁。即使安装正在等待，导出也不会阻塞进程观察。
    let session = journal().clone();
    let report = Report {
        schema_version: 1,
        app_version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        exported_unix_ms: unix_ms(),
        session,
    };
    let bytes = serde_json::to_vec_pretty(&report).context("序列化调试日志失败")?;
    super::files::write_new(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_and_discloses_evictions() {
        let mut log = Journal::default();
        for i in 0..MAX_EVENTS + 3 {
            log.push("test", json!(i), 10);
        }
        assert_eq!(log.events.len(), MAX_EVENTS);
        assert_eq!(log.dropped_events, 3);
        assert_eq!(log.events.front().unwrap().seq, 4);
        log.push("last", Value::Null, MAX_BYTES);
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.events[0].seq, (MAX_EVENTS + 4) as u64);
        assert_eq!(log.bytes, MAX_BYTES);
    }

    #[test]
    fn urls_in_nested_errors_are_not_exported() {
        let mut data = json!({
            "chain": ["bad path HTTPS://example.invalid/?token=abc", "missing"],
            "os_code": 2,
        });
        strip_urls(&mut data);
        assert_eq!(data["chain"][0], "[URL omitted]");
        assert_eq!(data["chain"][1], "missing");
        assert_eq!(data["os_code"], 2);
    }
}
