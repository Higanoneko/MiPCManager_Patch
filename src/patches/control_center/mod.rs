//! 小米电脑管家 6.0 控制中心功能解锁。使用项目共用的 .NET 元数据读取器和文件事务。
//! 文件 API 只处理指定 DLL。三端通过同一事务组合 DLL 和本版本设置页。

pub(crate) mod settings;

use super::{PatchOutcome, PatchState};
use crate::{
    infra::{
        dotnet::{self, Method, MethodHeader},
        pe::PeImage,
    },
    install::{self, FileChange, FilePlan, FileSnapshot},
};
use anyhow::{Context, Result, ensure};
use std::{ops::Range, path::Path};

pub const TARGET_DLL: &str = "XiaomiPCManager.dll";
const TYPE_NAME: &str = "DeviceModelConfig";
const STATIC_BOOL_STRING: &[u8] = &[0, 1, 2, 14];
const RETURN_TRUE: [u8; 2] = [0x17, 0x2a];

#[derive(Debug)]
pub struct CheckStatus {
    pub method: String,
    pub applied: bool,
}

#[derive(Debug)]
pub struct Status {
    pub state: PatchState,
    pub checks: Vec<CheckStatus>,
    pub skipped: Vec<String>,
}

impl Status {
    pub fn applied(&self) -> usize {
        self.checks.iter().filter(|entry| entry.applied).count()
    }
}

#[derive(Debug)]
pub struct Report {
    pub outcome: PatchOutcome,
    pub changed: Vec<String>,
    pub skipped: Vec<String>,
}

struct Site {
    name: String,
    code: Range<usize>,
    applied: bool,
}

struct Scan {
    sites: Vec<Site>,
    skipped: Vec<String>,
}

fn candidate(method: &Method<'_>) -> bool {
    method.name.starts_with("Is") && method.name.ends_with("Supported")
}

// 某些构建可能把设置页条件移入 DLL。只排除明确的驱动、固件更新或性能调节项，
// 不按 Power / Battery 等片段过滤，避免影响电量提醒之类的普通功能。
fn follows_device(name: &str) -> bool {
    matches!(
        name,
        "IsDriverSupported"
            | "IsDriverScanSupported"
            | "IsDriverManageSupported"
            | "IsDriverManagementSupported"
            | "IsDriverInstallationSupported"
            | "IsDriverUpdateSupported"
            | "IsFirmwareUpdateSupported"
            | "IsBIOSUpdateSupported"
            | "IsBiosUpdateSupported"
            | "IsBatteryPerformanceSupported"
            | "IsPerformanceModeSupported"
            | "IsPerformanceTuningSupported"
            | "IsPerformanceAdjustmentSupported"
            | "IsPowerModeSupported"
            | "IsSceneSmartPowerSavingSupported"
            | "IsTurboEngineSupported"
    )
}

fn compatible(method: &Method<'_>) -> bool {
    // MethodAttributes.Static，非 abstract/PInvoke，托管 IL、非 internalcall。
    method.attributes & 0x2410 == 0x10
        && method.impl_flags & 0x1007 == 0
        && method.signature == STATIC_BOOL_STRING
        && method.location.body_rva != 0
}

fn body(pe: &PeImage, method: &Method<'_>) -> Result<Range<usize>> {
    ensure!(
        compatible(method),
        "需要 static bool (string) 类型的托管方法"
    );
    let rva = method.location.body_rva;
    let start = pe.rva_to_offset(rva).context("方法位置无效")?;
    let header = MethodHeader::parse(&pe.data, start)?;
    ensure!(!header.more_sections, "存在异常处理或附加段");
    ensure!(
        header.max_stack >= 1 && header.code.len() >= 2,
        "方法体过短"
    );
    ensure!(
        pe.rva_range(rva, header.code.end - start).is_some(),
        "方法体跨越节边界"
    );
    ensure!(pe.data[header.code.end - 1] == 0x2a, "方法结尾不符合预期");
    Ok(header.code)
}

fn scan(pe: &PeImage) -> Result<Scan> {
    let cli = pe.cli_header()?;
    ensure!(cli[16] & 1 != 0, "不是纯 IL 程序集");
    ensure!(cli[64..72] == [0; 8], "不支持 ReadyToRun 或预编译程序集");
    let mut class = dotnet::methods(pe, TYPE_NAME)?;
    // 编译器可能复用方法体，不能连带修改同一地址上的无关方法。
    for method in &class.methods {
        if !candidate(method) || follows_device(method.name) || !compatible(method) {
            class.other_rvas.insert(method.location.body_rva);
        }
    }

    let mut sites = Vec::new();
    let mut skipped = Vec::new();
    for method in class.methods.iter().filter(|m| candidate(m)) {
        if follows_device(method.name) {
            skipped.push(format!("{}（随设备显示）", method.name));
            continue;
        }
        let code = match body(pe, method) {
            Ok(code) => code,
            Err(error) => {
                skipped.push(format!("{}（{error}）", method.name));
                continue;
            }
        };
        if class.other_rvas.contains(&method.location.body_rva) {
            skipped.push(format!("{}（与非目标方法共用方法体）", method.name));
            continue;
        }
        let il = &pe.data[code.clone()];
        let applied = il.ends_with(&RETURN_TRUE) && il[..il.len() - 2].iter().all(|&b| b == 0);
        sites.push(Site {
            name: method.name.into(),
            code,
            applied,
        });
    }
    sites.sort_by_key(|s| s.code.start);
    for pair in sites.windows(2) {
        ensure!(
            pair[0].code.end <= pair[1].code.start || pair[0].code == pair[1].code,
            "目标方法体范围异常重叠，已中止"
        );
    }
    Ok(Scan { sites, skipped })
}

