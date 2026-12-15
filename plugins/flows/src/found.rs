//! Where a flow kept as a file is found by its name
//! (`docs/task-workflow-design.md`, "置き場"): `.horizon/flows/<name>.toml`
//! of the checkout the flow is to work in, else `flows/<name>.toml` beside
//! Horizon's config file.

use std::path::{Path, PathBuf};

use horizon_flow::Definition;

/// The flow `name`, for one that works in `directory`: read and checked,
/// or why there is none to start.
pub fn named(name: &str, directory: &str) -> Result<Definition, String> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Err(format!("`{name}` is no flow's name"));
    }
    let places = places(Path::new(directory));
    for place in &places {
        let path = place.join(format!("{name}.toml"));
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                return Definition::from_toml(&text)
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

/// A flow written out in `text`, as JSON (an object) or as TOML: checked,
/// or what is wrong with it.
pub fn written(text: &str) -> Result<Definition, String> {
    match text.trim_start().starts_with('{') {
        true => Definition::from_json(text),
        false => Definition::from_toml(text),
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
            let (description, wrong) = match read.and_then(|text| Definition::from_toml(&text)) {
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

/// The directories a flow that works in `directory` is looked for in, the
/// first that has it giving it.
fn places(directory: &Path) -> Vec<PathBuf> {
    // The checkout's own: its toplevel is the nearest directory with a
    // `.git` in it. A directory in no checkout has its own.
    let checkout = (directory.ancestors())
        .find(|at| at.join(".git").symlink_metadata().is_ok())
        .unwrap_or(directory);
    let mut places = vec![checkout.join(".horizon").join("flows")];
    // The person's: beside the config file, which the shell names where
    // it lends what is there.
    let config = std::env::var_os("HORIZON_CONFIG").map(PathBuf::from);
    if let Some(beside) = config.as_deref().and_then(Path::parent) {
        places.push(beside.join("flows"));
    }
    places
}
