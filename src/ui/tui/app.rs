//! TUI 应用状态与事件循环。

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, List, ListItem, Paragraph},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mipcplus::{
    devicelist,
    i18n::{self, Lang},
    ops::{self, BroadcastMode},
};

use super::{theme, widgets};
use crate::ui::confirmation::Confirmation;

struct RunningOperation {
    label: String,
    handle: JoinHandle<(Result<Vec<String>>, ops::InstallationStatus)>,
}

// ── Tabs ───────────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Patches,
    Install,
    Uninstall,
    Log,
}

impl Tab {
    fn all() -> &'static [Tab] {
        &[Tab::Patches, Tab::Install, Tab::Uninstall, Tab::Log]
    }

    fn label(self, lang: Lang) -> &'static str {
        match self {
            Tab::Patches => i18n::tr("tui.tab.patches", lang),
            Tab::Install => i18n::tr("tui.tab.install", lang),
            Tab::Uninstall => i18n::tr("tui.tab.uninstall", lang),
            Tab::Log => i18n::tr("tui.tab.log", lang),
        }
    }

    fn next(self) -> Tab {
        let all = Self::all();
        let idx = all.iter().position(|t| *t == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    fn prev(self) -> Tab {
        let all = Self::all();
        let idx = all.iter().position(|t| *t == self).unwrap_or(0);
        all[(idx + all.len() - 1) % all.len()]
    }
}

// ── Patch row ────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum PatchRow {
    Locale,
    Continuity,
    Midrop(ops::MiDropSupport),
    ControlCenter,
    Camera,
    Hotkey,
    Audio,
    Device,
    LegacyRestore,
    Xiaoai,
}

impl PatchRow {
    fn available(features: ops::Features) -> Vec<PatchRow> {
        let mut rows = vec![Self::Locale];
        if features.continuity {
            rows.push(Self::Continuity);
        }
        if features.control_center {
            rows.push(Self::ControlCenter);
        }
        if features.midrop != ops::MiDropSupport::Hidden {
            rows.push(Self::Midrop(features.midrop));
        }
        if features.camera {
            rows.push(Self::Camera);
        }
        if features.manager {
            rows.extend([Self::Hotkey, Self::Audio]);
        }
        match features.device {
            ops::DeviceSupport::Legacy => rows.push(Self::Device),
            ops::DeviceSupport::RestoreOnly => rows.push(Self::LegacyRestore),
            ops::DeviceSupport::Unavailable => {}
        }
        if features.xiaoai {
            rows.push(Self::Xiaoai);
        }
        rows
    }

    fn label(&self, lang: Lang) -> &'static str {
        match self {
            PatchRow::Locale => i18n::tr("patch.locale.detail", lang),
            PatchRow::Continuity => i18n::tr("patch.continuity", lang),
            PatchRow::Midrop(_) => i18n::tr("patch.midrop", lang),
            PatchRow::ControlCenter => i18n::tr("patch.control.detail", lang),
            PatchRow::Camera => i18n::tr("patch.camera.detail", lang),
            PatchRow::Hotkey => i18n::tr("patch.hotkey.detail", lang),
            PatchRow::Audio => i18n::tr("patch.audio.detail", lang),
            PatchRow::LegacyRestore => i18n::tr("patch.legacy.restore", lang),
            PatchRow::Device => i18n::tr("patch.device.detail", lang),
            PatchRow::Xiaoai => i18n::tr("patch.xiaoai.detail", lang),
        }
    }

    fn desc(&self, lang: Lang) -> &'static str {
        match self {
            PatchRow::Locale => i18n::tr("patch.locale.desc", lang),
            PatchRow::Continuity => i18n::tr("patch.continuity.desc", lang),
            PatchRow::Midrop(support) => i18n::tr(support.hint_key(), lang),
            PatchRow::ControlCenter => i18n::tr("patch.control.desc", lang),
            PatchRow::Camera => i18n::tr("patch.camera.desc", lang),
            PatchRow::Hotkey => i18n::tr("patch.hotkey.desc", lang),
            PatchRow::Audio => i18n::tr("patch.audio.desc", lang),
            PatchRow::LegacyRestore => i18n::tr("patch.legacy.restore.desc", lang),
            PatchRow::Device => i18n::tr("patch.device.desc", lang),
            PatchRow::Xiaoai => i18n::tr("patch.xiaoai.desc", lang),
        }
    }

    fn btn_labels(&self, lang: Lang) -> Vec<String> {
        match self {
            PatchRow::ControlCenter => vec![i18n::tr("control.choose", lang).to_owned()],
            PatchRow::Midrop(support) => support
                .action()
                .into_iter()
                .map(|action| i18n::tr(action.label_key(), lang).to_owned())
                .collect(),
            PatchRow::LegacyRestore => vec![i18n::tr("btn.revert", lang).to_owned()],
            PatchRow::Audio => vec![
                i18n::tr("btn.wifi", lang).to_string(),
                i18n::tr("btn.lan", lang).to_string(),
                i18n::tr("btn.revert", lang).to_string(),
            ],
            _ => vec![
                i18n::tr("btn.apply", lang).to_string(),
                i18n::tr("btn.revert", lang).to_string(),
            ],
        }
    }

    fn btn_execute(self, idx: usize, app: &mut App) {
        let lang = app.lang;
        match (self, idx) {
            (PatchRow::Midrop(support), 0) => match support.action() {
                Some(ops::MiDropAction::Trust) => {
                    match ops::prepare_midrop_trust() {
                        Ok(Some(plan)) => {
                            app.confirmation_visible = false;
                            app.confirm_mode = Some(Confirmation::Trust(plan));
                        }
                        Ok(None) => {
                            app.log.push(i18n::tr("midrop.trust.already", lang).into());
                            app.refresh_status();
                        }
                        Err(error) => app.log.push(format!("✗ {error:#}")),
                    }
                    app.log_offset = 0;
                }
                Some(ops::MiDropAction::Add | ops::MiDropAction::Migrate) => {
                    app.start_operation(i18n::tr("op.midrop.apply", lang).into(), ops::apply_midrop)
                }
                Some(ops::MiDropAction::Remove) => app.start_operation(
                    i18n::tr("op.midrop.revert", lang).into(),
                    ops::revert_midrop,
                ),
                None => {}
            },
            (PatchRow::Locale, 0) => {
                let label = i18n::tr("tui.op.locale.apply", lang).to_string();
                let region = app.region.clone();
                app.start_operation(label, move || ops::apply_locale(None, &region, true, false));
            }
            (PatchRow::Locale, 1) => {
                let label = i18n::tr("tui.op.locale.revert", lang).to_string();
                app.start_operation(label, || ops::revert_locale(None, true, false));
            }
            (PatchRow::Continuity, 0) => {
                let no_restart = !app.restart_continuity;
                let guard = app.logon_guard;
                app.start_operation(i18n::tr("op.continuity.apply", lang).into(), move || {
                    ops::apply_continuity(None, no_restart, guard)
                });
            }
            (PatchRow::Continuity, 1) => {
                let no_restart = !app.restart_continuity;
                app.start_operation(i18n::tr("op.continuity.revert", lang).into(), move || {
                    ops::revert_continuity(None, no_restart)
                });
            }
            (PatchRow::ControlCenter, 0) => {
                app.control_menu = Some(ControlMenu {
                    cursor: 0,
                    selected: vec![false; app.controls.len()],
                });
            }
            (PatchRow::Camera, 0) => {
                let label = i18n::tr("tui.op.camera.apply", lang).to_string();
                app.start_operation(label, || ops::apply_camera(None, false));
            }
            (PatchRow::Camera, 1) => {
                let label = i18n::tr("tui.op.camera.revert", lang).to_string();
                app.start_operation(label, || ops::revert_camera(None, false));
            }
            (PatchRow::Hotkey, 0) => {
                let label = i18n::tr("tui.op.hotkey.apply", lang).to_string();
                app.start_operation(label, || ops::apply_mouse_hotkeys(None, false));
            }
            (PatchRow::Hotkey, 1) => {
                let label = i18n::tr("tui.op.hotkey.revert", lang).to_string();
                app.start_operation(label, || ops::revert_mouse_hotkeys(None, false));
            }
            (PatchRow::Audio, 0) => {
                let label = i18n::tr("tui.op.audio.wifi", lang).to_string();
                app.start_operation(label, || {
                    ops::apply_audio(BroadcastMode::Wireless, None, false)
                });
            }
            (PatchRow::Audio, 1) => {
                let label = i18n::tr("tui.op.audio.lan", lang).to_string();
                app.start_operation(label, || {
                    ops::apply_audio(BroadcastMode::Wired, None, false)
                });
            }
            (PatchRow::Audio, 2) => {
                let label = i18n::tr("tui.op.audio.revert", lang).to_string();
                app.start_operation(label, || ops::revert_audio(None, false));
            }
            (PatchRow::Device, 0) => {
                let model = app.current_device_model().to_string();
                let label = i18n::tr("tui.op.device.apply", lang).replace("{model}", &model);
                app.start_operation(label, move || ops::apply_device(&model, None, false));
            }
            (PatchRow::Device, 1) | (PatchRow::LegacyRestore, 0) => {
                let label = i18n::tr("tui.op.device.revert", lang).to_string();
                app.start_operation(label, || ops::revert_device(None, false));
            }
            (PatchRow::Xiaoai, 0) => {
                let label = i18n::tr("tui.op.xiaoai.apply", lang).to_string();
                app.start_operation(label, || ops::apply_xiaoai(None, false));
            }
            (PatchRow::Xiaoai, 1) => {
                let label = i18n::tr("tui.op.xiaoai.revert", lang).to_string();
                app.start_operation(label, || ops::revert_xiaoai(None, false));
            }
            _ => {}
        }
    }
}

