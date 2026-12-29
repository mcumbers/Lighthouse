//! Build in the public key that the plugin catalog must be signed with: the same key as the
//! app's updates (`assets/update-key.pub`, see docs/building.md). Without it, the catalog
//! can't be used.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/update-key.pub");
    if let Ok(key) = std::fs::read_to_string("../../assets/update-key.pub") {
        let key = key.trim();
        if !key.is_empty() {
            println!("cargo:rustc-env=LIGHTHOUSE_UPDATE_KEY={key}");
        }
    }
}
