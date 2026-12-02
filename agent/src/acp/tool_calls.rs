//! A session's tool calls as ACP's tool call updates: what the view titles,
//! kinds, places and shows of each, the way it reads Horizon's tools.

use std::path::{Path, PathBuf};

use agent_client_protocol_schema::v2;
use oi_kit_provider_types::conversation::message::{ToolRequest, ToolResponse};
use serde_json::Value;

use crate::tools::output::PATCH_META;

/// A call the model asked for, waiting to run.
pub(crate) fn requested(request: &ToolRequest, root: &Path) -> v2::SessionUpdate {
    let mut update =
        v2::ToolCallUpdate::new(request.id.clone()).status(v2::ToolCallStatus::Pending);
    if let Ok(call) = &request.tool_call {
        let input = Value::Object(call.arguments.clone().unwrap_or_default());
        update = update
            .name(call.name.to_string())
            .title(title(&call.name, &input))
            .kind(kind(&call.name))
            .locations(locations(root, &call.name, &input))
            .raw_input(input);
    }
    v2::SessionUpdate::ToolCallUpdate(update)
}

/// A call that runs now.
pub(crate) fn running(id: &str) -> v2::SessionUpdate {
    v2::SessionUpdate::ToolCallUpdate(
        v2::ToolCallUpdate::new(id.to_string()).status(v2::ToolCallStatus::InProgress),
    )
}