// ── Uninstall row ────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum UninstallRow {
    Msix,
    Product,
}

impl UninstallRow {
    fn all() -> &'static [UninstallRow] {
        &[UninstallRow::Msix, UninstallRow::Product]
    }

    fn label(&self, lang: Lang) -> &'static str {
        match self {
            UninstallRow::Msix => i18n::tr("tui.op.uninstall.msix", lang),
            UninstallRow::Product => i18n::tr("tui.op.uninstall.product", lang),
        }
    }
}

// ── Overlay modes ────────────────────────────────────────────────
struct InputMode {
    target: PatchRow,
    buffer: String,
}

// ── App state ────────────────────────────────────────────────────
struct ControlMenu {
    cursor: usize,
    selected: Vec<bool>,
}

pub struct App {
    controls: Vec<ops::ControlFeature>,
    control_menu: Option<ControlMenu>,
    lang: Lang,

    tab: Tab,
    rows: Vec<PatchRow>,
    patch_idx: usize,
    patch_btn_idx: usize,
    installers: Vec<ops::InstallerCandidate>,
    install_idx: usize,
    uninstall_idx: usize,
    log_offset: usize,

    restart_continuity: bool,
    logon_guard: bool,
    region: String,
    device_preset_idx: usize,
    custom_device_model: Option<String>,

    input_mode: Option<InputMode>,
    confirm_mode: Option<Confirmation>,
    confirmation_visible: bool,

    load_status: fn() -> ops::InstallationStatus,
    status_lines: Vec<String>,
    full_features: bool,

    log: Vec<String>,
    operation: Option<RunningOperation>,
}

impl App {
    pub fn new(lang: Lang, load_status: fn() -> ops::InstallationStatus) -> Self {
        let mut app = Self {
            lang,
            tab: Tab::Patches,
            rows: Vec::new(),
            patch_idx: 0,
            patch_btn_idx: 0,
            controls: Vec::new(),
            control_menu: None,
            installers: Vec::new(),
            install_idx: 0,
            uninstall_idx: 0,
            log_offset: 0,
            restart_continuity: true,
            logon_guard: true,
            region: "CN".into(),
            device_preset_idx: 0,
            custom_device_model: None,
            input_mode: None,
            confirm_mode: None,
            confirmation_visible: false,
            load_status,
            status_lines: Vec::new(),
            full_features: false,
            log: Vec::new(),
            operation: None,
        };
        app.refresh_status();
        app
    }

