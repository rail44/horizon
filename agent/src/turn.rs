//! A turn: oi-kit's state machine run over a session's record. The machine
//! loads the session from the record before each pass and the effects of a
//! pass are written to it, so the record is all the turn's state.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::exit_on_error::ExitOnErrorOperation;
use oi_kit_agent::inference::{
    InferenceEffect, InferenceRequestPreparer, InferenceRunner, PreparedInferenceRequest,
};
use oi_kit_agent::machine::{EffectHandler, MachineSession, SessionLoader, StateMachine, Step};
use oi_kit_agent::operation::{ConversationEffect, Emitter, InferenceInput, MachineEffect};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::token_usage::ProviderUsage;
use tokio_util::sync::CancellationToken;

use oi_kit_agent::tool::ToolOperation;
use oi_kit_agent::tool_approval::ToolApprovalOperation;
use oi_kit_agent::unhandled_tool_calls::UnhandledToolCallsOperation;

use oi_kit_agent::events::AgentEvent;
use oi_kit_context_management::ProviderModel;

use oi_kit_agent::extension::ExtensionConfig;
use oi_kit_agent::mcp::{ExtensionOperation, ExtensionSource};

use crate::approval::{Mode, Tiers};
use crate::client_tools::ClientTools;
use crate::context::{CHARS_PER_TOKEN, Cleared, Clearing, Compaction};
use crate::continuation::Continuation;
use crate::decision::Decisions;
use crate::judge::Judge;
use crate::provider::Model;
use crate::record::{
    Entry, Folded, MessageEdit, Record, Section, State, Task, apply_sections, fold,
};
use crate::reports::JobReports;
use crate::tools::jobs::{self, Jobs};
use crate::tools::place::{Place, Places};
use crate::tools::worktree::{self, Entered};
use crate::tools::{BuiltIn, HasPlace};
use crate::{instructions, skills};
use oi_kit_agent::tool::ToolProvider;

/// What a pass of the machine does, as the record keeps it.
pub(crate) enum Effect {
    Conversation(ConversationEffect),
    Usage(Box<ProviderUsage>),
    Clear(Cleared),
    State(State),
}

impl From<State> for Effect {
    fn from(state: State) -> Self {
        Self::State(state)
    }
}

impl From<ConversationEffect> for Effect {
    fn from(effect: ConversationEffect) -> Self {
        Self::Conversation(effect)
    }
}

impl From<Cleared> for Effect {
    fn from(cleared: Cleared) -> Self {
        Self::Clear(cleared)
    }
}

impl MachineEffect for Effect {
    fn ensure_message_ids(&mut self) {
        if let Self::Conversation(effect) = self {
            effect.ensure_message_ids();
        }
    }
}

impl From<Message> for Effect {
    fn from(message: Message) -> Self {
        Self::Conversation(ConversationEffect::AppendMessage(message))
    }
}

impl InferenceEffect for Effect {
    fn record_usage(usage: ProviderUsage) -> Self {
        Self::Usage(Box::new(usage))
    }
}

/// A session as a pass of the machine sees it: its record, folded, and
/// where its tools work.
pub(crate) struct Loaded {
    id: String,
    pub(crate) folded: Folded,
    place: Arc<Place>,
    client_tools: Option<Arc<ClientTools>>,
}

impl HasPlace for Loaded {
    fn place(&self) -> &Arc<Place> {
        &self.place
    }

    fn client_tools(&self) -> Option<&Arc<ClientTools>> {
        self.client_tools.as_ref()
    }
}

impl MachineSession for Loaded {
    fn id(&self) -> &str {
        &self.id
    }

    fn conversation(&self) -> Option<&Conversation> {
        Some(&self.folded.conversation)
    }

    /// What the last request used, less what clearing took out since.
    fn reported_context_tokens(&self) -> Option<i64> {
        let used = (self.folded.usage.as_ref()).and_then(|usage| usage.usage.total_tokens)?;
        let cleared =
            i64::try_from(self.folded.cleared_chars / CHARS_PER_TOKEN).unwrap_or(i64::MAX);
        Some(used.saturating_sub(cleared))
    }
}

