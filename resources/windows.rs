//! Both workspace packages get their Windows file properties from Cargo.
pub fn embed(resource: &str, binary: &str) {
    let version = env!("CARGO_PKG_VERSION");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let header = format!(
        "#define APP_VERSION {},{},{},0\n#define APP_VERSION_TEXT \"{version}\"\n#define APP_EXE \"{binary}.exe\"\n",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    );
    std::fs::write(out.join(format!("{binary}.h")), header).unwrap();
    embed_resource::compile_for(resource, [binary], embed_resource::ParamsIncludeDirs([out]))
        .manifest_required()
        .unwrap();
}
