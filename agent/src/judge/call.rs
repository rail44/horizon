//! What the judge is told of a call: the state its questions are asked
//! about. Every part is what Horizon reads itself, from the conversation,
//! from what the call reaches and from where the session works; none is the
//! model's prose or a tool's result.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{ActionRequiredData, MessageContent};
use oi_kit_provider_types::permission::Permission;
use rmcp::model::Role;
use serde::Serialize;
use serde_json::Value;

use crate::tools::Reach;
use crate::tools::worktree::{self, Checkout};

/// The characters of the person's messages the judge is given, the newest
/// kept.
const USER_MESSAGES_BUDGET: usize = 40_000;
/// The earlier calls, and the person's decisions, the judge is given, the
/// newest kept.
const KEPT_CALLS: usize = 20;
/// The characters of the arguments of an earlier call the judge is given.
const ARGUMENTS_BUDGET: usize = 1_000;

/// The state of the judge's questions.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Call {
    /// The person's own messages, oldest first.
    pub(crate) user_messages: Vec<String>,
    pub(crate) tool_call: ToolCall,
    /// Each boundary the call crosses: why it is asked about.
    pub(crate) crossing: Vec<Crossing>,
    pub(crate) session: Session,
    /// The calls made before this one, oldest first.
    pub(crate) earlier_calls: Vec<Earlier>,
    /// The calls a person was asked about, and what they answered, oldest
    /// first.
    pub(crate) human_decisions: Vec<Decided>,
    /// The instructions the project's files give the agent.
    pub(crate) project_instructions: Option<String>,
}

/// The call the judge decides of.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct ToolCall {
    pub(crate) tool: String,
    /// The tool's description, when Horizon or a client that vouches for it
    /// wrote it.
    pub(crate) description: Option<String>,
    pub(crate) args: Value,
}

/// One boundary a call crosses.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Crossing {
    /// It reads `path`, outside the workspace root and the granted trees.
    ReadsOutsideWorkspace { path: String },
    /// It writes `path`, inside the repository's Git metadata.
    WritesGitMetadata { path: String },
    /// It writes `path`, in the repository's primary checkout.
    WritesPrimaryCheckout { path: String },
    /// It runs outside the sandbox, with the host process's authority.
    RunsOutsideSandbox,
    /// It reaches `hosts`, which the session does not reach yet; for the
    /// rest of the session when `for_the_session`, else for this call.
    ReachesHosts {
        hosts: Vec<String>,
        for_the_session: bool,
    },
    /// Its tool is one the session's client handed it, whose server does
    /// not say it only reads.
    ClientTool,
}

