//! A turn: oi-kit's state machine run over a session's record. The machine
//! loads the session from the record before each pass and the effects of a
//! pass are written to it, so the record is all the turn's state.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use async_trait::async_trait;
use oi_kit_agent::inference::{
    InferenceEffect, InferenceRequestPreparer, InferenceRunner, PreparedInferenceRequest,
};
use oi_kit_agent::machine::{EffectHandler, MachineSession, SessionLoader, StateMachine, Step};
use oi_kit_agent::operation::{
    ConversationEffect, Emitter, InferenceInput, MachineEffect, Operation,
};
use oi_kit_provider_types::conversation::Conversation;
use oi_kit_provider_types::conversation::message::{Message, MessageContent};
use oi_kit_provider_types::conversation::token_usage::ProviderUsage;
use tokio_util::sync::CancellationToken;

use oi_kit_agent::events::AgentEvent;

use crate::Services;
use crate::assembly::{self, Turn};
use crate::client_tools::ClientTools;
use crate::context::{CHARS_PER_TOKEN, Cleared, ObservedModel};
use crate::decision::Decisions;
use crate::parts::{Data, Show};
use crate::provider::Model;
use crate::record::{Entry, Folded, MessageEdit, Record, Section, State, apply_sections, fold};
use crate::tools::HasPlace;
use crate::tools::place::{Place, Places};
use crate::tools::worktree;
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
    data: Arc<Data>,
    client_tools: Option<Arc<ClientTools>>,
}

impl HasPlace for Loaded {
    fn place(&self) -> &Arc<Place> {
        &self.place
    }

    fn data(&self) -> &Arc<Data> {
        &self.data
    }

    fn client_tools(&self) -> Option<&Arc<ClientTools>> {
        self.client_tools.as_ref()
    }
}

