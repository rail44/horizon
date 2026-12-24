//! The file tools: `fs_read`, `fs_glob`, `fs_grep`, `fs_write`, `fs_edit`.

mod edit;
mod glob;
pub(super) mod grep;
mod locks;
mod patch;
pub(super) mod read;
pub(super) mod safety;
mod traverse;
mod write;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::Tool;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::input::{EditFiles, EditFilesArgs, Glob, Grep, ReadFile, WriteFile};
use super::output::{Response, error};
use super::place::Place;
use super::{Group, Reach, ToolName, Working, decoded, not_a_tool, schema};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::MessageContent;

use crate::parts::{Call, Kind, Part, ShowsCalls};
use crate::record::{Record, fold};

pub(super) use edit::execute as edit;
pub(super) use glob::execute as glob;
pub(super) use grep::execute as grep;
pub(super) use read::execute as read;
pub(super) use write::execute as write;

/// Whether `resolved` is unchanged since the session last read or wrote
/// it; why not, as the model is told.
fn check_staleness(place: &Place, resolved: &Path, display_path: &str) -> Result<(), Response> {
    let Some(recorded) = place.recorded_mtime(resolved) else {
        return Err(error(format!(
            "`{display_path}` has not been read this session — read it first"
        )));
    };
    let current = std::fs::metadata(resolved)
        .and_then(|metadata| metadata.modified())
        .map_err(|cause| error(format!("cannot stat `{display_path}`: {cause}")))?;
    if current != recorded {
        return Err(error(format!(
            "`{display_path}` changed on disk — read it again"
        )));
    }
    Ok(())
}

/// Records `resolved`'s version as the session now knows it; the version.
fn record(place: &super::Working, resolved: &Path) -> Option<String> {
    let metadata = std::fs::metadata(resolved).ok()?;
    record_with(place, resolved, &metadata)
}

/// Records `resolved`'s version, from the `metadata` it was statted with, as
/// the session now knows it; the version.
fn record_with(
    place: &super::Working,
    resolved: &Path,
    metadata: &std::fs::Metadata,
) -> Option<String> {
    place.reached(resolved);
    if let Ok(mtime) = metadata.modified() {
        place.record_mtime(resolved.to_path_buf(), mtime);
    }
    super::place::content_version(metadata)
}

/// Records, from what earlier calls answered, the version each file was at
/// when the session last read, wrote or edited it, so a session started
/// again over its record edits what it read before without reading it
/// again, unless the file changed since.
pub(crate) fn restore_versions<'a>(
    place: &Place,
    answered: impl IntoIterator<Item = (ToolName, &'a serde_json::Value)>,
) {
    for (tool, output) in answered {
        let versions: Vec<(&str, &str)> = match tool {
            ToolName::FsRead | ToolName::FsWrite => {
                (output.get("path").and_then(|path| path.as_str()))
                    .zip(
                        output
                            .get("content_version")
                            .and_then(|version| version.as_str()),
                    )
                    .into_iter()
                    .collect()
            }
            ToolName::FsEdit => (output.get("edits").and_then(|edits| edits.as_array()))
                .into_iter()
                .flatten()
                .filter_map(|receipt| {
                    (receipt.get("path").and_then(|path| path.as_str())).zip(
                        receipt
                            .get("content_version")
                            .and_then(|version| version.as_str()),
                    )
                })
                .collect(),
            _ => continue,
        };
        for (path, version) in versions {
            if let (Some(mtime), Ok(resolved)) = (
                super::place::version_mtime(version),
                safety::resolve_read_path(place, path, true),
            ) {
                place.record_mtime(resolved, mtime);
            }
        }
    }
}

/// The file tools as a group: reading, finding and searching files, and
/// writing and editing them.
pub(crate) struct Files;

/// A call of a file tool, decoded.
enum FileCall {
    ReadFile(ReadFile),
    Glob(Glob),
    Grep(Grep),
    WriteFile(WriteFile),
    EditFiles(EditFiles),
}

