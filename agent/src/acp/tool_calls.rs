//! A session's tool calls as ACP's tool call updates: what the view titles,
//! kinds, places and shows of each, the way it reads Horizon's tools.

use std::path::{Path, PathBuf};

use agent_client_protocol::v2::schema as v2;
use oi_kit_provider_types::conversation::message::{ToolRequest, ToolResponse};
use serde_json::Value;

use crate::parts::{Call, CallState, Calls, Kind};
use crate::tools::output::{CANCELLED, INTERRUPTED, PATCH_META};

/// A call the model asked for, waiting to run, shown as `calls` say.
pub(crate) fn requested(request: &ToolRequest, root: &Path, calls: &Calls) -> v2::SessionUpdate {
    let mut update =
        v2::ToolCallUpdate::new(request.id.clone()).status(v2::ToolCallStatus::Pending);
    if let Ok(call) = &request.tool_call {
        let input = Value::Object(call.arguments.clone().unwrap_or_default());
        let shown = calls.shown(&call.name, &input);
        update = update
            .name(call.name.to_string())
            .title(shown.title)
            .kind(kind(shown.kind))
            .locations(locations(root, &shown.paths))
            .raw_input(input);
    }
    v2::SessionUpdate::ToolCallUpdate(update)
}

/// What a part does itself, as a call of its own: `call`, given `input`,
/// with the `text` that came of it.
pub(crate) fn own(
    id: &str,
    call: &Call,
    state: CallState,
    input: &Value,
    text: Option<&str>,
) -> v2::SessionUpdate {
    let mut update = v2::ToolCallUpdate::new(id.to_string())
        .title(call.title.clone())
        .kind(kind(call.kind))
        .status(match state {
            CallState::Running => v2::ToolCallStatus::InProgress,
            CallState::Done => v2::ToolCallStatus::Completed,
            CallState::Failed => v2::ToolCallStatus::Failed,
            CallState::Cancelled => v2::ToolCallStatus::Cancelled,
        })
        .raw_input(input.clone());
    if let Some(text) = text {
        update = update.content(vec![v2::ContentBlock::from(text.to_string()).into()]);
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
            // A call the turn's cancel closed did not fail: it was stopped,
            // before it ran or while it did.
            let stopped = failed
                && (result.content.iter())
                    .filter_map(|block| block.as_text())
                    .any(|text| text.text.contains(CANCELLED) || text.text == INTERRUPTED);
            update
                .status(match (stopped, failed) {
                    (true, _) => v2::ToolCallStatus::Cancelled,
                    (false, true) => v2::ToolCallStatus::Failed,
                    (false, false) => v2::ToolCallStatus::Completed,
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

fn kind(kind: Kind) -> v2::ToolKind {
    match kind {
        Kind::Read => v2::ToolKind::Read,
        Kind::Edit => v2::ToolKind::Edit,
        Kind::Execute => v2::ToolKind::Execute,
        Kind::Search => v2::ToolKind::Search,
        Kind::Fetch => v2::ToolKind::Fetch,
        Kind::Think => v2::ToolKind::Think,
        Kind::Other => v2::ToolKind::Other,
    }
}

/// `paths`, absolute under `root` when they are relative.
fn locations(root: &Path, paths: &[String]) -> Vec<v2::ToolCallLocation> {
    (paths.iter())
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
    fn locations_are_absolute_under_the_root() {
        let located = locations(Path::new("/w"), &["a.rs".into(), "/abs/b.rs".into()]);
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
