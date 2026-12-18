//! 小米电脑管家 6.0 控制中心功能解锁。使用项目共用的 .NET 元数据读取器和文件事务。
//! 文件 API 只处理指定 DLL。三端按选择组合控制中心、设置页和手机盘组件。

pub(crate) mod settings;

use super::{PatchOutcome, PatchState, phone_drive};
use crate::{
    infra::{
        dotnet::{self, Method, MethodHeader},
        pe::PeImage,
    },
    install::{self, FileChange, FilePlan, FileSnapshot},
};
use anyhow::{Context, Result, bail, ensure};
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

/// 功能来源决定校验哪个文件，和界面中的展示列分开。未知标识交给控制中心扫描结果校验。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    ControlCenter,
    Settings,
    PhoneDrive,
}

impl Source {
    fn for_key(key: &str) -> Self {
        if key == phone_drive::FEATURE_KEY {
            Self::PhoneDrive
        } else if settings::is_key(key) {
            Self::Settings
        } else {
            Self::ControlCenter
        }
    }
}

/// 选项以扫描到的稳定键为准。显式空选择不能退回全选。
#[derive(Clone, Copy)]
pub(crate) enum Selection<'a> {
    All,
    Only(&'a [String]),
}

impl Selection<'_> {
    fn includes(self, key: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(keys) => keys.iter().any(|k| k == key),
        }
    }

    pub(crate) fn requested(self, source: Source) -> bool {
        match self {
            Self::All => true,
            Self::Only(keys) => keys.iter().any(|k| Source::for_key(k) == source),
        }
    }

    fn validate(self, source: Source, found: impl Fn(&str) -> bool) -> Result<()> {
        if let Self::Only(keys) = self {
            ensure!(!keys.is_empty(), "请先选择要操作的功能");
            for key in keys.iter().filter(|k| Source::for_key(k) == source) {
                ensure!(found(key), "当前版本没有可操作的功能 {key}，请刷新状态");
            }
        }
        Ok(())
    }
}

fn write_enabled(il: &mut [u8]) {
    let tail = il.len() - 2;
    il[..tail].fill(0);
    il[tail..].copy_from_slice(&RETURN_TRUE);
}

// 从原件重建当前选择，核对方法名、范围和完整文件，避免把其它变动一起还原。
fn validate_snapshot(file: &FileSnapshot, current: &Scan) -> Result<()> {
    file.validate_backup(|bytes| {
        let mut baseline = PeImage::parse_managed(std::mem::take(bytes))?;
        let original = scan(&baseline)?;
        ensure!(
            original.sites.len() == current.sites.len(),
            "备份中的功能列表不匹配"
        );
        for (before, now) in original.sites.iter().zip(&current.sites) {
            ensure!(
                before.name == now.name && before.code == now.code,
                "备份中的功能位置不匹配"
            );
            ensure!(!before.applied, "备份中已有补丁，无法还原 {}", before.name);
            if now.applied {
                write_enabled(&mut baseline.data[before.code.clone()]);
            }
        }
        *bytes = baseline.data;
        Ok(())
    })
}

