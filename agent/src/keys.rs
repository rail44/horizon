//! Where the agent's keys are kept: the operating system's keystore (the
//! Secret Service on Linux, the Keychain on macOS), each key under the
//! name of what it is the key of (docs/provider-configuration.md, "Keys").
//! `horizon-agent configure` writes them; the agent reads them as it starts.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// The service the keystore's entries are under.
const SERVICE: &str = "horizon";

/// The variable that names a file standing in for the keystore, where
/// there is none to ask: a test's process, a machine without one.
pub const FILE_VAR: &str = "HORIZON_AGENT_KEYS";

/// The keys, each by the name of what it is the key of.
pub trait Keys: Send + Sync {
    /// The key of `name`; `None` when there is none. Why it was not read.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, key: &str) -> Result<(), String>;
    /// Forgets the key of `name`; one that is not there is forgotten.
    fn remove(&self, name: &str) -> Result<(), String>;
}

/// The keys the process reads and writes: the file `var` names
/// ([`FILE_VAR`]), else the operating system's keystore.
pub fn open(var: impl Fn(&str) -> Option<String>) -> Box<dyn Keys> {
    match var(FILE_VAR).filter(|path| !path.is_empty()) {
        Some(path) => Box::new(KeyFile(PathBuf::from(path))),
        None => Box::new(Keystore),
    }
}

/// The operating system's keystore.
pub struct Keystore;

impl Keystore {
    fn entry(name: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, name).map_err(|error| format!("the keystore: {error}"))
    }
}

impl Keys for Keystore {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        match Self::entry(name)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(format!("the keystore: {error}")),
        }
    }

    fn set(&self, name: &str, key: &str) -> Result<(), String> {
        (Self::entry(name)?.set_password(key)).map_err(|error| format!("the keystore: {error}"))
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("the keystore: {error}")),
        }
    }
}

/// A TOML file of `name = "key"` lines, read and written whole.
pub struct KeyFile(pub PathBuf);

impl KeyFile {
    fn read(&self) -> Result<BTreeMap<String, String>, String> {
        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", self.0.display());
        match std::fs::read_to_string(&self.0) {
            Ok(text) => toml::from_str(&text).map_err(|error| failed(&error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(failed(&error)),
        }
    }

    fn write(&self, keys: &BTreeMap<String, String>) -> Result<(), String> {
        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", self.0.display());
        let text = toml::to_string(keys).map_err(|error| failed(&error))?;
        std::fs::write(&self.0, text).map_err(|error| failed(&error))
    }
}

impl Keys for KeyFile {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.read()?.remove(name))
    }

    fn set(&self, name: &str, key: &str) -> Result<(), String> {
        let mut keys = self.read()?;
        keys.insert(name.to_string(), key.to_string());
        self.write(&keys)
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        let mut keys = self.read()?;
        match keys.remove(name) {
            Some(_) => self.write(&keys),
            None => Ok(()),
        }
    }
}

/// Keys held in the process.
#[derive(Default)]
pub struct Held(Mutex<BTreeMap<String, String>>);

impl Held {
    /// The keys of `pairs`, each a name and its key.
    pub fn of(pairs: &[(&str, &str)]) -> Self {
        let keys = (pairs.iter()).map(|(name, key)| (name.to_string(), key.to_string()));
        Self(Mutex::new(keys.collect()))
    }
}

impl Keys for Held {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(keys.get(name).cloned())
    }

    fn set(&self, name: &str, key: &str) -> Result<(), String> {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.insert(name.to_string(), key.to_string());
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.remove(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_file_keeps_what_it_is_given_until_it_is_removed() {
        let dir = std::env::temp_dir().join(format!("horizon-agent-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let keys = KeyFile(dir.join("keys.toml"));
        assert_eq!(keys.get("openai"), Ok(None));
        keys.set("openai", "one").unwrap();
        keys.set("exa", "two").unwrap();
        assert_eq!(keys.get("openai"), Ok(Some("one".to_string())));
        keys.remove("openai").unwrap();
        keys.remove("openai").unwrap();
        assert_eq!(keys.get("openai"), Ok(None));
        assert_eq!(keys.get("exa"), Ok(Some("two".to_string())));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_keys_are_the_named_file_or_else_the_keystore() {
        let named = open(|name| (name == FILE_VAR).then(|| "/nowhere/keys.toml".to_string()));
        assert_eq!(named.get("openai"), Ok(None));
    }
}
