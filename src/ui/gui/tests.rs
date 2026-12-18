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

/// 只接收 Slint 分发的动作，确保按钮文案与点击行为一致，不调用系统部署接口。
fn check_midrop_actions() {
    use ops::MiDropSupport::*;
    let app = build_window(i18n::Lang::Zh);
    let called = Rc::new(std::cell::Cell::new(""));
    let record = |action| {
        let called = Rc::clone(&called);
        move || called.set(action)
    };
    app.on_request_midrop_trust(record("trust"));
    app.on_apply_midrop(record("add"));
    app.on_revert_midrop(record("remove"));
    for (support, label, action) in [
        (Available, "添加入口", "add"),
        (Restore, "移除入口", "remove"),
        (Migrate, "迁移入口", "add"),
        (NeedsCertificate, "安装证书", "trust"),
        (InvalidCertificate, "", ""),
        (Legacy, "", ""),
        (MissingPayload, "", ""),
        (Hidden, "", ""),
    ] {
        show_status(
            &app,
            ops::InstallationStatus {
                features: ops::Features {
                    midrop: support,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert_eq!(app.get_midrop_action_label(), label);
        app.set_busy(true);
        app.invoke_run_midrop();
        app.set_busy(false);
        app.set_show_confirm(true);
        app.invoke_run_midrop();
        app.set_show_confirm(false);
        assert_eq!(called.get(), "");
        app.invoke_run_midrop();
        assert_eq!(called.take(), action);
    }
}

fn test_window() -> AppWindow {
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
    app
}

#[test]
#[ignore = "只读本机安装状态，独立运行以隔离 Slint 后端和进程计数"]
fn native_refresh_starts_no_child_processes() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr;
    use windows_sys::Win32::System::{JobObjects::*, Threading::GetCurrentProcess};

    // 仅通过 Job 的累计值观测当前测试进程，即使控制台瞬间退出也不会漏计。
    // 不设进程数限制，不阻止子进程启动，不接管已打开的 MIPCPlus 窗口。
    let job = unsafe {
        let raw = CreateJobObjectW(ptr::null(), ptr::null());
        assert!(!raw.is_null(), "{}", std::io::Error::last_os_error());
        let job = OwnedHandle::from_raw_handle(raw);
        assert_ne!(
            AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()),
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        job
    };
    let check = |step| {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: 只读取本次创建的 Job，缓冲区与查询类别、长度一致。
        unsafe {
            assert_ne!(
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    ptr::from_mut(&mut info).cast(),
                    size_of_val(&info) as u32,
                    ptr::null_mut()
                ),
                0,
                "{}",
                std::io::Error::last_os_error()
            );
        }
        assert_eq!(info.TotalProcesses, 1, "{step}启动了额外的子进程");
    };
    let app = test_window();
    refresh(&app);
    wait_for_completion(&app);
    assert!(!app.get_status_text().is_empty());
    check("启动");
    app.invoke_refresh();
    wait_for_completion(&app);
    check("手动刷新");
    run_patch(&app, "只读模拟", || Ok(vec!["完成".into()]));
    wait_for_completion(&app);
    assert!(app.get_log_text().contains("完成"));
    check("操作后刷新");
    app.hide().unwrap();
}

#[test]
fn renders_version_specific_actions_and_serializes_background_work() {
    let app = test_window();
    check_midrop_actions();
    for (lang, name, width) in [(i18n::Lang::Zh, "cn", 1280), (i18n::Lang::En, "en", 1100)] {
        let app = build_window(lang);
        app.window()
            .set_size(slint::LogicalSize::new(width as f32, 720.0));
        app.show().unwrap();
        let mut features = ops::Features {
            manager: true,
            midrop: ops::MiDropSupport::Available,
            continuity: true,
            control_center: true,
            xiaoai: true,
            device: ops::DeviceSupport::Available,
            ..Default::default()
        };
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                controls: [
                    "IsPortraitCenterSupported",
                    "IsNoiseReductionSupported",
                    "IsSmartTrackSupported",
                    "IsControlCenterSmartTrackSupported",
                    "IsSubtitleTranscriptionSupported",
                    "IsNfcShareSupported",
                    "IsTouchpadInstallationGuideSupported",
                    "RemoteFileManager",
                    "PhoneDrive",
                    "MeetingAssistant",
                    "AnomalyRepair",
                    "DiskSpaceReminder",
                    "Touchpad",
                    "XiaomiNetworkModule",
                    "AiBrightness",
                    "ScreenTouch",
                    "OsdNumLock",
                ]
                .into_iter()
                .enumerate()
                .map(|(i, key)| ops::ControlFeature {
                    key: key.into(),
                    settings: i >= 7,
                    applied: matches!(
                        key,
                        "IsSmartTrackSupported" | "RemoteFileManager" | "ScreenTouch"
                    ),
                })
                .collect(),
                installers: vec![
                    ops::InstallerCandidate {
                        family: ops::InstallerFamily::Manager,
                        path: r"D:\Test\XiaomiPCManager.exe".into(),
                    },
                    ops::InstallerCandidate {
                        family: ops::InstallerFamily::Xiaoai,
                        path: r"D:\Test\XiaoaiAgent_Setup.exe".into(),
                    },
                    ops::InstallerCandidate {
                        family: ops::InstallerFamily::Xiaoai,
                        path: r"D:\Test\vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe".into(),
                    },
                ],
                lines: [
                    "MiDropExt · 小米互传：未添加入口",
                    "XiaomiPCManager 6.0.2.47",
                    "  6.0 剪贴板地区覆盖：未应用",
                    "    当前用户=未设置，系统服务=未设置",
                    "  控制中心功能解锁：部分应用（1/7 项）",
                    "    未应用 · 触控板安装引导",
                    "    未应用 · 人像居中",
                    "    未应用 · AI 降噪",
                    "    已应用 · 智能跟踪拾音",
                    "    未应用 · 字幕转录",
                    "    未应用 · NFC 分享",
                    "    未应用 · 控制中心智能跟踪入口",
                    "  设置页功能入口：部分应用（2/9 组）",
                    "    已应用 · 文件服务（手机查看电脑）",
                    "    未应用 · 会议助手（智能跟踪降噪、会议宽带保护）",
                    "    未应用 · 异常修复",
                    "    未应用 · 磁盘空间不足提醒",
                    "    未应用 · 触控板设置和轻触点击",
                    "    未应用 · 小米网络模组（需检测到模组）",
                    "    未应用 · AI 屏幕亮度（保留硬件探测）",
                    "    已应用 · 屏幕触控（需触摸输入）",
                    "    未应用 · OSD 数字锁定键通知（NumLock）",
                    "  手机盘功能解锁：未应用（0/1 项）",
                    "    未应用 · 文件服务（电脑查看手机）",
                    "  局域网互联：启动配置 0/3 项就绪，运行中",
                    "  鼠标快捷键: 未应用",
                    "  -- 音频流转广播模式 --",
                    "     MiPCAudio.exe: 无线 (WiFi)",
                    "     idmruntime.dll: 无线 (WiFi)",
                    "     Wi-Fi 本地路由: 未配置",
                    r"安装根目录：C:\Program Files\MI\XiaomiPCManager",
                    r"当前版本目录：C:\Program Files\MI\XiaomiPCManager\6.0.2.47",
                    r"组件目录：C:\Program Files\MI\XiaomiPCManager\6.0.2.47\MiSmartShare",
                ]
                .into_iter()
                .map(String::from)
                .collect(),
            },
        );
        assert!(app.get_control_center_supported());
        assert!(app.get_midrop_visible() && app.get_midrop_apply_enabled());
        assert_eq!(
            app.get_midrop_action_label(),
            i18n::tr("btn.midrop.add", lang)
        );
        assert!(!app.get_midrop_trust_enabled());
        assert!(!app.get_midrop_revert_enabled());
        assert!(app.get_continuity_available());
        assert!(app.get_restart_continuity() && app.get_logon_guard());
        assert!(app.get_device_supported());
        assert!(!app.get_camera_supported());
        assert_eq!(app.get_region(), "CN");
        snapshot(&app, &format!("v6-{name}"));
        app.set_show_controls(true);
        app.invoke_submit_controls(true);
        assert!(!app.get_busy() && app.get_show_controls());
        // 按功能标识操作，新增或调整设置项时仍能核对同一组勾选和截图。
        let controls = app.get_controls();
        let index_of = |key: &str| {
            controls
                .iter()
                .position(|choice| choice.key == key)
                .unwrap_or_else(|| panic!("未显示功能 {key}"))
        };
        let tracking = index_of("IsSmartTrackSupported");
        let meeting = index_of("MeetingAssistant");
        let on_phone = index_of("RemoteFileManager");
        let on_pc = index_of("PhoneDrive");
        assert_eq!(on_pc, on_phone + 1);
        assert!(controls.row_data(on_phone).unwrap().applied);
        assert!(!controls.row_data(on_pc).unwrap().applied);
        app.invoke_select_control(tracking as i32, true);
        app.invoke_select_control(meeting as i32, true);
        app.invoke_select_control(meeting as i32, true);
        assert_eq!(app.get_selected_count(), 2);
        snapshot(&app, &format!("controls-{name}"));
        #[cfg(debug_assertions)]
        let checkbox = {
            let item = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
                &app,
                i18n::tr("RemoteFileManager", lang),
            )
            .find(|item| item.accessible_checked() == Some(false))
            .expect("缺少文件服务复选框");
            item.invoke_accessible_default_action();
            assert_eq!(app.get_selected_count(), 3);
            assert!(controls.row_data(on_phone).unwrap().selected);
            assert!(!controls.row_data(on_pc).unwrap().selected);
            assert_eq!(item.accessible_checked(), Some(true));
            item
        };
        app.invoke_select_controls(true);
        assert_eq!(app.get_selected_count(), 17);
        app.invoke_select_controls(false);
        #[cfg(debug_assertions)]
        assert_eq!(checkbox.accessible_checked(), Some(false));
        assert_eq!(app.get_selected_count(), 0);
        assert!(controls.row_data(tracking).unwrap().applied);
        assert!(!controls.row_data(meeting).unwrap().applied);
        app.invoke_select_control(0, true);
        let escape = slint::platform::Key::Escape;
        app.window().dispatch_event(WindowEvent::KeyPressed {
            text: escape.into(),
        });
        app.window().dispatch_event(WindowEvent::KeyReleased {
            text: escape.into(),
        });
        assert!(!app.get_show_controls());
        assert_eq!(app.get_selected_count(), 0);
        assert!(app.get_path_input().is_empty());
        app.invoke_pick_package(false, 1);
        app.invoke_pick_package(true, 2);
        assert_eq!(app.get_path_input(), r"D:\Test\XiaomiPCManager.exe");
        assert_eq!(
            app.get_xiaoai_path_input(),
            r"D:\Test\vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe"
        );
        assert!(!app.get_busy());
        app.set_confirm_desc(format!("将卸载小米电脑管家\n\n版本目录：D:\\{}\\6.0.2.47\n包含主程序、AIService 和 MiService\n将清理相关服务、临时文件和本工具为该安装创建的登录检查。\n\n此操作不可逆！", "Long-folder-name\\".repeat(10)).into());
        app.set_show_confirm(true);
        snapshot(&app, &format!("confirm-{name}"));
        app.invoke_cancel_operation();
        assert!(!app.get_show_confirm());
        assert!(app.get_confirm_desc().is_empty());
        app.set_restart_continuity(false);
        app.set_logon_guard(false);
        features.midrop = ops::MiDropSupport::Migrate;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                ..Default::default()
            },
        );
        assert!(app.get_midrop_apply_enabled());
        assert_eq!(
            app.get_midrop_action_label(),
            i18n::tr("btn.midrop.migrate", lang)
        );
        assert!(!app.get_midrop_trust_enabled() && !app.get_midrop_revert_enabled());
        snapshot(&app, &format!("migrate-{name}"));
        features.midrop = ops::MiDropSupport::Restore;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                ..Default::default()
            },
        );
        assert_eq!(
            app.get_midrop_action_label(),
            i18n::tr("btn.midrop.remove", lang)
        );
        assert!(app.get_midrop_revert_enabled() && !app.get_midrop_apply_enabled());
        assert!(!app.get_midrop_trust_enabled());
        assert!(!app.get_restart_continuity() && !app.get_logon_guard());
        snapshot(&app, &format!("restore-{name}"));
        features.midrop = ops::MiDropSupport::InvalidCertificate;
        features.camera = true;
        features.control_center = false;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                lines: vec!["XiaomiPCManager 5.8.0.74".into()],
                ..Default::default()
            },
        );
        assert!(app.get_device_supported());
        assert!(app.get_camera_supported());
        assert!(
            app.get_midrop_visible()
                && !app.get_midrop_apply_enabled()
                && !app.get_midrop_revert_enabled()
        );
        snapshot(&app, &format!("legacy-{name}"));
        features.midrop = ops::MiDropSupport::NeedsCertificate;
        show_status(
            &app,
            ops::InstallationStatus {
                features,
                ..Default::default()
            },
        );
        assert_eq!(
            app.get_midrop_hint(),
            i18n::tr("patch.midrop.certificate", lang)
        );
        assert!(app.get_midrop_visible() && !app.get_midrop_apply_enabled());
        assert!(app.get_midrop_trust_enabled());
        snapshot(&app, &format!("certificate-{name}"));
        #[cfg(midrop_self_signed)]
        if let Some(plan) = ops::prepare_midrop_trust().unwrap() {
            app.invoke_run_midrop();
            assert!(app.get_show_confirm() && app.get_confirm_trust());
            assert_eq!(app.get_confirm_desc().as_str(), plan.description(lang));
            assert!(app.get_confirm_desc().contains("SHA-256"));
            assert!(!app.get_busy());
            snapshot(&app, &format!("trust-{name}"));
            app.invoke_cancel_operation();
            app.invoke_confirm_operation();
            assert!(!app.get_show_confirm() && !app.get_busy());
            assert!(app.get_confirm_desc().is_empty());
        }
        show_status(
            &app,
            ops::InstallationStatus {
                features: ops::Features {
                    continuity: true,
                    midrop: ops::MiDropSupport::Available,
                    ..Default::default()
                },
                lines: vec![
                    "HyperConnect 2.0.0.429".into(),
                    "局域网互联：启动配置 1/1 项就绪".into(),
                ],
                ..Default::default()
            },
        );
        assert!(app.get_continuity_available());
        assert!(!app.get_full_features());
        assert!(!app.get_xiaoai_available());
        app.set_path_input("".into());
        app.set_xiaoai_path_input("".into());
        snapshot(&app, &format!("standalone-{name}"));
        show_status(&app, ops::InstallationStatus::default());
        assert!(!app.get_continuity_available());
        assert!(!app.get_midrop_visible());
        app.invoke_apply_locale("日本".into());
        assert_eq!(app.get_last_error(), i18n::tr("region.invalid", lang));
        assert!(!app.get_busy());
        app.hide().unwrap();
    }

    // 不绑定任何安装操作，直接通过下拉控件的键盘路径选择第二个文件。
    #[cfg(debug_assertions)]
    {
        let chooser = AppWindow::new().unwrap();
        chooser.on_tr(|key| i18n::tr(&key, i18n::Lang::Zh).into());
        chooser
            .window()
            .set_size(slint::LogicalSize::new(1280., 800.));
        show_installers(
            &chooser,
            [
                "XiaoaiAgent_Setup.exe",
                "vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe",
            ]
            .map(|path| ops::InstallerCandidate {
                family: ops::InstallerFamily::Xiaoai,
                path: path.into(),
            })
            .into(),
        );
        chooser.show().unwrap();
        snapshot(&chooser, "installer-chooser");
        let combo = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &chooser,
            i18n::tr("install.xiaoai.title", i18n::Lang::Zh),
        )
        .find(|item| item.accessible_expandable() == Some(true))
        .expect("小爱候选下拉框不可用");
        combo.invoke_accessible_expand_action();
        for expected in [
            "XiaoaiAgent_Setup.exe",
            "vJ_O_XiaoaiAgent_3.0.4.289_988cf645.exe",
        ] {
            let key = slint::platform::Key::DownArrow;
            chooser
                .window()
                .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            chooser
                .window()
                .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
            assert_eq!(chooser.get_xiaoai_path_input(), expected);
        }
        assert_eq!(chooser.get_xiaoai_choice(), 2);
        assert!(chooser.get_path_input().is_empty());
        assert!(!chooser.get_busy());
        chooser.hide().unwrap();
    }

    // 取消或重复发出确认信号时，未持有计划的回调不能启动工作线程。
    app.invoke_cancel_operation();
    app.invoke_confirm_operation();
    assert!(!app.get_busy());
    assert!(app.get_log_text().is_empty());

    // 引导程序已启动，但安装窗口尚未退出。状态页只在任务结束后刷新。
    let (finish, wait) = std::sync::mpsc::channel();
    app.set_status_text("旧状态".into());
    run_task(
        &app,
        Task::Install("安装小米电脑管家"),
        || ops::InstallationStatus {
            lines: vec!["安装器退出后刷新".into()],
            ..Default::default()
        },
        move || {
            wait.recv()?;
            anyhow::bail!("模拟取消安装")
        },
    );
    assert!(app.get_busy() && app.get_installing());
    assert_eq!(app.get_status_text(), "旧状态");
    snapshot(&app, "install-wait");
    let export_dir = tempfile::tempdir().unwrap();
    let path = export_dir.path().join(ops::debug_log_filename());
    save_debug_log(&app, &path, i18n::Lang::Zh);
    let raw = std::fs::read(&path).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(report["app_version"], env!("CARGO_PKG_VERSION"));
    assert!(app.get_debug_export_status().contains("已保存"));
    assert!(app.get_busy() && app.get_installing());
    assert_eq!(app.get_status_text(), "旧状态");
    snapshot(&app, "install-exported");
    save_debug_log(&app, &path, i18n::Lang::Zh);
    assert!(app.get_debug_export_status().contains("导出日志失败"));
    assert_eq!(std::fs::read(&path).unwrap(), raw);
    app.invoke_clear_log();
    assert!(!app.get_log_text().is_empty());
    finish.send(()).unwrap();
    wait_for_completion(&app);
    assert!(!app.get_busy() && !app.get_installing());
    assert_eq!(app.get_status_text(), "安装器退出后刷新");
    assert!(app.get_last_error().contains("模拟取消安装"));
    save_debug_log(&app, &export_dir.path().join("after.json"), i18n::Lang::Zh);
    assert!(app.get_last_error().contains("模拟取消安装"));
    app.invoke_clear_log();
    assert!(app.get_log_text().is_empty() && app.get_debug_export_status().is_empty());

    let calls = Arc::new(AtomicUsize::new(0));
    let ui_thread = std::thread::current().id();
    for _ in 0..2 {
        let calls = Arc::clone(&calls);
        run_task(
            &app,
            Task::Operation("模拟操作"),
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
        Task::Operation("模拟重试"),
        ops::InstallationStatus::default,
        || Ok(vec!["操作完成".into()]),
    );
    wait_for_completion(&app);
    assert!(app.get_last_error().is_empty());
    assert!(app.get_log_text().contains("操作完成"));
    app.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(!app.window().is_visible());
}
