//! - Windows: put the app icon into lighthouse.exe, for Explorer, the Start menu and the
//!   desktop shortcut (cargo-packager doesn't). Other platforms get theirs from the app bundle.
//! - Build in the public key that updates must be signed with (`assets/update-key.pub`, see
//!   docs/building.md). Without it, the app doesn't update.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/update-key.pub");
    if let Ok(key) = std::fs::read_to_string("../../assets/update-key.pub") {
        let key = key.trim();
        if !key.is_empty() {
            println!("cargo:rustc-env=LIGHTHOUSE_UPDATE_KEY={key}");
        }
    }
    println!("cargo:rerun-if-changed=../../assets/icon/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon/app.ico");
        res.set("ProductName", "Lighthouse");
        res.set("FileDescription", "Lighthouse");
        if let Err(e) = res.compile() {
            panic!("embedding the Windows icon: {e}");
        }
    }
}
