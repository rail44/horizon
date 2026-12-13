//! An extension's own settings (`horizon:ui/settings`,
//! `docs/extension-boundary-design.md`, "An extension's own settings"):
//! its table of the configuration, `[extension.<name>]`, as the extension
//! is given it and as what it puts there is written. The file is edited
//! with `toml_edit`, so every other table, key and comment stays as it is
//! written.

use std::path::Path;

use toml_edit::{DocumentMut, Item, TableLike};

/// `table` as the extension is given it, JSON with its keys in the file's
/// order; a table of nothing where it has none.
pub fn json_of(table: Option<&toml::Table>) -> String {
    table
        .and_then(|table| serde_json::to_string(table).ok())
        .unwrap_or_else(|| "{}".to_string())
}

/// `value`, JSON, as the configuration writes it: refused where TOML has
/// no such value (a `null`).
pub fn value_of(value: &str) -> Result<toml::Value, String> {
    let read: serde_json::Value =
        serde_json::from_str(value).map_err(|error| format!("not JSON: {error}"))?;
    toml::Value::try_from(read).map_err(|error| format!("not a value TOML has: {error}"))
}

fn last(key: &[String]) -> Result<(&[String], &String), String> {
    let (last, tables) = key.split_last().ok_or("a setting is named by a key")?;
    Ok((tables, last))
}

/// Puts `value` at `key`, a path of keys, in `table`, or with none takes
/// what is there away: what the shell keeps of the configuration in use.
pub fn put(
    table: &mut toml::Table,
    key: &[String],
    value: Option<toml::Value>,
) -> Result<(), String> {
    let (tables, last) = last(key)?;
    let mut at = table;
    for name in tables {
        let next = match (at.get(name).is_some(), value.is_some()) {
            // (Nothing to take away under a table that is not there.)
            (false, false) => return Ok(()),
            _ => (at.entry(name.clone())).or_insert_with(|| toml::Value::Table(Default::default())),
        };
        at = next
            .as_table_mut()
            .ok_or_else(|| format!("`{name}` is not a table"))?;
    }
    match value {
        Some(value) => _ = at.insert(last.clone(), value),
        None => _ = at.remove(last),
    }
    Ok(())
}

/// A value as `toml_edit` writes it where a key is set to it: a table as
/// a table of its own (`[extension.agent.agents.claude]`).
fn item_of(value: toml::Value) -> Item {
    match value {
        toml::Value::Table(table) => {
            let mut written = toml_edit::Table::new();
            for (key, value) in table {
                written.insert(&key, item_of(value));
            }
            Item::Table(written)
        }
        other => Item::Value(written_of(other)),
    }
}

/// A value as `toml_edit` writes it inside another value.
fn written_of(value: toml::Value) -> toml_edit::Value {
    match value {
        toml::Value::String(text) => text.into(),
        toml::Value::Integer(number) => number.into(),
        toml::Value::Float(number) => number.into(),
        toml::Value::Boolean(said) => said.into(),
        toml::Value::Datetime(when) => when.to_string().parse().unwrap_or_else(|_| "".into()),
        toml::Value::Array(values) => {
            toml_edit::Value::Array(values.into_iter().map(written_of).collect())
        }
        toml::Value::Table(table) => {
            let mut written = toml_edit::InlineTable::new();
            for (key, value) in table {
                written.insert(&key, written_of(value));
            }
            toml_edit::Value::InlineTable(written)
        }
    }
}

/// The table `name` of `parent`, made where there is none, with no header
/// of its own while it holds only tables.
fn table_mut<'a>(
    parent: &'a mut dyn TableLike,
    name: &str,
) -> Result<&'a mut dyn TableLike, String> {
    (parent.entry(name))
        .or_insert_with(|| {
            let mut made = toml_edit::Table::new();
            made.set_implicit(true);
            Item::Table(made)
        })
        .as_table_like_mut()
        .ok_or_else(|| format!("`{name}` is not a table"))
}

