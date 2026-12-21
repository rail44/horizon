//! The built-in tools (docs/agent-oikit-runtime-design.md, "ファイルの
//! ツール・bash・封じ込めの承認"): their definitions and runs as one oi-kit
//! `ToolProvider`, and what each call reaches ([`Reach`]), which is all the
//! approval decides from.

pub(crate) mod bash;
pub(crate) mod fs;
pub(crate) mod input;
pub(crate) mod jobs;
pub(crate) mod output;
pub(crate) mod place;
mod process;
pub(crate) mod web;
pub(crate) mod worktree;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use oi_kit_agent::operation::Emitter;
use oi_kit_agent::tool::ToolProvider;
use rmcp::model::{CallToolRequestParams, CallToolResult, ErrorData, JsonObject, Tool};
use serde_json::Value;

use jobs::Jobs;
use place::Place;
#[cfg(test)]
use web::Search;

use tokio_util::sync::CancellationToken;

use crate::approval::{Allowed, Mode};
use crate::parts::Data;
use crate::parts::ShowsCalls;
use crate::task::Task;

use crate::client_tools::{ClientTools, Handed};

/// What a session needs of its tools: where they work.
pub(crate) trait HasPlace {
    fn place(&self) -> &Arc<Place>;

    /// What the session's parts keep.
    fn data(&self) -> &Arc<Data>;

    /// What a built-in call of the session works with.
    fn working(&self) -> Working {
        Working {
            place: self.place().clone(),
            data: self.data().clone(),
        }
    }

    /// The tools the session's client handed it; `None` when it handed
    /// none.
    fn client_tools(&self) -> Option<&Arc<ClientTools>> {
        None
    }
}

/// What a built-in call works with: where the session works, and what its
/// parts keep (the jobs it runs, what a person let it do, its mode, the
/// task it runs as, the files it reached).
#[derive(Clone)]
pub(crate) struct Working {
    pub(crate) place: Arc<Place>,
    pub(crate) data: Arc<Data>,
}

impl std::ops::Deref for Working {
    type Target = Place;

    fn deref(&self) -> &Place {
        &self.place
    }
}

impl Working {
    /// The session's background jobs.
    pub(crate) fn jobs(&self) -> Arc<Jobs> {
        self.data.get_or_default()
    }

    /// What a person let the session do.
    pub(crate) fn allowed(&self) -> Arc<Allowed> {
        self.data.get_or_default()
    }

    /// Whether the session may reach `host`: its project grants it, or a
    /// person let it.
    pub(crate) fn reaches(&self, host: &str) -> bool {
        self.place.grants_host(host) || self.allowed().reaches(host)
    }

    /// Whether the session works in a repository's primary checkout that
    /// no person has let it write yet: its sandbox does not write the
    /// checkout, and its file tools ask before they do.
    pub(crate) fn primary_read_only(&self) -> bool {
        self.place.primary() && !self.allowed().primary()
    }

    /// Whether the session writes nowhere (an `explore` task): its
    /// file-writing tools are not offered and its sandbox writes only its
    /// temporary directory.
    pub(crate) fn writes_nowhere(&self) -> bool {
        (self.data.get::<Task>()).is_some_and(|task| task.writes_nowhere())
    }

    /// Whether the session is in the read-only mode, as its turn started:
    /// its calls that change files or run outside the sandbox are refused.
    pub(crate) fn read_only(&self) -> bool {
        self.data.get::<Mode>().as_deref() == Some(&Mode::ReadOnly)
    }

    /// Whether its sandbox writes only its temporary directory: it writes
    /// nowhere, or is in the read-only mode.
    pub(crate) fn writes_only_temp(&self) -> bool {
        self.writes_nowhere() || self.read_only()
    }

    /// Notes that a tool read, wrote or edited `path`.
    pub(crate) fn reached(&self, path: &Path) {
        self.data.get_or_default::<Reached>().note(path);
    }
}

#[cfg(test)]
impl Working {
    /// What a call works with in `place`, for a session whose parts keep
    /// nothing yet.
    pub(crate) fn of(place: Place) -> Self {
        Self {
            place: Arc::new(place),
            data: Arc::default(),
        }
    }
}

