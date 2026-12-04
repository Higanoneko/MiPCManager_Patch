//! 局域网互联修复：解决同局域网设备无法发现 / 无法互联的开机服务竞态问题。
//!
//! ## 根因
//! Windows 开机时，`micont_service`（XiaoMi Continuity Service）与 `MiService`（小米账号 SSO
//! 管道服务）同为普通自启动（`AUTO_START`）且无服务依赖关系。`micont_service` 经常抢在
//! `MiService` 完成子服务初始化（或无线网卡就绪）前通过命名管道请求账号状态，导致请求无响应并
//! 触发 `MiAccountImpl::RefreshAccountRegion: get account region timeout` 且不再重试。
//!
//! 随后底层 Lyra 引擎会一直停留在未登录状态（`this_account_id=[0000]`、`device_list=0`、
//! `worker_start=0`），即便局域网 mDNS/BLE 已正常收到同账号手机广播，也会因账号哈希不匹配而
//! 过滤该设备；单纯重启桌面端 `XiaomiPCManager.exe` 不会重启 Windows 系统服务 `micont_service`。
//!
//! ## 方案
//! 1. 将 `micont_service` 配置为 `AUTO_START (DELAYED)`，并在本机存在 `MiService` 时显式添加
//!    对 `MiService` 的服务依赖；
//! 2. 将本机存在的关联协同服务（`dist_service`、`DistributedService`、`handoff_service`）
//!    一并配置为 `AUTO_START (DELAYED)` 并依赖 `micont_service`，确保启动顺序为
//!    `MiService -> micont_service -> 关联服务`；
//! 3. 首次修改前将各服务原始启动类型与依赖列表原子写入状态文件 `.mipcm_continuity_services`，
//!    支持完全幂等重复执行与一键精确还原；
//! 4. 默认按依赖顺序重启上述服务，使当前会话立即恢复局域网设备发现与互联。

use crate::infra::powershell::run_powershell;
use crate::install;
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// 小米跨端协同核心服务名（XiaoMi Continuity Service）。
pub const CORE_SERVICE: &str = "micont_service";
/// 小米账号 SSO 与基础服务名（完整版小米电脑管家存在）。
pub const SSO_SERVICE: &str = "MiService";
/// 依赖 `micont_service` 的关联协同服务（仅对本机已安装的服务生效）。
pub const DEPENDENT_SERVICES: &[&str] = &["dist_service", "DistributedService", "handoff_service"];

const STATE_FILE_NAME: &str = ".mipcm_continuity_services";
const LYRA_LOG_DIR: &str = r"C:\ProgramData\MI\Lyra\Log";
const MAX_LOG_SCAN_BYTES: u64 = 16 * 1024 * 1024;

/// Windows 服务启动类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Auto,
    DelayedAuto,
    Demand,
    Disabled,
}

impl StartMode {
    pub fn as_sc_arg(self) -> &'static str {
        match self {
            StartMode::Auto => "auto",
            StartMode::DelayedAuto => "delayed-auto",
            StartMode::Demand => "demand",
            StartMode::Disabled => "disabled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StartMode::Auto => "自动",
            StartMode::DelayedAuto => "自动(延迟启动)",
            StartMode::Demand => "手动",
            StartMode::Disabled => "已禁用",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim() {
            "auto" => Ok(StartMode::Auto),
            "delayed-auto" => Ok(StartMode::DelayedAuto),
            "demand" => Ok(StartMode::Demand),
            "disabled" => Ok(StartMode::Disabled),
            other => bail!("无效的服务启动类型：{other}"),
        }
    }

    fn from_registry_values(start: u32, delayed: u32) -> Result<Self> {
        match start {
            2 if delayed != 0 => Ok(StartMode::DelayedAuto),
            2 => Ok(StartMode::Auto),
            3 => Ok(StartMode::Demand),
            4 => Ok(StartMode::Disabled),
            other => bail!("不支持的服务 Start 数值：{other}"),
        }
    }
}

/// 单个 Windows 服务的启动类型与依赖配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub name: String,
    pub start_mode: StartMode,
    pub dependencies: Vec<String>,
}

