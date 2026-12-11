//! `[grants]`: what each extension is permitted to reach outside the page
//! (`docs/extension-boundary-design.md`).
//!
//! ```toml
//! [grants.extension.agent]
//! fetch = ["cdn.agentclientprotocol.com"]
//! start = ["npx"]
//! ```
//!
//! It lives in the user's own config file, never in a repository: a
//! tracked file would let what is cloned widen its own authority.

use serde::Deserialize;

/// `[grants]`: the whole section. A table, so that another kind of grant
/// can join `extension` in it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawGrantsConfig {
    /// `[grants.extension.<name>]`: what the extension of that name is
    /// permitted to reach outside the page.
    pub extension: std::collections::BTreeMap<String, RawExtensionGrant>,
}

/// One `[grants.extension.<name>]` entry: what its person has permitted
/// the extension, of what its manifest says it reaches.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RawExtensionGrant {
    /// The hosts it fetches from, by name.
    pub fetch: Vec<String>,
    /// The programs it starts, each by its name as a command writes it.
    pub start: Vec<String>,
}
