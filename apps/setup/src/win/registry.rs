//! The uninstall entry, under `HKEY_CURRENT_USER` only.
//!
//! Adapted from opencode-rune's `crates/win-install` (`win/registry.rs`; MIT, see
//! `LICENSE.opencode-rune`).

use std::path::{Path, PathBuf};

use windows_registry::CURRENT_USER;

use crate::product::{self, Value};

pub fn write_entry(root: &Path, version: &str, size_kb: u32, date: &str) -> Result<(), String> {
    let key_name = product::uninstall_key();
    let key = CURRENT_USER.create(&key_name).map_err(|e| format!("HKCU\\{key_name}: {e}"))?;
    for (name, value) in product::uninstall_entry(root, version, size_kb, date) {
        let written = match value {
            Value::Text(text) => key.set_string(name, text),
            Value::Number(n) => key.set_u32(name, n),
        };
        written.map_err(|e| format!("HKCU\\{key_name} {name}: {e}"))?;
    }
    Ok(())
}

/// The install folder and version the entry names, when there is one.
pub fn installed() -> Option<(PathBuf, String)> {
    let key = CURRENT_USER.open(product::uninstall_key()).ok()?;
    let root = key.get_string("InstallLocation").ok().filter(|r| !r.is_empty())?;
    Some((PathBuf::from(root), key.get_string("DisplayVersion").unwrap_or_default()))
}

/// `Ok(true)` when it removed the entry, `Ok(false)` when there was none.
pub fn remove_entry() -> Result<bool, String> {
    let key = product::uninstall_key();
    if CURRENT_USER.open(&key).is_err() {
        return Ok(false);
    }
    CURRENT_USER.remove_tree(&key).map(|()| true).map_err(|e| format!("HKCU\\{key}: {e}"))
}
