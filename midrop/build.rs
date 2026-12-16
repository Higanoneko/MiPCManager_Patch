fn main() {
    // 两个 COM 导出仅由系统按名称解析，不生成供其他项目静态链接的导入库。
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rerun-if-changed=exports.def");
        println!(
            "cargo:rustc-cdylib-link-arg=/DEF:{}/exports.def",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
