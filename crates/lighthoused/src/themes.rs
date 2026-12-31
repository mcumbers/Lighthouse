//! Screen themes: folders holding an `index.html`, in the `themes` folder Lighthouse ships
//! with and in `themes` in the user's config directory (a user's theme with the same folder
//! name replaces a shipped one). The config's `theme` picks one by folder name; `--theme`
//! fixes one file instead.

use lighthouse_actions::config::Config;
use lighthouse_core::theme::Theme;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::{info, warn};

/// The theme used when the config names none (or one that isn't there).
pub const DEFAULT: &str = "default";

#[derive(Debug, Clone, Serialize)]
pub struct ThemeInfo {
    /// Folder name, as saved in the config.
    pub id: String,
    /// From the page's `<title>`, else the folder name.
    pub name: String,
    /// Found in the user's folder rather than shipped.
    pub user: bool,
    #[serde(skip)]
    pub path: PathBuf,
}

/// Every theme in `folders`, sorted by name; a later folder's theme replaces an earlier one's
/// with the same id. The last folder is the user's.
pub fn discover(folders: &[PathBuf]) -> Vec<ThemeInfo> {
    let mut found: std::collections::BTreeMap<String, ThemeInfo> = Default::default();
    for (i, folder) in folders.iter().enumerate() {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path().join("index.html");
            if !path.is_file() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let name = title(&path).unwrap_or_else(|| id.clone());
            found.insert(id.clone(), ThemeInfo { id, name, user: i + 1 == folders.len() && folders.len() > 1, path });
        }
    }
    let mut themes: Vec<_> = found.into_values().collect();
    themes.sort_by(|a, b| (a.id != DEFAULT, a.name.to_lowercase()).cmp(&(b.id != DEFAULT, b.name.to_lowercase())));
    themes
}

fn title(path: &Path) -> Option<String> {
    let html = std::fs::read_to_string(path).ok()?;
    let start = html.find("<title>")? + "<title>".len();
    let end = start + html[start..].find("</title>")?;
    let t = html[start..end].trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Which theme is in use, and the folders to find others in.
pub struct Picker {
    pub folders: Vec<PathBuf>,
    /// `--theme`: always this file, whatever the config says.
    pub fixed: Option<PathBuf>,
    /// The id (or fixed path) of the loaded theme.
    current: Option<String>,
}

impl Picker {
    pub fn new(folders: Vec<PathBuf>, fixed: Option<PathBuf>) -> Self {
        Picker { folders, fixed, current: None }
    }

    /// Where the user's own themes go: the last folder, after the shipped ones.
    pub fn user_folder(&self) -> Option<&PathBuf> {
        self.folders.last().filter(|_| self.folders.len() > 1)
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// Load the theme `config` asks for, if it isn't the one loaded already. `None` when it's
    /// unchanged or couldn't be loaded (the current one stays).
    pub fn pick(&mut self, config: &Config) -> anyhow::Result<Option<Arc<Theme>>> {
        let (key, path) = match &self.fixed {
            Some(path) => (path.display().to_string(), path.clone()),
            None => {
                let wanted = config.theme.as_deref().unwrap_or(DEFAULT);
                let themes = discover(&self.folders);
                let found = themes.iter().find(|t| t.id == wanted).or_else(|| {
                    warn!("theme {wanted:?} isn't in {:?}; using {DEFAULT:?}", self.folders);
                    themes.iter().find(|t| t.id == DEFAULT)
                });
                let Some(t) = found else { anyhow::bail!("no themes found in {:?}", self.folders) };
                (t.id.clone(), t.path.clone())
            }
        };
        if self.current.as_deref() == Some(key.as_str()) {
            return Ok(None);
        }
        let theme = Theme::load(&path).map_err(|e| anyhow::anyhow!("loading theme {}: {e:#}", path.display()))?;
        info!("theme: {}", path.display());
        self.current = Some(key);
        Ok(Some(Arc::new(theme)))
    }
}
