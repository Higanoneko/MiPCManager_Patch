fn main() {
    configure_midrop();
    println!("cargo:rerun-if-changed=resources/mipcm_patch.rc");
    println!("cargo:rerun-if-changed=resources/mipcm_patch.exe.manifest");
    println!("cargo:rerun-if-changed=resources/mipcm_gui.rc");
    println!("cargo:rerun-if-changed=resources/mipcm_gui.exe.manifest");
    println!("cargo:rerun-if-changed=resources/mipcm_gui_test.rc");
    println!("cargo:rerun-if-changed=resources/mipcm_gui_test.exe.manifest");
    println!("cargo:rerun-if-changed=assets/MiPCManager.ico");
    #[cfg(feature = "gui")]
    {
        println!("cargo:rerun-if-env-changed=MIPCM_SKIP_GUI_MANIFEST");
        println!("cargo:rerun-if-changed=src/ui/app.slint");
        // 调试构建保留可访问性测试所需的控件信息，发布版不携带调试元数据。
        let config = slint_build::CompilerConfiguration::new()
            .with_debug_info(std::env::var("PROFILE").as_deref() != Ok("release"));
        slint_build::compile_with_config("src/ui/app.slint", config).unwrap();
    }

    // Cargo also builds the binaries as test harnesses during `cargo test`; embedding a
    // requireAdministrator manifest there would make ordinary test runs require UAC.
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        return;
    }

    // CLI：仅 requireAdministrator。
    #[cfg(feature = "cli")]
    embed_resource::compile_for(
        "resources/mipcm_patch.rc",
        ["MiPCM_CLI"],
        embed_resource::NONE,
    )
    .manifest_required()
    .unwrap();

    // GUI：requireAdministrator + Common Controls v6（现代主题）。
    // 设置 MIPCM_SKIP_GUI_MANIFEST=1 可跳过（便于本机无 UAC 冒烟测试）。
    #[cfg(feature = "gui")]
    if std::env::var_os("MIPCM_SKIP_GUI_MANIFEST").is_none() {
        embed_resource::compile_for(
            "resources/mipcm_gui.rc",
            ["MiPCM_GUI"],
            embed_resource::NONE,
        )
        .manifest_required()
        .unwrap();
    } else {
        // 仍嵌入图标 + Common Controls v6，但不强制管理员，便于自动化冒烟。
        embed_resource::compile_for(
            "resources/mipcm_gui_test.rc",
            ["MiPCM_GUI"],
            embed_resource::NONE,
        )
        .manifest_required()
        .unwrap();
    }
}

// MiDropShare 依赖不含前端的本库。先单独编译它，再把 SDK 校验过的产物嵌入两个前端。
fn configure_midrop() {
    println!("cargo:rustc-check-cfg=cfg(midrop_layout)");
    println!("cargo:rustc-check-cfg=cfg(midrop_signed)");
    println!("cargo:rustc-check-cfg=cfg(midrop_local_certificate)");
    println!("cargo:rerun-if-env-changed=MIPCM_MIDROP_PAYLOAD");
    println!("cargo:rerun-if-env-changed=MIPCM_MIDROP_LOCAL_CERTIFICATE");
    if !cfg!(any(feature = "cli", feature = "gui")) {
        return;
    }
    let Some(value) = std::env::var_os("MIPCM_MIDROP_PAYLOAD") else {
        return;
    };
    let path = std::path::absolute(value).expect("MiDropExt 路径无效");
    let mode = if path.is_dir() {
        assert_eq!(
            std::fs::read(path.join("AppxManifest.xml")).unwrap(),
            include_bytes!("midrop/AppxManifest.xml").as_slice(),
            "请重新执行 midrop/Build.ps1"
        );
        "midrop_layout"
    } else {
        assert!(
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("msix"))
        );
        if let Some(value) = std::env::var_os("MIPCM_MIDROP_LOCAL_CERTIFICATE") {
            let cert = std::path::absolute(value).expect("MiDropExt 公钥证书路径无效");
            assert!(
                cert.is_file()
                    && cert
                        .extension()
                        .is_some_and(|v| v.eq_ignore_ascii_case("cer")),
                "只接受本次签名生成的 .cer 公钥证书"
            );
            println!("cargo:rerun-if-changed={}", cert.display());
            println!("cargo:rustc-env=MIPCM_MIDROP_DER={}", cert.display());
            println!("cargo:rustc-cfg=midrop_local_certificate");
        }
        "midrop_signed"
    };
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rustc-env=MIPCM_MIDROP_INPUT={}", path.display());
    println!("cargo:rustc-cfg={mode}");
}
