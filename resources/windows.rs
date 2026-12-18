//! Both workspace packages get their Windows file properties from Cargo.
pub fn embed(resource: &str, filename: &str) {
    let (target, extension) = filename
        .rsplit_once('.')
        .expect("Windows target must have a file extension");
    let file_type = match extension {
        "exe" => "0x1L", // VFT_APP
        "dll" => "0x2L", // VFT_DLL
        _ => panic!("Unsupported Windows output: {filename}"),
    };
    let version = env!("CARGO_PKG_VERSION");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let header = format!(
        "#define APP_VERSION {},{},{},0\n\
         #define APP_VERSION_TEXT \"{version}\"\n\
         #define APP_FILENAME \"{filename}\"\n\
         #define APP_FILE_TYPE {file_type}\n",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    );
    std::fs::write(out.join(format!("{target}.h")), header).unwrap();
    let includes = embed_resource::ParamsIncludeDirs([out]);
    let result = if extension == "dll" {
        embed_resource::compile_for_cdylib(resource, includes)
    } else {
        embed_resource::compile_for(resource, [target], includes)
    };
    result.manifest_required().unwrap();
}
