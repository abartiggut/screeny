fn main() {
    println!("cargo:rerun-if-changed=screeny.rc");
    println!("cargo:rerun-if-changed=assets/screeny.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version_words = format!("{},{},{},0", env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH"));
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/screeny.ico");
    let content = include_str!("screeny.rc")
        .replace("@ICON@", &icon.to_string_lossy().replace('\\', "/"))
        .replace("@FILEVERSION@", &version_words)
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"));
    let target = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("screeny.rc");
    std::fs::write(&target, content).expect("write Screeny Windows resources");
    embed_resource::compile_for(target, ["screeny"], embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed Screeny Windows resources");
}
