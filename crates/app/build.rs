fn main() {
    slint_build::compile_with_config(
        "ui/main.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent".into()),
    )
    .unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // The icon (rendered from assets/icon.svg at 16 to 256 pixels) and the manifest: per-monitor DPI,
        // UTF-8, common controls 6.
        // The version that Explorer and Task Manager show, from Cargo.toml.
        let version = std::env::var("CARGO_PKG_VERSION").unwrap();
        let n: Vec<&str> = version.split(|c: char| !c.is_ascii_digit()).take(3).collect();
        let (a, b, c) = (n[0], n[1], n[2]);
        let out = std::env::var("OUT_DIR").unwrap();
        let info = format!(
            r#"1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "OPR"
      VALUE "FileVersion", "{version}"
      VALUE "OriginalFilename", "opr.exe"
      VALUE "ProductName", "OPR"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
        );
        std::fs::write(format!("{out}/version.rc"), info).unwrap();
        let manifest = std::fs::read_to_string("assets/opr.manifest").unwrap();
        let identity = format!("version=\"{a}.{b}.{c}.0\"");
        assert!(manifest.contains(&identity), "assets/opr.manifest must carry {identity}, as Cargo.toml does");
        // assets/opr.rc includes version.rc from OUT_DIR.
        embed_resource::compile(
            "assets/opr.rc",
            embed_resource::ParamsMacrosAndIncludeDirs(embed_resource::NONE, [&out]),
        )
        .manifest_required()
        .unwrap();
        // Windows N editions lack the Media Foundation libraries. Loading them on first use lets the
        // application start and explain, instead of the loader refusing to run it.
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        for dll in ["mfplat.dll", "mf.dll", "mfreadwrite.dll"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
    }
    println!("cargo:rerun-if-changed=assets");
}
