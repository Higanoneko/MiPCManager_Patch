#[path = "../resources/windows.rs"]
mod windows;

fn main() {
    // 两个 COM 导出仅由系统按名称解析，不生成供其他项目静态链接的导入库。
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rerun-if-changed=exports.def");
        println!(
            "cargo:rustc-cdylib-link-arg=/DEF:{}/exports.def",
            env!("CARGO_MANIFEST_DIR")
        );
        // 系统从分享进程读取图标时，也使用与资源管理器相同的互传图标。
        println!("cargo:rerun-if-changed=MiDropShare.rc");
        println!("cargo:rerun-if-changed=mipcplus_midrop.rc");
        println!("cargo:rerun-if-changed=../assets/MiDrop.ico");
        println!("cargo:rerun-if-changed=../resources/version.rcinc");
        println!("cargo:rerun-if-changed=../resources/windows.rs");
        windows::embed("MiDropShare.rc", "MiDropShare.exe");
        windows::embed("mipcplus_midrop.rc", "mipcplus_midrop.dll");
    }
}
