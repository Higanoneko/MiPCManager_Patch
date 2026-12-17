#![windows_subsystem = "windows"]

use anyhow::Result;
use mipcplus::{devicelist, elevate, i18n, ops};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::rc::Rc;

#[path = "../confirmation.rs"]
mod confirmation;
use confirmation::Confirmation;

slint::include_modules!();

#[cfg(not(windows))]
fn main() {
    eprintln!("MIPCPlus_GUI 仅支持 Windows。");
}

#[cfg(windows)]
fn main() {
    elevate::ensure_elevated();

    let app = build_window(i18n::detect_lang());
    refresh(&app);
    app.run().unwrap();
}

#[cfg(windows)]
fn build_window(lang: i18n::Lang) -> AppWindow {
    let app = AppWindow::new().unwrap();

    app.set_app_version(env!("CARGO_PKG_VERSION").into());
    app.on_tr(move |key: SharedString| -> SharedString { i18n::tr(&key, lang).into() });

    let devices = devicelist::devices();
    let presets: Vec<SharedString> = devices
        .iter()
        .map(|device| SharedString::from(device.label()))
        .collect();
    let model = Rc::new(VecModel::from(presets));
    app.set_model_presets(ModelRc::from(model));

    let codes: Vec<SharedString> = devices
        .iter()
        .map(|device| SharedString::from(device.code.as_str()))
        .collect();
    let codes_model = Rc::new(VecModel::from(codes));
    app.set_model_codes(ModelRc::from(codes_model));
    app.set_custom_model_input(devicelist::default_code().into());

    setup_callbacks(&app, lang);
    let weak = app.as_weak();
    app.window().on_close_requested(move || {
        if weak.upgrade().is_some_and(|app| app.get_busy()) {
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            slint::CloseRequestResponse::HideWindow
        }
    });
    app
}

fn refresh(app: &AppWindow) {
    run_task(app, Task::Refresh, ops::installation_status, || {
        Ok(Vec::new())
    });
}

fn show_status(app: &AppWindow, status: ops::InstallationStatus) {
    show_installers(app, status.installers);
    let choices = status
        .controls
        .into_iter()
        .map(|feature| ControlChoice {
            key: feature.key.into(),
            settings: feature.settings,
            applied: feature.applied,
            selected: false,
        })
        .collect::<Vec<_>>();
    app.set_controls(Rc::new(VecModel::from(choices)).into());
    app.set_selected_count(0);
    let features = status.features;
    app.set_full_features(features.manager);
    app.set_legacy_device_supported(features.device == ops::DeviceSupport::Legacy);
    app.set_legacy_device_restore(features.device == ops::DeviceSupport::RestoreOnly);
    app.set_xiaoai_available(features.xiaoai);
    app.set_continuity_available(features.continuity);
    app.set_control_center_supported(features.control_center);
    let action = features.midrop.action();
    app.set_midrop_visible(features.midrop != ops::MiDropSupport::Hidden);
    app.set_midrop_action_label(
        action
            .map(|a| app.invoke_tr(a.label_key().into()))
            .unwrap_or_default(),
    );
    app.set_midrop_trust_enabled(action == Some(ops::MiDropAction::Trust));
    app.set_midrop_apply_enabled(matches!(
        action,
        Some(ops::MiDropAction::Add | ops::MiDropAction::Migrate)
    ));
    app.set_midrop_revert_enabled(action == Some(ops::MiDropAction::Remove));
    app.set_midrop_hint(app.invoke_tr(features.midrop.hint_key().into()));
    app.set_camera_supported(features.camera);
    app.set_status_text(status.lines.join("\n").into());
}

fn show_installers(app: &AppWindow, candidates: Vec<ops::InstallerCandidate>) {
    let (agents, managers): (Vec<_>, _) = candidates
        .into_iter()
        .partition(|entry| entry.family == ops::InstallerFamily::Xiaoai);
    let model = |entries: &[ops::InstallerCandidate]| {
        let names = std::iter::once(app.invoke_tr("install.local.choose".into()))
            .chain(entries.iter().map(|entry| {
                SharedString::from(
                    entry
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref(),
                )
            }))
            .collect::<Vec<_>>();
        ModelRc::from(Rc::new(VecModel::from(names)))
    };
    app.set_manager_packages(model(&managers));
    app.set_xiaoai_packages(model(&agents));
    let selected = |items: &[ops::InstallerCandidate], input: SharedString| {
        items
            .iter()
            .position(|entry| entry.path == std::path::Path::new(input.as_str()))
            .map_or(0, |index| (index + 1) as i32)
    };
    app.set_manager_choice(selected(&managers, app.get_path_input()));
    app.set_xiaoai_choice(selected(&agents, app.get_xiaoai_path_input()));
    let weak = app.as_weak();
    app.on_pick_package(move |xiaoai, index| {
        let group = if xiaoai { &agents } else { &managers };
        let app = weak.unwrap();
        let path = match index {
            0 => SharedString::default(),
            n if n > 0 && (n as usize) <= group.len() => {
                group[n as usize - 1].path.display().to_string().into()
            }
            _ => return,
        };
        if xiaoai {
            app.set_xiaoai_path_input(path);
        } else {
            app.set_path_input(path);
        }
    });
}