/// The files the session's tools read, wrote or edited since they were
/// last taken.
#[derive(Default)]
pub(crate) struct Reached(Mutex<Vec<PathBuf>>);

impl Reached {
    fn note(&self, path: &Path) {
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).push(path.to_path_buf());
    }

    /// The files reached since this was last asked.
    pub(crate) fn take(&self) -> Vec<PathBuf> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The name of one of the agent's own tools: the closed set its groups
/// offer and its `task` tools, as the wire names calls them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ToolName {
    Bash,
    BashStop,
    FsRead,
    FsGlob,
    FsGrep,
    FsWrite,
    FsEdit,
    WebSearch,
    WebFetch,
    Task,
    TaskStop,
    WorktreeEnter,
}

/// What a string that names no tool is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UnknownTool(pub(crate) String);

impl std::fmt::Display for UnknownTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl ToolName {
    /// Its wire name.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::BashStop => "bash_stop",
            Self::FsRead => "fs_read",
            Self::FsGlob => "fs_glob",
            Self::FsGrep => "fs_grep",
            Self::FsWrite => "fs_write",
            Self::FsEdit => "fs_edit",
            Self::WebSearch => "web_search",
            Self::WebFetch => "web_fetch",
            Self::Task => "task",
            Self::TaskStop => "task_stop",
            Self::WorktreeEnter => "worktree_enter",
        }
    }
}

impl std::str::FromStr for ToolName {
    type Err = UnknownTool;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Ok(match name {
            "bash" => Self::Bash,
            "bash_stop" => Self::BashStop,
            "fs_read" => Self::FsRead,
            "fs_glob" => Self::FsGlob,
            "fs_grep" => Self::FsGrep,
            "fs_write" => Self::FsWrite,
            "fs_edit" => Self::FsEdit,
            "web_search" => Self::WebSearch,
            "web_fetch" => Self::WebFetch,
            "task" => Self::Task,
            "task_stop" => Self::TaskStop,
            "worktree_enter" => Self::WorktreeEnter,
            _ => return Err(UnknownTool(name.to_string())),
        })
    }
}

/// A group of built-in tools: the tools it offers, how it runs a call of
/// one, what such a call reaches (the facts the approval decides from) and
/// how the client is shown it.
#[async_trait]
pub(crate) trait Group: ShowsCalls {
    /// Its tools, each as the model is told it.
    fn definitions(&self) -> Vec<Tool>;

    /// Whether its tool `name` is offered to a session that writes nowhere.
    fn offered_writing_nowhere(&self, name: ToolName) -> bool;

    /// Runs a call of its tool `name` the approval let run. A read outside
    /// what the session may read without asking is one the approval asked
    /// about: it runs.
    async fn run(
        &self,
        working: &Working,
        name: ToolName,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> output::Response;

    /// What a call of `name` with `arguments` reaches; `None` when the tool
    /// is not its own, or the call does not read (it is answered with an
    /// error, reaching nothing).
    fn reach(&self, working: &Working, name: ToolName, arguments: &Value) -> Option<Reach>;

    /// What its tool `name` says of itself, as the model is told it.
    fn description(&self, name: ToolName) -> Option<String> {
        (self.definitions().into_iter())
            .find(|tool| tool.name == name.as_str())
            .and_then(|tool| tool.description.map(|description| description.to_string()))
    }
}

/// A group of built-in tools as one oi-kit tool provider.
pub(crate) struct Provider(pub(crate) Arc<dyn Group>);

impl Provider {
    /// The group's tools a session that works with `working` is offered.
    fn offered(&self, working: &Working) -> Vec<Tool> {
        let writes_nowhere = working.writes_nowhere();
        (self.0.definitions().into_iter())
            .filter(|tool| {
                !writes_nowhere
                    || tool
                        .name
                        .parse::<ToolName>()
                        .is_ok_and(|name| self.0.offered_writing_nowhere(name))
            })
            .collect()
    }
}

#[async_trait]
impl<S: HasPlace + Send + Sync + 'static> ToolProvider<S> for Provider {
    async fn tools(&self, session: &S) -> anyhow::Result<Vec<Tool>> {
        Ok(self.offered(&session.working()))
    }

