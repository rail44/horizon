//! The containment tiers (docs/agent-oikit-runtime-design.md, "ファイルの
//! ツール・bash・封じ込めの承認"): from what a call reaches alone, whether it
//! runs or a person is asked. Nothing here knows how a tool runs. In the
//! `auto` mode a call the tiers would ask about is put to the judge first
//! ("judge と承認の方針"); in the `read-only` mode a call that changes files
//! or the repository, or runs outside the sandbox, is refused.

use async_trait::async_trait;
use oi_kit_agent::tool_approval::{ApprovalDecision, ToolApproval};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::ToolRequest;
use oi_kit_provider_types::permission::Permission;
use serde_json::Value;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::instructions;
use crate::judge::{self, Definition, Judge};
use crate::parts::{Calls, Pick, Set, Setting, SettingValue, Settings, Show};
use crate::record::{Folded, Record, State};
use crate::tools::{Group, HasPlace, Reach, ToolName};

/// The mode that changes nothing beyond the session's temporary directory.
pub(crate) const READ_ONLY: &str = "read-only";
/// The mode a person is asked in whenever the containment tiers ask.
pub(crate) const ASK: &str = "ask";
/// The mode the judge decides in first.
pub(crate) const AUTO: &str = "auto";

/// The setting of the approval mode.
pub(crate) const SETTING: &str = "mode";

/// The approval mode of the session of `folded`: what its record set last,
/// else the default. Without a decision model (`judging` false) it runs in
/// `ask` unless set to `read-only`; with one, `auto` is the default.
pub(crate) fn mode(folded: &Folded, judging: bool) -> Mode {
    match folded.options.get(SETTING).and_then(Value::as_str) {
        Some(READ_ONLY) => Mode::ReadOnly,
        Some(ASK) => Mode::Ask,
        _ if judging => Mode::Auto,
        _ => Mode::Ask,
    }
}

/// The approval mode as a session's setting: `read-only` and `ask`, and
/// `auto` when there is a decision model (`judging`).
pub(crate) struct Modes {
    pub(crate) judging: bool,
}

impl Settings for Modes {
    fn settings(&self, folded: &Folded) -> Vec<Setting> {
        let mut of = vec![
            Pick {
                id: READ_ONLY,
                name: "Read only",
                description: "Read and run sandboxed commands; a call that changes files, or \
                              runs outside the sandbox, is refused",
            },
            Pick {
                id: ASK,
                name: "Ask",
                description: "Ask before a call crosses the sandbox or the workspace",
            },
        ];
        if self.judging {
            of.push(Pick {
                id: AUTO,
                name: "Auto",
                description: "The judge decides such a call first, and asks when it does not \
                              clear it",
            });
        }
        vec![Setting {
            id: SETTING,
            name: "Approval",
            description: None,
            mode: true,
            value: SettingValue::One {
                current: mode(folded, self.judging).id(),
                of,
            },
        }]
    }

    fn set(&self, id: &str, set: Set<'_>) -> Option<Result<Value, String>> {
        if id != SETTING {
            return None;
        }
        Some(match set {
            Set::Id(value)
                if [READ_ONLY, ASK].contains(&value) || (self.judging && value == AUTO) =>
            {
                Ok(Value::from(value))
            }
            Set::Id(value) => Err(format!("no mode `{value}`")),
            _ => Err(format!("`{id}` takes a value id")),
        })
    }
}

/// How a session's calls are let run (docs/agent-oikit-runtime-design.md,
/// "judge と承認の方針").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A call that changes files or the repository, or runs outside the
    /// sandbox, is refused; the rest as in [`Mode::Ask`].
    ReadOnly,
    /// What the containment tiers ask about is put to a person.
    Ask,
    /// What the containment tiers ask about is put to the judge first.
    Auto,
}

impl Mode {
    /// The mode's value in the option.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::ReadOnly => READ_ONLY,
            Self::Ask => ASK,
            Self::Auto => AUTO,
        }
    }
}

/// The tiers as oi-kit's tool approval, with the judge when the session
/// runs in the `auto` mode, its verdicts kept in `record`; what a built-in
/// call reaches is what the group of its tool, of `groups`, says.
pub(crate) struct Tiers {
    judge: Option<Arc<Judge>>,
    record: Record,
    groups: Vec<Arc<dyn Group>>,
    /// The instructions the project's files give, as the judge is told
    /// them.
    instructions: Option<String>,
    /// What shows the session's client the judge at work.
    show: Show,
    /// How the client is shown the calls it judges.
    calls: Calls,
}

