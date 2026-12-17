//! Where the agent's keys are kept: the operating system's keystore (the
//! Secret Service on Linux, the Keychain on macOS), or, where a person
//! said so because there is none to reach, a file beside what is set up.
//! Each key is under the name of what it is the key of
//! (docs/provider-configuration.md, "Keys"). `rad-agent configure`
//! writes them; the agent reads them as it starts and again when its
//! configuration files change.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::provider::setup::{Home, Setup};
use std::sync::{Mutex, PoisonError};

/// The service the keystore's entries are under.
const SERVICE: &str = "rad-agent";

/// Where the keys are kept, as `providers.toml` says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kept {
    /// The operating system's keystore.
    #[default]
    Keystore,
    /// `keys.toml` beside `providers.toml`, readable by its owner only.
    File,
}

impl Kept {
    pub(crate) fn is_keystore(&self) -> bool {
        *self == Self::Keystore
    }
}

/// The keys, each by the name of what it is the key of.
pub trait Keys: Send + Sync {
    /// The key of `name`; `None` when there is none. Why it was not read.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, key: &str) -> Result<(), String>;
    /// Forgets the key of `name`; one that is not there is forgotten.
    fn remove(&self, name: &str) -> Result<(), String>;
}

/// Whether `setup` keeps the keys in `keys.toml` beside `providers.toml`,
/// and `home` has a directory for it.
pub(crate) fn in_file(home: &Home, setup: &Setup) -> bool {
    setup.keys == Kept::File && home.keys_file().is_some()
}

/// The keys where `setup` says they are kept: `keys.toml` when it says a
/// file and `home` has a directory for it, else `keystore`.
pub(crate) fn of<'a>(home: &Home, setup: &Setup, keystore: &'a dyn Keys) -> KeptIn<'a> {
    match (setup.keys, home.keys_file()) {
        (Kept::File, Some(file)) => KeptIn::File(KeyFile(file)),
        _ => KeptIn::Keystore(keystore),
    }
}

/// Where the keys are kept, as `providers.toml` says.
pub(crate) enum KeptIn<'a> {
    /// The operating system's keystore.
    Keystore(&'a dyn Keys),
    /// `keys.toml` beside `providers.toml`.
    File(KeyFile),
}

impl KeptIn<'_> {
    /// The file the keys are in, when they are in one.
    pub(crate) fn file(&self) -> Option<&KeyFile> {
        match self {
            Self::Keystore(_) => None,
            Self::File(file) => Some(file),
        }
    }
}

impl Keys for KeptIn<'_> {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        match self {
            Self::Keystore(keystore) => keystore.get(name),
            Self::File(file) => file.get(name),
        }
    }

    fn set(&self, name: &str, key: &str) -> Result<(), String> {
        match self {
            Self::Keystore(keystore) => keystore.set(name, key),
            Self::File(file) => file.set(name, key),
        }
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match self {
            Self::Keystore(keystore) => keystore.remove(name),
            Self::File(file) => file.remove(name),
        }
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

/// A TOML file of `name = "key"` lines, read and written whole, which
/// its owner alone reads.
pub struct KeyFile(pub PathBuf);

impl KeyFile {
    /// Whether the file can be read and parsed: why not.
    pub(crate) fn check(&self) -> Result<(), String> {
        self.read().map(|_| ())
    }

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
        // (The mode is given as the file is made: it is never there for
        // others to read. One that was there is narrowed.)
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = (std::fs::OpenOptions::new())
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.0)
            .map_err(|error| failed(&error))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| failed(&error))?;
        file.write_all(text.as_bytes())
            .map_err(|error| failed(&error))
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
        let dir = std::env::temp_dir().join(format!("rad-agent-keys-{}", std::process::id()));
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
    fn the_keys_are_the_file_beside_what_is_set_up_once_it_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rad-agent-keys-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("providers.toml"), "keys = \"file\"\n").unwrap();
        // One that others could read is narrowed as it is written.
        std::fs::write(dir.join("keys.toml"), "").unwrap();
        let open_to_all = std::fs::Permissions::from_mode(0o644);
        std::fs::set_permissions(dir.join("keys.toml"), open_to_all).unwrap();
        let home = Home::at(&dir);
        let keys = || of(&home, &home.setup().unwrap(), &Keystore);
        keys().set("openai", "one").unwrap();
        assert_eq!(keys().get("openai"), Ok(Some("one".to_string())));
        let mode = std::fs::metadata(dir.join("keys.toml")).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
