//! What the built-in tools take, in the shapes the agent view reads. A
//! number out of its range is clamped where it is used ([`bounded`]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) const READ_LINE_CAP: u64 = 500;
pub(crate) const READ_LINE_MAX: u64 = 2000;
pub(crate) const GREP_RESULT_LIMIT: u64 = 100;
pub(crate) const GLOB_RESULT_LIMIT: u64 = 200;
pub(crate) const BASH_TIMEOUT_DEFAULT_SECS: u64 = 300;
pub(crate) const BASH_TIMEOUT_MAX_SECS: u64 = 1_800;

/// `value`, or `default` when absent, within `min..=max`.
pub(crate) fn bounded(value: Option<u64>, default: u64, min: u64, max: u64) -> u64 {
    value.unwrap_or(default).clamp(min, max)
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadFile {
    /// Path of the file to read: absolute, or relative to the workspace root.
    pub(crate) path: String,
    /// One-based first line (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) offset: Option<u64>,
    /// Maximum lines returned (default 500, at most 2000); output character
    /// caps apply independently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) limit: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Glob {
    /// Directory to search under: absolute, or relative to the workspace root.
    #[serde(alias = "path")]
    pub(crate) base_path: String,
    /// Glob pattern relative to base_path (e.g. **/*.rs).
    pub(crate) pattern: String,
    /// Maximum paths returned (default 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) limit: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grep {
    /// File or directory to search under: absolute, or relative to the
    /// workspace root.
    #[serde(alias = "path")]
    pub(crate) base_path: String,
    /// Regular expression to match.
    pub(crate) pattern: String,
    /// Optional glob restricting files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) glob: Option<String>,
    /// Maximum matches returned (default 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) limit: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteFile {
    /// Path of the file to write: absolute, or relative to the workspace root.
    pub(crate) path: String,
    /// Full new file content.
    pub(crate) content: String,
}

/// `fs_edit`'s arguments with every edit's file settled. Decoded from
/// [`EditFilesArgs`], the shape the model is shown.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "EditFilesArgs")]
pub(crate) struct EditFiles {
    pub(crate) edits: Vec<Edit>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Edit {
    pub(crate) path: String,
    pub(crate) old_string: String,
    pub(crate) new_string: String,
    pub(crate) replace_all: bool,
}

/// `fs_edit` as the model writes it: an edit's own `path` wins, a
/// top-level one fills in for an edit that has none.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditFilesArgs {
    /// Path of the file for every edit that names none of its own: absolute,
    /// or relative to the workspace root.
    #[serde(default)]
    pub(crate) path: Option<String>,
    /// Ordered edits. Read each existing target before editing it.
    #[schemars(length(min = 1))]
    pub(crate) edits: Vec<EditArgs>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditArgs {
    /// Path of the file, absolute or relative to the workspace root; may be
    /// left out when the top-level `path` names it.
    #[serde(default)]
    pub(crate) path: Option<String>,
    /// Exact nonempty text to replace.
    #[schemars(length(min = 1))]
    pub(crate) old_string: String,
    pub(crate) new_string: String,
    #[serde(default)]
    pub(crate) replace_all: bool,
}

impl TryFrom<EditFilesArgs> for EditFiles {
    type Error = String;

    fn try_from(args: EditFilesArgs) -> Result<Self, String> {
        if args.edits.is_empty() {
            return Err("`edits` is empty: give at least one edit".into());
        }
        let edits = (args.edits.iter().enumerate())
            .map(|(index, edit)| {
                if edit.old_string.is_empty() {
                    return Err(format!("edits[{index}]'s `old_string` is empty"));
                }
                let path = edit.path.as_ref().or(args.path.as_ref()).ok_or_else(|| {
                    format!(
                        "edits[{index}] names no file: give it a `path`, or give one `path` \
                         beside `edits` for every edit"
                    )
                })?;
                Ok(Edit {
                    path: path.clone(),
                    old_string: edit.old_string.clone(),
                    new_string: edit.new_string.clone(),
                    replace_all: edit.replace_all,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self { edits })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bash {
    /// Shell command, running in the session's working directory.
    pub(crate) command: String,
    /// How long to wait for the command, in seconds (default 300, at most
    /// 1800); one still running then goes on in the background, as with
    /// `run_in_background`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timeout_secs: Option<u64>,
    /// Start the command as a background job and return at once (after a
    /// second, to catch a command that fails right away): for a server, a
    /// watcher, or a long build or test run to go on while you work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) run_in_background: bool,
    /// Run this call once outside the sandbox, with the host's ordinary
    /// authority. Only after a sandboxed run failed because the sandbox
    /// blocked it (a read-only file system, a refused host); it needs
    /// approval, and later calls run sandboxed again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) outside_sandbox: bool,
    /// Hosts this call needs beyond the session's allowed domains
    /// (`example.com`, `*.example.com`). They open for this call only, once
    /// approved; the call stays sandboxed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) domains: Vec<String>,
}

impl Bash {
    pub(crate) fn timeout_secs(&self) -> u64 {
        bounded(
            self.timeout_secs,
            BASH_TIMEOUT_DEFAULT_SECS,
            1,
            BASH_TIMEOUT_MAX_SECS,
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct BashStop {
    /// The background job to stop, as `bash` named it (`job_...`).
    pub(crate) job_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WebSearch {
    /// What to search for.
    pub(crate) query: String,
    /// How many results (default 5, at most 10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) num_results: Option<u64>,
    /// Characters of each result's excerpt (default 2000, at most 4000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_characters: Option<u64>,
}

impl WebSearch {
    pub(crate) fn count(&self) -> usize {
        bounded(self.num_results, 5, 1, 10) as usize
    }

    pub(crate) fn max_characters(&self) -> usize {
        bounded(self.max_characters, 2_000, 1, 4_000) as usize
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WebFetch {
    /// A public http(s) URL.
    pub(crate) url: String,
    /// Characters of the page's text to return (default 20000, at most
    /// 50000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_characters: Option<u64>,
}

impl WebFetch {
    pub(crate) fn max_characters(&self) -> usize {
        bounded(self.max_characters, 20_000, 1, 50_000) as usize
    }
}

/// A call's input, decoded by the tool it names.
#[derive(Clone, Debug)]
pub(crate) enum Input {
    ReadFile(ReadFile),
    Glob(Glob),
    Grep(Grep),
    WriteFile(WriteFile),
    EditFiles(EditFiles),
    Bash(Bash),
    BashStop(BashStop),
    WorktreeEnter,
    WebSearch(WebSearch),
    WebFetch(WebFetch),
}

impl Input {
    /// `arguments` as the input of tool `name`; why not, when they are not.
    pub(crate) fn parse(name: &str, arguments: serde_json::Value) -> Result<Self, String> {
        fn decode<T: serde::de::DeserializeOwned>(
            name: &str,
            arguments: serde_json::Value,
        ) -> Result<T, String> {
            serde_json::from_value(arguments)
                .map_err(|error| format!("invalid {name} input: {error}"))
        }
        Ok(match name {
            "fs_read" => Self::ReadFile(decode(name, arguments)?),
            "fs_glob" => Self::Glob(decode(name, arguments)?),
            "fs_grep" => Self::Grep(decode(name, arguments)?),
            "fs_write" => Self::WriteFile(decode(name, arguments)?),
            "fs_edit" => Self::EditFiles(decode(name, arguments)?),
            "bash" => {
                let bash: Bash = decode(name, arguments)?;
                if bash.command.trim().is_empty() {
                    return Err("invalid bash input: `command` is empty".into());
                }
                Self::Bash(bash)
            }
            "bash_stop" => Self::BashStop(decode(name, arguments)?),
            "web_search" => Self::WebSearch(decode(name, arguments)?),
            "web_fetch" => Self::WebFetch(decode(name, arguments)?),
            "worktree_enter" => {
                let _: NoArguments = decode(name, arguments)?;
                Self::WorktreeEnter
            }
            other => return Err(format!("no tool `{other}`")),
        })
    }
}

/// The input of a tool that takes none.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoArguments {}
