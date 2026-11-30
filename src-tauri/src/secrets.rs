//! API keys, in the OS keychain.
//!
//! Not in a JSON file next to the app, which is where these normally end up and
//! where every other process running as the user can read them. macOS Keychain,
//! Windows Credential Manager, and the Secret Service on Linux all exist for
//! exactly this.
//!
//! If the keychain is unavailable — a headless Linux box, a locked session —
//! the functions return an error rather than silently falling back to a file,
//! because a silent fallback is worse than a visible failure.

use keyring::Entry;

const SERVICE: &str = "com.syrune.app";

fn entry(provider: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, &format!("provider:{provider}"))
        .map_err(|e| format!("keychain unavailable: {e}"))
}

pub fn set(provider: &str, key: &str) -> Result<(), String> {
    if provider.trim().is_empty() {
        return Err("provider is empty".into());
    }
    match entry(provider)?.set_password(key) {
        Ok(()) => Ok(()),
        Err(e) => Err(format!("could not save the key: {e}")),
    }
}

pub fn get(provider: &str) -> Result<Option<String>, String> {
    match entry(provider)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("could not read the key: {e}")),
    }
}

pub fn delete(provider: &str) -> Result<(), String> {
    match entry(provider)?.delete_credential() {
        Ok(()) => Ok(()),
        // Deleting a key that is not there is not an error worth surfacing.
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("could not delete the key: {e}")),
    }
}

/// Whether a key is stored, without returning it.
///
/// The settings screen needs to show "saved" or "not saved" and nothing else.
/// Sending the key to the frontend so it can render a dot is how keys end up in
/// a devtools console.
pub fn has(provider: &str) -> bool {
    matches!(get(provider), Ok(Some(_)))
}

pub fn masked(provider: &str) -> Option<String> {
    let key = get(provider).ok().flatten()?;
    if key.len() <= 8 {
        return Some("•".repeat(key.len().max(4)));
    }
    Some(format!("{}…{}", &key[..4], &key[key.len() - 4..]))
}
