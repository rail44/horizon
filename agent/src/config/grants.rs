//! `[grants]`: per-project filesystem trees and network destinations a
//! session may access from the start.
//!
//! ```toml
//! [[grants.project]]
//! root    = "/home/satoshi/src/github.com/rail44/horizon"
//! trees   = ["~/.cargo"]
//! network = ["build-cache.internal"]
//! ```
//!
//! `network` entries are domain names (`crates.io`, `*.example.com`) the
//! session's sandbox proxy lets through, so a project-trusted domain needs
//! no approval round trip. Validation is a light syntax check only
//! (non-empty, no URL scheme, no `/`, no whitespace, and not an `ip:port`
//! address); the proxy itself is the real gate at connect time.
//!
//! Three properties of this section are deliberate, not incidental:
//!
//! - **It lives in the user's own config file, never in the repository.**
//!   A tracked project file would let a cloned repository widen its own
//!   authority the moment an agent session opened it -- the classic
//!   confused deputy. This is direnv's allow model (the human, outside the
//!   repository, says which project may reach where), not VS Code's
//!   tracked-settings model.
//! - **It is keyed by project, not by machine or by spawn.** Needing
//!   `~/.cargo` is a property of developing *this* project.
//! - **Nothing here is command- or language-specific.** `trees` are plain
//!   paths; no rule in the agent maps a tool name to the directories it
//!   wants.
//!
//! Validation is warn-and-ignore, like every other section: a refused
//! entry names itself on stderr and drops out, and a file full of bad
//! grants still starts the agent with no grants rather than failing.
//!
//! This module keeps `horizon_sandbox` out of its own public surface --
//! [`ProjectGrant`] carries plain `PathBuf`s. The one thing it borrows
//! from that crate is the over-broad-tree *rule*
//! ([`horizon_sandbox::is_overbroad_tree`]), so the path a config file is
//! allowed to name and the path the sandbox will actually accept can never
//! drift apart.

mod resolution;

pub use resolution::resolve;

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// `[grants]`: the whole section. A table, so that another kind of grant
/// can join `project` in it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawGrantsConfig {
    /// `[[grants.project]]`, in file order.
    pub project: Vec<RawProjectGrant>,
}

/// One `[[grants.project]]` entry, exactly as written in the file --
/// unexpanded and unvalidated. [`resolve`] turns a list of these into
/// [`ProjectGrant`]s plus the warnings for whatever it refused.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RawProjectGrant {
    /// The project's main-repository toplevel. A session working in a
    /// derived worktree of this repository resolves back to this root.
    pub root: String,
    /// Directories granted read-write, as whole trees, to every session of
    /// this project.
    pub trees: Vec<String>,
    /// Domain names a sandboxed session of this project may reach beyond
    /// the empty runtime-approval default, pre-seeded into the session's
    /// network-proxy allowlist. An `ip:port` entry is refused: only domain
    /// names are taken.
    pub network: Vec<String>,
}

/// A validated `[[grants.project]]` entry: absolute paths, `~` already
/// expanded, every tree checked against the same over-broad rule the
/// sandbox enforces at spawn time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectGrant {
    pub root: PathBuf,
    pub trees: Vec<PathBuf>,
    /// Validated domain names from `network`, pre-seeded into a spawned
    /// session's `SessionDomainPolicy`.
    pub domains: Vec<String>,
}

/// The trees granted to a session whose project root is `project_root`.
/// Entries are matched by exact root path (both sides already canonical in
/// production: the config's own expansion here, and the git-resolved
/// repository toplevel on the session side). Several entries naming the
/// same root contribute all of their trees.
pub fn trees_for_project(entries: &[ProjectGrant], project_root: &Path) -> Vec<PathBuf> {
    collect_for_project(entries, project_root, |entry| &entry.trees)
}

/// The domain names granted to a session whose project root is
/// `project_root`. Same exact-root matching as [`trees_for_project`];
/// several entries naming the same root contribute all of their domains.
pub fn domains_for_project(entries: &[ProjectGrant], project_root: &Path) -> Vec<String> {
    collect_for_project(entries, project_root, |entry| &entry.domains)
}