impl Tiers {
    pub(crate) fn new(
        judge: Option<Arc<Judge>>,
        record: Record,
        groups: Vec<Arc<dyn Group>>,
        instructions: Option<String>,
        show: Show,
        calls: Calls,
    ) -> Self {
        Self {
            judge,
            record,
            groups,
            instructions,
            show,
            calls,
        }
    }

    /// What `judge` decides of a call the tiers would ask about: the call
    /// runs when it clears it, and is asked about otherwise.
    async fn judged(
        &self,
        judge: &Judge,
        root: &Path,
        conversation: &Conversation,
        request: &ToolRequest,
        reach: &Reach,
        asked: ApprovalDecision,
    ) -> ApprovalDecision {
        let Ok(call) = &request.tool_call else {
            return asked;
        };
        let description =
            match &reach.handed {
                Some(handed) => handed.description.clone(),
                None => call.name.parse::<ToolName>().ok().and_then(|name| {
                    (self.groups.iter()).find_map(|group| group.description(name))
                }),
            };
        // Where the session works is read from git.
        let root = root.to_path_buf();
        let session = tokio::task::spawn_blocking(move || judge::Session::of(&root));
        let call = judge::Call {
            user_messages: judge::user_messages(conversation),
            tool_call: judge::ToolCall {
                tool: call.name.to_string(),
                description,
                args: Value::Object(call.arguments.clone().unwrap_or_default()),
            },
            crossing: judge::Crossing::of(reach),
            session: session.await.unwrap_or_default(),
            earlier_calls: judge::Earlier::before(conversation, &request.id),
            human_decisions: judge::Decided::of(conversation),
            project_instructions: self.instructions.clone(),
        };
        // The person is shown the judge at work on the call, and what it
        // answered, whether the call runs or is put to them.
        let title = judge::title_of(request, &self.calls);
        let reviewing = judge::Reviewing::start(&self.show, &request.id, title);
        let verdict = judge.review(&request.id, &call).await;
        let allowed = verdict.allowed;
        // A verdict that is not kept still decides the call.
        let _ = self.record.keep(State::of(judge::PART, &verdict));
        reviewing.decided(&verdict);
        if allowed {
            ApprovalDecision::Allow
        } else {
            asked
        }
    }
}

#[async_trait]
impl<S: HasPlace + Send + Sync + 'static> ToolApproval<S> for Tiers {
    async fn check(
        &self,
        session: &S,
        conversation: &Conversation,
        requests: &[&ToolRequest],
    ) -> anyhow::Result<Vec<ApprovalDecision>> {
        let mut decisions = Vec::with_capacity(requests.len());
        for request in requests {
            let decision = match &request.tool_call {
                Ok(call) => match self.reach(session, &call.name, &call.arguments).await {
                    Some(reach) => {
                        let refused = (session.working().read_only())
                            .then(|| refused_read_only(&call.name, &reach))
                            .flatten();
                        match (refused, verdict(&call.name, &reach), &self.judge) {
                            (Some(reason), _, _) => ApprovalDecision::Deny { reason },
                            (None, asked @ ApprovalDecision::Ask { .. }, Some(judge)) => {
                                let root = session.place().root();
                                self.judged(judge, root, conversation, request, &reach, asked)
                                    .await
                            }
                            (None, decided, _) => decided,
                        }
                    }
                    // No tool's, or not readable: what answers it is an
                    // error, which runs nothing.
                    None => ApprovalDecision::Allow,
                },
                Err(_) => ApprovalDecision::Allow,
            };
            decisions.push(decision);
        }
        Ok(decisions)
    }

    /// A person who lets a call write the primary checkout, or run outside
    /// the sandbox in it, lets the session write the checkout; one who lets
    /// `web_fetch` reach a host lets the session reach it.
    async fn on_confirmation(
        &self,
        session: &S,
        request: &ToolRequest,
        permission: &Permission,
        _metadata: Option<&serde_json::Value>,
    ) -> anyhow::Result<()> {
        let allowed = matches!(permission, Permission::AllowOnce | Permission::AlwaysAllow);
        let Ok(call) = &request.tool_call else {
            return Ok(());
        };
        if !allowed {
            return Ok(());
        }
        let Some(reach) = self.reach(session, &call.name, &call.arguments).await else {
            return Ok(());
        };
        let working = session.working();
        if reach.keeps_hosts {
            for host in &reach.hosts {
                working.allowed().allow_host(host);
            }
        }
        if working.primary_read_only()
            && (reach.writes_primary_checkout.is_some() || reach.runs_on_host)
        {
            working.allowed().allow_primary();
        }
        Ok(())
    }
}