/// A call as it ended, with what it answered.
pub(crate) fn answered(response: &ToolResponse) -> v2::SessionUpdate {
    let update = v2::ToolCallUpdate::new(response.id.clone());
    let update = match &response.tool_result {
        Ok(result) => {
            let output = (result.structured_content.clone()).unwrap_or_else(|| {
                let text: String = (result.content.iter())
                    .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
                    .collect();
                serde_json::from_str(&text).unwrap_or(Value::String(text))
            });
            let patch = (result.meta.as_ref())
                .and_then(|meta| meta.0.get(PATCH_META))
                .and_then(Value::as_str);
            let failed = result.is_error == Some(true);
            update
                .status(match failed {
                    true => v2::ToolCallStatus::Failed,
                    false => v2::ToolCallStatus::Completed,
                })
                .content(content(&output, patch))
                .raw_output(output)
        }
        Err(error) => update
            .status(v2::ToolCallStatus::Failed)
            .raw_output(serde_json::json!({ "is_error": true, "message": error.message })),
    };
    v2::SessionUpdate::ToolCallUpdate(update)
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn edit_paths(input: &Value) -> Vec<&str> {
    let mut paths: Vec<&str> = Vec::new();
    let fallback = str_field(input, "path");
    for edit in (input.get("edits").and_then(Value::as_array))
        .into_iter()
        .flatten()
    {
        if let Some(path) = str_field(edit, "path").or(fallback)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
    }
    paths
}

pub(crate) fn title(name: &str, input: &Value) -> String {
    let path = str_field(input, "path").unwrap_or_default();
    match name {
        "fs_read" => format!("Read {path}"),
        "fs_write" => format!("Write {path}"),
        "fs_edit" => format!("Edit {}", edit_paths(input).join(", ")),
        "bash" => {
            let command = str_field(input, "command").unwrap_or_default();
            format!("Run {}", command.lines().next().unwrap_or_default())
        }
        "fs_grep" | "fs_glob" => {
            format!("Search {}", str_field(input, "pattern").unwrap_or_default())
        }
        "web_search" => format!(
            "Search the web for {}",
            str_field(input, "query").unwrap_or_default()
        ),
        "web_fetch" => format!("Fetch {}", str_field(input, "url").unwrap_or_default()),
        "load_skill" => format!(
            "Load skill {}",
            str_field(input, "name").unwrap_or_default()
        ),
        other => other.to_string(),
    }
}

fn kind(name: &str) -> v2::ToolKind {
    match name {
        "fs_read" | "load_skill" => v2::ToolKind::Read,
        "fs_write" | "fs_edit" => v2::ToolKind::Edit,
        "bash" => v2::ToolKind::Execute,
        "fs_grep" | "fs_glob" | "web_search" => v2::ToolKind::Search,
        "web_fetch" => v2::ToolKind::Fetch,
        _ => v2::ToolKind::Other,
    }
}

fn locations(root: &Path, name: &str, input: &Value) -> Vec<v2::ToolCallLocation> {
    let paths: Vec<&str> = match name {
        "fs_read" | "fs_write" => str_field(input, "path").into_iter().collect(),
        "fs_edit" => edit_paths(input),
        _ => Vec::new(),
    };
    (paths.into_iter())
        .map(|path| match Path::new(path).is_absolute() {
            true => PathBuf::from(path),
            false => root.join(path),
        })
        .map(v2::ToolCallLocation::new)
        .collect()
}

/// What the view shows of a finished call: the patch of what it changed in
/// files, or `bash`'s output.
fn content(output: &Value, patch: Option<&str>) -> Vec<v2::ToolCallContent> {
    if let Some(patch) = patch {
        let changes = changes(patch);
        if !changes.is_empty() {
            return vec![v2::Diff::patch(patch, changes).into()];
        }
    }
    match str_field(output, "output") {
        Some(text) if !text.is_empty() => vec![v2::ContentBlock::from(text.to_string()).into()],
        _ => Vec::new(),
    }
}

/// The files `patch` adds or modifies.
fn changes(patch: &str) -> Vec<v2::DiffChange> {
    let mut changes = Vec::new();
    let mut created = false;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            created = false;
        } else if line == "--- /dev/null" {
            created = true;
        } else if let Some(path) = line.strip_prefix("+++ ") {
            changes.push(match created {
                true => v2::DiffChange::add(PathBuf::from(path)),
                false => v2::DiffChange::modify(PathBuf::from(path)),
            });
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_title_says_what_the_call_does_and_to_what() {
        assert_eq!(
            title("fs_read", &json!({"path": "src/a.rs"})),
            "Read src/a.rs"
        );
        assert_eq!(
            title("bash", &json!({"command": "cargo test\necho done"})),
            "Run cargo test"
        );
        assert_eq!(title("fs_grep", &json!({"pattern": "todo"})), "Search todo");
        assert_eq!(
            title(
                "fs_edit",
                &json!({"path": "a.rs", "edits": [{"old_string": "x", "new_string": "y"}]})
            ),
            "Edit a.rs"
        );
    }

    #[test]
    fn locations_are_absolute_under_the_root_and_named_once() {
        let located = locations(
            Path::new("/w"),
            "fs_edit",
            &json!({"edits": [
                {"path": "a.rs", "old_string": "x", "new_string": "y"},
                {"path": "/abs/b.rs", "old_string": "x", "new_string": "y"},
                {"path": "a.rs", "old_string": "z", "new_string": "w"},
            ]}),
        );
        let paths: Vec<PathBuf> = located
            .iter()
            .map(|location| location.path.0.clone())
            .collect();
        assert_eq!(
            paths,
            [PathBuf::from("/w/a.rs"), PathBuf::from("/abs/b.rs")]
        );
    }

    #[test]
    fn a_patch_is_a_diff_naming_what_it_adds_and_modifies() {
        let patch = "diff --git /w/new.rs /w/new.rs\n--- /dev/null\n+++ /w/new.rs\n@@ -0,0 +1 @@\n+x\n\
                     diff --git /w/a.rs /w/a.rs\n--- /w/a.rs\n+++ /w/a.rs\n@@ -1 +1 @@\n-x\n+y\n";
        let changes = changes(patch);
        assert_eq!(changes.len(), 2);
        assert_eq!(content(&json!({}), Some(patch)).len(), 1);
    }
}