fn transform(bytes: &mut Vec<u8>) -> Result<Report> {
    let mut pe = PeImage::parse_managed(std::mem::take(bytes))?;
    let Scan { sites, skipped } = scan(&pe)?;
    ensure!(
        !sites.is_empty(),
        "未找到可用的 {TYPE_NAME} 机型判断方法。{}",
        skipped.join("、")
    );
    let mut changed = Vec::new();
    for site in sites.into_iter().filter(|s| !s.applied) {
        let il = &mut pe.data[site.code];
        // 保留原长度、方法头和元数据，返回指令必须位于最后。
        let tail = il.len() - 2;
        il[..tail].fill(0);
        il[tail..].copy_from_slice(&RETURN_TRUE);
        changed.push(site.name);
    }
    *bytes = pe.data;
    let outcome = if changed.is_empty() {
        PatchOutcome::AlreadyPatched
    } else {
        PatchOutcome::Patched
    };
    Ok(Report {
        outcome,
        changed,
        skipped,
    })
}

pub fn current_state(path: &Path) -> Result<Status> {
    let empty = |state, skipped| Status {
        state,
        checks: Vec::new(),
        skipped,
    };
    if !path.try_exists()? {
        let state = if install::backup_path(path).try_exists()? {
            PatchState::NeedsRecovery
        } else {
            PatchState::Missing
        };
        return Ok(empty(state, Vec::new()));
    }
    let file = FileSnapshot::read(path)?;
    let valid_backup = file.validate_backup(transform).is_ok();
    let has_original = file.has_distinct_backup();
    let pe = match PeImage::parse_managed(file.into_bytes()) {
        Ok(pe) => pe,
        Err(e) => return Ok(empty(PatchState::Incompatible, vec![e.to_string()])),
    };
    let Scan { sites, skipped } = match scan(&pe) {
        Ok(scan) => scan,
        Err(e) => return Ok(empty(PatchState::Incompatible, vec![e.to_string()])),
    };
    let eligible = sites.len();
    let applied = sites.iter().filter(|s| s.applied).count();
    let state = if !valid_backup {
        PatchState::External
    } else if eligible == 0 {
        PatchState::Incompatible
    } else if applied == 0 {
        PatchState::Original
    } else if applied < eligible {
        PatchState::Partial
    } else if !has_original {
        PatchState::NeedsRecovery
    } else {
        PatchState::Applied
    };
    Ok(Status {
        state,
        checks: sites
            .into_iter()
            .map(|site| CheckStatus {
                method: site.name,
                applied: site.applied,
            })
            .collect(),
        skipped,
    })
}

fn apply_dll(path: &Path) -> Result<(FileChange, Report)> {
    let snapshot = FileSnapshot::read(path)?;
    snapshot.validate_backup(transform)?;
    let mut file = snapshot.edit();
    let report = transform(&mut file.after)?;
    Ok((file, report))
}

pub(crate) fn plan_apply(path: &Path) -> Result<FilePlan<Report>> {
    let (file, report) = apply_dll(path)?;
    Ok(FilePlan::new([file], report))
}

pub fn apply(path: &Path) -> Result<Report> {
    plan_apply(path)?.commit()
}

fn revert_dll(path: &Path) -> Result<FileChange> {
    let snapshot = FileSnapshot::read(path)?;
    ensure!(
        snapshot.check_original(transform)?.outcome == PatchOutcome::Patched,
        "备份已经是补丁状态，无法恢复原版"
    );
    snapshot.restore()
}

pub(crate) fn plan_revert(path: &Path) -> Result<FilePlan<()>> {
    Ok(FilePlan::new([revert_dll(path)?], ()))
}

pub fn revert(path: &Path) -> Result<()> {
    plan_revert(path)?.commit()
}

pub(crate) enum DllUpdate {
    Apply(Report),
    Revert,
    KeepUnmanaged,
}

pub(crate) struct FeatureUpdate {
    pub dll: DllUpdate,
    pub settings: Option<Report>,
}

/// 两个文件在关进程前完成预检，再交给同一事务。非本工具管理的原件不能补建为备份。
pub(crate) fn plan_features(
    path: &Path,
    script: Option<&Path>,
    apply: bool,
) -> Result<FilePlan<FeatureUpdate>> {
    let mut files = Vec::new();
    let settings = if let Some(script) = script {
        let (file, report) = settings::prepare(script, apply).context("设置页预检失败")?;
        files.extend(file);
        Some(report)
    } else {
        None
    };
    let dll = if apply {
        let (file, report) = apply_dll(path)?;
        if report.outcome == PatchOutcome::Patched || file.before.has_distinct_backup() {
            files.insert(0, file);
        }
        DllUpdate::Apply(report)
    } else if !files.is_empty() && !install::backup_path(path).try_exists()? {
        // DLL 在本次应用前已由外部工具修改时，只还原本工具已验证的设置页变更。
        DllUpdate::KeepUnmanaged
    } else {
        files.insert(0, revert_dll(path)?);
        DllUpdate::Revert
    };
    Ok(FilePlan::new(files, FeatureUpdate { dll, settings }))
}
