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