fn append_log(app: &AppWindow, label: &str, result: Result<Vec<String>>) {
    let mut log = format!("—— {} ——\n", label);
    match result {
        Ok(lines) => {
            app.set_last_error("".into());
            for line in lines {
                log.push_str(&line);
                log.push('\n');
            }
        }
        Err(e) => {
            let m = format!("{:#}", e);
            log.push_str(&format!("Error: {}\n", m));
            app.set_last_error(m.into());
        }
    }
    let current: String = app.get_log_text().into();
    app.set_log_text(format!("{}{}", current, log).into());
    app.set_log_viewport_y(-100000.0);
}

enum Task<'a> {
    Refresh,
    Install(&'a str),
    Operation(&'a str),
}

fn run_install(
    app: &AppWindow,
    label: &str,
    action: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
) {
    run_task(app, Task::Install(label), ops::installation_status, action);
}

fn run_patch(
    app: &AppWindow,
    label: &str,
    action: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
) {
    run_task(
        app,
        Task::Operation(label),
        ops::installation_status,
        action,
    );
}

/// 所有耗时操作共用一个忙碌状态。文件事务和服务恢复完成前不接收第二个操作。
fn run_task(
    app: &AppWindow,
    task: Task<'_>,
    load_status: fn() -> ops::InstallationStatus,
    action: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
) {
    if app.get_busy() || app.get_show_confirm() || app.get_show_controls() {
        return;
    }
    let label = match task {
        Task::Refresh => None,
        Task::Install(label) | Task::Operation(label) => Some(label),
    };
    app.set_installing(matches!(task, Task::Install(_)));
    app.set_debug_export_status("".into());
    app.set_busy(true);
    app.set_operation_label(label.unwrap_or_default().into());
    let weak = app.as_weak();
    let title = label.map(String::from);
    let worker = std::thread::Builder::new()
        .name("mipcm-operation".into())
        .spawn(move || {
            let result = action();
            let status = load_status();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = weak.upgrade() else { return };
                show_status(&app, status);
                if let Some(title) = title {
                    append_log(&app, &title, result);
                }
                app.set_installing(false);
                app.set_busy(false);
            });
        });
    if let Err(error) = worker {
        app.set_installing(false);
        app.set_busy(false);
        append_log(app, label.unwrap_or_default(), Err(error.into()));
    }
}

fn save_debug_log(app: &AppWindow, path: &std::path::Path, lang: i18n::Lang) {
    // 导出也可在安装等待时执行，不重置安装任务、错误提示或状态页。
    let message = match ops::export_debug_log(path, lang) {
        Ok(lines) => lines.join("\n"),
        Err(error) => format!("{} · {error:#}", i18n::tr("debug.failed", lang)),
    };
    app.set_log_text(format!("{}{message}\n", app.get_log_text()).into());
    app.set_log_viewport_y(-100000.0);
    app.set_debug_export_status(message.into());
}

fn setup_control_menu(app: &AppWindow, lang: i18n::Lang) {
    let weak = app.as_weak();
    app.on_select_control(move |index, selected| {
        let Some(app) = weak.upgrade() else { return };
        let model = app.get_controls();
        let Some(mut choice) = model.row_data(index as usize) else {
            return;
        };
        if choice.selected != selected {
            choice.selected = selected;
            model.set_row_data(index as usize, choice);
        }
        app.set_selected_count(model.iter().filter(|item| item.selected).count() as i32);
    });
    let weak = app.as_weak();
    app.on_select_controls(move |selected| {
        let Some(app) = weak.upgrade() else { return };
        let model = app.get_controls();
        for (index, mut choice) in model.iter().enumerate() {
            if choice.selected != selected {
                choice.selected = selected;
                model.set_row_data(index, choice);
            }
        }
        app.set_selected_count(if selected {
            model.row_count() as i32
        } else {
            0
        });
    });
    let weak = app.as_weak();
    app.on_submit_controls(move |apply| {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_show_controls() || app.get_busy() || app.get_show_confirm() {
            return;
        }
        let keys: Vec<_> = app
            .get_controls()
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.key.to_string())
            .collect();
        if keys.is_empty() {
            return;
        }
        app.set_show_controls(false);
        let key = if apply {
            "op.control.apply"
        } else {
            "op.control.revert"
        };
        run_patch(&app, i18n::tr(key, lang), move || {
            ops::update_selected_features(None, false, &keys, apply)
        });
    });
}

