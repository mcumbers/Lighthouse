//! The plugin catalog: plugins published in the `mcumbers/Lighthouse-Plugins` repo, which the
//! settings page can install, update and remove (docs/plugins.md, "The plugin catalog").
//!
//! Each release there carries `catalog.json` (every plugin: name, description, version, and
//! a download for each platform with its SHA-256) and `catalog.json.sig`, signed with the same
//! key as Lighthouse's own updates. So:
//! 1. the catalog is only used if its signature matches the key built into Lighthouse
//!    (`assets/update-key.pub`), which only its developer can sign with;
//! 2. a download is only unpacked if its SHA-256 matches the signed catalog's.
//!
//! A download is a `.tar.gz` of the plugin's folder (with its `plugin.json` at the top). It's
//! unpacked next to the install folder's plugins, then swapped in, so a failure leaves the
//! installed copy as it was.
//!
//! `LIGHTHOUSE_PLUGIN_CATALOG` replaces the catalog's address, and in development builds
//! `LIGHTHOUSE_CATALOG_KEY` the key, for testing with a local, test-signed catalog.

use anyhow::{Context, bail, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CATALOG: &str = "https://github.com/mcumbers/Lighthouse-Plugins/releases/latest/download/catalog.json";

/// The update key, built in by build.rs.
const PUBLIC_KEY: Option<&str> = option_env!("LIGHTHOUSE_UPDATE_KEY");

/// Largest download accepted.
const MAX_DOWNLOAD: usize = 200 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub plugins: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// The oldest Lighthouse it works with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_lighthouse: Option<String>,
    /// By platform (`windows-x86_64`, `macos-aarch64`, `linux-x86_64`, ...), or `any` for
    /// plugins that run the same everywhere (scripts).
    pub downloads: BTreeMap<String, Download>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Download {
    pub url: String,
    pub sha256: String,
}

impl Entry {
    /// This platform's download, if there is one.
    pub fn download(&self) -> Option<&Download> {
        self.downloads.get(&platform()).or_else(|| self.downloads.get("any"))
    }

    /// Whether this version of Lighthouse is new enough for it.
    pub fn compatible(&self) -> bool {
        let Some(min) = &self.min_lighthouse else { return true };
        match (semver::Version::parse(min), semver::Version::parse(env!("CARGO_PKG_VERSION"))) {
            (Ok(min), Ok(this)) => this >= min,
            _ => false,
        }
    }
}

/// This platform, as the catalog names it (the same as the app's updates).
pub fn platform() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// Whether `a` is a newer version than `b` (both semver; anything unreadable isn't).
pub fn newer(a: &str, b: &str) -> bool {
    matches!((semver::Version::parse(a), semver::Version::parse(b)), (Ok(a), Ok(b)) if a > b)
}

fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Lighthouse/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()?)
}

async fn get(client: &reqwest::Client, url: &str) -> anyhow::Result<Vec<u8>> {
    let response = client.get(url).send().await.with_context(|| format!("couldn't reach {url}"))?;
    ensure!(response.status().is_success(), "{url}: {}", response.status());
    if let Some(len) = response.content_length() {
        ensure!(len as usize <= MAX_DOWNLOAD, "{url} is too big ({len} bytes)");
    }
    let bytes = response.bytes().await?;
    ensure!(bytes.len() <= MAX_DOWNLOAD, "{url} is too big");
    Ok(bytes.to_vec())
}

fn key() -> anyhow::Result<String> {
    if cfg!(debug_assertions)
        && let Ok(k) = std::env::var("LIGHTHOUSE_CATALOG_KEY")
    {
        return Ok(k);
    }
    PUBLIC_KEY.map(str::to_string).context("this build of Lighthouse has no signing key (assets/update-key.pub), so it can't use the plugin catalog")
}

/// Check a minisign signature, as cargo-packager writes them (both the key and the signature
/// are base64 of minisign's text files).
fn verify(data: &[u8], signature: &[u8], key: &str) -> anyhow::Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let key_text = String::from_utf8(b64.decode(key.trim())?)?;
    let public = minisign_verify::PublicKey::decode(&key_text).map_err(|e| anyhow::anyhow!("the signing key: {e}"))?;
    let sig_text = String::from_utf8(b64.decode(String::from_utf8_lossy(signature).trim())?)?;
    let sig = minisign_verify::Signature::decode(&sig_text).map_err(|e| anyhow::anyhow!("the catalog's signature: {e}"))?;
    public.verify(data, &sig, true).map_err(|_| anyhow::anyhow!("the catalog's signature doesn't match: it wasn't published by Lighthouse's developer"))
}