/// 应用局域网互联修复后的结果汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub configured: Vec<String>,
    pub already_configured: Vec<String>,
    pub restarted: Vec<String>,
    pub sso_service_present: bool,
    pub state_saved: bool,
}

/// 还原局域网互联服务配置后的结果汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOutcome {
    pub restored: Vec<String>,
    pub skipped_missing: Vec<String>,
    pub restarted: Vec<String>,
}

/// 应用局域网互联修复：配置延迟启动与依赖关系，并可选按序重启服务。
///
/// `state_dir` 为状态文件 `.mipcm_continuity_services` 所在目录（通常为安装根目录）。
pub fn apply(state_dir: &Path, restart_services: bool) -> Result<ApplyOutcome> {
    let sso_service_present = query_service_config(SSO_SERVICE)?.is_some();

    let Some(core) = query_service_config(CORE_SERVICE)? else {
        bail!(
            "未检测到 XiaoMi Continuity Service（{CORE_SERVICE}）服务，请确认已安装小米电脑管家或小米互联"
        );
    };

    let mut current_configs = vec![core];
    for &name in DEPENDENT_SERVICES {
        if let Some(cfg) = query_service_config(name)? {
            current_configs.push(cfg);
        }
    }

    let targets = plan_target_configs(&current_configs, sso_service_present);
    let mut to_update: Vec<&ServiceConfig> = Vec::new();
    let mut already_configured = Vec::new();

    for (current, target) in current_configs.iter().zip(targets.iter()) {
        if current == target {
            already_configured.push(current.name.clone());
        } else {
            to_update.push(target);
        }
    }

    let state_path = state_file_path(state_dir);
    let mut state_saved = false;
    if !to_update.is_empty() && !state_path.exists() {
        write_state_file(&state_path, &current_configs)?;
        state_saved = true;
    }

    let mut configured = Vec::new();
    for target in &to_update {
        apply_service_config(target)?;
        configured.push(target.name.clone());
    }

    let restarted = if restart_services {
        let existing_dependents: Vec<&str> = current_configs
            .iter()
            .skip(1)
            .map(|cfg| cfg.name.as_str())
            .collect();
        restart_service_chain(sso_service_present, &existing_dependents)?
    } else {
        Vec::new()
    };

    Ok(ApplyOutcome {
        configured,
        already_configured,
        restarted,
        sso_service_present,
        state_saved,
    })
}

/// 按状态文件 `.mipcm_continuity_services` 精确还原各服务的原始启动类型与依赖。
pub fn revert(state_dir: &Path, restart_services: bool) -> Result<RevertOutcome> {
    let state_path = state_file_path(state_dir);
    let Some(saved_configs) = read_state_file(&state_path)? else {
        bail!(
            "未找到局域网互联服务配置备份（{}），尚未应用该修复或备份已被移除",
            state_path.display()
        );
    };

    let mut restored = Vec::new();
    let mut skipped_missing = Vec::new();
    for cfg in &saved_configs {
        if query_service_config(&cfg.name)?.is_some() {
            apply_service_config(cfg)?;
            restored.push(cfg.name.clone());
        } else {
            skipped_missing.push(cfg.name.clone());
        }
    }

    remove_state_file(&state_path)?;

    let restarted = if restart_services && query_service_config(CORE_SERVICE)?.is_some() {
        let sso_service_present = query_service_config(SSO_SERVICE)?.is_some();
        let existing_dependents: Vec<&str> = DEPENDENT_SERVICES
            .iter()
            .copied()
            .filter(|name| restored.iter().any(|r| r.eq_ignore_ascii_case(name)))
            .collect();
        restart_service_chain(sso_service_present, &existing_dependents)?
    } else {
        Vec::new()
    };

    Ok(RevertOutcome {
        restored,
        skipped_missing,
        restarted,
    })
}

