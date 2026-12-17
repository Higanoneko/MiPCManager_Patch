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
    use sha2::{Digest, Sha256};

    println!("cargo:rustc-check-cfg=cfg(midrop_signed)");
    println!("cargo:rustc-check-cfg=cfg(midrop_self_signed)");
    println!("cargo:rerun-if-env-changed=MIPCM_MIDROP_PAYLOAD");
    println!("cargo:rerun-if-env-changed=MIPCM_MIDROP_LOCAL_CERTIFICATE");
    if !cfg!(any(feature = "cli", feature = "gui")) {
        return;
    }
    let Some(value) = std::env::var_os("MIPCM_MIDROP_PAYLOAD") else {
        return;
    };
    let path = std::path::absolute(value).expect("MiDropExt 路径无效");
    assert!(
        path.is_file()
            && path
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("msix")),
        "只允许内嵌已签名的 MiDropExt.msix，不支持开发目录"
    );
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rerun-if-changed=midrop/AppxManifest.xml");
    println!("cargo:rerun-if-changed=midrop/Verify.ps1");
    println!("cargo:rerun-if-changed=assets/MiDrop.ico");
    println!("cargo:rerun-if-changed=assets/MiDrop.png");

    // 校验和编译使用同一份快照。只从签名中提取公开 DER，避免嵌入任意外部证书。
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let snapshot = out.join("MiDropExt.msix");
    std::fs::copy(&path, &snapshot).expect("无法读取扩展包");
    let mut verify = std::process::Command::new("pwsh.exe");
    verify
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-File",
            "midrop/Verify.ps1",
            "-PackagePath",
        ])
        .arg(&snapshot)
        .arg("-CertificateOutput")
        .arg(out.join("MiDropExt.cer"));
    if let Some(value) = std::env::var_os("MIPCM_MIDROP_LOCAL_CERTIFICATE") {
        let cert = std::path::absolute(value).expect("MiDropExt 公钥证书路径无效");
        assert!(
            cert.is_file()
                && cert
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("cer")),
            "需要匹配的 .cer 公钥证书"
        );
        println!("cargo:rerun-if-changed={}", cert.display());
        verify.arg("-ExpectedCertificate").arg(cert);
    }
    let result = verify.output().expect("校验 MiDropExt 需要 PowerShell 7");
    assert!(
        result.status.success(),
        "MiDropExt 校验失败：{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let metadata = String::from_utf8(result.stdout).unwrap();
    let (kind, expires) = metadata.trim().split_once(' ').expect("未读取到签名信息");
    assert!(
        matches!(kind, "self" | "public") && expires.len() == 19 && !expires.contains(['\r', '\n'])
    );
    if kind == "self" {
        println!("cargo:rustc-cfg=midrop_self_signed");
    }
    let pair = Sha256::new()
        .chain_update(std::fs::read(out.join("MiDropExt.cer")).unwrap())
        .chain_update(std::fs::read(snapshot).unwrap())
        .finalize();
    println!("cargo:rustc-env=MIPCM_MIDROP_PAIR={pair:X}");
    println!("cargo:rustc-env=MIPCM_MIDROP_EXPIRES={expires}");
    println!("cargo:rustc-cfg=midrop_signed");
}
