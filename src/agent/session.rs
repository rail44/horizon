//! One agent session as a pane sees it: commands in, the session's model
//! folded from what the daemon sends, and someone to wake when it has
//! changed. A session outlives a pane of it: the model is kept for the
//! next pane to draw.

use crate::board::activity::BoardSessionActivity;
use horizon_shell_runtime::agent_model::SessionStatus;
use std::sync::{Arc, Mutex};
use std::task::Waker;

use crossbeam_channel::Sender;
use horizon_shell_runtime::agent_model::{
    AgentModel, ToolCallIdentity, actionable_pending_approval_identities_in,
    state_indicates_turn_in_flight,
};
use horizon_shell_runtime::agent_view::adapter::{Adapted, SettledUnits, adapt, unix_epoch_ms};
use horizon_shell_runtime::agent_view::title::derive_title_from_items;
use horizon_shell_runtime::{AgentCommand, AgentSessionHandle, AgentUpdate, AttachmentState};
use horizon_workspace::title::derive_session_title;

/// The model as folded so far, and how many updates went into it.
#[derive(Default)]
struct Folded {
    model: AgentModel,
    attachment: AttachmentState,
    revision: u64,
}

type Wake = Arc<Mutex<Option<Waker>>>;

/// The session's title from what it is about: the agent's, else its first
/// message as it was sent.
#[derive(Default)]
struct Title {
    derived: Option<String>,
    /// Whether `derived` has changed since it was last taken.
    fresh: bool,
}

fn wake(waker: &Wake) {
    if let Some(waker) = waker.lock().unwrap().as_ref() {
        waker.wake_by_ref();
    }
}

/// Gives the session its title: the agent's, once it has given one (it is
/// untrusted text, shaped as any title is), else its first message.
fn title_from(folded: &Folded, title: &Arc<Mutex<Title>>) {
    let given = (folded.model.title.as_deref()).and_then(derive_session_title);
    let derived = given.or_else(|| derive_title_from_items(&folded.model.frame.items));
    let mut held = title.lock().unwrap();
    if derived.is_some() && held.derived != derived {
        held.derived = derived;
        held.fresh = true;
    }
}

/// What the agent sent for the session as ACP JSON (`session/update`s and
/// `session/request_permission`s), for a client of it other than its pane
/// (an extension's, `horizon:ui/agent`). An attachment that starts over
/// sends its history again, and the log with it.
#[derive(Default)]
pub struct Messages {
    log: Mutex<Vec<String>>,
    /// The number of messages logged, moved at each.
    count: Option<tokio::sync::watch::Sender<usize>>,
}

impl Messages {
    fn new() -> Self {
        Self {
            log: Mutex::default(),
            count: Some(tokio::sync::watch::channel(0).0),
        }
    }

    fn push(&self, message: serde_json::Value) {
        let mut log = self.log.lock().unwrap();
        log.push(message.to_string());
        let count = log.len();
        drop(log);
        if let Some(sender) = &self.count {
            sender.send_replace(count);
        }
    }

    fn start_over(&self) {
        self.log.lock().unwrap().clear();
        if let Some(sender) = &self.count {
            sender.send_replace(0);
        }
    }

    /// The messages after the first `seen`, and how many there are now. A
    /// log that started over since is read from its start.
    pub fn since(&self, seen: usize) -> (Vec<String>, usize) {
        let log = self.log.lock().unwrap();
        let from = if seen > log.len() { 0 } else { seen };
        (log[from..].to_vec(), log.len())
    }

    /// Changes each time a message is logged.
    pub fn changes(&self) -> Option<tokio::sync::watch::Receiver<usize>> {
        self.count.as_ref().map(|sender| sender.subscribe())
    }
}

/// An update or a permission request as ACP JSON.
fn message_of(event: &horizon_shell_runtime::agent_model::AgentEvent) -> Option<serde_json::Value> {
    use horizon_shell_runtime::agent_model::AgentEvent;
    match event {
        AgentEvent::Update(update) => Some(serde_json::json!({
            "method": "session/update",
            "params": { "update": update },
        })),
        AgentEvent::PermissionRequested(_, request) => Some(serde_json::json!({
            "method": "session/request_permission",
            "params": request,
        })),
        AgentEvent::Ended | AgentEvent::PermissionResolved { .. } => None,
    }
}

pub struct AgentSession {
    commands: Sender<AgentCommand>,
    messages: Arc<Messages>,
    folded: Arc<Mutex<Folded>>,
    title: Arc<Mutex<Title>>,
    waker: Wake,
    /// The attachment to the agent runtime: letting go of it detaches the
    /// session, which goes on.
    attachment: AgentSessionHandle,
}

/// What the commands' availability is decided from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub pending_approval: bool,
    pub turn_in_flight: bool,
}

impl AgentSession {
    /// A session of `horizon-agent-acp`'s, through the runtime client.
    pub fn attached(mut handle: AgentSessionHandle) -> Self {
        let (folded, waker) = (Arc::<Mutex<Folded>>::default(), Wake::default());
        let (folding, woken) = (Arc::clone(&folded), Arc::clone(&waker));
        let title = Arc::<Mutex<Title>>::default();
        let titled = Arc::clone(&title);
        let messages = Arc::new(Messages::new());
        let logged = Arc::clone(&messages);
        let mut updates = handle.take_events();
        std::thread::spawn(move || {
            let changed = |change: &mut dyn FnMut(&mut Folded)| {
                let mut folded = folding.lock().unwrap();
                change(&mut folded);
                folded.revision += 1;
                title_from(&folded, &titled);
                drop(folded);
                wake(&woken);
            };
            while let Some(update) = updates.blocking_recv() {
                let mut update = Some(update);
                changed(&mut |folded| match update.take() {
                    Some(AgentUpdate::State(state)) => {
                        // Restoring opens the attachment's bootstrap: the
                        // fold starts over.
                        if state == AttachmentState::Restoring {
                            folded.model.restart();
                            logged.start_over();
                        }
                        folded.attachment = state;
                    }
                    Some(AgentUpdate::Event(event)) => {
                        if let Some(message) = message_of(&event) {
                            logged.push(message);
                        }
                        folded.model.apply(*event)
                    }
                    None => {}
                });
            }
            changed(&mut |folded| folded.attachment.stream_ended());
        });
        Self {
            commands: handle.sender(),
            messages,
            folded,
            title,
            waker,
            attachment: handle,
        }
    }