/// Session `id`'s place in `root`: one that writes nowhere for an
/// `explore` task.
fn placed(places: &Places, id: &str, root: &Path, project: &Path, task: Option<&Task>) -> Place {
    let place = places.place(id, root, project);
    match task {
        Some(task) if task.role == EXPLORE => place.writing_nowhere(),
        _ => place,
    }
}

/// The role of a task that reads and writes nowhere.
pub(crate) const EXPLORE: &str = "explore";
/// The role of a task with the tools of the session that started it.
pub(crate) const GENERAL: &str = "general";

/// The record a turn loads its session from and writes its effects to.
pub(crate) struct Store {
    pub(crate) id: String,
    pub(crate) record: Record,
    /// The directory the session was started in.
    started_in: PathBuf,
    places: Places,
    /// Where the session works: where it was started, or the worktree its
    /// record says it entered last.
    place: Mutex<Arc<Place>>,
    /// The tools the session's client handed it, when it did.
    pub(crate) client_tools: Option<Arc<ClientTools>>,
    /// What started the session, when another session did with `task`.
    pub(crate) task: Option<Task>,
    /// The hosts a person let the session reach, kept across its places.
    hosts: Arc<Mutex<BTreeSet<String>>>,
    /// The session's background jobs, kept across its places.
    jobs: Arc<Jobs>,
    /// The skill files that did not read the session was told of.
    told: Mutex<BTreeSet<std::path::PathBuf>>,
}

impl Store {
    /// Session `id`'s store, of `record`, started in `started_in`.
    pub(crate) fn new(
        id: &str,
        record: Record,
        places: Places,
        started_in: &Path,
        client_tools: Option<Arc<ClientTools>>,
    ) -> Self {
        let task = record.header().ok().and_then(|header| header.task);
        let hosts = Arc::default();
        let jobs = Arc::new(Jobs::new(
            Some(record.clone()),
            task.is_some()
                .then_some("a task's session runs no background jobs"),
        ));
        // Jobs the record says were running ran in an agent process that
        // is gone.
        if let Ok(lines) = record.lines() {
            let (started, tasks) = jobs::recorded(&fold(&lines));
            jobs.lost_tasks(tasks.into_iter().collect());
            let started = (started.into_iter())
                .map(|(id, (command, log))| jobs::Listing {
                    id,
                    command,
                    cwd: started_in.to_path_buf(),
                    log: PathBuf::from(log),
                })
                .collect();
            jobs.lost(started);
        }
        let place = placed(&places, id, started_in, started_in, task.as_ref());
        let place = Arc::new(
            place
                .sharing_hosts(Arc::clone(&hosts))
                .sharing_jobs(Arc::clone(&jobs)),
        );
        Self {
            id: id.to_string(),
            record,
            started_in: started_in.to_path_buf(),
            places,
            place: Mutex::new(place),
            client_tools,
            task,
            hosts,
            jobs,
            told: Mutex::default(),
        }
    }

    /// The session's background jobs.
    pub(crate) fn jobs(&self) -> &Arc<Jobs> {
        &self.jobs
    }

    /// Of `unread`, those the session was not told of yet, now told.
    fn first_told(&self, unread: Vec<skills::Unread>) -> Vec<skills::Unread> {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        (unread.into_iter())
            .filter(|unread| told.insert(unread.path.clone()))
            .collect()
    }

