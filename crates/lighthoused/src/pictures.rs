//! The images the screen's HTML can show: media cards' current frames (`lh-media://KEY`) and
//! the picture files plugins come with (`lh-plugin://PLUGIN/sun.svg`, which is
//! `assets/sun.svg` in that plugin's folder).

use crate::media::Media;
use lighthouse_actions::plugin::ASSETS;
use lighthouse_render_blitz::{Bytes, Resources};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tracing::warn;

const EXTENSIONS: [&str; 4] = ["svg", "png", "jpg", "jpeg"];
/// The biggest file read. A picture for an 800x480 screen is far smaller.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

pub struct Pictures {
    media: Arc<Media>,
    /// Running plugins' folders, by id.
    plugins: RwLock<HashMap<String, PathBuf>>,
    /// Files read so far, by address; `None` for ones that can't be shown.
    files: RwLock<HashMap<String, Option<Bytes>>>,
}

impl Pictures {
    pub fn new(media: Arc<Media>) -> Self {
        Pictures { media, plugins: Default::default(), files: Default::default() }
    }

    /// Show pictures from these plugins' folders. Forgets the files read before, as a plugin
    /// may have been updated.
    pub fn set_plugins(&self, folders: HashMap<String, PathBuf>) {
        *self.plugins.write().unwrap() = folders;
        self.files.write().unwrap().clear();
    }

    fn read(&self, address: &str) -> anyhow::Result<Bytes> {
        let (plugin, file) = address.split_once('/').unwrap_or((address, ""));
        let file = decode(file);
        let folder = self.plugins.read().unwrap().get(plugin).cloned().ok_or_else(|| anyhow::anyhow!("there's no plugin {plugin:?}"))?;
        // Only what's inside the assets folder.
        anyhow::ensure!(
            !file.contains(['\\', ':']) && file.split('/').all(|part| !part.is_empty() && part != "." && part != ".."),
            "not a file in the plugin's {ASSETS} folder"
        );
        let extension = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        anyhow::ensure!(EXTENSIONS.contains(&extension.as_str()), "pictures can be {}", EXTENSIONS.join(", "));
        let path = folder.join(ASSETS).join(file);
        let size = std::fs::metadata(&path)?.len();
        anyhow::ensure!(size <= MAX_BYTES, "it's too big ({size} bytes)");
        Ok(Bytes::from(std::fs::read(&path)?))
    }
}

impl Resources for Pictures {
    fn get(&self, url: &str) -> Option<Bytes> {
        let Some(address) = url.strip_prefix("lh-plugin://") else { return self.media.get(url) };
        if let Some(known) = self.files.read().unwrap().get(address) {
            return known.clone();
        }
        // A name made from a value that isn't there yet (`icons/{{...}}.svg`) is no mistake.
        let unnamed = address.rsplit('/').next().is_some_and(|name| name.starts_with('.'));
        let found = self.read(address).inspect_err(|e| if !unnamed { warn!("picture {url}: {e:#}") }).ok();
        self.files.write().unwrap().insert(address.to_string(), found.clone());
        found
    }
}

/// Undo a URL's %XX.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_only_pictures_in_a_plugins_assets() {
        let dir = std::env::temp_dir().join(format!("lighthouse-pictures-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets/icons")).unwrap();
        for file in ["secret.svg", "assets/a b.svg", "assets/icons/sun.PNG", "assets/cards.html"] {
            std::fs::write(dir.join(file), file).unwrap();
        }
        let p = Pictures::new(Default::default());
        p.set_plugins(HashMap::from([("wx".to_string(), dir.clone())]));
        assert_eq!(p.get("lh-plugin://wx/a%20b.svg").unwrap(), "assets/a b.svg");
        assert_eq!(p.get("lh-plugin://wx/icons/sun.PNG").unwrap(), "assets/icons/sun.PNG");
        for bad in ["wx/../secret.svg", "wx/%2e%2e/secret.svg", "wx/..%5csecret.svg", "wx//a.svg", "wx/cards.html", "wx/none.svg", "wx", "other/a b.svg", "wx/%"] {
            assert!(p.get(&format!("lh-plugin://{bad}")).is_none(), "{bad}");
        }
        std::fs::write(dir.join("assets/a b.svg"), "new").unwrap();
        assert_eq!(p.get("lh-plugin://wx/a%20b.svg").unwrap(), "assets/a b.svg", "kept in memory");
        p.set_plugins(HashMap::from([("wx".to_string(), dir.clone())]));
        assert_eq!(p.get("lh-plugin://wx/a%20b.svg").unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
