//! What `rad-agent configure` has set up, kept beside `config.toml`
//! (docs/provider-configuration.md): `providers.toml`, which names the
//! built-in providers that are turned on, the decision endpoints and where
//! the keys are kept, and
//! `providers/`, a file for each provider that is not built in, in
//! oi-kit's own form.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oi_kit_providers::declarative::{DeclarativeProviderConfig, deserialize_provider_config};
use serde::{Deserialize, Serialize};

use crate::keys::Kept;

/// `providers.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Setup {
    /// Where the keys are kept: the keystore, unless a person said a file.
    #[serde(skip_serializing_if = "Kept::is_keystore")]
    pub(crate) keys: Kept,
    /// The built-in providers that are turned on, by name.
    pub(crate) enabled: Vec<String>,
    /// The decision endpoints, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) decisions: BTreeMap<String, DecisionEndpoint>,
}

/// Where a decision model is asked: System One's route is `v1/systemone`
/// under `host`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct DecisionEndpoint {
    pub(crate) host: String,
}

/// The directory `config.toml` is in, where the set-up is kept.
#[derive(Clone, Debug)]
pub struct Home(Option<PathBuf>);

impl Home {
    /// The directory of the config file at `config`; nothing is set up
    /// where there is no such path.
    pub fn beside(config: Option<&Path>) -> Self {
        Self(config.and_then(Path::parent).map(Path::to_path_buf))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self(Some(dir.into()))
    }

    fn dir(&self) -> Result<&Path, String> {
        (self.0.as_deref()).ok_or_else(|| "there is no config directory".to_string())
    }

    /// The directory `config.toml` is in, when there is one.
    pub(crate) fn directory(&self) -> Option<&Path> {
        self.0.as_deref()
    }

    /// The file that keeps the keys where the keystore does not.
    pub(crate) fn keys_file(&self) -> Option<PathBuf> {
        self.0.as_ref().map(|dir| dir.join("keys.toml"))
    }

    /// `providers.toml`, beside `config.toml`.
    pub(crate) fn providers_file(&self) -> Option<PathBuf> {
        self.0.as_ref().map(|dir| dir.join("providers.toml"))
    }

    /// `providers.toml` as it is; one that is not there sets nothing up.
    pub(crate) fn setup(&self) -> Result<Setup, String> {
        let Some(path) = self.providers_file() else {
            return Ok(Setup::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Setup::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub(crate) fn save(&self, setup: &Setup) -> Result<(), String> {
        let path = self.dir()?.join("providers.toml");
        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let text = toml::to_string(setup).map_err(|error| failed(&error))?;
        std::fs::create_dir_all(self.dir()?).map_err(|error| failed(&error))?;
        std::fs::write(&path, text).map_err(|error| failed(&error))
    }

    /// The providers of `providers/`, as their files write them. A file
    /// that cannot be read or does not parse is named in the error.
    pub(crate) fn custom(&self) -> Result<Vec<DeclarativeProviderConfig>, String> {
        let Some(dir) = &self.0 else {
            return Ok(Vec::new());
        };
        let dir = dir.join("providers");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let entries =
            std::fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let mut configs = Vec::new();
        for entry in entries {
            let path = entry
                .map_err(|error| format!("{}: {error}", dir.display()))?
                .path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
            let content = std::fs::read_to_string(&path).map_err(|error| failed(&error))?;
            let config = deserialize_provider_config(&content).map_err(|error| failed(&error))?;
            configs.push(config);
        }
        Ok(configs)
    }

    /// Writes `config` as the file of the provider it names.
    pub(crate) fn save_custom(&self, config: &DeclarativeProviderConfig) -> Result<(), String> {
        let dir = self.dir()?.join("providers");
        let path = dir.join(format!("{}.json", config.name));
        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let text = serde_json::to_string_pretty(config).map_err(|error| failed(&error))?;
        std::fs::create_dir_all(&dir).map_err(|error| failed(&error))?;
        std::fs::write(&path, text + "\n").map_err(|error| failed(&error))
    }

    /// Removes the file of the provider `name`; whether there was one.
    pub(crate) fn remove_custom(&self, name: &str) -> Result<bool, String> {
        let path = self.dir()?.join("providers").join(format!("{name}.json"));
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_set_up_is_read_back_as_it_was_saved() {
        let dir = std::env::temp_dir().join(format!("rad-agent-setup-{}", std::process::id()));
        let home = Home::at(&dir);
        assert_eq!(home.setup(), Ok(Setup::default()));
        assert!(home.custom().unwrap().is_empty());
        let setup = Setup {
            keys: Kept::Keystore,
            enabled: vec!["openai".to_string(), "deepseek".to_string()],
            decisions: BTreeMap::from([(
                "liquid".to_string(),
                DecisionEndpoint {
                    host: "https://api.liquid.ai/decisions".to_string(),
                },
            )]),
        };
        home.save(&setup).unwrap();
        assert_eq!(home.setup(), Ok(setup));
        assert_eq!(
            std::fs::read_to_string(dir.join("providers.toml")).unwrap(),
            "enabled = [\"openai\", \"deepseek\"]\n\n\
             [decisions.liquid]\nhost = \"https://api.liquid.ai/decisions\"\n"
        );
        let custom =
            super::super::known::endpoint("deepinfra", "https://api.deepinfra.com/v1/openai");
        home.save_custom(&custom).unwrap();
        let read = home.custom().unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].name, "deepinfra");
        assert_eq!(home.remove_custom("deepinfra"), Ok(true));
        assert_eq!(home.remove_custom("deepinfra"), Ok(false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_is_set_up_where_there_is_no_config_directory() {
        let home = Home::beside(None);
        assert_eq!(home.setup(), Ok(Setup::default()));
        assert!(home.save(&Setup::default()).is_err());
    }
}