    /// Where the session works now.
    pub(crate) fn place(&self) -> Arc<Place> {
        self.place
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The worktree the session entered, when it entered one.
    pub(crate) fn entered(&self) -> Result<Option<Entered>> {
        Ok(worktree::entered(&fold(&self.record.lines()?).conversation))
    }

    pub(crate) fn load(&self) -> Result<Loaded> {
        let folded = fold(&self.record.lines()?);
        let root = (worktree::entered(&folded.conversation))
            .map_or_else(|| self.started_in.clone(), |entered| entered.root);
        let place = {
            let mut place = self.place.lock().unwrap_or_else(PoisonError::into_inner);
            let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
            if place.root() != canonical {
                let moved = placed(
                    &self.places,
                    &self.id,
                    &root,
                    &self.started_in,
                    self.task.as_ref(),
                );
                *place = Arc::new(
                    moved
                        .sharing_hosts(self.hosts.clone())
                        .sharing_jobs(self.jobs.clone()),
                );
            }
            place.clone()
        };
        Ok(Loaded {
            id: self.id.clone(),
            folded,
            place,
            client_tools: self.client_tools.clone(),
        })
    }
}

#[async_trait]
impl SessionLoader<Loaded> for Store {
    async fn load(&self, _session_id: &str) -> Result<Loaded> {
        Store::load(self)
    }
}

#[async_trait]
impl EffectHandler<Loaded, Effect> for Store {
    async fn apply_effects(
        &self,
        session: &Loaded,
        effects: &mut [Effect],
        emit: &Emitter,
    ) -> Result<()> {
        self.record
            .append(entries(&session.folded.conversation, effects))?;
        // A replaced conversation is told once it is kept: the client shows
        // where it was compacted.
        for effect in effects.iter() {
            if let Effect::Conversation(ConversationEffect::ReplaceConversation(conversation)) =
                effect
            {
                emit.emit(AgentEvent::HistoryReplaced(conversation.clone()));
            }
        }
        Ok(())
    }
}

/// The entries `effects` are, in their order. The messages of a pass come
/// in the pieces they were streamed in; pieces of one message (one id) are
/// put together into one entry.
fn entries(conversation: &Conversation, effects: &[Effect]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut messages = Conversation::empty();
    for effect in effects {
        let entry = match effect {
            Effect::Conversation(ConversationEffect::AppendMessage(message)) => {
                messages.push(message.clone());
                continue;
            }
            Effect::Conversation(ConversationEffect::ReplaceConversation(replacement)) => {
                Entry::Replace {
                    conversation: replacement.messages().clone(),
                }
            }
            Effect::Conversation(ConversationEffect::SetMessageVisibility {
                message_id,
                user_visible,
                agent_visible,
            }) => Entry::MessageEdit {
                target_id: message_id.clone(),
                edit: MessageEdit::Visibility {
                    user_visible: *user_visible,
                    agent_visible: *agent_visible,
                },
            },
            Effect::Conversation(ConversationEffect::SetMessageOperationNote {
                message_id,
                operation,
                key,
                value,
            }) => Entry::MessageEdit {
                target_id: message_id.clone(),
                edit: MessageEdit::Note {
                    operation: operation.clone(),
                    key: key.clone(),
                    value: value.clone(),
                },
            },
            Effect::Conversation(ConversationEffect::PatchToolRequestMeta {
                tool_call_id,
                patch,
            }) => {
                let Some(target_id) = requesting(conversation, &messages, tool_call_id) else {
                    continue;
                };
                Entry::MessageEdit {
                    target_id,
                    edit: MessageEdit::ToolMeta {
                        tool_call_id: tool_call_id.clone(),
                        patch: patch.clone(),
                    },
                }
            }
            Effect::Usage(usage) => Entry::Usage {
                usage: usage.clone(),
            },
            Effect::Clear(cleared) => Entry::MessageEdit {
                target_id: cleared.message_id.clone(),
                edit: MessageEdit::Cleared {
                    placeholders: cleared.placeholders.clone(),
                },
            },
            Effect::State(state) => Entry::from(state.clone()),
        };
        flush(&mut messages, &mut entries);
        entries.push(entry);
    }
    flush(&mut messages, &mut entries);
    entries
}

fn flush(messages: &mut Conversation, entries: &mut Vec<Entry>) {
    let messages = std::mem::replace(messages, Conversation::empty());
    (entries)
        .extend((messages.messages().iter().cloned()).map(|message| Entry::Message { message }));
}

/// The id of the message holding the tool request `tool_call_id`, among
/// the recorded ones and those of this pass.
fn requesting(recorded: &Conversation, pass: &Conversation, tool_call_id: &str) -> Option<String> {
    (recorded.iter().chain(pass.iter()))
        .rev()
        .find(|message| {
            message.content.iter().any(|content| {
                matches!(content, MessageContent::ToolRequest(request) if request.id == tool_call_id)
            })
        })
        .and_then(|message| message.id.clone())
}

/// The sections a session's system prompt starts with: who the agent is,
/// and where it was started.
pub(crate) fn first_sections(cwd: &Path) -> Vec<Section> {
    [
        ("identity", "You are a coding agent.".to_string()),
        (
            "environment",
            format!(
                "Working directory: {}\nOperating system: {}",
                cwd.display(),
                std::env::consts::OS
            ),
        ),
    ]
    .into_iter()
    .map(|(name, text)| Section {
        name: name.to_string(),
        text: Some(text),
    })
    .collect()
}

/// Sends the system prompt the record holds, after recording the sections
/// the parts give where they are not what it holds: the sections the
/// session started with stay, and any other no part gives now is removed.
struct RecordedPrompt {
    record: Record,
}

#[async_trait]
impl InferenceRequestPreparer<Loaded> for RecordedPrompt {
    async fn prepare(
        &self,
        session: &Loaded,
        _conversation: &Conversation,
        input: InferenceInput,
    ) -> Result<PreparedInferenceRequest> {
        let changed = changes(&session.folded, &input.prompt_parts);
        let mut sections = session.folded.sections.clone();
        if !changed.is_empty() {
            self.record.append([Entry::Prompt {
                sections: changed.clone(),
            }])?;
            apply_sections(&mut sections, &changed);
        }
        let system_prompt = (sections.iter())
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok(PreparedInferenceRequest {
            system_prompt,
            tools: input.tools,
            additional_messages: Vec::new(),
        })
    }
}

/// How the sections `given` change those `folded` holds: each given one
/// that differs set, and each held one neither given nor one the session
/// started with removed.
fn changes(folded: &Folded, given: &[(String, String)]) -> Vec<Section> {
    let held = |name: &str| {
        (folded.sections.iter())
            .find(|(held, _)| held == name)
            .map(|(_, text)| text)
    };
    let set = (given.iter())
        .filter(|(name, text)| held(name) != Some(text))
        .map(|(name, text)| Section {
            name: name.clone(),
            text: Some(text.clone()),
        });
    let removed = (folded.sections.iter())
        .filter(|(name, _)| !folded.started_with.contains(name))
        .filter(|(name, _)| !given.iter().any(|(given, _)| given == name))
        .map(|(name, _)| Section {
            name: name.clone(),
            text: None,
        });
    set.chain(removed).collect()
}

/// What a turn is put together from: the model the session chose, asking
/// for the effort it chose, and what decides which parts the turn runs
/// with ([`steps`]).
pub(crate) struct Run {
    pub(crate) model: Model,
    /// The decision model, when there is one.
    pub(crate) decisions: Option<Arc<Decisions>>,
    /// The session's approval mode.
    pub(crate) mode: Mode,
    /// Whether the continuation check is on.
    pub(crate) continuation: bool,
    /// What runs the `task` and `task_stop` tools, when there is one.
    pub(crate) tasks: Option<Arc<dyn ToolProvider<Loaded>>>,
    /// Whether clearing and compaction run.
    pub(crate) context: horizon_config::RawContextConfig,
    /// What tells the person of a skill file that did not read.
    pub(crate) tell: Tell,
}

/// What tells the person of a skill file that did not read, once a session.
pub(crate) type Tell = Arc<dyn Fn(&skills::Unread) + Send + Sync>;

/// Runs the machine over `store` until it yields or `cancel` stops it; the
/// session as it was left.
pub(crate) async fn run(
    store: &Store,
    run: &Run,
    cancel: CancellationToken,
    emit: &Emitter,
) -> Result<Loaded> {
    let window = run.model.window.tokens().await;
    let steps = steps(store, run, window)?;
    StateMachine::new(steps, cancel)
        .run(store, &store.id, emit)
        .await
}

/// The steps a turn of `store` runs, for a window of `window` tokens: the
/// one place that puts the session's parts together.
///
/// Clearing before compaction, which then reads what is left. Compaction
/// before the exit on an error, as it recovers from a request too long for
/// the window. The approval before the tools, so no call it would ask about
/// runs unasked; the unclaimed calls answered before the model is asked
/// again; the continuation check before the model is asked, on a reply that
/// ended the turn.
fn steps<'a>(
    store: &'a Store,
    run: &'a Run,
    window: Option<usize>,
) -> Result<Vec<Step<'a, Loaded, Effect>>> {
    let model = &run.model;
    store.place().set_read_only(run.mode == Mode::ReadOnly);
    let place = store.place();
    let scan = skills::scan(place.prompting(), place.root());
    for unread in store.first_told(scan.unread) {
        eprintln!(
            "horizon-agent: skill {} left out: {}",
            unread.path.display(),
            unread.why
        );
        (run.tell)(&unread);
    }
    let mut steps: Vec<Step<'_, Loaded, Effect>> = Vec::new();
    if let Some(window) = window {
        let summarizer = Arc::new(ProviderModel::new(
            model.provider.clone(),
            model.config.clone(),
        ));
        if run.context.clearing {
            steps.push(Step::Operation(Arc::new(Clearing::new(window))));
        }
        if run.context.compaction {
            steps.push(Step::Operation(Arc::new(Compaction::new(
                summarizer, window,
            ))));
        }
    }
    let judge = (run.decisions.clone())
        .filter(|_| run.mode == Mode::Auto)
        .map(|decisions| Arc::new(Judge::new(decisions)));
    let tiers = Tiers::new(judge, store.record.clone());
    steps.extend([
        Step::Operation(Arc::new(ExitOnErrorOperation)),
        Step::Operation(Arc::new(ToolApprovalOperation::new(Arc::new(tiers)))),
    ]);
    let mut tools = ToolOperation::new().with_provider(Arc::new(BuiltIn));
    // A child starts no child of its own.
    if let Some(tasks) = run.tasks.clone().filter(|_| store.task.is_none()) {
        tools = tools.with_provider(tasks);
    }
    steps.push(Step::Operation(Arc::new(tools)));
    if let Some(client_tools) = &store.client_tools {
        let source: Arc<dyn ExtensionSource<Loaded, ExtensionConfig>> = client_tools.clone();
        steps.push(Step::Operation(Arc::new(ExtensionOperation::new(source))));
    }
    steps.push(Step::Operation(Arc::new(instructions::Repository::read(
        place.prompting(),
        place.root(),
        window,
    ))));
    if let Some(skills) = skills::Skills::new(&scan.skills, window) {
        steps.push(Step::Operation(Arc::new(skills)));
    }
    steps.push(Step::Operation(
        Arc::new(UnhandledToolCallsOperation::new()),
    ));
    // The instructions of the directories the calls reached, and the
    // reports of jobs and children that ended, once the calls are answered
    // and before the model is asked again.
    steps.push(Step::Operation(Arc::new(instructions::Nested::new(window))));
    steps.push(Step::Operation(Arc::new(JobReports)));
    if let Some(decisions) = run.decisions.clone().filter(|_| run.continuation) {
        steps.push(Step::Operation(Arc::new(Continuation::new(decisions))));
    }
    let inference = InferenceRunner::new(model.provider.clone(), model.config.clone())
        .with_request_preparer(Arc::new(RecordedPrompt {
            record: store.record.clone(),
        }));
    steps.push(Step::Inference(Arc::new(inference)));
    Ok(steps)
}

#[cfg(test)]
mod tests;
