// Shared by the Windows programs' build scripts (`include!`d): embed the
// rustdeck icon and version info in exe `bin` with the Windows SDK's rc.exe.
// Skipped when the host isn't Windows (cross-checking from Linux), and only
// a warning if rc.exe is missing: the exe just gets the default icon.

#[allow(dead_code)]
fn windows_icon(bin: &str, description: &str) {
    println!("cargo:rerun-if-changed=../../packaging/windows/rustdeck.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../../packaging/windows/rustdeck.ico")
            .set("ProductName", "rustdeck")
            .set("FileDescription", description)
            .set("CompanyName", "evulnet")
            .set("LegalCopyright", "MIT licence");
        if let Err(e) = r.compile_for(bin) {
            println!("cargo:warning=no Windows icon for {bin}: {e}");
        }
    }
    let _ = (bin, description);
}