/// [`put`], in the document of a configuration file, under
/// `[extension.<extension>]`.
fn put_written(
    document: &mut DocumentMut,
    extension: &str,
    key: &[String],
    value: Option<toml::Value>,
) -> Result<(), String> {
    let (tables, last) = last(key)?;
    let own = table_mut(document.as_table_mut(), "extension")?;
    let mut at = table_mut(own, extension)?;
    for name in tables {
        at = table_mut(at, name)?;
    }
    match value {
        Some(value) => _ = at.insert(last, item_of(value)),
        None => _ = at.remove(last),
    }
    Ok(())
}

/// Puts `value` at `key` in the settings of `extension` in the
/// configuration file at `path`, or with none takes what is there away;
/// the file is made where there is none.
pub fn write(
    path: &Path,
    extension: &str,
    key: &[String],
    value: Option<toml::Value>,
) -> Result<(), String> {
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let existing = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(said(&error)),
    };
    let mut document: DocumentMut = existing.parse().map_err(|error| said(&error))?;
    put_written(&mut document, extension, key, value)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| said(&error))?;
    }
    std::fs::write(path, document.to_string()).map_err(|error| said(&error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn written(before: &str, key_: &[&str], value: Option<&str>) -> String {
        let mut document: DocumentMut = before.parse().unwrap();
        let value = value.map(|value| value_of(value).unwrap());
        put_written(&mut document, "agent", &key(key_), value).unwrap();
        document.to_string()
    }

    /// A table put at a key is written as a table of its own, under
    /// headers of nothing else, and what the file had stays as written.
    #[test]
    fn a_table_put_is_a_table_of_its_own_and_the_rest_stays_as_written() {
        let before = "# mine\n[theme]\naccent = \"red\" # kept\n";
        let after = written(
            before,
            &["agents", "claude"],
            Some(r#"{"registry":"claude-acp"}"#),
        );
        assert_eq!(
            after,
            "# mine\n[theme]\naccent = \"red\" # kept\n\n\
             [extension.agent.agents.claude]\nregistry = \"claude-acp\"\n"
        );
        let more = written(
            &after,
            &["agents", "mine"],
            Some(r#"{"command":["a","b"]}"#),
        );
        assert!(
            more.ends_with("[extension.agent.agents.mine]\ncommand = [\"a\", \"b\"]\n"),
            "{more}"
        );
        // What is read back is what the extension is given.
        let read: toml::Table = toml::from_str(&more).unwrap();
        let own = read["extension"]["agent"].as_table();
        assert_eq!(
            json_of(own),
            r#"{"agents":{"claude":{"registry":"claude-acp"},"mine":{"command":["a","b"]}}}"#
        );
    }

    /// A key taken away leaves the others, and one that is not there is
    /// taken away without a word.
    #[test]
    fn a_key_taken_away_leaves_the_others() {
        let before = "[extension.agent.agents.claude]\nregistry = \"claude-acp\"\n\n\
                      [extension.agent.agents.mine]\ncommand = [\"a\"]\n";
        let after = written(before, &["agents", "claude"], None);
        // (The line that kept the two apart stays.)
        assert_eq!(
            after,
            "\n[extension.agent.agents.mine]\ncommand = [\"a\"]\n"
        );
        assert_eq!(written(&after, &["agents", "none"], None), after);
        assert_eq!(written(&after, &["others", "none"], None), after);
    }

    /// The table the shell keeps is changed as the file is.
    #[test]
    fn the_table_kept_is_changed_as_the_file_is() {
        let mut table = toml::Table::new();
        let value = value_of(r#"{"registry":"claude-acp"}"#).unwrap();
        put(&mut table, &key(&["agents", "claude"]), Some(value)).unwrap();
        put(
            &mut table,
            &key(&["shown"]),
            Some(value_of("true").unwrap()),
        )
        .unwrap();
        assert_eq!(
            json_of(Some(&table)),
            r#"{"agents":{"claude":{"registry":"claude-acp"}},"shown":true}"#
        );
        put(&mut table, &key(&["agents", "claude"]), None).unwrap();
        put(&mut table, &key(&["none", "there"]), None).unwrap();
        assert_eq!(json_of(Some(&table)), r#"{"agents":{},"shown":true}"#);
        assert!(put(&mut table, &key(&["shown", "under"]), None).is_err());
        assert!(put(&mut table, &[], None).is_err());
        assert!(value_of("null").is_err());
    }
}