impl FileCall {
    /// `arguments` as the input of file tool `name`, or the response that
    /// says why they are not.
    fn parse(name: ToolName, arguments: Value) -> Result<Self, Response> {
        Ok(match name {
            ToolName::FsRead => Self::ReadFile(decoded(name, arguments)?),
            ToolName::FsGlob => Self::Glob(decoded(name, arguments)?),
            ToolName::FsGrep => Self::Grep(decoded(name, arguments)?),
            ToolName::FsWrite => Self::WriteFile(decoded(name, arguments)?),
            ToolName::FsEdit => Self::EditFiles(decoded(name, arguments)?),
            other => return Err(not_a_tool(other)),
        })
    }
}

/// What a call that writes or edits files changes, as a person is told it.
const CHANGES: &str = "changes files";

/// The file tools a session that writes nowhere is offered.
const READING: &[ToolName] = &[ToolName::FsRead, ToolName::FsGlob, ToolName::FsGrep];

#[async_trait]
impl Group for Files {
    fn definitions(&self) -> Vec<Tool> {
        let tool =
            |name: &'static str, description: String, schema| Tool::new(name, description, schema);
        vec![
        tool(
            ToolName::FsRead.as_str(),
            format!(
                "Read a known text file or a relevant line window, with line numbers; use it \
                 rather than cat or sed in bash. The path is absolute or relative to the \
                 workspace root. Use fs_grep to locate specific content before reading a large \
                 file, and fs_glob when the file path is unknown. Pass offset/limit to continue \
                 through a file; the result stops at {} content characters and returns \
                 next_offset. Each line is truncated at {} characters.",
                read::MAX_CONTENT_CHARS,
                read::MAX_LINE_LEN
            ),
            schema::<ReadFile>(),
        ),
        tool(
            ToolName::FsGlob.as_str(),
            "Find files under a directory matching a glob pattern (e.g. `**/*.rs`).".to_string(),
            schema::<Glob>(),
        ),
        tool(
            ToolName::FsGrep.as_str(),
            format!(
                "Find where text occurs. Search one file or all files under a directory with \
                 a regular expression, optionally restricted by glob. Each match comes with \
                 its line (cut at {} characters); read around it with fs_read, passing offset \
                 and limit near the reported line.",
                grep::MAX_LINE_CHARS
            ),
            schema::<Grep>(),
        ),
        tool(
            ToolName::FsWrite.as_str(),
            "Create or overwrite a file with the given content, creating parent directories as \
             needed. Overwriting an existing file requires it to have been read in this \
             session with no changes on disk since."
                .to_string(),
            schema::<WriteFile>(),
        ),
        tool(
            ToolName::FsEdit.as_str(),
            "Apply one or more string replacements in a single call. Batch related edits -- \
             several files, or several hunks of one file -- into one list instead of one call \
             each. Every edit is matched against the file as it was before the call, so no \
             edit sees another's result, and two edits of one file must not overlap. Each \
             `old_string` must match exactly once unless `replace_all: true` is set for that \
             edit, and every file must have been read in this session with no changes on \
             disk since. Text that differs only in trailing whitespace, typographic quotes or \
             dashes is still found. If any edit fails, no file is written and every failing \
             edit is named, so fix them and resend the whole list."
                .to_string(),
            schema::<EditFilesArgs>(),
        ),
        ]
    }

    fn offered_writing_nowhere(&self, name: ToolName) -> bool {
        READING.contains(&name)
    }

    async fn run(
        &self,
        working: &Working,
        name: ToolName,
        arguments: Value,
        _cancel: &CancellationToken,
    ) -> Response {
        let input = match FileCall::parse(name, arguments) {
            Ok(input) => input,
            Err(response) => return response,
        };
        let working = working.clone();
        let run = move || match input {
            FileCall::ReadFile(input) => read(&working, &input, true),
            FileCall::Glob(input) => glob(&working, &input, true),
            FileCall::Grep(input) => grep(&working, &input, true),
            FileCall::WriteFile(input) => write(&working, &input),
            FileCall::EditFiles(input) => edit(&working, &input),
        };
        tokio::task::spawn_blocking(run)
            .await
            .unwrap_or_else(|cause| error(format!("the tool failed: {cause}")))
    }