fn edit_dll(path: &Path, selection: Selection<'_>, apply: bool) -> Result<(FileChange, Report)> {
    let snapshot = FileSnapshot::read(path)?;
    let mut file = snapshot.edit();
    let mut pe = PeImage::parse_managed(std::mem::take(&mut file.after))?;
    let scan = scan(&pe)?;
    validate_snapshot(&file.before, &scan)?;
    let Scan { sites, skipped } = scan;
    selection.validate(Source::ControlCenter, |key| {
        sites.iter().any(|s| s.name == key)
    })?;
    for pair in sites.windows(2) {
        if pair[0].code == pair[1].code {
            ensure!(
                selection.includes(&pair[0].name) == selection.includes(&pair[1].name),
                "{} 和 {} 共用方法体，请同时选择",
                pair[0].name,
                pair[1].name
            );
        }
    }
    ensure!(
        !sites.is_empty(),
        "未找到可用的 {TYPE_NAME} 机型判断方法。{}",
        skipped.join("、")
    );
    if !file.before.has_distinct_backup() && sites.iter().any(|s| s.applied) {
        // 兼容旧版整包操作：无原件且全部已应用时只读取 DLL，不给它补建备份。
        ensure!(
            apply && matches!(selection, Selection::All) && sites.iter().all(|s| s.applied),
            "缺少控制中心原始备份，无法安全修改已有补丁"
        );
    }
    let mut changed = Vec::new();
    for site in sites
        .iter()
        .filter(|s| selection.includes(&s.name) && s.applied != apply)
    {
        let il = &mut pe.data[site.code.clone()];
        if apply {
            write_enabled(il);
        } else {
            let original = &file.before.original()?[site.code.clone()];
            il.copy_from_slice(original);
        }
        changed.push(site.name.clone());
    }
    file.after = pe.data;
    let outcome = if changed.is_empty() {
        PatchOutcome::AlreadyPatched
    } else {
        PatchOutcome::Patched
    };
    Ok((
        file,
        Report {
            outcome,
            changed,
            skipped,
        },
    ))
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
    let has_original = file.has_distinct_backup();
    let pe = match PeImage::parse_managed(file.bytes().to_vec()) {
        Ok(pe) => pe,
        Err(e) => return Ok(empty(PatchState::Incompatible, vec![e.to_string()])),
    };
    let scanned = match scan(&pe) {
        Ok(scan) => scan,
        Err(e) => return Ok(empty(PatchState::Incompatible, vec![e.to_string()])),
    };
    let valid_backup = validate_snapshot(&file, &scanned).is_ok();
    let Scan { sites, skipped } = scanned;
    let eligible = sites.len();
    let applied = sites.iter().filter(|s| s.applied).count();
    let state = if !valid_backup {
        PatchState::External
    } else if eligible == 0 {
        PatchState::Incompatible
    } else if applied == 0 {
        PatchState::Original
    } else if !has_original {
        PatchState::NeedsRecovery
    } else if applied < eligible {
        PatchState::Partial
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

pub(crate) fn plan_apply(path: &Path) -> Result<FilePlan<Report>> {
    let (file, report) = edit_dll(path, Selection::All, true)?;
    Ok(FilePlan::new([file], report))
}

pub fn apply(path: &Path) -> Result<Report> {
    plan_apply(path)?.commit()
}

fn revert_dll(path: &Path) -> Result<FileChange> {
    let (file, _) = edit_dll(path, Selection::All, false)?;
    file.before.original()?;
    Ok(file)
}

pub(crate) fn plan_revert(path: &Path) -> Result<FilePlan<()>> {
    Ok(FilePlan::new([revert_dll(path)?], ()))
}

pub fn revert(path: &Path) -> Result<()> {
    plan_revert(path)?.commit()
}

pub(crate) enum DllUpdate {
    Changed(Report),
    NotSelected,
    KeepUnmanaged,
}

pub(crate) struct FeatureUpdate {
    pub dll: DllUpdate,
    pub settings: Option<Report>,
    pub phone_drive: Option<PhoneUpdate>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PhoneUpdate {
    Changed,
    Unchanged,
    Skipped(String),
}

/// 各文件在关进程前完成预检，再交给同一事务。非本工具管理的原件不能补建为备份。
pub(crate) fn plan_features(
    path: &Path,
    script: Option<&Path>,
    share: Option<&Path>,
    apply: bool,
    selection: Selection<'_>,
) -> Result<FilePlan<FeatureUpdate>> {
    if let Selection::Only(keys) = selection {
        ensure!(!keys.is_empty(), "请先选择要操作的功能");
    }
    let mut files = Vec::new();
    let settings = if !selection.requested(Source::Settings) {
        None
    } else if let Some(script) = script {
        let (file, report) =
            settings::prepare_selected(script, apply, selection).context("设置页预检失败")?;
        files.extend(file);
        Some(report)
    } else {
        ensure!(
            matches!(selection, Selection::All),
            "当前版本缺少设置页文件，请刷新状态"
        );
        None
    };
    let phone_drive = if !selection.requested(Source::PhoneDrive) {
        None
    } else if let Some(share) = share {
        use phone_drive::Preparation;
        match phone_drive::prepare_selected(share, apply).context("手机盘组件预检失败")? {
            Preparation::Change(file) => {
                files.push(file);
                Some(PhoneUpdate::Changed)
            }
            Preparation::Unchanged => Some(PhoneUpdate::Unchanged),
            Preparation::Incompatible(reason) if matches!(selection, Selection::All) => {
                Some(PhoneUpdate::Skipped(reason))
            }
            Preparation::Incompatible(reason) => bail!("手机盘组件不兼容：{reason}"),
        }
    } else {
        ensure!(
            matches!(selection, Selection::All),
            "当前版本缺少 {}，请刷新状态",
            phone_drive::TARGET_DLL,
        );
        None
    };
    let dll = if !selection.requested(Source::ControlCenter) {
        DllUpdate::NotSelected
    } else if !apply
        && matches!(selection, Selection::All)
        && !files.is_empty()
        && !install::backup_path(path).try_exists()?
    {
        DllUpdate::KeepUnmanaged
    } else {
        let (file, report) = edit_dll(path, selection, apply)?;
        if !apply && matches!(selection, Selection::All) {
            file.before.original()?;
        }
        if report.outcome == PatchOutcome::Patched || file.before.has_distinct_backup() {
            files.insert(0, file);
        }
        DllUpdate::Changed(report)
    };
    Ok(FilePlan::new(
        files,
        FeatureUpdate {
            dll,
            settings,
            phone_drive,
        },
    ))
}