/// 生成用于 `status` 展示的局域网互联服务状态摘要（只读，不报错）。
pub fn current_state_summary(state_dir: &Path) -> String {
    let core = match query_service_config(CORE_SERVICE) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return format!("未检测到 {CORE_SERVICE} 服务"),
        Err(error) => return format!("查询失败（{error}）"),
    };

    let sso_present = query_service_config(SSO_SERVICE).ok().flatten().is_some();
    let has_backup = state_file_path(state_dir).exists();
    let target_core = target_config_for(&core, sso_present);
    let race_detected = detect_latest_boot_race();

    format_state_summary(&core, &target_core, has_backup, race_detected)
}

fn format_state_summary(
    core: &ServiceConfig,
    target_core: &ServiceConfig,
    has_backup: bool,
    race_detected: bool,
) -> String {
    let deps_text = if core.dependencies.is_empty() {
        "无依赖".to_string()
    } else {
        format!("依赖 {}", core.dependencies.join(", "))
    };
    let backup_text = if has_backup {
        "；已记录还原备份"
    } else {
        ""
    };
    let base = if core == target_core {
        format!(
            "已修复（{}，{}{backup_text}）",
            core.start_mode.label(),
            deps_text
        )
    } else {
        format!(
            "未修复（{}，{}{backup_text}）",
            core.start_mode.label(),
            deps_text
        )
    };

    if race_detected {
        format!("{base} ⚠ 检测到近期开机账号初始化超时，建议执行修复")
    } else {
        base
    }
}

/// 为检测到的服务列表计算目标配置（纯逻辑，便于单元测试）。
fn plan_target_configs(
    existing: &[ServiceConfig],
    sso_service_present: bool,
) -> Vec<ServiceConfig> {
    existing
        .iter()
        .map(|cfg| target_config_for(cfg, sso_service_present))
        .collect()
}

fn target_config_for(current: &ServiceConfig, sso_service_present: bool) -> ServiceConfig {
    let mut deps = current.dependencies.clone();
    let required_dep = if current.name.eq_ignore_ascii_case(CORE_SERVICE) {
        sso_service_present.then_some(SSO_SERVICE)
    } else if DEPENDENT_SERVICES
        .iter()
        .any(|name| current.name.eq_ignore_ascii_case(name))
    {
        Some(CORE_SERVICE)
    } else {
        None
    };

    if let Some(dep) = required_dep
        && !deps
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(dep))
    {
        deps.push(dep.to_string());
    }

    ServiceConfig {
        name: current.name.clone(),
        start_mode: StartMode::DelayedAuto,
        dependencies: deps,
    }
}

// ── Windows SCM 查询 / 配置 / 按序重启 ───────────────────────────

fn query_service_config(name: &str) -> Result<Option<ServiceConfig>> {
    validate_service_name(name)?;
    let script = format!(
        "$p = 'HKLM:\\SYSTEM\\CurrentControlSet\\Services\\{name}'; \
         if (-not (Test-Path $p)) {{ exit 0 }}; \
         $props = Get-ItemProperty -Path $p -ErrorAction Stop; \
         $delayed = if ($null -ne $props.DelayedAutostart) {{ [int]$props.DelayedAutostart }} else {{ 0 }}; \
         $deps = if ($null -ne $props.DependOnService) {{ ($props.DependOnService | Where-Object {{ $_ -and $_.Trim() -ne '' }}) -join '/' }} else {{ '' }}; \
         '{{0}}|{{1}}|{{2}}|{{3}}' -f '{name}', [int]$props.Start, $delayed, $deps"
    );
    let output = run_powershell(&script).with_context(|| format!("查询服务 {name} 配置失败"))?;
    let Some(line) = output.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return Ok(None);
    };
    parse_registry_query_line(line).map(Some)
}