    async fn call(
        &self,
        session: &S,
        _request_id: &str,
        call: CallToolRequestParams,
        emit: &Emitter,
    ) -> Result<CallToolResult, ErrorData> {
        let working = session.working();
        let name =
            call.name.parse::<ToolName>().ok().filter(|name| {
                (self.offered(&working).iter()).any(|tool| tool.name == name.as_str())
            });
        let Some(name) = name else {
            let message = format!("`{}` is not a tool of this session", call.name);
            return Ok(output::error(message).into_result());
        };
        let arguments = Value::Object(call.arguments.unwrap_or_default());
        Ok((self.0)
            .run(&working, name, arguments, emit.cancel_token())
            .await
            .into_result())
    }
}

/// `arguments` as the input of tool `name`, or the response that says why
/// they are not.
pub(crate) fn decoded<T: serde::de::DeserializeOwned>(
    name: ToolName,
    arguments: Value,
) -> Result<T, output::Response> {
    serde_json::from_value(arguments)
        .map_err(|error| output::error(format!("invalid {} input: {error}", name.as_str())))
}

/// The response to a call of tool `name` that a group does not have.
pub(crate) fn not_a_tool(name: ToolName) -> output::Response {
    output::error(format!("no tool `{}`", name.as_str()))
}

/// The built-in groups, as the tests call them: the file tools, `bash`,
/// the web tools with `search`, and the worktree.
#[cfg(test)]
fn groups(search: Option<&Arc<dyn Search>>) -> Vec<Arc<dyn Group>> {
    crate::assembly::tool_groups(&crate::Services {
        search: search.cloned(),
        ..crate::Services::default()
    })
}

/// Runs a call of built-in tool `name`, as its group does.
#[cfg(test)]
async fn run(
    place: &Working,
    search: Option<&Arc<dyn Search>>,
    name: &str,
    arguments: Value,
    cancel: &CancellationToken,
) -> output::Response {
    let name: ToolName = name.parse().expect("a built-in tool");
    let groups = groups(search);
    let group = (groups.iter())
        .find(|group| {
            group
                .definitions()
                .iter()
                .any(|tool| tool.name == name.as_str())
        })
        .expect("a built-in tool");
    group.run(place, name, arguments, cancel).await
}

/// What a call of built-in tool `name` reaches, as its group says.
#[cfg(test)]
fn reach(
    place: &Working,
    search: Option<&Arc<dyn Search>>,
    name: &str,
    arguments: Value,
) -> Option<Reach> {
    let name: ToolName = name.parse().expect("a built-in tool");
    (groups(search).iter()).find_map(|group| group.reach(place, name, &arguments))
}

/// What one call reaches, as facts: what the approval decides from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reach {
    /// A path it reads outside the workspace root, the granted trees and the
    /// session's temporary directory.
    pub(crate) reads_outside: Option<String>,
    /// A path it writes inside the workspace's `.git`.
    pub(crate) writes_git_metadata: Option<String>,
    /// A path it writes in a repository's primary checkout that no person
    /// let the session write yet.
    pub(crate) writes_primary_checkout: Option<String>,
    /// What it changes beyond the session's temporary directory, as a
    /// person is told it (files, the repository).
    pub(crate) changes: Option<&'static str>,
    /// That it runs on the host: asked for, or no sandbox can contain it.
    pub(crate) runs_on_host: bool,
    /// Hosts it asks to reach beyond those the session may reach.
    pub(crate) hosts: Vec<String>,
    /// Whether a person who lets it reach `hosts` lets the session reach
    /// them from now on, `bash` in the sandbox too; otherwise for the one
    /// call.
    pub(crate) keeps_hosts: bool,
    /// What a person is told of `hosts` beyond their names.
    pub(crate) hosts_note: Option<String>,
    /// That the tool is one the session's client handed it, and what its
    /// server says of it.
    pub(crate) handed: Option<Handed>,
}

pub(crate) fn schema<T: schemars::JsonSchema>() -> Arc<JsonObject> {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default();
    Arc::new(match schema {
        Value::Object(map) => map,
        _ => JsonObject::new(),
    })
}

#[cfg(test)]
mod tests;