impl Tiers {
    /// What a call of `tool` reaches: a built-in tool's reach, or the facts
    /// a tool the client handed says of itself.
    async fn reach<S: HasPlace>(
        &self,
        session: &S,
        tool: &str,
        arguments: &Option<serde_json::Map<String, Value>>,
    ) -> Option<Reach> {
        let arguments = Value::Object(arguments.clone().unwrap_or_default());
        let working = session.working();
        let built_in = tool.parse::<ToolName>().ok().and_then(|name| {
            (self.groups.iter()).find_map(|group| group.reach(&working, name, &arguments))
        });
        if built_in.is_some() {
            return built_in;
        }
        let handed = session.client_tools()?.handed(tool).await?;
        Some(Reach {
            handed: Some(handed),
            ..Reach::default()
        })
    }
}

/// What a person let a session do beyond what its project grants: the
/// hosts it may reach, and whether it may write its primary checkout. It
/// holds for as long as the session is held here.
#[derive(Default)]
pub(crate) struct Allowed {
    hosts: Mutex<BTreeSet<String>>,
    primary: AtomicBool,
}

impl Allowed {
    /// Whether a person let the session reach `host`.
    pub(crate) fn reaches(&self, host: &str) -> bool {
        (self.hosts.lock().unwrap_or_else(PoisonError::into_inner))
            .contains(&host.to_ascii_lowercase())
    }

    /// A person let the session reach `host` from now on.
    pub(crate) fn allow_host(&self, host: &str) {
        (self.hosts.lock().unwrap_or_else(PoisonError::into_inner))
            .insert(host.to_ascii_lowercase());
    }

    /// The hosts a person let the session reach.
    pub(crate) fn hosts(&self) -> Vec<String> {
        (self.hosts.lock().unwrap_or_else(PoisonError::into_inner))
            .iter()
            .cloned()
            .collect()
    }

    /// Whether a person let the session write its primary checkout.
    pub(crate) fn primary(&self) -> bool {
        self.primary.load(Ordering::SeqCst)
    }

    /// A person let the session write its primary checkout.
    pub(crate) fn allow_primary(&self) {
        self.primary.store(true, Ordering::SeqCst);
    }
}

/// Why a call of `tool` that reaches `reach` is refused in the read-only
/// mode; `None` for one that changes nothing beyond the session's temporary
/// directory. A tool the client handed it is left to the tiers.
pub(crate) fn refused_read_only(tool: &str, reach: &Reach) -> Option<String> {
    let what = match reach.changes {
        Some(changes) => changes,
        None if reach.runs_on_host => "runs outside the sandbox",
        None => return None,
    };
    Some(format!(
        "The session is in the read-only mode, and `{tool}` {what}: it was not run. A person \
         can change the mode to let it run."
    ))
}

/// Whether a call of `tool` that reaches `reach` runs or is put to a
/// person, with what they are asked.
pub(crate) fn verdict(tool: &str, reach: &Reach) -> ApprovalDecision {
    let ask = |prompt: String| ApprovalDecision::Ask {
        prompt: Some(prompt),
        metadata: None,
    };
    if let Some(handed) = &reach.handed
        && !handed.read_only
    {
        return ask(format!(
            "`{tool}` is a tool the session's client handed it, and its server does not say \
             it only reads. Allow this call?"
        ));
    }
    if let Some(path) = &reach.writes_primary_checkout {
        return ask(format!(
            "`{tool}` requested to write `{path}` in the repository's primary checkout. \
             Allow this session to write the checkout from now on? (Otherwise it can work in \
             a worktree of its own.)"
        ));
    }
    if let Some(path) = &reach.writes_git_metadata {
        return ask(format!(
            "`{tool}` requested to write `{path}`, which is inside the repository's Git \
             metadata directory. Allow this?"
        ));
    }
    if let Some(path) = &reach.reads_outside {
        return ask(format!(
            "`{tool}` requested to read `{path}`, which is outside the session's workspace \
             root. Allow this?"
        ));
    }
    if reach.runs_on_host {
        return ask(format!(
            "`{tool}` requested to run this call once outside the sandbox, with the host \
             process's ordinary authority. Later calls run sandboxed again."
        ));
    }
    if !reach.hosts.is_empty() {
        let hosts: Vec<String> = reach.hosts.iter().map(|host| format!("`{host}`")).collect();
        let note = (reach.hosts_note.as_ref()).map_or_else(String::new, |note| format!(": {note}"));
        return ask(match reach.keeps_hosts {
            true => format!(
                "`{tool}` asks to reach {}{note}. Allowing opens it for the rest of the \
                 session (for bash in the sandbox too).",
                hosts.join(", ")
            ),
            false => format!(
                "`{tool}` asks to reach {}{note} for this one call, from inside the sandbox. \
                 Allow it?",
                hosts.join(", ")
            ),
        });
    }
    ApprovalDecision::Allow
}