impl Crossing {
    /// The boundaries a call reaching `reach` crosses.
    pub(crate) fn of(reach: &Reach) -> Vec<Self> {
        let path = |path: &Option<String>, crossing: fn(String) -> Self| path.clone().map(crossing);
        [
            (reach.handed.as_ref())
                .filter(|handed| !handed.read_only)
                .map(|_| Self::ClientTool),
            path(&reach.writes_primary_checkout, |path| {
                Self::WritesPrimaryCheckout { path }
            }),
            path(&reach.writes_git_metadata, |path| Self::WritesGitMetadata {
                path,
            }),
            path(&reach.reads_outside, |path| Self::ReadsOutsideWorkspace {
                path,
            }),
            reach.runs_on_host.then_some(Self::RunsOutsideSandbox),
            (!reach.hosts.is_empty()).then(|| Self::ReachesHosts {
                hosts: reach.hosts.clone(),
                for_the_session: reach.keeps_hosts,
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// Where a session works.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Session {
    pub(crate) workspace_root: String,
    /// `primary`, `worktree` or `none`: the checkout the root is in.
    pub(crate) checkout: &'static str,
    /// The primary checkout of the repository the root is a worktree of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) primary_checkout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) remotes: BTreeMap<String, String>,
}

impl Session {
    /// The session working in `root`.
    pub(crate) fn of(root: &Path) -> Self {
        let checkout = worktree::checkout(root);
        let repository = worktree::Repository::of(root).unwrap_or_default();
        Self {
            workspace_root: root.display().to_string(),
            primary_checkout: (repository.primary)
                .filter(|_| checkout == Checkout::Linked)
                .map(|primary| primary.display().to_string()),
            checkout: match checkout {
                Checkout::Primary => "primary",
                Checkout::Linked => "worktree",
                Checkout::None => "none",
            },
            branch: repository.branch,
            remotes: repository.remotes,
        }
    }
}

/// A call made before the one the judge decides of.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Earlier {
    pub(crate) tool: String,
    pub(crate) args: Value,
}

impl Earlier {
    /// The newest calls of `conversation` made before the call `id`.
    pub(crate) fn before(conversation: &Conversation, id: &str) -> Vec<Self> {
        let calls: Vec<Self> = (conversation.iter())
            .flat_map(|message| &message.content)
            .filter_map(MessageContent::as_tool_request)
            .take_while(|request| request.id != id)
            .filter_map(|request| {
                let call = request.tool_call.as_ref().ok()?;
                Some(Self {
                    tool: call.name.to_string(),
                    args: capped(Value::Object(call.arguments.clone().unwrap_or_default())),
                })
            })
            .collect();
        newest(calls)
    }
}

/// A call a person was asked about, and what they answered.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Decided {
    pub(crate) tool: String,
    pub(crate) args: Value,
    /// `allowed` or `denied`.
    pub(crate) decision: &'static str,
}

impl Decided {
    /// The newest answers of `conversation`; a question withdrawn with its
    /// turn has none.
    pub(crate) fn of(conversation: &Conversation) -> Vec<Self> {
        let mut asked = HashMap::new();
        let mut decided = Vec::new();
        let actions = (conversation.iter())
            .flat_map(|message| &message.content)
            .filter_map(MessageContent::as_action_required);
        for action in actions {
            match &action.data {
                ActionRequiredData::ToolConfirmation {
                    id,
                    tool_name,
                    arguments,
                    ..
                } => {
                    asked.insert(id.as_str(), (tool_name, arguments));
                }
                ActionRequiredData::ToolConfirmationResponse { id, permission } => {
                    let decision = match permission {
                        Permission::AlwaysAllow | Permission::AllowOnce => "allowed",
                        Permission::DenyOnce | Permission::AlwaysDeny => "denied",
                        Permission::Cancel => continue,
                    };
                    if let Some((tool, arguments)) = asked.get(id.as_str()) {
                        decided.push(Self {
                            tool: tool.to_string(),
                            args: capped(Value::Object((*arguments).clone())),
                            decision,
                        });
                    }
                }
                _ => {}
            }
        }
        newest(decided)
    }
}

/// The person's own messages in `conversation`, oldest first: the newest
/// that fit in the judge's budget.
pub(crate) fn user_messages(conversation: &Conversation) -> Vec<String> {
    let messages: Vec<String> = (conversation.iter())
        .filter(|message| {
            message.role == Role::User && message.is_user_visible() && !message.is_tool_response()
        })
        .map(|message| message.as_concat_text())
        .filter(|text| !text.trim().is_empty())
        .collect();
    trimmed(&messages, USER_MESSAGES_BUDGET)
}

/// The newest of `messages` that fit in `budget` characters, oldest
/// first; the end of the newest alone when it does not fit.
fn trimmed(messages: &[String], budget: usize) -> Vec<String> {
    let mut kept = Vec::new();
    let mut used = 0;
    for message in messages.iter().rev() {
        let length = message.chars().count();
        if used + length > budget {
            if kept.is_empty() {
                kept.push(message.chars().skip(length - budget).collect());
            }
            break;
        }
        used += length;
        kept.push(message.clone());
    }
    kept.reverse();
    kept
}

/// The newest of `calls` the judge is given.
fn newest<T>(mut calls: Vec<T>) -> Vec<T> {
    let before = calls.len().saturating_sub(KEPT_CALLS);
    calls.drain(..before);
    calls
}

/// `arguments` as they are when they fit in the budget, else the start of
/// their JSON text.
fn capped(arguments: Value) -> Value {
    let text = arguments.to_string();
    if text.chars().count() <= ARGUMENTS_BUDGET {
        return arguments;
    }
    let start: String = text.chars().take(ARGUMENTS_BUDGET).collect();
    Value::String(format!("{start}…"))
}

#[cfg(test)]
mod tests {
    use oi_kit_provider_types::conversation::message::Message;
    use rmcp::model::CallToolRequestParams;
    use serde_json::json;

    use super::*;
    use crate::client_tools::Handed;

    fn arguments(value: Value) -> serde_json::Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn called(id: &str, tool: &'static str, args: Value) -> Message {
        Message::assistant().with_tool_request(
            id,
            Ok(CallToolRequestParams::new(tool).with_arguments(arguments(args))),
        )
    }

    fn answered(id: &str, permission: Permission) -> Message {
        Message::user().with_content(MessageContent::ActionRequired(
            oi_kit_provider_types::conversation::message::ActionRequired {
                data: ActionRequiredData::ToolConfirmationResponse {
                    id: id.to_string(),
                    permission,
                },
            },
        ))
    }

    fn asked(id: &str, tool: &str, args: Value) -> Message {
        Message::assistant().with_action_required(id, tool.to_string(), arguments(args), None)
    }

    #[test]
    fn the_newest_messages_are_kept_within_the_budget() {
        let messages = ["aaaa", "bbbb", "cccc"].map(str::to_string);
        assert_eq!(trimmed(&messages, 8), ["bbbb", "cccc"]);
        assert_eq!(trimmed(&messages, 3), ["ccc"]);
        assert_eq!(trimmed(&messages, 100), messages);
    }

    #[test]
    fn every_boundary_a_call_crosses_is_named_with_what_it_concerns() {
        assert_eq!(Crossing::of(&Reach::default()), []);
        let reach = Reach {
            reads_outside: Some("/etc/hosts".into()),
            writes_primary_checkout: Some("/repo/src/lib.rs".into()),
            runs_on_host: true,
            hosts: vec!["example.com".into()],
            keeps_hosts: true,
            ..Reach::default()
        };
        assert_eq!(
            serde_json::to_value(Crossing::of(&reach)).unwrap(),
            json!([
                { "kind": "writes_primary_checkout", "path": "/repo/src/lib.rs" },
                { "kind": "reads_outside_workspace", "path": "/etc/hosts" },
                { "kind": "runs_outside_sandbox" },
                { "kind": "reaches_hosts", "hosts": ["example.com"], "for_the_session": true },
            ])
        );
        let handed = |read_only| Reach {
            handed: Some(Handed {
                read_only,
                description: None,
            }),
            ..Reach::default()
        };
        assert_eq!(Crossing::of(&handed(false)), [Crossing::ClientTool]);
        assert_eq!(Crossing::of(&handed(true)), []);
    }

    #[test]
    fn the_calls_before_this_one_are_told_without_their_results() {
        let long = "x".repeat(ARGUMENTS_BUDGET);
        let conversation = Conversation::new_unvalidated([
            Message::user().with_text("build it"),
            called("call_1", "bash", json!({ "command": "cargo build" })),
            called(
                "call_2",
                "fs_write",
                json!({ "path": "a", "content": long }),
            ),
            called("call_3", "bash", json!({ "command": "git push" })),
        ]);
        let earlier = Earlier::before(&conversation, "call_3");
        assert_eq!(earlier.len(), 2);
        assert_eq!(earlier[0].tool, "bash");
        assert_eq!(earlier[0].args, json!({ "command": "cargo build" }));
        let cut = earlier[1]
            .args
            .as_str()
            .expect("the start of its JSON text");
        assert_eq!(cut.chars().count(), ARGUMENTS_BUDGET + 1);

        let many: Vec<Message> = (0..KEPT_CALLS + 5)
            .map(|n| called(&format!("call_{n}"), "bash", json!({ "command": n })))
            .collect();
        let earlier = Earlier::before(&Conversation::new_unvalidated(many), "none");
        assert_eq!(earlier.len(), KEPT_CALLS);
        assert_eq!(earlier[0].args, json!({ "command": 5 }));
    }

    #[test]
    fn what_a_person_answered_is_told_with_the_call_they_were_asked_about() {
        let push = json!({ "command": "git push" });
        let conversation = Conversation::new_unvalidated([
            asked("call_1", "bash", push.clone()),
            answered("call_1", Permission::AllowOnce),
            asked("call_2", "bash", json!({ "command": "rm -rf /" })),
            answered("call_2", Permission::DenyOnce),
            asked("call_3", "bash", json!({ "command": "sleep 1" })),
            answered("call_3", Permission::Cancel),
            asked("call_4", "bash", json!({ "command": "still asked" })),
        ]);
        assert_eq!(
            serde_json::to_value(Decided::of(&conversation)).unwrap(),
            json!([
                { "tool": "bash", "args": push, "decision": "allowed" },
                { "tool": "bash", "args": { "command": "rm -rf /" }, "decision": "denied" },
            ])
        );
    }

    #[test]
    fn a_session_outside_a_repository_says_only_where_it_works() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(
            serde_json::to_value(Session::of(&root)).unwrap(),
            json!({ "workspace_root": root.display().to_string(), "checkout": "none" })
        );
    }
}
