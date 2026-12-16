#![windows_subsystem = "windows"]

use anyhow::Result;
use mipcmanager_patch::{devicelist, elevate, i18n, ops};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::rc::Rc;

slint::include_modules!();

#[cfg(not(windows))]
fn main() {
    eprintln!("MiPCM_GUI 仅支持 Windows。");
}

#[cfg(windows)]
fn main() {
    elevate::ensure_elevated();

    let lang = i18n::detect_lang();

    let app = AppWindow::new().unwrap();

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

    refresh(&app);

    setup_callbacks(&app, lang);

    app.run().unwrap();
}

fn refresh(app: &AppWindow) {
    show_status(app, ops::installation_status());
}

fn show_status(app: &AppWindow, status: ops::InstallationStatus) {
    let features = status.features;
    app.set_full_features(features.manager);
    app.set_legacy_device_supported(features.device == ops::DeviceSupport::Legacy);
    app.set_legacy_device_restore(features.device == ops::DeviceSupport::RestoreOnly);
    app.set_xiaoai_available(features.xiaoai);
    app.set_control_center_supported(features.control_center);
    app.set_camera_supported(features.camera);
    app.set_status_text(status.lines.join("\n").into());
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
    refresh(app);
}

fn run_patch(app: &AppWindow, label: &str, f: impl FnOnce() -> Result<Vec<String>>) {
    append_log(app, label, f());
}

#[cfg(windows)]
fn spawn_xiaoai_operation(
    app_weak: slint::Weak<AppWindow>,
    label: String,
    operation: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
) {
    std::thread::spawn(move || {
        let result = operation();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = app_weak.upgrade() {
                app.set_xiaoai_busy(false);
                append_log(&app, &label, result);
            }
        });
    });
}