/// Fetch the catalog and check its signature.
pub async fn fetch() -> anyhow::Result<Catalog> {
    let key = key()?;
    let url = std::env::var("LIGHTHOUSE_PLUGIN_CATALOG").unwrap_or_else(|_| CATALOG.into());
    let client = client()?;
    let data = get(&client, &url).await?;
    let signature = get(&client, &format!("{url}.sig")).await?;
    verify(&data, &signature, &key)?;
    let catalog: Catalog = serde_json::from_slice(&data).context("reading the catalog")?;
    Ok(catalog)
}

/// Download an entry's file for this platform and check it against the catalog's SHA-256.
pub async fn download(entry: &Entry) -> anyhow::Result<Vec<u8>> {
    let d = entry.download().with_context(|| format!("{} has no download for {}", entry.name, platform()))?;
    let data = get(&client()?, &d.url).await?;
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    ensure!(sum.eq_ignore_ascii_case(d.sha256.trim()), "the download of {} doesn't match the catalog (SHA-256), so it wasn't installed", entry.name);
    Ok(data)
}

/// Where plugin `id` is installed in `dir`, if it is.
pub fn installed_folder(dir: &Path, id: &str) -> Option<PathBuf> {
    let folder = dir.join(id);
    folder.join("plugin.json").is_file().then_some(folder)
}

/// Unpack a downloaded plugin into `dir/<id>`, replacing what's there. The archive's
/// `plugin.json` must be at its top and have this id.
pub fn unpack(id: &str, archive: &[u8], dir: &Path) -> anyhow::Result<()> {
    ensure!(!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "bad plugin id {id:?}");
    std::fs::create_dir_all(dir)?;
    let staging = dir.join(format!(".installing-{id}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let result = (|| -> anyhow::Result<()> {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        tar.set_preserve_permissions(true);
        // unpack_in refuses entries that would land outside `staging` ("../", absolute paths).
        for entry in tar.entries()? {
            let mut entry = entry?;
            if !entry.unpack_in(&staging)? {
                bail!("the download has a file outside its folder: {}", entry.path()?.display());
            }
        }
        let spec = lighthouse_actions::plugin::load(&staging).context("the download isn't a plugin")?;
        ensure!(spec.manifest.id == id, "the download is plugin {:?}, not {id:?}", spec.manifest.id);
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let target = dir.join(id);
    let old = dir.join(format!(".removing-{id}"));
    let _ = std::fs::remove_dir_all(&old);
    if target.exists() {
        std::fs::rename(&target, &old).with_context(|| format!("moving the installed {id} aside"))?;
    }
    if let Err(e) = std::fs::rename(&staging, &target) {
        // Put the old copy back.
        let _ = std::fs::rename(&old, &target);
        return Err(e).context(format!("installing {id}"));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin folder as a .tar.gz.
    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let gz = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            for (name, text) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(text.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                tar.append_data(&mut header, name, text.as_bytes()).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        out
    }

    const MANIFEST: &str = r#"{ "id": "demo", "name": "Demo", "version": "1.0.0", "protocol": 1, "run": ["demo"], "actions": [] }"#;

    #[test]
    fn unpacks_and_replaces() {
        let dir = std::env::temp_dir().join(format!("lighthouse-catalog-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        unpack("demo", &archive(&[("plugin.json", MANIFEST), ("demo", "v1")]), &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("demo/demo")).unwrap(), "v1");
        unpack("demo", &archive(&[("plugin.json", MANIFEST), ("demo", "v2"), ("assets/icons/a.svg", "a")]), &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("demo/assets/icons/a.svg")).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(dir.join("demo/demo")).unwrap(), "v2");
        assert!(installed_folder(&dir, "demo").is_some());

        // A different plugin, no manifest: refused, and the installed copy is untouched.
        assert!(unpack("demo", &archive(&[("plugin.json", &MANIFEST.replace("\"demo\",", "\"other\","))]), &dir).is_err());
        assert!(unpack("demo", &archive(&[("readme.txt", "hi")]), &dir).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("demo/demo")).unwrap(), "v2");
        assert!(!dir.join(".installing-demo").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_versions_and_platforms() {
        assert!(newer("1.2.0", "1.1.9"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("x", "1.0.0"));
        assert!(platform().contains(std::env::consts::ARCH));
        let entry: Entry = serde_json::from_value(serde_json::json!({
            "id": "demo", "name": "Demo", "version": "1.0.0", "min_lighthouse": "99.0.0",
            "downloads": { "any": { "url": "https://example.com/demo.tar.gz", "sha256": "00" } }
        }))
        .unwrap();
        assert!(entry.download().is_some(), "any covers every platform");
        assert!(!entry.compatible(), "needs a newer Lighthouse");
    }
}