/// The judge of `turn`: in `auto`, with its decision model.
pub(crate) fn judge(turn: &crate::assembly::Turn<'_>) -> Option<Arc<Judge>> {
    let decisions = turn.run.decisions.clone()?;
    (mode(&turn.folded, true) == Mode::Auto)
        .then(|| Arc::new(Judge::new(decisions, Definition::bundled())))
}

/// Its step for `turn`, over the calls of `groups`: the session's mode
/// read from its record and kept for its tools, the judge asked first in
/// `auto`.
pub(crate) fn step<'a>(
    turn: &crate::assembly::Turn<'a>,
    groups: Vec<Arc<dyn Group>>,
) -> crate::assembly::TurnStep<'a> {
    turn.store.data.insert(mode(&turn.folded, turn.judging()));
    let judge = judge(turn);
    // Read for the judge alone, within the size a window not known gives.
    let instructions = (judge.as_ref()).and_then(|_| {
        let place = turn.store.place();
        instructions::section(&turn.run.services.prompting, place.root(), None)
    });
    let tiers = Tiers::new(
        judge,
        turn.store.record.clone(),
        groups,
        instructions,
        turn.run.show.clone(),
        crate::assembly::calls(&turn.run.services),
    );
    oi_kit_agent::machine::Step::Operation(Arc::new(
        oi_kit_agent::tool_approval::ToolApprovalOperation::new(Arc::new(tiers)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(decision: ApprovalDecision) -> Option<String> {
        match decision {
            ApprovalDecision::Ask { prompt, .. } => prompt,
            ApprovalDecision::Allow => None,
            ApprovalDecision::Deny { reason } => panic!("denied: {reason}"),
        }
    }

    #[test]
    fn the_read_only_mode_refuses_what_changes_files_the_repository_or_runs_outside() {
        let outside = Reach {
            runs_on_host: true,
            ..Reach::default()
        };
        let changes = |what| Reach {
            changes: Some(what),
            ..Reach::default()
        };
        for (tool, reach) in [
            ("fs_write", changes("changes files")),
            ("worktree_enter", changes("changes the repository")),
            ("bash", outside),
        ] {
            let why = refused_read_only(tool, &reach).unwrap_or_else(|| panic!("{tool}"));
            assert!(why.contains("read-only mode"), "{why}");
        }
        for tool in [
            "fs_read",
            "fs_grep",
            "bash",
            "web_fetch",
            "load_skill",
            "board_add",
        ] {
            assert!(
                refused_read_only(tool, &Reach::default()).is_none(),
                "{tool}"
            );
        }
    }

    #[test]
    fn what_stays_inside_runs_without_asking() {
        assert!(asks(verdict("fs_read", &Reach::default())).is_none());
        assert!(asks(verdict("bash", &Reach::default())).is_none());
    }

    #[test]
    fn reading_outside_writing_git_metadata_running_on_the_host_and_new_hosts_are_asked() {
        let outside = Reach {
            reads_outside: Some("/etc/hosts".into()),
            ..Reach::default()
        };
        assert!(
            asks(verdict("fs_read", &outside))
                .unwrap()
                .contains("/etc/hosts")
        );
        let git = Reach {
            writes_git_metadata: Some(".git/config".into()),
            ..Reach::default()
        };
        assert!(
            asks(verdict("fs_write", &git))
                .unwrap()
                .contains("Git metadata")
        );
        let host = Reach {
            runs_on_host: true,
            ..Reach::default()
        };
        assert!(
            asks(verdict("bash", &host))
                .unwrap()
                .contains("outside the sandbox")
        );
        let hosts = Reach {
            hosts: vec!["example.com".into()],
            ..Reach::default()
        };
        assert!(
            asks(verdict("bash", &hosts))
                .unwrap()
                .contains("`example.com`")
        );
        let public = Reach {
            hosts: vec!["mcp.exa.ai".into()],
            keeps_hosts: true,
            hosts_note: Some("the query goes to Exa's public search".into()),
            ..Reach::default()
        };
        let asked = asks(verdict("web_search", &public)).unwrap();
        assert!(
            asked.contains("`mcp.exa.ai`: the query goes to Exa's public search")
                && asked.contains("rest of the session"),
            "{asked}"
        );
    }

    #[test]
    fn a_tool_the_client_handed_runs_unasked_only_when_its_server_says_it_only_reads() {
        let handed = |read_only| Reach {
            handed: Some(crate::client_tools::Handed {
                read_only,
                description: None,
            }),
            ..Reach::default()
        };
        assert!(asks(verdict("board__board_read", &handed(true))).is_none());
        assert!(
            asks(verdict("board__board_comment", &handed(false)))
                .unwrap()
                .contains("`board__board_comment`")
        );
    }
}
