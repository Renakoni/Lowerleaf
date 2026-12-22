fn main() {
    // Without a declared input Cargo also watches unrelated files on Linux.
    println!("cargo:rerun-if-changed=assets/lowerleaf.ico");
    // The build script runs on the host. Cross-checking another platform
    // from a Mac must not compile or link the AppKit bridge into that target.
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/platform/macos.m");
        println!("cargo:rustc-link-lib=framework=AppKit");
        cc::Build::new()
            .file("src/platform/macos.m")
            .flag("-fobjc-arc")
            .compile("lowerleaf_macos");
    }
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/lowerleaf.ico")
            .set("ProductName", "Lowerleaf")
            .set("FileDescription", "Lowerleaf · 本地 LaTeX 与 Typst 编辑器")
            .compile()
            .expect("Windows application resources");
    }
}
