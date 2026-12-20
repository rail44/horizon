//! The configuration file's document, changed in one way: read (an absent
//! file is an empty document), parsed as `toml_edit`'s `DocumentMut` so
//! every other table, key and comment stays as it is written, given to a
//! change, and written back, its directory made where it is not there.
//! What a change is belongs to its caller (`crate::extension_settings`,
//! `crate::permits`, `crate::theme_save`).

use std::path::Path;

use toml_edit::{DocumentMut, Item, TableLike};

/// `error` as the configuration file at `path` says it.
pub fn said(path: &Path, error: &dyn std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

/// What was being done with the document's file when it went wrong.
#[derive(Clone, Copy)]
pub enum Stage {
    /// Read from the file.
    Read,
    /// Parsed as TOML.
    Parse,
    /// Written to the file, its directory made.
    Write,
}

/// The configuration at `path`, its document given to `change` and written
/// back as `change` leaves it; the file is made where there is none. An
/// error is `change`'s own, or why the file was not read, parsed or
/// written, said of its path.
pub fn edit(
    path: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    edit_saying(path, change, |_, error| said(path, error))
}

/// [`edit`], with why the file was not read, parsed or written said by
/// `say` rather than of its path.
pub fn edit_saying(
    path: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
    say: impl Fn(Stage, &dyn std::fmt::Display) -> String,
) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(say(Stage::Read, &error)),
    };
    let mut document: DocumentMut = existing
        .parse()
        .map_err(|error| say(Stage::Parse, &error))?;
    change(&mut document)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| say(Stage::Write, &error))?;
    }
    std::fs::write(path, document.to_string()).map_err(|error| say(Stage::Write, &error))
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