fn apply_service_config(cfg: &ServiceConfig) -> Result<()> {
    validate_service_name(&cfg.name)?;
    for dep in &cfg.dependencies {
        validate_service_name(dep)?;
    }

    let start_arg = cfg.start_mode.as_sc_arg();
    let depend_arg = if cfg.dependencies.is_empty() {
        "/".to_string()
    } else {
        cfg.dependencies.join("/")
    };

    let script = format!(
        "$sc = Join-Path $env:SystemRoot 'System32\\sc.exe'; \
         $out1 = & $sc config '{}' 'start=' '{}' 2>&1; \
         if ($LASTEXITCODE -ne 0) {{ throw \"sc config start failed ($LASTEXITCODE): $out1\" }}; \
         $out2 = & $sc config '{}' 'depend=' '{}' 2>&1; \
         if ($LASTEXITCODE -ne 0) {{ throw \"sc config depend failed ($LASTEXITCODE): $out2\" }}; \
         'ok'",
        cfg.name, start_arg, cfg.name, depend_arg
    );

    let output =
        run_powershell(&script).with_context(|| format!("修改服务 {} 启动配置失败", cfg.name))?;
    if output.trim() != "ok" {
        bail!(
            "修改服务 {} 启动配置返回异常结果：{}",
            cfg.name,
            output.trim()
        );
    }
    Ok(())
}

fn restart_service_chain(
    sso_service_present: bool,
    existing_dependents: &[&str],
) -> Result<Vec<String>> {
    for &name in existing_dependents {
        validate_service_name(name)?;
    }

    let mut script = String::new();
    script.push_str("$ErrorActionPreference = 'Stop'; $restarted = @(); ");

    // 1. 先确保 MiService 处于运行状态（若原本未启动则等待初始化完成）。
    if sso_service_present {
        script.push_str(&format!(
            "$sso = Get-Service -Name '{SSO_SERVICE}' -ErrorAction SilentlyContinue; \
             if ($null -ne $sso -and $sso.Status -ne 'Running') {{ \
                 Start-Service -Name '{SSO_SERVICE}' -ErrorAction Stop; \
                 Start-Sleep -Seconds 2; \
                 $restarted += '{SSO_SERVICE}'; \
             }}; "
        ));
    }

    // 2. 逆序停止依赖服务，再停止核心服务 micont_service。
    for &dep in existing_dependents.iter().rev() {
        script.push_str(&format!(
            "Stop-Service -Name '{dep}' -Force -ErrorAction SilentlyContinue; "
        ));
    }
    script.push_str(&format!(
        "Stop-Service -Name '{CORE_SERVICE}' -Force -ErrorAction SilentlyContinue; \
         Start-Sleep -Seconds 1; "
    ));

    // 3. 先启动核心服务 micont_service，待其管道与账号初始化后再启动依赖服务。
    script.push_str(&format!(
        "Start-Service -Name '{CORE_SERVICE}' -ErrorAction Stop; \
         $restarted += '{CORE_SERVICE}'; "
    ));
    if !existing_dependents.is_empty() {
        script.push_str("Start-Sleep -Seconds 2; ");
        for &dep in existing_dependents {
            script.push_str(&format!(
                "Start-Service -Name '{dep}' -ErrorAction Stop; \
                 $restarted += '{dep}'; "
            ));
        }
    }

    script.push_str("$restarted -join ','");

    let output = run_powershell(&script).context("按序重启局域网互联服务失败")?;
    let names = output
        .trim()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    Ok(names)
}

// ── 状态文件序列化 / 校验 ────────────────────────────────────────

fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

fn write_state_file(path: &Path, configs: &[ServiceConfig]) -> Result<()> {
    let content = serialize_state(configs)?;
    install::write_file_atomic(path, content.as_bytes())
}

fn read_state_file(path: &Path) -> Result<Option<Vec<ServiceConfig>>> {
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(path)
        .with_context(|| format!("读取局域网互联服务状态文件失败 {}", path.display()))?;
    parse_state(&content).map(Some)
}

fn remove_state_file(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)
            .with_context(|| format!("删除局域网互联服务状态文件失败 {}", path.display()))?;
    }
    Ok(())
}

fn serialize_state(configs: &[ServiceConfig]) -> Result<String> {
    let mut out = String::from("version=1\n");
    for cfg in configs {
        validate_service_name(&cfg.name)?;
        for dep in &cfg.dependencies {
            validate_service_name(dep)?;
        }
        out.push_str(&format!(
            "service={}|{}|{}\n",
            cfg.name,
            cfg.start_mode.as_sc_arg(),
            cfg.dependencies.join("/")
        ));
    }
    Ok(out)
}