    /// The session's id: the agent's name for it, once it has named it.
    pub fn session_id(&self) -> horizon_workspace::SessionId {
        self.attachment.session_id()
    }

    /// What the agent sent for the session, as ACP JSON.
    pub fn messages(&self) -> Arc<Messages> {
        self.messages.clone()
    }

    /// Where commands to the session go, from any thread.
    pub fn commands(&self) -> Sender<AgentCommand> {
        self.commands.clone()
    }

    pub fn send(&self, command: AgentCommand) {
        let _ = self.commands.send(command);
    }

    /// What a pane draws of the session and the number of the update it is
    /// as of, if that is not `seen`. `settled` is the pane's own: the
    /// units of the turns that have ended, kept between calls.
    pub fn adapted_after(&self, seen: u64, settled: &mut SettledUnits) -> Option<(u64, Adapted)> {
        let folded = self.folded.lock().unwrap();
        if folded.revision == seen {
            return None;
        }
        let unreachable = folded.attachment.is_closed();
        let adapted = adapt(&folded.model, unreachable, unix_epoch_ms(), settled);
        Some((folded.revision, adapted))
    }

    /// How many items the session's frame holds: where what a prompt sent
    /// now brings begins.
    pub fn frame_len(&self) -> usize {
        self.folded.lock().unwrap().model.frame.items.len()
    }

    /// The answer of a turn that ended after the frame's first `since`
    /// items: the last agent message before that end, empty when it gave
    /// none. `None` until such a turn has ended.
    pub fn answer_after(&self, since: usize) -> Option<String> {
        use horizon_shell_runtime::agent_model::{AgentFrameItem, MessageRole};
        let folded = self.folded.lock().unwrap();
        let items = folded.model.frame.items.get(since..)?;
        let end =
            (items.iter()).position(|item| matches!(item, AgentFrameItem::TurnEnded { .. }))?;
        let answer = items[..end].iter().rev().find_map(|item| match item {
            AgentFrameItem::Message(message) if message.role == MessageRole::Assistant => {
                Some(message.text.clone())
            }
            _ => None,
        });
        Some(answer.unwrap_or_default())
    }

    /// The approvals the session waits on, oldest first.
    pub fn pending_approvals(&self) -> Vec<ToolCallIdentity> {
        let folded = self.folded.lock().unwrap();
        actionable_pending_approval_identities_in(&folded.model.frame.items)
    }

    /// What the session is doing, as a board row says it.
    pub fn activity(&self) -> BoardSessionActivity {
        let folded = self.folded.lock().unwrap();
        if folded.attachment.is_closed() {
            return BoardSessionActivity::Unavailable;
        }
        match folded.model.frame.status() {
            None => BoardSessionActivity::Loading,
            Some(SessionStatus::Starting) => BoardSessionActivity::Starting,
            Some(SessionStatus::Running) => BoardSessionActivity::Running,
            Some(SessionStatus::ToolRunning) => BoardSessionActivity::ToolRunning,
            Some(SessionStatus::WaitingForInput) => BoardSessionActivity::WaitingForInput,
            Some(SessionStatus::WaitingForApproval) => BoardSessionActivity::WaitingForApproval,
            Some(SessionStatus::Cancelled) => BoardSessionActivity::Cancelled,
            Some(SessionStatus::Completed) => BoardSessionActivity::Completed,
            Some(SessionStatus::Failed) => BoardSessionActivity::Failed,
            Some(SessionStatus::Paused) => BoardSessionActivity::Paused,
            Some(SessionStatus::Terminated) => BoardSessionActivity::Terminated,
        }
    }

    /// What the session does or asks, in a line (`AgentFrame::words`).
    pub fn words(&self) -> Option<String> {
        let folded = self.folded.lock().unwrap();
        match folded.attachment.is_closed() {
            true => None,
            false => folded.model.frame.words(),
        }
    }

    /// The session's reasoning effort, when its model takes one.
    pub fn effort(&self) -> Option<horizon_shell_runtime::agent_model::EffortSelection> {
        self.folded.lock().unwrap().model.effort.clone()
    }

    /// What the session can be switched to, as its `model` option offers it.
    pub fn models(&self) -> horizon_shell_runtime::agent_model::ModelChoices {
        self.folded.lock().unwrap().model.models.clone()
    }

    pub fn standing(&self) -> Standing {
        let folded = self.folded.lock().unwrap();
        let frame = &folded.model.frame;
        Standing {
            pending_approval: !actionable_pending_approval_identities_in(&frame.items).is_empty(),
            turn_in_flight: state_indicates_turn_in_flight(frame.state()),
        }
    }

    /// The session's title, if it has one it has not given yet.
    pub fn take_title(&self) -> Option<String> {
        let mut title = self.title.lock().unwrap();
        std::mem::take(&mut title.fresh)
            .then(|| title.derived.clone())
            .flatten()
    }

    /// Who to wake when the session has changed.
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.lock().unwrap() = Some(waker);
    }
}