    // ── Public: Event loop ─────────────────────────────────────
    pub fn run_loop(
        &mut self,
        terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    ) -> Result<()> {
        let tick = Duration::from_millis(50);
        'draw: loop {
            terminal.draw(|f| self.render(f))?;
            // 空闲时阻塞等待按键或窗口变化，只有后台任务在运行时才轮询。
            while self.operation.is_some() && !event::poll(tick)? {
                self.poll_operation();
                if self.operation.is_none() {
                    continue 'draw;
                }
            }
            if let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
                && !(key.kind == KeyEventKind::Repeat
                    && matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')))
                && !self.handle_key(key.code)
            {
                return Ok(());
            }
            self.poll_operation();
        }
    }

    // ── Keyboard ───────────────────────────────────────────────
    fn handle_key(&mut self, code: KeyCode) -> bool {
        // 安装未结束时也能取走当前诊断，不启动第二个后台任务。
        if matches!(code, KeyCode::Char('e' | 'E'))
            && matches!(self.tab, Tab::Log | Tab::Install)
            && self.input_mode.is_none()
            && self.confirm_mode.is_none()
        {
            self.export_debug_log(ops::patcher_dir());
            return true;
        }
        if self.operation.is_some() {
            return true;
        }
        if self.control_menu.is_some() {
            self.handle_control_key(code);
            return true;
        }
        if self.input_mode.is_some() {
            return self.handle_input_key(code);
        }
        if self.confirm_mode.is_some() {
            return self.handle_confirm_key(code);
        }

        match code {
            KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => return false,
            KeyCode::Tab => {
                self.tab = self.tab.next();
                self.patch_btn_idx = 0;
                return true;
            }
            KeyCode::BackTab => {
                self.tab = self.tab.prev();
                self.patch_btn_idx = 0;
                return true;
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                self.refresh_status();
                self.log.extend(self.status_lines.iter().cloned());
                self.log_offset = 0;
                self.tab = Tab::Log;
                return true;
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_status();
                return true;
            }
            _ => {}
        }

        match self.tab {
            Tab::Patches => self.handle_patches_key(code),
            Tab::Uninstall => self.handle_uninstall_key(code),
            Tab::Log => self.handle_log_key(code),
            Tab::Install => self.handle_install_key(code),
        }
        true
    }