#[cfg(windows)]
fn setup_callbacks(app: &AppWindow, lang: i18n::Lang) {
    let app_weak = app.as_weak();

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

    app.on_revert_locale({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.locale.revert", lang), || {
                ops::revert_locale(None, true, false)
            });
        }
    });

    app.on_apply_device({
        let app_weak = app_weak.clone();
        move |model: SharedString| {
            let app = app_weak.unwrap();
            let m = model.to_string();
            let label = i18n::tr("gui.op.device.apply", lang).replace("{model}", &m);
            run_patch(&app, &label, || ops::apply_device(&m, None, false));
        }
    });

    app.on_revert_device({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.device.revert", lang), || {
                ops::revert_device(None, false)
            });
        }
    });

    app.on_licenses({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            let current = app.get_log_text();
            app.set_log_text(format!("{current}\n{}\n", ops::THIRD_PARTY_NOTICES).into());
            app.set_log_viewport_y(-100000.0);
        }
    });

    app.on_apply_control_center({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("op.control.apply", lang), || {
                ops::apply_control_center(None, false)
            });
        }
    });

    app.on_revert_control_center({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("op.control.revert", lang), || {
                ops::revert_control_center(None, false)
            });
        }
    });

    app.on_apply_camera({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.camera.apply", lang), || {
                ops::apply_camera(None, false)
            });
        }
    });

    app.on_revert_camera({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.camera.revert", lang), || {
                ops::revert_camera(None, false)
            });
        }
    });

    app.on_apply_hotkey({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.hotkey.apply", lang), || {
                ops::apply_mouse_hotkeys(None, false)
            });
        }
    });

    app.on_revert_hotkey({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.hotkey.revert", lang), || {
                ops::revert_mouse_hotkeys(None, false)
            });
        }
    });

    app.on_apply_audio_wifi({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.audio.wifi", lang), || {
                ops::apply_audio(ops::BroadcastMode::Wireless, None, false)
            });
        }
    });

    app.on_apply_audio_lan({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.audio.lan", lang), || {
                ops::apply_audio(ops::BroadcastMode::Wired, None, false)
            });
        }
    });

    app.on_revert_audio({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.audio.revert", lang), || {
                ops::revert_audio(None, false)
            });
        }
    });

    app.on_apply_xiaoai({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.xiaoai.apply", lang), || {
                ops::apply_xiaoai(None, false)
            });
        }
    });

    app.on_revert_xiaoai({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.xiaoai.revert", lang), || {
                ops::revert_xiaoai(None, false)
            });
        }
    });

    app.on_clear_log({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            app.set_log_text("".into());
            app.set_last_error("".into());
        }
    });

    app.on_uninstall_msix({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            run_patch(&app, i18n::tr("gui.op.uninstall.msix", lang), || {
                ops::uninstall_msix(false)
            });
        }
    });

    app.on_request_uninstall({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            match ops::uninstall_product_description() {
                Ok(d) => {
                    app.set_confirm_desc(d.into());
                    app.set_show_confirm(true);
                }
                Err(e) => {
                    append_log(&app, i18n::tr("gui.op.uninstall.product", lang), Err(e));
                }
            }
        }
    });

    app.on_confirm_uninstall({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
            app.set_show_confirm(false);
            app.set_confirm_desc("".into());
            run_patch(
                &app,
                i18n::tr("gui.op.uninstall.product", lang),
                ops::uninstall_product,
            );
        }
    });

    app.on_cancel_uninstall({
        let app_weak = app_weak.clone();
        move || {
            let app = app_weak.unwrap();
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
            app.set_downloading(true);
            let log = format!(
                "{}\n",
                i18n::tr("gui.downloading.start", lang).replace("{url}", &url)
            );
            let current: String = app.get_log_text().into();
            app.set_log_text(format!("{}{}", current, log).into());

            let app_weak2 = app_weak.clone();
            std::thread::spawn(move || {
                let result = ops::download_manager(&url);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(app) = app_weak2.upgrade() else {
                        return;
                    };
                    app.set_downloading(false);
                    match result {
                        Ok(path) => {
                            let path_str = path.display().to_string();
                            let label =
                                i18n::tr("gui.op.install", lang).replace("{path}", &path_str);
                            append_log(&app, &label, ops::install_from_path(&path));
                        }
                        Err(e) => {
                            append_log(
                                &app,
                                i18n::tr("install.download.and.install", lang),
                                Err(e),
                            );
                        }
                    }
                });
            });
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
                app.set_path_input(path.display().to_string().into());
            }
        }
    });

    app.on_start_install({
        let app_weak = app_weak.clone();
        move |path: SharedString| {
            let app = app_weak.unwrap();
            let p = PathBuf::from(path.to_string());
            if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                return;
            }
            let path_str = p.display().to_string();
            let label = i18n::tr("gui.op.install", lang).replace("{path}", &path_str);
            append_log(&app, &label, ops::install_from_path(&p));
            app.set_path_input("".into());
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
            app.set_xiaoai_busy(true);
            let current: String = app.get_log_text().into();
            let line = i18n::tr("gui.downloading.start", lang).replace("{url}", &url);
            app.set_log_text(format!("{current}{line}\n").into());

            spawn_xiaoai_operation(
                app_weak.clone(),
                i18n::tr("install.xiaoai.title", lang).to_string(),
                move || ops::download_and_install_xiaoai(&url),
            );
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
                app.set_xiaoai_path_input(path.display().to_string().into());
            }
        }
    });

    app.on_start_xiaoai_install({
        let app_weak = app_weak.clone();
        move |path: SharedString| {
            let path = PathBuf::from(path.to_string());
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            {
                return;
            }
            let app = app_weak.unwrap();
            app.set_xiaoai_busy(true);
            app.set_xiaoai_path_input("".into());
            let label = i18n::tr("gui.op.xiaoai.install", lang)
                .replace("{path}", &path.display().to_string());
            spawn_xiaoai_operation(app_weak.clone(), label, move || {
                ops::install_xiaoai_from_path(&path)
            });
        }
    });
}