/// Pushes `value` unless `values` already holds it, so every grant list
/// keeps first-seen order without duplicates.
pub(crate) fn push_unique<T: Clone + PartialEq>(values: &mut Vec<T>, value: &T) {
    if !values.contains(value) {
        values.push(value.clone());
    }
}

/// Exact-root union shared by every authority category, in first-seen order.
fn collect_for_project<T: Clone + PartialEq>(
    entries: &[ProjectGrant],
    project_root: &Path,
    values: impl Fn(&ProjectGrant) -> &[T],
) -> Vec<T> {
    let mut collected = Vec::new();
    for entry in entries.iter().filter(|entry| entry.root == project_root) {
        for value in values(entry) {
            push_unique(&mut collected, value);
        }
    }
    collected
}

/// Expands a leading `~`/`~/` against `home` and requires the result to be
/// absolute. A
/// `~user` form is deliberately *not* supported: it would need passwd
/// lookups to mean anything, and this file only ever describes the account
/// the agent runs as.
pub(crate) fn expand(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = if trimmed == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home?.join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    expanded.is_absolute().then_some(expanded)
}

/// Validates one `network` entry as a domain name. Only a light syntax
/// check: reject anything empty, carrying a URL scheme, a path separator,
/// or whitespace, since none of those is a bare domain name a proxy
/// `CONNECT` target could be. The proxy itself, not this function, is the
/// real gate at connect time.
fn validate_domain_entry(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("empty entry".to_string());
    }
    if trimmed.contains("://") {
        return Err(format!(
            "{trimmed:?} looks like a URL; write a bare domain name with no scheme"
        ));
    }
    if trimmed.contains('/') {
        return Err(format!(
            "{trimmed:?} contains '/'; write a bare domain name"
        ));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(format!(
            "{trimmed:?} contains whitespace; write a bare domain name"
        ));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &str, trees: &[&str]) -> RawProjectGrant {
        RawProjectGrant {
            root: root.to_string(),
            trees: trees.iter().map(|tree| tree.to_string()).collect(),
            network: Vec::new(),
        }
    }

    #[test]
    fn a_tilde_tree_expands_against_home() {
        let home = PathBuf::from("/home/someone");
        let (resolved, warnings) = resolve(&[entry("/src/project", &["~/.cargo"])], Some(&home));

        assert!(warnings.is_empty(), "warnings = {warnings:?}");
        assert_eq!(
            resolved,
            vec![ProjectGrant {
                root: PathBuf::from("/src/project"),
                trees: vec![PathBuf::from("/home/someone/.cargo")],
                domains: Vec::new(),
            }]
        );
    }

    #[test]
    fn a_tilde_root_expands_against_home_too() {
        let home = PathBuf::from("/home/someone");
        let (resolved, _) = resolve(
            &[entry("~/src/project", &["~/.cache/project"])],
            Some(&home),
        );

        assert_eq!(resolved[0].root, PathBuf::from("/home/someone/src/project"));
        assert_eq!(
            resolved[0].trees,
            vec![PathBuf::from("/home/someone/.cache/project")]
        );
    }

    #[test]
    fn home_itself_is_refused_with_a_named_warning() {
        let home = PathBuf::from("/home/someone");
        let (resolved, warnings) = resolve(&[entry("/src/project", &["~"])], Some(&home));

        assert!(resolved[0].trees.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("/home/someone"));
        assert!(warnings[0].contains("refusing to grant it"));
    }

    #[test]
    fn the_filesystem_root_and_system_directories_are_refused() {
        let home = PathBuf::from("/home/someone");
        let (resolved, warnings) = resolve(
            &[entry("/src/project", &["/", "/usr", "/etc", "~/.cargo"])],
            Some(&home),
        );

        assert_eq!(
            resolved[0].trees,
            vec![PathBuf::from("/home/someone/.cargo")],
            "only the sound tree survives"
        );
        assert_eq!(warnings.len(), 3, "warnings = {warnings:?}");
        assert!(warnings.iter().all(|w| w.contains("refusing to grant it")));
    }

    #[test]
    fn a_relative_tree_is_refused() {
        let home = PathBuf::from("/home/someone");
        let (resolved, warnings) =
            resolve(&[entry("/src/project", &["relative/dir"])], Some(&home));

        assert!(resolved[0].trees.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("not an absolute path"));
    }

    #[test]
    fn a_relative_root_drops_the_whole_entry() {
        let home = PathBuf::from("/home/someone");
        let (resolved, warnings) = resolve(&[entry("project", &["~/.cargo"])], Some(&home));

        assert!(resolved.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("ignoring this entry"));
    }

    #[test]
    fn a_tilde_path_without_home_is_refused_rather_than_guessed() {
        let (resolved, warnings) = resolve(&[entry("/src/project", &["~/.cargo"])], None);

        assert!(resolved[0].trees.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
    }

    #[test]
    fn duplicate_trees_collapse() {
        let home = PathBuf::from("/home/someone");
        let (resolved, _) = resolve(
            &[entry("/src/project", &["~/.cargo", "/home/someone/.cargo"])],
            Some(&home),
        );

        assert_eq!(resolved[0].trees.len(), 1);
    }

    #[test]
    fn trees_are_looked_up_by_exact_project_root() {
        let home = PathBuf::from("/home/someone");
        let (resolved, _) = resolve(
            &[
                entry("/src/project", &["~/.cargo"]),
                entry("/src/other", &["~/.other-cache"]),
                entry("/src/project", &["~/.extra"]),
            ],
            Some(&home),
        );

        assert_eq!(
            trees_for_project(&resolved, Path::new("/src/project")),
            vec![
                PathBuf::from("/home/someone/.cargo"),
                PathBuf::from("/home/someone/.extra"),
            ],
            "every entry naming this root contributes"
        );
        assert_eq!(
            trees_for_project(&resolved, Path::new("/src/other")),
            vec![PathBuf::from("/home/someone/.other-cache")]
        );
        assert!(trees_for_project(&resolved, Path::new("/src/unlisted")).is_empty());
    }

    #[test]
    fn a_subdirectory_of_a_listed_root_is_not_a_match() {
        let home = PathBuf::from("/home/someone");
        let (resolved, _) = resolve(&[entry("/src/project", &["~/.cargo"])], Some(&home));

        assert!(
            trees_for_project(&resolved, Path::new("/src/project/crates/inner")).is_empty(),
            "a grant is keyed by the project root itself, not by containment"
        );
    }

    // --- network: domain names --------------------------------------------

    fn entry_with_network(root: &str, network: &[&str]) -> RawProjectGrant {
        RawProjectGrant {
            root: root.to_string(),
            trees: Vec::new(),
            network: network.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn an_ip_port_entry_is_refused_because_only_domain_names_are_taken() {
        for value in [
            "127.0.0.1:4226",
            "10.0.0.1:4226",
            "[::1]:4226",
            "127.0.0.1:0",
        ] {
            let (resolved, warnings) =
                resolve(&[entry_with_network("/src/project", &[value])], None);
            assert!(resolved[0].domains.is_empty(), "{value}");
            assert_eq!(warnings.len(), 1, "{value}: {warnings:?}");
            assert!(warnings[0].contains(value), "{value}: {warnings:?}");
            assert!(
                warnings[0].contains("only domain names are taken"),
                "{value}: {warnings:?}"
            );
        }
    }

    #[test]
    fn a_bare_domain_entry_is_taken_as_a_domain() {
        let (resolved, warnings) = resolve(
            &[entry_with_network(
                "/src/project",
                &["build-cache.internal"],
            )],
            None,
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
        assert_eq!(
            resolved[0].domains,
            vec!["build-cache.internal".to_string()]
        );
    }

    #[test]
    fn a_value_that_is_not_an_ip_port_address_is_taken_as_a_domain() {
        // Only `ip:port` addresses are refused: this deliberately accepts
        // domain-shaped strings that aren't valid DNS names either; the
        // proxy is the real gate at connect time (see the module doc).
        let (resolved, warnings) = resolve(
            &[entry_with_network("/src/project", &["not-an-address"])],
            None,
        );
        assert!(warnings.is_empty(), "warnings = {warnings:?}");
        assert_eq!(resolved[0].domains, vec!["not-an-address".to_string()]);
    }

    #[test]
    fn a_domain_entry_with_a_url_scheme_is_refused() {
        let (resolved, warnings) = resolve(
            &[entry_with_network("/src/project", &["https://example.com"])],
            None,
        );
        assert!(resolved[0].domains.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("URL"));
    }

    #[test]
    fn a_domain_entry_with_a_path_is_refused() {
        let (resolved, warnings) = resolve(
            &[entry_with_network("/src/project", &["example.com/path"])],
            None,
        );
        assert!(resolved[0].domains.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains('/'));
    }

    #[test]
    fn a_domain_entry_with_whitespace_is_refused() {
        let (resolved, warnings) = resolve(
            &[entry_with_network("/src/project", &["exa mple.com"])],
            None,
        );
        assert!(resolved[0].domains.is_empty());
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("whitespace"));
    }

    #[test]
    fn duplicate_domain_entries_collapse() {
        let (resolved, _) = resolve(
            &[entry_with_network(
                "/src/project",
                &["build-cache.internal", "build-cache.internal"],
            )],
            None,
        );
        assert_eq!(resolved[0].domains.len(), 1);
    }

    #[test]
    fn domains_are_looked_up_by_exact_project_root() {
        let (resolved, _) = resolve(
            &[
                entry_with_network("/src/project", &["a.internal"]),
                entry_with_network("/src/other", &["b.internal"]),
                entry_with_network("/src/project", &["c.internal"]),
            ],
            None,
        );
        assert_eq!(
            domains_for_project(&resolved, Path::new("/src/project")),
            vec!["a.internal".to_string(), "c.internal".to_string()],
            "every entry naming this root contributes"
        );
        assert!(domains_for_project(&resolved, Path::new("/src/unlisted")).is_empty());
    }

    #[test]
    fn a_mixed_network_list_keeps_its_domains_and_refuses_an_ip_port_entry() {
        let (resolved, warnings) = resolve(
            &[entry_with_network(
                "/src/project",
                &["127.0.0.1:4226", "build-cache.internal"],
            )],
            None,
        );
        assert_eq!(warnings.len(), 1, "warnings = {warnings:?}");
        assert!(warnings[0].contains("127.0.0.1:4226"));
        assert_eq!(
            resolved[0].domains,
            vec!["build-cache.internal".to_string()]
        );
    }

    #[test]
    fn invalid_root_stops_entry_validation_and_warning_order_follows_categories() {
        let invalid = RawProjectGrant {
            root: "relative".into(),
            trees: vec!["relative".into()],
            network: vec!["https://bad".into()],
        };
        let (resolved, warnings) = resolve(std::slice::from_ref(&invalid), None);
        assert!(resolved.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("ignoring this entry"));
        let (_, warnings) = resolve(
            &[RawProjectGrant {
                root: "/src/project".into(),
                ..invalid
            }],
            None,
        );
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("tree"));
        assert!(warnings[1].contains("network entry"));
    }

    #[test]
    fn every_grant_collection_matches_exact_roots_and_keeps_first_seen_order() {
        let grant = |root: &str, number: u16| ProjectGrant {
            root: root.into(),
            trees: vec![format!("/cache/{number}").into()],
            domains: vec![format!("{number}.example")],
        };
        let entries = [
            grant("/project", 2),
            grant("/project/child", 9),
            grant("/project", 1),
            grant("/project", 2),
        ];
        let root = Path::new("/project");
        assert_eq!(
            trees_for_project(&entries, root),
            [PathBuf::from("/cache/2"), PathBuf::from("/cache/1")]
        );
        assert_eq!(
            domains_for_project(&entries, root),
            ["2.example", "1.example"]
        );
    }
}
