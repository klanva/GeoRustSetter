fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icons/icon.ico");
        res.set("ProductName", "GeoRustSetter");
        res.set(
            "FileDescription",
            "64-bit native Rust photo & video geotagger (JPEG/PNG/MP4/RAW)",
        );
        res.set("LegalCopyright", "MIT License (c) 2026 klanva");
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource compile failed: {err}");
        }
    }
}
