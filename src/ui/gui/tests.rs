//! 只渲染内存中的窗口，模拟耗时操作，绝不启动安装包或应用真实补丁。
use super::*;
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
use slint::platform::WindowEvent;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

fn snapshot(app: &AppWindow, name: &str) {
    let buffer = app.window().take_snapshot().unwrap();
    assert!(buffer.width() >= 1100 && buffer.height() >= 720);
    assert!(
        buffer
            .as_slice()
            .iter()
            .any(|pixel| *pixel != buffer.as_slice()[0])
    );
    if let Some(dir) = std::env::var_os("MIPCM_GUI_SNAPSHOTS") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
        let mut encoder = png::Encoder::new(file, buffer.width(), buffer.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(buffer.as_bytes())
            .unwrap();
    }
}

fn wait_for_completion(app: &AppWindow) {
    let origin = Instant::now();
    let weak = app.as_weak();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(10),
        move || {
            if !weak.unwrap().get_busy() || origin.elapsed() > Duration::from_secs(15) {
                slint::quit_event_loop().unwrap();
            }
        },
    );
    slint::run_event_loop().unwrap();
    assert!(!app.get_busy(), "后台操作未能结束");
}

#[test]
fn renders_version_specific_actions_and_serializes_background_work() {
    // 每个进程只能安装一次带事件循环的测试后端。
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    // 保持主窗口存活，避免最后一个预览窗口隐藏后触发自动退出。
    let app = build_window(i18n::Lang::Zh);
    app.window().set_size(slint::LogicalSize::new(1280., 720.));
    app.show().unwrap();
    for (lang, name, width) in [(i18n::Lang::Zh, "cn", 1280), (i18n::Lang::En, "en", 1100)] {
        let app = build_window(lang);
        app.window()
            .set_size(slint::LogicalSize::new(width as f32, 720.0));
        app.show().unwrap();
        let mut features = ops::Features {
            manager: true,
            control_center: true,
            xiaoai: true,
            ..Default::default()
        };
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                lines: vec!["XiaomiPCManager 6.0.2.30".into(), "MiSmartShare".into()],
            },
        );
        assert!(app.get_control_center_supported());
        assert!(!app.get_legacy_device_supported());
        assert!(!app.get_camera_supported());
        assert_eq!(app.get_region(), "CN");
        snapshot(&app, &format!("v6-{name}"));
        features.device = ops::DeviceSupport::RestoreOnly;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                ..Default::default()
            },
        );
        assert!(app.get_legacy_device_restore());
        snapshot(&app, &format!("restore-{name}"));
        assert!(!app.get_legacy_device_supported());
        features.device = ops::DeviceSupport::Legacy;
        features.camera = true;
        features.control_center = false;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                lines: vec!["XiaomiPCManager 5.8.0.74".into()],
            },
        );
        assert!(!app.get_legacy_device_restore());
        assert!(app.get_legacy_device_supported());
        assert!(app.get_camera_supported());
        snapshot(&app, &format!("legacy-{name}"));
        app.invoke_apply_locale("日本".into());
        assert_eq!(app.get_last_error(), i18n::tr("region.invalid", lang));
        assert!(!app.get_busy());
        app.hide().unwrap();
    }

    // 取消或重复发出确认信号时，未持有计划的回调不能启动工作线程。
    app.invoke_cancel_uninstall();
    app.invoke_confirm_uninstall();
    assert!(!app.get_busy());
    assert!(app.get_log_text().is_empty());

    let calls = Arc::new(AtomicUsize::new(0));
    let ui_thread = std::thread::current().id();
    for _ in 0..2 {
        let calls = Arc::clone(&calls);
        run_task(
            &app,
            Some("模拟操作"),
            ops::InstallationStatus::default,
            move || {
                assert_ne!(ui_thread, std::thread::current().id());
                calls.fetch_add(1, Ordering::SeqCst);
                anyhow::bail!("模拟写入失败")
            },
        );
    }
    assert!(app.get_busy());
    app.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(app.window().is_visible());
    snapshot(&app, "processing");
    wait_for_completion(&app);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(app.get_last_error().contains("模拟写入失败"));
    run_task(
        &app,
        Some("模拟重试"),
        ops::InstallationStatus::default,
        || Ok(vec!["操作完成".into()]),
    );
    wait_for_completion(&app);
    assert!(app.get_last_error().is_empty());
    assert!(app.get_log_text().contains("操作完成"));
    app.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(!app.window().is_visible());
}