#[cfg(windows)]
fn setup_callbacks(app: &AppWindow, lang: i18n::Lang) {
    let app_weak = app.as_weak();

    // 无输入参数的回调统一在这里绑定。仅持有弱引用，窗口销毁即失效。
    let bind = |key: &'static str, action: fn() -> Result<Vec<String>>| {
        let weak = app_weak.clone();
        let label = i18n::tr(key, lang);
        move || {
            if let Some(app) = weak.upgrade() {
                run_patch(&app, label, action);
            }
        }
    };
    app.on_revert_locale(bind("gui.op.locale.revert", || {
        ops::revert_locale(None, true, false)
    }));
    app.on_revert_device(bind("gui.op.device.revert", || {
        ops::revert_device(None, false)
    }));
    app.on_apply_continuity({
        let weak = app_weak.clone();
        move |restart, guard| {
            if let Some(app) = weak.upgrade() {
                run_patch(&app, i18n::tr("op.continuity.apply", lang), move || {
                    ops::apply_continuity(None, !restart, guard)
                });
            }
        }
    });
    app.on_revert_continuity({
        let weak = app_weak.clone();
        move |restart| {
            if let Some(app) = weak.upgrade() {
                run_patch(&app, i18n::tr("op.continuity.revert", lang), move || {
                    ops::revert_continuity(None, !restart)
                });
            }
        }
    });
    app.on_apply_midrop(bind("op.midrop.apply", ops::apply_midrop));
    app.on_revert_midrop(bind("op.midrop.revert", ops::revert_midrop));
    setup_control_menu(app, lang);
    app.on_apply_camera(bind("gui.op.camera.apply", || {
        ops::apply_camera(None, false)
    }));
    app.on_revert_camera(bind("gui.op.camera.revert", || {
        ops::revert_camera(None, false)
    }));
    app.on_apply_hotkey(bind("gui.op.hotkey.apply", || {
        ops::apply_mouse_hotkeys(None, false)
    }));
    app.on_revert_hotkey(bind("gui.op.hotkey.revert", || {
        ops::revert_mouse_hotkeys(None, false)
    }));
    app.on_apply_audio_wifi(bind("gui.op.audio.wifi", || {
        ops::apply_audio(ops::BroadcastMode::Wireless, None, false)
    }));
    app.on_apply_audio_lan(bind("gui.op.audio.lan", || {
        ops::apply_audio(ops::BroadcastMode::Wired, None, false)
    }));
    app.on_revert_audio(bind("gui.op.audio.revert", || {
        ops::revert_audio(None, false)
    }));
    app.on_apply_xiaoai(bind("gui.op.xiaoai.apply", || {
        ops::apply_xiaoai(None, false)
    }));
    app.on_revert_xiaoai(bind("gui.op.xiaoai.revert", || {
        ops::revert_xiaoai(None, false)
    }));
    app.on_uninstall_msix(bind("gui.op.uninstall.msix", || ops::uninstall_msix(false)));

    app.on_refresh({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            refresh(&app);
        }
    });

    app.on_apply_locale({
        let app_weak = app_weak.clone();
        move |value: SharedString| {
            let app = app_weak.unwrap();
            let label = i18n::tr("gui.op.locale.apply", lang);
            let Ok(region) = ops::normalize_region(&value) else {
                append_log(
                    &app,
                    label,
                    Err(anyhow::anyhow!(i18n::tr("region.invalid", lang))),
                );
                return;
            };
            app.set_region(region.as_str().into());
            run_patch(&app, label, move || {
                ops::apply_locale(None, &region, true, false)
            });
        }
    });

    app.on_apply_device({
        let app_weak = app_weak.clone();
        move |model: SharedString| {
            let app = app_weak.unwrap();
            let m = model.to_string();
            let label = i18n::tr("gui.op.device.apply", lang).replace("{model}", &m);
            run_patch(&app, &label, move || ops::apply_device(&m, None, false));
        }
    });

    app.on_clear_log({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            if app.get_busy() {
                return;
            }
            ops::clear_debug_log();
            app.set_debug_export_status("".into());
            app.set_log_text("".into());
            app.set_last_error("".into());
        }
    });

    app.on_export_debug_log({
        let weak = app_weak.clone();
        move || {
            let Some(app) = weak.upgrade() else { return };
            if let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("debug.dialog", lang))
                .set_file_name(ops::debug_log_filename())
                .add_filter("JSON", &["json"])
                .save_file()
            {
                save_debug_log(&app, &path, lang);
            }
        }
    });

    let pending = Rc::new(std::cell::Cell::new(None));
    app.on_request_midrop_trust({
        let app_weak = app_weak.clone();
        let pending = Rc::clone(&pending);
        move || {
            let app = app_weak.unwrap();
            if app.get_busy() || app.get_show_confirm() || !app.get_midrop_trust_enabled() {
                return;
            }
            let label = i18n::tr("op.midrop.trust", lang);
            match ops::prepare_midrop_trust() {
                Ok(Some(plan)) => {
                    let plan = Confirmation::Trust(plan);
                    app.set_confirm_desc(plan.description(lang).into());
                    app.set_confirm_trust(true);
                    pending.set(Some(plan));
                    app.set_show_confirm(true);
                }
                Ok(None) => {
                    append_log(
                        &app,
                        label,
                        Ok(vec![i18n::tr("midrop.trust.already", lang).into()]),
                    );
                    refresh(&app);
                }
                Err(error) => append_log(&app, label, Err(error)),
            }
        }
    });
    app.on_request_uninstall({
        let app_weak = app_weak.clone();
        let pending = Rc::clone(&pending);
        move || {
            let app = app_weak.unwrap();
            if app.get_busy() || app.get_show_confirm() {
                return;
            }
            match ops::prepare_uninstall_product() {
                Ok(plan) => {
                    let plan = Confirmation::Uninstall(plan);
                    app.set_confirm_trust(false);
                    app.set_confirm_desc(plan.description(lang).into());
                    pending.set(Some(plan));
                    app.set_show_confirm(true);
                }
                Err(e) => append_log(&app, i18n::tr("gui.op.uninstall.product", lang), Err(e)),
            }
        }
    });

    app.on_confirm_operation({
        let app_weak = app_weak.clone();
        let pending = Rc::clone(&pending);
        move || {
            let app = app_weak.unwrap();
            if !app.get_show_confirm() || app.get_busy() {
                return;
            }
            let Some(plan) = pending.take() else { return };
            let key = match plan {
                Confirmation::Uninstall(_) => "gui.op.uninstall.product",
                Confirmation::Trust(_) => "op.midrop.trust",
            };
            app.set_show_confirm(false);
            app.set_confirm_trust(false);
            app.set_confirm_desc("".into());
            run_patch(&app, i18n::tr(key, lang), move || plan.execute());
        }
    });

    app.on_cancel_operation({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            pending.set(None);
            app.set_confirm_trust(false);
            app.set_show_confirm(false);
            app.set_confirm_desc("".into());
        }
    });

    app.on_download_and_install({
        let app_weak = app_weak.clone();
        move |url: SharedString| {
            let url = url.to_string();
            if url.trim().is_empty() {
                return;
            }
            let app = app_weak.unwrap();
            run_install(
                &app,
                i18n::tr("install.download.and.install", lang),
                move || ops::download_and_install_manager(&url),
            );
        }
    });

    app.on_browse_installer({
        let app_weak = app_weak.clone();
        move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(i18n::tr("gui.browse.filter", lang), &["exe"])
                .set_title(i18n::tr("gui.browse.title", lang))
                .pick_file()
            {
                let app = app_weak.unwrap();
                app.set_manager_choice(0);
                app.set_path_input(path.display().to_string().into());
            }
        }
    });

    app.on_start_install({
        let app_weak = app_weak.clone();
        move |path: SharedString| {
            let app = app_weak.unwrap();
            let p = PathBuf::from(path.to_string());
            let path_str = p.display().to_string();
            let label = i18n::tr("gui.op.install", lang).replace("{path}", &path_str);
            run_install(&app, &label, move || ops::install_from_path(&p));
        }
    });

    app.on_download_and_install_xiaoai({
        let app_weak = app_weak.clone();
        move |url: SharedString| {
            let url = url.to_string();
            if url.trim().is_empty() {
                return;
            }
            let app = app_weak.unwrap();
            run_install(&app, i18n::tr("install.xiaoai.title", lang), move || {
                ops::download_and_install_xiaoai(&url)
            });
        }
    });

    app.on_browse_xiaoai_installer({
        let app_weak = app_weak.clone();
        move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(i18n::tr("gui.browse.filter", lang), &["exe"])
                .set_title(i18n::tr("install.xiaoai.title", lang))
                .pick_file()
            {
                let app = app_weak.unwrap();
                app.set_xiaoai_choice(0);
                app.set_xiaoai_path_input(path.display().to_string().into());
            }
        }
    });

    app.on_start_xiaoai_install({
        let app_weak = app_weak.clone();
        move |path: SharedString| {
            let path = PathBuf::from(path.to_string());
            let app = app_weak.unwrap();
            let label = i18n::tr("gui.op.xiaoai.install", lang)
                .replace("{path}", &path.display().to_string());
            run_install(&app, &label, move || ops::install_xiaoai_from_path(&path));
        }
    });
}

#[cfg(all(test, windows))]
mod tests;
