fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/Kidal.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/Kidal.ico")
            .set_language(0x0409)
            .set("ProductName", "Kidal")
            .set("FileDescription", "Kidal")
            .set("InternalName", "Kidal")
            .set("OriginalFilename", "Kidal.exe")
            .set("Comments", "Medal Rust Optimized")
            .compile()?;
    }
    Ok(())
}