fn parse_state(content: &str) -> Result<Vec<ServiceConfig>> {
    let mut version_seen = false;
    let mut configs = Vec::new();
    for line in content.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(version) = line.strip_prefix("version=") {
            if version != "1" {
                bail!("不支持的局域网互联状态文件版本：{version}");
            }
            version_seen = true;
            continue;
        }
        if let Some(record) = line.strip_prefix("service=") {
            let mut fields = record.split('|');
            let name = fields
                .next()
                .ok_or_else(|| anyhow!("状态记录缺少服务名"))?
                .trim();
            let start_raw = fields
                .next()
                .ok_or_else(|| anyhow!("状态记录缺少启动类型"))?
                .trim();
            let deps_raw = fields
                .next()
                .ok_or_else(|| anyhow!("状态记录缺少依赖列表"))?
                .trim();
            if fields.next().is_some() {
                bail!("状态记录格式无效：{record}");
            }
            validate_service_name(name)?;
            let start_mode = StartMode::parse(start_raw)?;
            let dependencies = parse_dependency_list(deps_raw)?;
            configs.push(ServiceConfig {
                name: name.to_string(),
                start_mode,
                dependencies,
            });
            continue;
        }
        bail!("状态文件包含未知条目：{line}");
    }
    if !version_seen || configs.is_empty() {
        bail!("局域网互联服务状态文件为空或格式无效");
    }
    Ok(configs)
}

fn parse_registry_query_line(line: &str) -> Result<ServiceConfig> {
    let mut fields = line.split('|');
    let name = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少名称"))?
        .trim();
    let start = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少 Start 值"))?
        .trim()
        .parse::<u32>()
        .context("服务 Start 值无效")?;
    let delayed = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少 DelayedAutostart 值"))?
        .trim()
        .parse::<u32>()
        .context("服务 DelayedAutostart 值无效")?;
    let deps_raw = fields
        .next()
        .ok_or_else(|| anyhow!("服务查询结果缺少依赖字段"))?
        .trim();
    if fields.next().is_some() {
        bail!("服务查询结果格式无效：{line}");
    }
    validate_service_name(name)?;
    let start_mode = StartMode::from_registry_values(start, delayed)?;
    let dependencies = parse_dependency_list(deps_raw)?;
    Ok(ServiceConfig {
        name: name.to_string(),
        start_mode,
        dependencies,
    })
}

fn parse_dependency_list(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut deps = Vec::new();
    for item in raw.split('/').map(str::trim).filter(|s| !s.is_empty()) {
        validate_service_name(item)?;
        deps.push(item.to_string());
    }
    Ok(deps)
}

fn validate_service_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        bail!("无效的 Windows 服务名：{name}");
    }
    Ok(())
}

// ── 只读开机竞态日志诊断 ─────────────────────────────────────────

/// 检查最新 `micont_service` 日志是否出现开机账号初始化超时且后续未成功登录。
fn detect_latest_boot_race() -> bool {
    let Ok(entries) = fs::read_dir(LYRA_LOG_DIR) else {
        return false;
    };
    let latest = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("micont_service_micont_") && n.ends_with(".log"))
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let modified = meta.modified().ok()?;
            (meta.is_file() && meta.len() <= MAX_LOG_SCAN_BYTES).then_some((modified, e.path()))
        })
        .max_by_key(|(modified, _)| *modified);

    let Some((_, path)) = latest else {
        return false;
    };
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    detect_boot_race_in_reader(BufReader::new(file))
}

