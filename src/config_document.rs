//! The configuration file's document, changed in one way: read (an absent
//! file is an empty document), parsed as `toml_edit`'s `DocumentMut` so
//! every other table, key and comment stays as it is written, given to a
//! change, and written back, its directory made where it is not there.
//! What a change is belongs to its caller (`crate::extension_settings`,
//! `crate::permits`, `crate::theme_save`, the shell's
//! `disabled_extensions`).

use std::path::Path;

use toml_edit::{DocumentMut, Item, TableLike};

/// `error` as the configuration file at `path` says it.
pub fn said(path: &Path, error: &dyn std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

/// The configuration at `path`, its document given to `change` and written
/// back as `change` leaves it; the file is made where there is none. An
/// error is `change`'s own, or why the file was not read, parsed or
/// written, said of its path.
pub fn edit(
    path: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(said(path, &error)),
    };
    let mut document: DocumentMut = existing.parse().map_err(|error| said(path, &error))?;
    change(&mut document)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| said(path, &error))?;
    }
    std::fs::write(path, document.to_string()).map_err(|error| said(path, &error))
}

/// The array at `key` of `table`, made empty where there is none.
pub fn array<'a>(
    table: &'a mut dyn TableLike,
    key: &str,
) -> Result<&'a mut toml_edit::Array, String> {
    table
        .entry(key)
        .or_insert_with(|| toml_edit::value(toml_edit::Array::new()))
        .as_array_mut()
        .ok_or_else(|| format!("`{key}` is not an array"))
}

/// Has the names in `array` include `name`, or not: the others stay as
/// they are written.
pub fn include(array: &mut toml_edit::Array, name: &str, included: bool) {
    let there = array.iter().any(|value| value.as_str() == Some(name));
    match included {
        true if !there => array.push(name),
        false => array.retain(|value| value.as_str() != Some(name)),
        true => {}
    }
}

/// The table `name` of `parent`, made where there is none, with no header
/// of its own while it holds only tables.
pub fn table<'a>(
    parent: &'a mut dyn TableLike,
    name: &str,
) -> Result<&'a mut dyn TableLike, String> {
    parent
        .entry(name)
        .or_insert_with(|| {
            let mut made = toml_edit::Table::new();
            made.set_implicit(true);
            Item::Table(made)
        })
        .as_table_like_mut()
        .ok_or_else(|| format!("`{name}` is not a table"))
}