    fn reach(&self, working: &Working, name: ToolName, arguments: &Value) -> Option<Reach> {
        let mut reach = Reach::default();
        match FileCall::parse(name, arguments.clone()).ok()? {
            FileCall::ReadFile(ReadFile { path, .. })
            | FileCall::Glob(Glob {
                base_path: path, ..
            })
            | FileCall::Grep(Grep {
                base_path: path, ..
            }) => {
                reach.reads_outside = safety::escapes_root(working, &path).then_some(path);
            }
            FileCall::WriteFile(WriteFile { path, .. }) => {
                reach.changes = Some(CHANGES);
                reach.writes_git_metadata =
                    safety::is_in_git_metadata(working, &path).then(|| path.clone());
                reach.writes_primary_checkout = (working.primary_read_only()
                    && safety::writes_root(working, &path))
                .then(|| path.clone());
            }
            FileCall::EditFiles(edits) => {
                reach.changes = Some(CHANGES);
                reach.writes_git_metadata = (edits.edits.iter())
                    .find(|edit| safety::is_in_git_metadata(working, &edit.path))
                    .map(|edit| edit.path.clone());
                reach.writes_primary_checkout = (edits.edits.iter())
                    .find(|edit| {
                        working.primary_read_only() && safety::writes_root(working, &edit.path)
                    })
                    .map(|edit| edit.path.clone());
            }
        }
        Some(reach)
    }
}

impl ShowsCalls for Files {
    fn call(&self, name: &str, input: &Value) -> Option<Call> {
        let name = name.parse::<ToolName>().ok()?;
        let field = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
        let path = field("path").to_string();
        Some(match name {
            ToolName::FsRead => Call {
                title: format!("Read {path}"),
                kind: Kind::Read,
                paths: vec![path],
            },
            ToolName::FsWrite => Call {
                title: format!("Write {path}"),
                kind: Kind::Edit,
                paths: vec![path],
            },
            ToolName::FsEdit => {
                let paths = edit_paths(input);
                Call {
                    title: format!("Edit {}", paths.join(", ")),
                    kind: Kind::Edit,
                    paths,
                }
            }
            ToolName::FsGrep | ToolName::FsGlob => {
                Call::of(format!("Search {}", field("pattern")), Kind::Search)
            }
            _ => return None,
        })
    }
}

/// The files an `fs_edit` call names, each once, in order.
fn edit_paths(input: &Value) -> Vec<String> {
    let fallback = input.get("path").and_then(Value::as_str);
    let mut paths: Vec<String> = Vec::new();
    for edit in (input.get("edits").and_then(Value::as_array))
        .into_iter()
        .flatten()
    {
        if let Some(path) = edit.get("path").and_then(Value::as_str).or(fallback)
            && !paths.iter().any(|known| known == path)
        {
            paths.push(path.to_string());
        }
    }
    paths
}

/// The versions of the files a session's calls read and wrote, as a part
/// of it: set again where it works once it is held, so a file it read
/// before it was held again is written without a read.
pub(crate) struct Versions {
    place: Arc<Place>,
    record: Record,
}

impl Versions {
    pub(crate) fn new(place: Arc<Place>, record: Record) -> Self {
        Self { place, record }
    }
}

impl Part for Versions {
    fn held(&self) {
        if let Ok(lines) = self.record.lines() {
            restore_answered(&self.place, &fold(&lines).conversation);
        }
    }
}

/// The versions of the files the conversation's calls read and wrote.
fn restore_answered(place: &Place, conversation: &Conversation) {
    let contents = || conversation.iter().flat_map(|message| &message.content);
    let names: HashMap<&str, ToolName> = contents()
        .filter_map(|content| match content {
            MessageContent::ToolRequest(request) => {
                let call = request.tool_call.as_ref().ok()?;
                Some((request.id.as_str(), call.name.parse().ok()?))
            }
            _ => None,
        })
        .collect();
    let answered = contents().filter_map(|content| {
        let response = content.as_tool_response()?;
        let output = response
            .tool_result
            .as_ref()
            .ok()?
            .structured_content
            .as_ref()?;
        Some((*names.get(response.id.as_str())?, output))
    });
    restore_versions(place, answered);
}