    fn handle_input_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Esc => self.input_mode = None,
            KeyCode::Enter => {
                if let Some(input) = self.input_mode.take() {
                    if input.target == PatchRow::Locale {
                        match ops::normalize_region(&input.buffer) {
                            Ok(region) => self.region = region,
                            Err(_) => {
                                self.log.push(i18n::tr("region.invalid", self.lang).into());
                                self.log_offset = 0;
                            }
                        }
                        return true;
                    }
                    let model = input.buffer.trim().to_string();
                    if !model.is_empty() && input.target == PatchRow::Device {
                        self.custom_device_model = Some(model.clone());
                        self.log.push(
                            i18n::tr("tui.log.model.set", self.lang).replace("{model}", &model),
                        );
                        self.log_offset = 0;
                    }
                }
            }
            KeyCode::Backspace => {
                if let Some(ref mut input) = self.input_mode {
                    input.buffer.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(ref mut input) = self.input_mode {
                    input.buffer.push(c);
                }
            }
            _ => {}
        }
        true
    }

    fn handle_confirm_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') if self.confirmation_visible => {
                if let Some(plan) = self.confirm_mode.take() {
                    let key = match plan {
                        Confirmation::Uninstall(_) => "tui.op.uninstall.product",
                        Confirmation::Trust(_) => "op.midrop.trust",
                    };
                    self.start_operation(i18n::tr(key, self.lang).into(), move || plan.execute());
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.confirm_mode = None;
            }
            _ => {}
        }
        true
    }

    fn handle_patches_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => {
                if self.patch_idx > 0 {
                    self.patch_idx -= 1;
                    self.patch_btn_idx = 0;
                }
            }
            KeyCode::Down => {
                if self.patch_idx < self.rows.len() - 1 {
                    self.patch_idx += 1;
                    self.patch_btn_idx = 0;
                }
            }
            KeyCode::Left => {
                if self.patch_btn_idx > 0 {
                    self.patch_btn_idx -= 1;
                }
            }
            KeyCode::Right => {
                let patch = self.rows[self.patch_idx];
                let max = patch.btn_labels(self.lang).len().saturating_sub(1);
                if self.patch_btn_idx < max {
                    self.patch_btn_idx += 1;
                }
            }
            KeyCode::Enter => {
                let patch = self.rows[self.patch_idx];
                patch.btn_execute(self.patch_btn_idx, self);
            }
            KeyCode::Char('n' | 'N') if self.rows[self.patch_idx] == PatchRow::Continuity => {
                self.restart_continuity = !self.restart_continuity;
            }
            KeyCode::Char('g' | 'G') if self.rows[self.patch_idx] == PatchRow::Continuity => {
                self.logon_guard = !self.logon_guard;
            }
            KeyCode::Char('m') | KeyCode::Char('M') => self.cycle_preset(),
            KeyCode::Char('c') | KeyCode::Char('C') => {
                let patch = self.rows[self.patch_idx];
                if matches!(patch, PatchRow::Device | PatchRow::Locale) {
                    self.input_mode = Some(InputMode {
                        target: patch,
                        buffer: String::new(),
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_uninstall_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up => {
                if self.uninstall_idx > 0 {
                    self.uninstall_idx -= 1;
                }
            }
            KeyCode::Down => {
                if self.uninstall_idx < UninstallRow::all().len() - 1 {
                    self.uninstall_idx += 1;
                }
            }
            KeyCode::Enter => match UninstallRow::all()[self.uninstall_idx] {
                UninstallRow::Msix => {
                    let label = i18n::tr("tui.op.uninstall.msix", self.lang).to_string();
                    self.start_operation(label, || ops::uninstall_msix(false));
                }
                UninstallRow::Product => match ops::prepare_uninstall_product() {
                    Ok(plan) => {
                        self.confirmation_visible = false;
                        self.confirm_mode = Some(Confirmation::Uninstall(plan));
                    }
                    Err(e) => {
                        self.log.push(
                            i18n::tr("tui.log.uninstall.fetch.error", self.lang)
                                .replace("{error}", &format!("{e:#}")),
                        );
                        self.log_offset = 0;
                    }
                },
            },
            _ => {}
        }
    }

    fn handle_control_key(&mut self, code: KeyCode) {
        let Some(menu) = &mut self.control_menu else {
            return;
        };
        let last = self.controls.len().saturating_sub(1);
        match code {
            KeyCode::Esc => self.control_menu = None,
            KeyCode::Up | KeyCode::Char('k') => menu.cursor = menu.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => menu.cursor = (menu.cursor + 1).min(last),
            KeyCode::Home => menu.cursor = 0,
            KeyCode::End => menu.cursor = last,
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(value) = menu.selected.get_mut(menu.cursor) {
                    *value = !*value;
                }
            }
            KeyCode::Char('s' | 'S') => {
                let select = !menu.selected.iter().all(|&v| v);
                menu.selected.fill(select);
            }
            KeyCode::Char(ch @ ('a' | 'A' | 'r' | 'R')) => {
                let keys: Vec<_> = self
                    .controls
                    .iter()
                    .zip(&menu.selected)
                    .filter(|(_, selected)| **selected)
                    .map(|(c, _)| c.key.clone())
                    .collect();
                if keys.is_empty() {
                    return;
                }
                self.control_menu = None;
                let apply = ch.eq_ignore_ascii_case(&'a');
                let title = if apply {
                    "op.control.apply"
                } else {
                    "op.control.revert"
                };
                self.start_operation(i18n::tr(title, self.lang).into(), move || {
                    ops::update_selected_features(None, false, &keys, apply)
                });
            }
            _ => {}
        }
    }

    fn handle_install_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.install_idx = self.install_idx.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.install_idx =
                    (self.install_idx + 1).min(self.installers.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                if let Some(candidate) = self.installers.get(self.install_idx).cloned() {
                    let label = format!(
                        "{} · {} · {}",
                        i18n::tr("install.wait", self.lang),
                        candidate.family.label_for(&candidate.path, self.lang),
                        candidate.path.display()
                    );
                    self.start_operation(label, move || candidate.family.install(&candidate.path));
                }
            }
            _ => {}
        }
    }

    fn export_debug_log(&mut self, dir: Result<std::path::PathBuf>) {
        match dir
            .and_then(|dir| ops::export_debug_log(&dir.join(ops::debug_log_filename()), self.lang))
        {
            Ok(lines) => self.log.extend(lines),
            Err(error) => self.log.push(format!(
                "✗ {} · {error:#}",
                i18n::tr("debug.failed", self.lang)
            )),
        }
        self.log_offset = 0;
    }

    fn handle_log_key(&mut self, code: KeyCode) {
        // 每次绘制按实际终端宽度校正最大偏移。
        self.log_offset = match code {
            KeyCode::Up | KeyCode::Char('k') => self.log_offset.saturating_add(1),
            KeyCode::Down | KeyCode::Char('j') => self.log_offset.saturating_sub(1),
            KeyCode::PageUp => self.log_offset.saturating_add(10),
            KeyCode::PageDown => self.log_offset.saturating_sub(10),
            KeyCode::Home => usize::MAX,
            KeyCode::End => 0,
            _ => self.log_offset,
        };
    }

    // ── Helpers ────────────────────────────────────────────────
    fn current_device_model(&self) -> &str {
        self.custom_device_model
            .as_deref()
            .unwrap_or_else(|| devicelist::devices()[self.device_preset_idx].code.as_str())
    }

    fn cycle_preset(&mut self) {
        let patch = self.rows[self.patch_idx];
        let lang = self.lang;
        if patch == PatchRow::Device {
            self.custom_device_model = None;
            let devices = devicelist::devices();
            self.device_preset_idx = (self.device_preset_idx + 1) % devices.len();
            let device = &devices[self.device_preset_idx];
            self.log.push(
                i18n::tr("tui.log.model.switch", lang)
                    .replace("{code}", &device.code)
                    .replace("{name}", &device.name),
            );
            self.log_offset = 0;
        }
    }

    fn refresh_status(&mut self) {
        self.set_status((self.load_status)());
    }

    fn set_status(&mut self, status: ops::InstallationStatus) {
        self.control_menu = None;
        self.controls = status.controls;
        self.rows = PatchRow::available(status.features);
        self.patch_idx = self.patch_idx.min(self.rows.len().saturating_sub(1));
        self.patch_btn_idx = self.patch_btn_idx.min(
            self.rows[self.patch_idx]
                .btn_labels(self.lang)
                .len()
                .saturating_sub(1),
        );
        let selected = self.installers.get(self.install_idx);
        self.install_idx = selected
            .and_then(|entry| status.installers.iter().position(|c| c == entry))
            .unwrap_or(0);
        self.installers = status.installers;
        self.status_lines = status.lines;
        self.full_features = status.features.manager;
    }

    fn start_operation(
        &mut self,
        label: String,
        action: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
    ) {
        if self.operation.is_some() {
            return;
        }
        let load_status = self.load_status;
        self.log.push(format!("—— {label} ——"));
        let worker = thread::Builder::new()
            .name("mipcm-tui-operation".into())
            .spawn(move || (action(), load_status()));
        match worker {
            Ok(handle) => self.operation = Some(RunningOperation { label, handle }),
            Err(error) => self.log.push(format!("✗ {label} · {error}")),
        }
        self.log_offset = 0;
    }

    fn poll_operation(&mut self) {
        if self
            .operation
            .as_ref()
            .is_some_and(|active| active.handle.is_finished())
        {
            self.finish_operation();
        }
    }

    fn finish_operation(&mut self) {
        let Some(RunningOperation { label, handle }) = self.operation.take() else {
            return;
        };
        match handle.join() {
            Ok((result, status)) => {
                self.set_status(status);
                match result {
                    Ok(lines) => {
                        self.log.extend(lines);
                        self.log.push(format!("✓ {label}"));
                    }
                    Err(error) => self.log.push(format!("✗ {label} · {error:#}")),
                }
            }
            Err(_) => self.log.push(format!(
                "✗ {label} · {}",
                i18n::tr("tui.log.worker.failed", self.lang)
            )),
        }
        self.log_offset = 0;
    }

    // ── Rendering ──────────────────────────────────────────────
    fn render(&mut self, f: &mut Frame) {
        let area = f.area();
        let bg = Block::default().style(Style::default().bg(theme::BG));
        f.render_widget(bg, area);
        if let Some(menu) = &self.control_menu {
            return self.render_controls(f, area, menu);
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(if self.tab == Tab::Log || area.height < 16 {
                    0
                } else {
                    5
                }),
                Constraint::Length(1),
            ])
            .split(area);

        self.render_header(f, chunks[0]);
        let tab_labels: Vec<&str> = Tab::all().iter().map(|t| t.label(self.lang)).collect();
        widgets::draw_tabs(f, chunks[1], &tab_labels, self.tab as usize);

        match self.tab {
            Tab::Patches => self.render_patches(f, chunks[2]),
            Tab::Install => self.render_install(f, chunks[2]),
            Tab::Uninstall => self.render_uninstall(f, chunks[2]),
            Tab::Log => widgets::draw_log(
                f,
                chunks[2],
                &self.log,
                Some(&mut self.log_offset),
                self.lang,
            ),
        }

        widgets::draw_log(f, chunks[3], &self.log, None, self.lang);

        self.render_shortcuts(f, chunks[4]);
        if let Some(ref confirm) = self.confirm_mode {
            self.confirmation_visible = widgets::draw_confirm_overlay(
                f,
                area,
                i18n::tr("tui.overlay.confirm", self.lang),
                &confirm.description(self.lang),
                i18n::tr("tui.overlay.confirm.yn", self.lang),
                i18n::tr("tui.overlay.resize", self.lang),
            );
        }
        if let Some(ref input) = self.input_mode {
            let target_label = match input.target {
                PatchRow::Locale => i18n::tr("region.input", self.lang),
                PatchRow::Device => i18n::tr("tui.input.device", self.lang),
                _ => "",
            };
            let title =
                i18n::tr("tui.overlay.input.title", self.lang).replace("{target}", target_label);
            widgets::draw_input_overlay(
                f,
                area,
                &title,
                &input.buffer,
                i18n::tr("tui.overlay.input.hint", self.lang),
            );
        }
    }

    fn render_header(&self, f: &mut Frame, area: Rect) {
        let title = format!(" MIPCPlus v{}", env!("CARGO_PKG_VERSION"));
        let mut title_spans = vec![Span::styled(title, theme::header_title())];

        if let Some(operation) = &self.operation {
            title_spans.push(Span::styled(
                format!("  ⏳ {}…", operation.label),
                Style::default().fg(theme::YELLOW).bg(theme::ACCENT_DIM),
            ));
        }

        f.render_widget(
            Paragraph::new(Line::from(title_spans)),
            Rect::new(area.x, area.y, area.width, 1),
        );

        let status_icon = if self.full_features {
            Span::styled(
                format!(" ✓ {} ", i18n::tr("tui.header.ready", self.lang)),
                theme::header_status_icon(true),
            )
        } else {
            Span::styled(
                format!(" ⚠ {} ", i18n::tr("tui.header.limited", self.lang)),
                theme::header_status_icon(false),
            )
        };

        let ver_short = concat!("v", env!("CARGO_PKG_VERSION"));
        let right_line = Line::from(vec![
            Span::styled(
                format!(" {ver_short} "),
                Style::default().fg(theme::MUTED).bg(theme::ACCENT_DIM),
            ),
            status_icon,
        ]);
        let right_w = right_line.width() as u16;
        f.render_widget(
            Paragraph::new(right_line).alignment(Alignment::Right),
            Rect::new(
                area.x + area.width.saturating_sub(right_w),
                area.y,
                right_w,
                1,
            ),
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                "─".repeat(area.width as usize),
                Style::default().fg(theme::ACCENT).bg(theme::ACCENT_DIM),
            )])),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }

    fn render_patches(&self, f: &mut Frame, area: Rect) {
        let block = widgets::draw_content_block(i18n::tr("section.patches", self.lang), true);
        let inner = block.inner(area);
        f.render_widget(block, area);

        let row_h = 4u16;
        let visible = inner.height as usize / row_h as usize;

        let scroll = if self.rows.len() > visible {
            self.patch_idx.saturating_sub(visible.saturating_sub(1))
        } else {
            0
        };

        for (i, patch) in self.rows.iter().enumerate().skip(scroll) {
            let row_y = inner.y + ((i - scroll) as u16 * row_h);
            if row_y + row_h > inner.y + inner.height {
                break;
            }
            let row_area = Rect::new(inner.x, row_y, inner.width, row_h);
            self.render_one_patch_row(f, row_area, patch, i);
        }
    }

    fn render_one_patch_row(&self, f: &mut Frame, area: Rect, patch: &PatchRow, idx: usize) {
        let is_sel = idx == self.patch_idx;
        let lang = self.lang;
        let labels = patch.btn_labels(lang);
        let btns: Vec<(bool, &str)> = labels.iter().map(|l| (true, l.as_str())).collect();

        let extra = if is_sel {
            match patch {
                PatchRow::Continuity => {
                    let checked = |flag| if flag { "[x]" } else { "[ ]" };
                    vec![Line::from(Span::styled(
                        format!(
                            "  N {} {}   G {} {}",
                            checked(self.restart_continuity),
                            i18n::tr("continuity.restart", lang),
                            checked(self.logon_guard),
                            i18n::tr("continuity.guard", lang)
                        ),
                        theme::item_hint(),
                    ))]
                }
                PatchRow::Locale => vec![Line::from(Span::styled(
                    i18n::tr("region.shortcut", lang).replace("{region}", &self.region),
                    theme::item_hint(),
                ))],
                PatchRow::Device => {
                    let model = self.current_device_model();
                    let preset = &devicelist::devices()[self.device_preset_idx];
                    let c = if self.custom_device_model.is_some() {
                        i18n::tr("tui.model.custom", lang)
                    } else {
                        ""
                    };
                    vec![Line::from(vec![
                        Span::styled(
                            format!(
                                "  {}: {model} · {}{c}",
                                i18n::tr("tui.model.preset", lang),
                                preset.name
                            ),
                            Style::default().fg(theme::CYAN),
                        ),
                        Span::styled(
                            format!("  {}", i18n::tr("tui.shortcuts.model.hint", lang)),
                            theme::item_hint(),
                        ),
                    ])]
                }
                _ => vec![],
            }
        } else {
            vec![]
        };

        widgets::draw_patch_row(
            area,
            f,
            patch.label(lang),
            patch.desc(lang),
            is_sel,
            &btns,
            if is_sel { self.patch_btn_idx } else { 0 },
            if extra.is_empty() { None } else { Some(&extra) },
        );
    }

    fn render_controls(&self, f: &mut Frame, area: Rect, menu: &ControlMenu) {
        let tr = |key| i18n::tr(key, self.lang);
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .areas(area);
        let count = menu.selected.iter().filter(|&&v| v).count();
        let title = format!(
            " {}    {} {count}/{}",
            tr("patch.control.detail"),
            tr("control.count"),
            self.controls.len()
        );
        f.render_widget(Paragraph::new(title).style(theme::header_title()), header);
        f.render_widget(
            Paragraph::new(tr("control.keys"))
                .style(theme::shortcut_bar())
                .wrap(ratatui::widgets::Wrap { trim: true }),
            footer,
        );
        if self.controls.is_empty() {
            f.render_widget(
                Paragraph::new(tr("control.empty")).style(theme::item_hint()),
                body,
            );
            return;
        }
        let items = self
            .controls
            .iter()
            .zip(&menu.selected)
            .map(|(feature, &selected)| {
                let mark = if selected { "[x]" } else { "[ ]" };
                let state = tr(if feature.applied {
                    "control.on"
                } else {
                    "control.off"
                });
                let group = tr(if feature.settings {
                    "control.settings"
                } else {
                    "control.center"
                });
                let label = feature.label(self.lang);
                let row = if body.width < 64 {
                    format!("{mark} {state}  {label}")
                } else {
                    format!("{mark} {state}  {label}  ·  {group}")
                };
                ListItem::new(row).style(if selected {
                    Style::default().fg(theme::CYAN)
                } else {
                    theme::item_normal()
                })
            });
        let mut state = ratatui::widgets::ListState::default().with_selected(Some(menu.cursor));
        f.render_stateful_widget(
            List::new(items)
                .highlight_style(theme::item_selected())
                .highlight_symbol("› "),
            body,
            &mut state,
        );
    }

    fn render_install(&self, f: &mut Frame, area: Rect) {
        let block = widgets::draw_content_block(i18n::tr("section.install", self.lang), true);
        let inner = block.inner(area);
        f.render_widget(block, area);

        let lang = self.lang;
        let [title, list, hints] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(2),
            Constraint::Max(6),
        ])
        .areas(inner);
        let heading = if self.installers.is_empty() {
            "install.local.empty"
        } else {
            "install.local.choose"
        };
        f.render_widget(
            Paragraph::new(i18n::tr(heading, lang)).style(theme::item_hint()),
            title,
        );
        let items = self.installers.iter().map(|entry| {
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let color = match entry.family {
                ops::InstallerFamily::Manager => theme::CYAN,
                ops::InstallerFamily::Xiaoai => theme::PURPLE,
            };
            ListItem::new(format!(
                "{name}  ·  {}",
                entry.family.label_for(&entry.path, lang)
            ))
            .style(Style::default().fg(color))
        });
        let mut selection = ratatui::widgets::ListState::default()
            .with_selected((!self.installers.is_empty()).then_some(self.install_idx));
        f.render_stateful_widget(
            List::new(items)
                .highlight_style(theme::item_selected())
                .highlight_symbol("› "),
            list,
            &mut selection,
        );
        let lines = [
            "tui.install.title",
            "tui.install.hint.cmd1",
            "tui.install.hint.cmd2",
            "tui.install.hint.xiaoai1",
            "tui.install.hint.xiaoai2",
            "tui.install.desc",
        ]
        .map(|key| Line::from(i18n::tr(key, lang)));
        f.render_widget(
            Paragraph::new(lines.to_vec()).style(theme::item_hint()),
            hints,
        );
    }

    fn render_uninstall(&self, f: &mut Frame, area: Rect) {
        let block = widgets::draw_content_block(i18n::tr("section.uninstall", self.lang), true);
        let inner = block.inner(area);
        f.render_widget(block, area);

        let lang = self.lang;
        let items: Vec<ListItem> = UninstallRow::all()
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let is_sel = i == self.uninstall_idx;
                let style = if is_sel {
                    theme::item_selected()
                } else {
                    theme::item_normal()
                };
                let marker = if is_sel { "▸" } else { " " };
                let desc = match row {
                    UninstallRow::Msix => i18n::tr("tui.uninstall.msix.desc", lang),
                    UninstallRow::Product => i18n::tr("tui.uninstall.product.desc", lang),
                };
                ListItem::new(vec![
                    Line::from(Span::styled(format!("{marker} {}", row.label(lang)), style)),
                    Line::from(Span::styled(format!("   {desc}"), theme::item_hint())),
                    Line::from(""),
                ])
            })
            .collect();

        f.render_widget(List::new(items), inner);
    }

    fn render_shortcuts(&self, f: &mut Frame, area: Rect) {
        let lang = self.lang;
        let text = if self.operation.is_some() && matches!(self.tab, Tab::Log | Tab::Install) {
            i18n::tr("debug.wait", lang)
        } else if self.input_mode.is_some() {
            i18n::tr("tui.shortcuts.input", lang)
        } else if self.confirm_mode.is_some() {
            return;
        } else {
            match self.tab {
                Tab::Patches => i18n::tr("tui.shortcuts.patches", lang),
                Tab::Install => i18n::tr("tui.shortcuts.install", lang),
                Tab::Uninstall => i18n::tr("tui.shortcuts.uninstall", lang),
                Tab::Log => i18n::tr("tui.shortcuts.log", lang),
            }
        };

        f.render_widget(
            Paragraph::new(text)
                .style(theme::shortcut_bar())
                .alignment(Alignment::Center),
            area,
        );
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // 即使终端读写失败，也要等后台文件事务和服务恢复结束。
        if let Some(active) = self.operation.take() {
            let _ = active.handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn missing_midrop_payload_keeps_reason_visible_without_an_action() {
        let mut app = App::new(Lang::Zh, || ops::InstallationStatus {
            features: ops::Features {
                midrop: ops::MiDropSupport::MissingPayload,
                ..Default::default()
            },
            ..Default::default()
        });
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Right);
        app.handle_key(KeyCode::Enter);
        assert!(app.operation.is_none());
        let mut terminal = Terminal::new(TestBackend::new(115, 30)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        // ratatui 的宽字符在测试缓冲中占两个单元，后一格为空格。
        let text = screen_text(&terminal).replace(' ', "");
        assert!(text.contains("未内嵌MiDropExt"), "实际内容为 {text}");
    }

    #[test]
    fn share_menu_can_be_restored_after_the_client_is_uninstalled() {
        use ops::MiDropSupport::*;
        for support in [
            Available,
            Migrate,
            Restore,
            Legacy,
            InvalidCertificate,
            NeedsCertificate,
            MissingPayload,
        ] {
            let rows = PatchRow::available(ops::Features {
                midrop: support,
                ..Default::default()
            });
            let row = PatchRow::Midrop(support);
            assert!(rows.contains(&row));
            let labels = row.btn_labels(Lang::Zh);
            let expected = match support {
                Available => vec!["添加入口"],
                Migrate => vec!["迁移入口"],
                NeedsCertificate => vec!["安装证书"],
                Restore => vec!["移除入口"],
                _ => vec![],
            };
            assert_eq!(labels, expected, "{support:?}");
            assert_eq!(row.btn_labels(Lang::En).len(), expected.len());
        }
    }

    #[test]
    #[cfg(midrop_self_signed)]
    fn trusting_a_signer_requires_a_visible_prompt_and_an_explicit_y() {
        if ops::prepare_midrop_trust().unwrap().is_none() {
            return; // Already trusted on this machine, never change it during tests.
        }
        let mut app = App::new(Lang::Zh, || ops::InstallationStatus {
            features: ops::Features {
                midrop: ops::MiDropSupport::NeedsCertificate,
                ..Default::default()
            },
            ..Default::default()
        });
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Right);
        app.handle_key(KeyCode::Enter);
        assert!(matches!(app.confirm_mode, Some(Confirmation::Trust(_))));
        let mut terminal = Terminal::new(TestBackend::new(24, 8)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert!(!app.confirmation_visible);
        app.handle_key(KeyCode::Char('y'));
        assert!(app.confirm_mode.is_some() && app.operation.is_none());
        let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert!(app.confirmation_visible);
        assert!(screen_text(&terminal).contains("SHA-256"));
        app.handle_key(KeyCode::Enter);
        assert!(app.confirm_mode.is_some() && app.operation.is_none());
        app.handle_key(KeyCode::Esc);
        assert!(app.confirm_mode.is_none() && app.operation.is_none());
    }

    #[test]
    fn only_legacy_managers_show_the_model_selector() {
        for support in [
            ops::DeviceSupport::Unavailable,
            ops::DeviceSupport::Legacy,
            ops::DeviceSupport::RestoreOnly,
        ] {
            let legacy = support == ops::DeviceSupport::Legacy;
            let rows = PatchRow::available(ops::Features {
                manager: true,
                device: support,
                control_center: !legacy,
                camera: legacy,
                ..Default::default()
            });
            assert_eq!(rows.contains(&PatchRow::Device), legacy);
            assert_eq!(
                rows.contains(&PatchRow::LegacyRestore),
                support == ops::DeviceSupport::RestoreOnly
            );
            assert_eq!(rows.contains(&PatchRow::Camera), legacy);
            assert_eq!(rows.contains(&PatchRow::ControlCenter), !legacy);
        }
    }

    #[test]
    fn standalone_continuity_supports_separate_restart_and_logon_toggles() {
        let mut app = App::new(Lang::Zh, || ops::InstallationStatus {
            features: ops::Features {
                continuity: true,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(app.rows == [PatchRow::Locale, PatchRow::Continuity]);
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Char('g'));
        assert!(app.restart_continuity && !app.logon_guard);
        app.handle_key(KeyCode::Char('n'));
        assert!(!app.restart_continuity && !app.logon_guard);
        app.handle_key(KeyCode::Char('r'));
        assert!(!app.restart_continuity && !app.logon_guard);
    }

    #[test]
    fn control_menu_keeps_selection_separate_from_state_and_blocks_empty_actions() {
        let mut app = App::new(Lang::Zh, || ops::InstallationStatus {
            features: ops::Features {
                manager: true,
                control_center: true,
                ..Default::default()
            },
            controls: ["RemoteFileManager", "MeetingAssistant"]
                .into_iter()
                .enumerate()
                .map(|(i, key)| ops::ControlFeature {
                    key: key.into(),
                    applied: i == 0,
                    settings: true,
                })
                .collect(),
            ..Default::default()
        });
        app.patch_idx = app
            .rows
            .iter()
            .position(|row| *row == PatchRow::ControlCenter)
            .unwrap();
        app.handle_key(KeyCode::Enter);
        for ch in ['a', 'r'] {
            app.handle_key(KeyCode::Char(ch));
            assert!(app.operation.is_none() && app.control_menu.is_some());
        }
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Char(' '));
        assert_eq!(app.control_menu.as_ref().unwrap().selected, [false, true]);
        for width in [30, 100] {
            let mut term = Terminal::new(TestBackend::new(width, 8)).unwrap();
            term.draw(|f| app.render(f)).unwrap();
        }
        app.handle_key(KeyCode::Char('s'));
        assert_eq!(app.control_menu.as_ref().unwrap().selected, [true, true]);
        assert!(app.handle_key(KeyCode::Esc));
        assert!(app.control_menu.is_none() && app.controls[0].applied);
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.control_menu.as_ref().unwrap().selected, [false, false]);
    }

    #[test]
    fn installer_navigation_preserves_the_actual_selection_across_refresh() {
        let mut app = App::new(Lang::Zh, ops::InstallationStatus::default);
        app.tab = Tab::Install;
        app.handle_key(KeyCode::Enter);
        assert!(app.operation.is_none());
        let manager = ops::InstallerCandidate {
            family: ops::InstallerFamily::Manager,
            path: "XiaomiPCManager.exe".into(),
        };
        let xiaoai = ops::InstallerCandidate {
            family: ops::InstallerFamily::Xiaoai,
            path: "XiaoaiAgent_master.exe".into(),
        };
        app.set_status(ops::InstallationStatus {
            installers: vec![manager, xiaoai.clone()],
            ..Default::default()
        });
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.installers[app.install_idx], xiaoai);
        app.set_status(ops::InstallationStatus {
            installers: vec![xiaoai],
            ..Default::default()
        });
        assert_eq!(app.install_idx, 0);
    }

    #[test]
    fn input_region_uses_same_validation_as_cli() {
        let mut app = App::new(Lang::En, || ops::InstallationStatus {
            lines: vec!["fixture status".into()],
            ..Default::default()
        });
        for input in ["jp", "j1", "日本", ""] {
            app.handle_key(KeyCode::Char('c'));
            for ch in input.chars() {
                app.handle_key(KeyCode::Char(ch));
            }
            app.handle_key(KeyCode::Enter);
            assert_eq!(app.region, "JP");
        }
        app.handle_key(KeyCode::Char('s'));
        assert!(app.tab == Tab::Log);
        assert_eq!(app.log.last().map(String::as_str), Some("fixture status"));
    }

    fn screen_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn narrow_terminal_displays_the_end_of_a_long_target_path_and_status() {
        let mut terminal = Terminal::new(TestBackend::new(44, 24)).unwrap();
        let path = format!("D:\\{}\\6.0.2.47", "测试版本目录\\".repeat(8));
        terminal
            .draw(|frame| {
                assert!(widgets::draw_confirm_overlay(
                    frame,
                    frame.area(),
                    "Confirm",
                    &path,
                    "Y / N",
                    "Resize"
                ));
            })
            .unwrap();
        let popup = screen_text(&terminal);
        assert!(popup.contains("2.47"), "{}", popup);
        assert!(popup.contains("Y / N"));
        let mut small = Terminal::new(TestBackend::new(24, 8)).unwrap();
        small
            .draw(|frame| {
                assert!(!widgets::draw_confirm_overlay(
                    frame,
                    frame.area(),
                    "Confirm",
                    &path,
                    "Y / N",
                    "Resize"
                ));
            })
            .unwrap();
        assert!(screen_text(&small).contains("Resize"));
        assert!(!screen_text(&small).contains("Y / N"));

        let mut app = App::new(Lang::En, ops::InstallationStatus::default);
        app.tab = Tab::Log;
        app.log.push(format!("FIRST{}\nLAST", "测试".repeat(500)));
        terminal.draw(|frame| app.render(frame)).unwrap();
        let text = screen_text(&terminal);
        assert!(text.contains("LAST"));
        assert!(!text.contains("FIRST"));
        app.handle_key(KeyCode::Home);
        terminal.draw(|frame| app.render(frame)).unwrap();
        let text = screen_text(&terminal);
        assert!(text.contains("FIRST"));
        assert!(!text.contains("LAST"));
        app.handle_key(KeyCode::End);
        terminal.draw(|frame| app.render(frame)).unwrap();
        assert!(screen_text(&terminal).contains("LAST"));
    }

    #[test]
    fn narrow_terminal_handles_multibyte_status_and_log() {
        let mut app = App::new(Lang::Zh, ops::InstallationStatus::default);
        app.log.push("互联地区覆盖测试".repeat(18));
        app.status_lines = vec!["状态 — 跨地区剪贴板".repeat(10)];
        for width in [44, 80, 120] {
            let mut terminal = Terminal::new(TestBackend::new(width, 26)).unwrap();
            for tab in [Tab::Patches, Tab::Log] {
                app.tab = tab;
                terminal.draw(|frame| app.render(frame)).unwrap();
            }
        }
    }

    #[test]
    fn exports_without_interrupting_a_running_task() {
        let mut app = App::new(Lang::Zh, ops::InstallationStatus::default);
        let temp = tempfile::tempdir().unwrap();
        let (finish, wait) = std::sync::mpsc::channel();
        app.tab = Tab::Install;
        app.start_operation("fixture".into(), move || {
            wait.recv()?;
            Ok(Vec::new())
        });
        app.export_debug_log(Ok(temp.path().to_owned()));
        let exported = std::fs::read_dir(temp.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(exported).unwrap()).unwrap();
        assert_eq!(data["schema_version"], 1);
        assert!(app.operation.is_some() && app.log.last().unwrap().contains("已保存"));
        finish.send(()).unwrap();
        app.finish_operation();
        assert!(app.operation.is_none());
    }

    #[test]
    fn busy_operation_rejects_extra_keys_and_can_retry_after_failure() {
        let mut app = App::new(Lang::En, ops::InstallationStatus::default);
        app.load_status = || ops::InstallationStatus {
            lines: vec!["refreshed".into()],
            ..Default::default()
        };
        // 只使用测试操作。即使退出键处理退化，也不在此测试中触发真实补丁。
        app.tab = Tab::Log;
        let (finish, wait) = std::sync::mpsc::channel();
        app.start_operation("fixture".into(), move || {
            wait.recv()?;
            anyhow::bail!("fixture failed")
        });
        assert!(app.operation.is_some());
        app.poll_operation();
        assert!(app.handle_key(KeyCode::Enter));
        assert!(app.handle_key(KeyCode::Char('q')));
        assert!(app.handle_key(KeyCode::Esc));
        assert!(app.handle_key(KeyCode::Tab));
        assert!(app.tab == Tab::Log);
        app.start_operation("duplicate".into(), || Ok(vec!["unexpected".into()]));
        assert_eq!(app.operation.as_ref().unwrap().label, "fixture");
        finish.send(()).unwrap();
        app.finish_operation();
        assert!(app.operation.is_none());
        assert_eq!(app.status_lines, ["refreshed"]);
        assert!(app.log.last().unwrap().contains("fixture failed"));
        assert!(!app.log.iter().any(|line| line.contains("duplicate")));

        app.start_operation("retry".into(), || Ok(vec!["restored".into()]));
        app.finish_operation();
        assert!(app.log.iter().any(|line| line == "restored"));
        assert!(!app.handle_key(KeyCode::Char('q')));
    }

    #[test]
    fn dropping_app_waits_for_worker_cleanup() {
        let (done, completion) = std::sync::mpsc::channel();
        let mut app = App::new(Lang::Zh, ops::InstallationStatus::default);
        app.start_operation("fixture".into(), move || {
            // 模拟终端退出时还在进行的恢复步骤。
            thread::sleep(Duration::from_millis(15));
            done.send(())?;
            Ok(Vec::new())
        });
        drop(app);
        completion.try_recv().unwrap();
    }
}
