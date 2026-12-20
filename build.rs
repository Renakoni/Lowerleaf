fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/lowerleaf.ico");
        winresource::WindowsResource::new()
            .set_icon("assets/lowerleaf.ico")
            .set("ProductName", "Lowerleaf")
            .set("FileDescription", "Lowerleaf · 本地 LaTeX 与 Typst 编辑器")
            .compile()
            .expect("Windows application resources");
    }
}
