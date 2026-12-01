//! Module settings of type `secret` (passwords, tokens), kept in the OS keychain: Credential
//! Manager on Windows, the login keychain on macOS, the Secret Service on Linux (GNOME Keyring
//! or KWallet; desktops without one can't keep secrets). Never written to the config file. Each one
//! is stored under the service "Lighthouse" with the account `<module>.<field>`.

use keyring::{Entry, Error};
use tracing::warn;

const SERVICE: &str = "Lighthouse";

fn entry(module: &str, key: &str) -> keyring::Result<Entry> {
    Entry::new(SERVICE, &format!("{module}.{key}"))
}

/// The stored value, if any. Keychain errors are logged and treated as "not set".
pub fn get(module: &str, key: &str) -> Option<String> {
    match entry(module, key).and_then(|e| e.get_password()) {
        Ok(v) => Some(v),
        Err(Error::NoEntry) => None,
        Err(e) => {
            warn!("reading {module}.{key} from the keychain: {e}");
            None
        }
    }
}

pub fn set(module: &str, key: &str, value: &str) -> anyhow::Result<()> {
    entry(module, key)?.set_password(value)?;
    Ok(())
}

pub fn delete(module: &str, key: &str) -> anyhow::Result<()> {
    match entry(module, key)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}
