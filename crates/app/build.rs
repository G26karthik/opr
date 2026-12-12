fn main() {
    slint_build::compile_with_config(
        "ui/main.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent".into()),
    )
    .unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // The icon (rendered from assets/icon.svg at 16 to 256 pixels) and the manifest: per-monitor DPI,
        // UTF-8, common controls 6.
        embed_resource::compile("assets/opr.rc", embed_resource::NONE).manifest_required().unwrap();
        // Windows N editions lack the Media Foundation libraries. Loading them on first use lets the
        // application start and explain, instead of the loader refusing to run it.
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        for dll in ["mfplat.dll", "mf.dll", "mfreadwrite.dll"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
    }
    println!("cargo:rerun-if-changed=assets");
}