fn detect_boot_race_in_reader<R: BufRead>(mut reader: R) -> bool {
    let mut saw_region_timeout = false;
    let mut saw_account_login = false;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                if line.contains("RefreshAccountRegion")
                    && line.contains("get account region timeout")
                {
                    saw_region_timeout = true;
                }
                if line.contains("MiAccountBase::OnAccountLogin") {
                    saw_account_login = true;
                }
            }
            Err(_) => break,
        }
    }
    saw_region_timeout && !saw_account_login
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_registry_query_for_auto_and_delayed_services() {
        let auto = parse_registry_query_line("micont_service|2|0|").unwrap();
        assert_eq!(
            auto,
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            }
        );

        let delayed = parse_registry_query_line("micont_service|2|1|MiService").unwrap();
        assert_eq!(
            delayed,
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::DelayedAuto,
                dependencies: vec!["MiService".to_string()],
            }
        );

        let multi = parse_registry_query_line("MiService|3|0|RPCSS/Tcpip").unwrap();
        assert_eq!(multi.start_mode, StartMode::Demand);
        assert_eq!(multi.dependencies, vec!["RPCSS", "Tcpip"]);
    }

    #[test]
    fn plans_full_manager_dependency_chain_idempotently() {
        let initial = vec![
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "dist_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "handoff_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec!["RPCSS".to_string()],
            },
        ];

        let planned = plan_target_configs(&initial, true);
        assert_eq!(planned[0].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned[0].dependencies, vec!["MiService"]);
        assert_eq!(planned[1].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned[1].dependencies, vec!["micont_service"]);
        assert_eq!(planned[2].start_mode, StartMode::DelayedAuto);
        assert_eq!(planned[2].dependencies, vec!["RPCSS", "micont_service"]);

        // 二次规划完全幂等，不会重复追加依赖。
        let second = plan_target_configs(&planned, true);
        assert_eq!(second, planned);
    }

    #[test]
    fn plans_standalone_continuity_without_miservice_dependency() {
        let initial = vec![ServiceConfig {
            name: "micont_service".to_string(),
            start_mode: StartMode::Auto,
            dependencies: vec![],
        }];

        let planned = plan_target_configs(&initial, false);
        assert_eq!(planned[0].start_mode, StartMode::DelayedAuto);
        assert!(planned[0].dependencies.is_empty());
    }

    #[test]
    fn state_file_roundtrips_and_rejects_unsafe_names() {
        let configs = vec![
            ServiceConfig {
                name: "micont_service".to_string(),
                start_mode: StartMode::Auto,
                dependencies: vec![],
            },
            ServiceConfig {
                name: "dist_service".to_string(),
                start_mode: StartMode::Demand,
                dependencies: vec!["RPCSS".to_string(), "EventLog".to_string()],
            },
        ];

        let serialized = serialize_state(&configs).unwrap();
        let parsed = parse_state(&serialized).unwrap();
        assert_eq!(parsed, configs);

        assert!(parse_state("version=1\nservice=bad;cmd|auto|\n").is_err());
        assert!(parse_state("version=2\nservice=micont_service|auto|\n").is_err());
        assert!(parse_state("version=1\n").is_err());
    }

    #[test]
    fn detects_boot_race_only_when_timeout_never_recovered() {
        let broken_log = "\
12-03 16:02:43.628 I lyra-identity: AccountModuleImpl::UpdateAccountState :172 old uid_hash , new uid_hash \n\
12-03 16:02:48.641 E lyra-identity-account: MiAccountImpl::RefreshAccountRegion :108 get account region timeout\n";
        assert!(detect_boot_race_in_reader(broken_log.as_bytes()));

        let healthy_log = "\
12-03 19:19:16.396 I lyra-identity-account: MiAccountBase::OnAccountLogin :50 account login, account_id 27****70\n\
12-03 19:19:17.487 I lyra-identity-account: RefreshAccountRegion :92 user_base_info={\"region\":\"CN\"}\n";
        assert!(!detect_boot_race_in_reader(healthy_log.as_bytes()));

        let recovered_log = format!("{broken_log}{healthy_log}");
        assert!(!detect_boot_race_in_reader(recovered_log.as_bytes()));
    }

    #[test]
    fn formats_status_summary_with_race_warning() {
        let current = ServiceConfig {
            name: "micont_service".to_string(),
            start_mode: StartMode::Auto,
            dependencies: vec![],
        };
        let target = target_config_for(&current, true);
        let summary = format_state_summary(&current, &target, false, true);
        assert!(summary.contains("未修复"));
        assert!(summary.contains("开机账号初始化超时"));

        let fixed_summary = format_state_summary(&target, &target, true, false);
        assert!(fixed_summary.contains("已修复"));
        assert!(fixed_summary.contains("MiService"));
        assert!(fixed_summary.contains("已记录还原备份"));
    }
}
