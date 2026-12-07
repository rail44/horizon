//! What the built-in tools answer: typed bodies the model reads as JSON,
//! in the shapes the agent view reads (`horizon-session-model`'s
//! `agent_view/turns`), and what a call changed in files as a patch the
//! model is not sent.

use rmcp::model::{CallToolResult, ContentBlock, MetaObject};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The key of `CallToolResult::meta` a call's patch is kept under.
pub(crate) const PATCH_META: &str = "horizonPatch";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToolError {
    pub(crate) message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileRead {
    /// The file that was read.
    pub(crate) path: String,
    /// The version the file was at when read.
    pub(crate) content_version: Option<String>,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) total_lines: usize,
    /// Whether the window stops before the end of the file.
    pub(crate) truncated: bool,
    /// The offset that continues this read, or absent at the end.
    pub(crate) next_offset: Option<usize>,
    pub(crate) content_chars: usize,
    pub(crate) notice: Option<String>,
    pub(crate) content: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Matches<T> {
    pub(crate) base_path: String,
    pub(crate) pattern: String,
    pub(crate) matches: Vec<T>,
    pub(crate) returned_count: usize,
    pub(crate) total_matches: usize,
    pub(crate) truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Location {
    pub(crate) path: String,
    /// One-based.
    pub(crate) line_number: usize,
    /// The line, cut at a fixed length (`line_truncated` says when).
    pub(crate) line: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) line_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileWritten {
    pub(crate) path: String,
    pub(crate) bytes_written: usize,
    pub(crate) created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) content_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FileEdits {
    /// One receipt per edit, in the order they were sent.
    pub(crate) edits: Vec<EditReceipt>,
    /// All of them, or none when one failed.
    pub(crate) applied_count: usize,
    pub(crate) file_count: usize,
    pub(crate) failed_index: Option<usize>,
    pub(crate) message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct EditReceipt {
    pub(crate) index: usize,
    pub(crate) path: String,
    #[serde(flatten)]
    pub(crate) outcome: EditOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) content_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum EditOutcome {
    Applied {
        occurrences: usize,
        /// Found only once whitespace and punctuation were normalized; the
        /// lines it covers were written in that form.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        normalized: bool,
    },
    Failed {
        message: String,
    },
    NotAttempted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "termination", rename_all = "snake_case")]
pub(crate) enum BashTermination {
    Exited {
        exit_code: i32,
    },
    TimedOut {
        timeout_secs: u64,
    },
    Terminated,
    /// The command goes on running as a background job.
    Background {
        job_id: String,
    },
    /// The command did not run or report: retrying it unchanged may work.
    Failed,
    /// The containment failed before the command could run: running the
    /// same command unchanged cannot succeed.
    InfrastructureFailed {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BashOutput {
    #[serde(flatten)]
    pub(crate) termination: BashTermination,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
    /// The command's stdout and stderr together, capped.
    pub(crate) output: String,
    pub(crate) truncated: bool,
    /// Where the whole output was written, when it was.
    pub(crate) output_file: Option<String>,
    /// Whether the command ran in the sandbox.
    pub(crate) sandboxed: bool,
    /// Hosts the sandbox's proxy refused, as the runtime reported them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) refused_hosts: Vec<String>,
}

/// A page `web_fetch` read.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WebFetch {
    /// Where it was read, after any redirect.
    pub(crate) url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) content_type: String,
    /// Its text (readable Markdown for HTML), after a line saying it is web
    /// content.
    pub(crate) content: String,
    pub(crate) truncated: bool,
}

/// What `web_search` found.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WebSearch {
    pub(crate) query: String,
    pub(crate) results: Vec<SearchResult>,
    /// Whether the excerpts were cut, at the most one call returns.
    #[serde(default)]
    pub(crate) truncated: bool,
}

/// One result of `web_search`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SearchResult {
    pub(crate) title: String,
    pub(crate) url: String,
    /// What the page says of the query, in excerpts.
    pub(crate) content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) published_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) author: Option<String>,
}

/// A tool's answer to one call.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Response {
    body: Value,
    failed: bool,
    patch: Option<String>,
}

impl Response {
    pub(crate) fn succeeded(body: impl Serialize) -> Self {
        Self {
            body: serde_json::to_value(body).expect("a tool's body serializes"),
            failed: false,
            patch: None,
        }
    }

    pub(crate) fn failed(body: impl Serialize) -> Self {
        Self {
            failed: true,
            ..Self::succeeded(body)
        }
    }

    pub(crate) fn with_patch(mut self, patch: Option<String>) -> Self {
        self.patch = patch;
        self
    }

    /// The response with its body changed by `change`.
    pub(crate) fn map_body(mut self, change: impl FnOnce(&mut Value)) -> Self {
        change(&mut self.body);
        self
    }

    /// What an error says; a generic word for a failed body of another kind.
    pub(crate) fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("tool failed")
    }

    /// The body as the model reads it.
    pub(crate) fn to_json(&self) -> Value {
        let mut body = self.body.clone();
        if self.failed
            && let Some(map) = body.as_object_mut()
        {
            map.insert("is_error".into(), Value::Bool(true));
        }
        body
    }

    pub(crate) fn into_result(self) -> CallToolResult {
        let body = self.to_json();
        let mut result = CallToolResult::success(vec![ContentBlock::text(body.to_string())]);
        result.structured_content = Some(body);
        result.is_error = Some(self.failed);
        if let Some(patch) = self.patch {
            let mut meta = serde_json::Map::new();
            meta.insert(PATCH_META.into(), Value::String(patch));
            result.meta = Some(MetaObject(meta));
        }
        result
    }
}

/// What a call the turn's cancel closed before it ran answers.
pub(crate) const CANCELLED: &str = "The call was cancelled before it ran.";

/// What oi-kit's machine answers for a call the turn's cancel stopped while
/// it ran.
pub(crate) const INTERRUPTED: &str = "Tool call was interrupted before completing";

pub(crate) fn error(message: impl Into<String>) -> Response {
    Response::failed(ToolError {
        message: message.into(),
    })
}
