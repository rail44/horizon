//! Where a flow kept as a file is found by its name
//! (`docs/task-workflow-design.md`, "置き場"): `.horizon/flows/<name>.toml`
//! of the checkout the flow is to work in, else `flows/<name>.toml` beside
//! Horizon's config file.
//!
//! The sessions kept across flows are declared in the same two places,
//! in `sessions.toml` (`.horizon/sessions.toml` of the checkout, and one
//! beside the config file): of two of a name, the checkout's is it.

use std::path::{Path, PathBuf};

use horizon_flow::{Declared, Definition};

/// The sessions kept across flows that are declared for a flow that
/// works in `directory`; or what is wrong with a file that declares
/// them.
pub fn declared(directory: &str) -> Result<Declared, String> {
    let mut declared = Declared::new();
    for root in roots(Path::new(directory)) {
        let path = root.join("sessions.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let here = horizon_flow::declared_from_toml(&text)
            .map_err(|wrong| format!("{}:\n{wrong}", path.display()))?;
        for (name, session) in here {
            declared.entry(name).or_insert(session);
        }
    }
    Ok(declared)
}

/// The repository a flow that works in `directory` is of, which a
/// session kept across flows is one of and works in: the checkout, or
/// for a linked worktree, the checkout it is linked from.
pub fn repository(directory: &str) -> String {
    let checkout = checkout(Path::new(directory));
    // (A linked worktree's `.git` is a file that names its directory
    // under the repository's own, `<repository>/.git/worktrees/<name>`.)
    let linked = std::fs::read_to_string(checkout.join(".git")).ok();
    let from = linked.as_deref().and_then(|named| {
        let directory = named.trim().strip_prefix("gitdir:")?.trim();
        Some(&directory[..directory.find("/.git/worktrees/")?])
    });
    match from {
        Some(repository) => repository.to_string(),
        None => checkout.to_string_lossy().into_owned(),
    }
}

/// The flow `name`, for one that works in `directory`: read and checked,
/// its steps' sessions its own or of `declared`; or why there is none to
/// start.
pub fn named(name: &str, directory: &str, declared: &Declared) -> Result<Definition, String> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err(format!("`{name}` is no flow's name"));
    }
    let places = places(Path::new(directory));
    for place in &places {
        let path = place.join(format!("{name}.toml"));
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                return Definition::from_toml(&text, declared)
                    .map_err(|wrong| format!("{}:\n{wrong}", path.display()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    let looked: Vec<String> = (places.iter())
        .map(|place| place.display().to_string())
        .collect();
    Err(format!("no flow `{name}` in {}", looked.join(" or ")))
}

/// A flow written out in `text`, as JSON (an object) or as TOML: checked
/// as [`named`] checks, or what is wrong with it.
pub fn written(text: &str, declared: &Declared) -> Result<Definition, String> {
    match text.trim_start().starts_with('{') {
        true => Definition::from_json(text, declared),
        false => Definition::from_toml(text, declared),
    }
}

/// A flow there is to start by its name.
#[derive(serde::Serialize)]
pub struct Listed {
    pub name: String,
    /// What it says it is for; none for one that cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its file.
    pub file: String,
    /// What keeps it from being started, if anything does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrong: Option<String>,
}

/// Every flow there is to start by its name for one that works in
/// `directory`, by name; of two of a name, the one `named` takes.
pub fn all(directory: &str) -> Vec<Listed> {
    let mut listed = std::collections::BTreeMap::new();
    // (Sessions that cannot be read are said by each flow that asks
    // one.)
    let declared = declared(directory).unwrap_or_default();
    for place in places(Path::new(directory)) {
        let Ok(entries) = std::fs::read_dir(&place) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = match (path.extension(), path.file_stem()) {
                (Some(extension), Some(stem)) if extension == "toml" => {
                    stem.to_string_lossy().into_owned()
                }
                _ => continue,
            };
            if name.starts_with('.') || listed.contains_key(&name) {
                continue;
            }
            let read = std::fs::read_to_string(&path).map_err(|error| error.to_string());
            let (description, wrong) =
                match read.and_then(|text| Definition::from_toml(&text, &declared)) {
                    Ok(definition) => (Some(definition.description), None),
                    Err(wrong) => (None, Some(wrong)),
                };
            let file = path.display().to_string();
            listed.insert(
                name.clone(),
                Listed {
                    name,
                    description,
                    file,
                    wrong,
                },
            );
        }
    }
    listed.into_values().collect()
}

/// The checkout `directory` is in: its toplevel is the nearest directory
/// with a `.git` in it. A directory in no checkout is its own.
fn checkout(directory: &Path) -> &Path {
    (directory.ancestors())
        .find(|at| at.join(".git").symlink_metadata().is_ok())
        .unwrap_or(directory)
}

/// Where what is kept for one that works in `directory` is, the first
/// that has a thing giving it: the checkout's own (`.horizon`), then the
/// person's, beside the config file, which the shell names where it lends
/// what is there.
fn roots(directory: &Path) -> Vec<PathBuf> {
    let mut roots = vec![checkout(directory).join(".horizon")];
    let config = std::env::var_os("HORIZON_CONFIG").map(PathBuf::from);
    if let Some(beside) = config.as_deref().and_then(Path::parent) {
        roots.push(beside.to_path_buf());
    }
    roots
}

/// The directories a flow that works in `directory` is looked for in, the
/// first that has it giving it.
fn places(directory: &Path) -> Vec<PathBuf> {
    (roots(directory).iter())
        .map(|root| root.join("flows"))
        .collect()
}