impl ObservedModel for Loaded {
    fn observed_model(&self) -> Option<&str> {
        self.folded.observed_model()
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

/// The record a turn loads its session from and writes its effects to.
pub(crate) struct Store {
    pub(crate) id: String,
    pub(crate) record: Record,
    /// The directory the session was started in.
    started_in: PathBuf,
    /// Where the session's place is made from: the grants and the sandbox
    /// runtime as the configuration has them now.
    places: Mutex<Places>,
    /// Where the session works: where it was started, or the worktree its
    /// record says it entered last.
    place: Mutex<Arc<Place>>,
    /// The worktree the record named when the session was held, and what
    /// became of it: where the session works for it, and what the client
    /// is told. `None` when it entered none.
    worktree: Mutex<Option<(PathBuf, worktree::Resumed)>>,
    /// What the session's parts keep, across its places.
    pub(crate) data: Arc<Data>,
    /// The tools the session's client handed it, when it did.
    pub(crate) client_tools: Option<Arc<ClientTools>>,
}

impl Store {
    /// Session `id`'s store, of `record`, started in `started_in`, its
    /// parts keeping `data`.
    pub(crate) fn new(
        id: &str,
        record: Record,
        places: Places,
        started_in: &Path,
        data: Data,
        client_tools: Option<Arc<ClientTools>>,
    ) -> Self {
        let folded = record.lines().ok().map(|lines| fold(&lines));
        let entered = folded
            .as_ref()
            .and_then(|folded| worktree::entered(&folded.conversation));
        let worktree = entered.map(|entered| {
            let resumed = worktree::resume(&entered, started_in);
            if let Some(note) = worktree::note(&entered, &resumed) {
                data.insert(worktree::Pending::new(note));
            }
            (entered.worktree, resumed)
        });
        let root = match &worktree {
            Some((_, resumed)) => resumed.root().to_path_buf(),
            None => started_in.to_path_buf(),
        };
        let place = Arc::new(places.place(id, &root, started_in));
        Self {
            id: id.to_string(),
            record,
            started_in: started_in.to_path_buf(),
            places: Mutex::new(places),
            place: Mutex::new(place),
            worktree: Mutex::new(worktree),
            data: Arc::new(data),
            client_tools,
        }
    }

    /// What became of the worktree the session entered, when it was held;
    /// `None` when it entered none.
    pub(crate) fn resumed_worktree(&self) -> Option<worktree::Resumed> {
        (self.worktree.lock().unwrap_or_else(PoisonError::into_inner))
            .as_ref()
            .map(|(_, resumed)| resumed.clone())
    }

    /// Gives the session's place the grants and the sandbox runtime of
    /// `places`, keeping where it works, its temporary directory and the
    /// versions of the files it read.
    pub(crate) fn set_places(&self, places: Places) {
        let (grants, sandbox) = {
            let mut held = self.places.lock().unwrap_or_else(PoisonError::into_inner);
            *held = places;
            (held.grants_for(&self.started_in), held.sandbox())
        };
        let mut place = self.place.lock().unwrap_or_else(PoisonError::into_inner);
        *place = Arc::new(place.renewed(grants, sandbox));
    }

    /// Where the session works now.
    pub(crate) fn place(&self) -> Arc<Place> {
        self.place
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn load(&self) -> Result<Loaded> {
        let folded = fold(&self.record.lines()?);
        let root = self.working_root(Some(&folded));
        let place = {
            let mut place = self.place.lock().unwrap_or_else(PoisonError::into_inner);
            let canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
            if place.root() != canonical {
                let places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
                *place = Arc::new(places.place(&self.id, &root, &self.started_in));
            }
            place.clone()
        };
        Ok(Loaded {
            id: self.id.clone(),
            folded,
            place,
            data: self.data.clone(),
            client_tools: self.client_tools.clone(),
        })
    }

    /// Where the session of `folded` works: the worktree its record says it
    /// entered last, as it was resolved when the session was held when that
    /// is the worktree, else where it was started.
    fn working_root(&self, folded: Option<&Folded>) -> PathBuf {
        let Some(folded) = folded else {
            return self.started_in.clone();
        };
        let Some(entered) = worktree::entered(&folded.conversation) else {
            return self.started_in.clone();
        };
        let resolved = self.worktree.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((worktree, resumed)) = resolved.as_ref()
            && *worktree == entered.worktree
        {
            return resumed.root().to_path_buf();
        }
        entered.root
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

/// The `environment` section of a session working in `root`.
pub(crate) fn environment_section(root: &Path) -> String {
    format!(
        "Working directory: {}\nOperating system: {}",
        root.display(),
        std::env::consts::OS
    )
}

/// The sections a session's system prompt starts with: who the agent is,
/// and where it was started.
pub(crate) fn first_sections(cwd: &Path) -> Vec<Section> {
    [
        ("identity", "You are a coding agent.".to_string()),
        ("environment", environment_section(cwd)),
    ]
    .into_iter()
    .map(|(name, text)| Section {
        name: name.to_string(),
        text: Some(text),
    })
    .collect()
}

/// The `environment` section as the session's working root is now: when
/// `worktree_enter` moves the session, the next request says where its
/// commands run.
pub(crate) struct Environment;

#[async_trait]
impl<S, E> Operation<S, E> for Environment
where
    S: HasPlace + Send + Sync + 'static,
    E: Send + 'static,
{
    fn name(&self) -> &'static str {
        "environment"
    }

    async fn prompt_parts(
        &self,
        session: &S,
        _conversation: &Conversation,
    ) -> Result<Vec<(String, String)>> {
        Ok(vec![(
            "environment".to_string(),
            environment_section(session.place().root()),
        )])
    }
}

/// Sends the system prompt the record holds, after recording the sections
/// the parts give where they are not what it holds: the sections the
/// session started with stay, and any other no part gives now is removed.
pub(crate) struct RecordedPrompt {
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
/// with (`assembly::steps`).
pub(crate) struct Run {
    pub(crate) model: Model,
    /// The decision model, when there is one.
    pub(crate) decisions: Option<Arc<Decisions>>,
    /// What runs the `task` and `task_stop` tools, when there is one.
    pub(crate) tasks: Option<Arc<dyn ToolProvider<Loaded>>>,
    /// Whether clearing and compaction run.
    pub(crate) context: crate::config::Context,
    /// The search service and where a prompt reads files from.
    pub(crate) services: Services,
    /// What shows the session's client what the turn's parts show: a skill
    /// file that did not read, once a session.
    pub(crate) show: Show,
}

/// Runs the machine over `store` until it yields or `cancel` stops it; the
/// session as it was left.
pub(crate) async fn run(
    store: &Store,
    run: &Run,
    cancel: CancellationToken,
    emit: &Emitter,
) -> Result<Loaded> {
    let folded = fold(&store.record.lines()?);
    let turn = assembly::Turn { store, run, folded };
    let steps = assembly::steps(&turn);
    StateMachine::new(steps, cancel)
        .run(store, &store.id, emit)
        .await
}

/// The step that asks the model of `turn`, on the prompt its record keeps.
pub(crate) fn inference<'a>(turn: &Turn<'a>) -> assembly::TurnStep<'a> {
    let model = &turn.run.model;
    let inference = InferenceRunner::new(model.provider.clone(), model.config.clone())
        .with_request_preparer(Arc::new(RecordedPrompt {
            record: turn.store.record.clone(),
        }));
    Step::Inference(Arc::new(inference))
}

#[cfg(test)]
pub(crate) mod tests;
