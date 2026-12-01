//! Embeds the app icon into `sanirc.exe` on Windows.
//!
//! GPUI takes the window's icon (title bar, taskbar, Alt-Tab) from the
//! executable's icon resource with ID 1, and Explorer shows the same one.
//!
//! The source is `assets/carrot.svg`. `assets/carrot.ico` holds it rendered at
//! 16, 20, 24, 32, 40, 48 and 64 px (uncompressed) and 256 px (PNG), each size
//! rendered from the SVG rather than scaled down from a bigger one.

fn main() {
    println!("cargo:rerun-if-changed=assets/carrot.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_icon();
    }
}

#[cfg(windows)]
fn embed_icon() {
    let mut res = winresource::WindowsResource::new();
    // ID 1, the one GPUI loads.
    res.set_icon("assets/carrot.ico");
    if let Err(e) = res.compile() {
        panic!("embedding the app icon failed: {e}");
    }
}

/// Cross-compiling for Windows from elsewhere: no resource compiler set up, so
/// the build goes on without the icon.
#[cfg(not(windows))]
fn embed_icon() {
    println!("cargo:warning=building for Windows from another OS: sanirc.exe gets no icon");
}
