//! The agent's view (moved from the shell's `src/agent`): a scrolling column of the conversation's units above
//! a composer.
//!
//! What it draws is the display model
//! (`horizon_session_model::agent_display`) and its fixed labels. The column holds the
//! units near what is in view as elements of the document
//! ([`horizon_ui::windowed`]), or, asked to, all of them. Each place in
//! the conversation keeps its element, so the list knows how tall it is;
//! what is inside is built again when the unit there is another
//! allocation (the turn in progress is one on every update).

use std::collections::HashSet;
use std::rc::Rc;

use horizon_ui::Accessor;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::windowed::windowed;
use horizon_ui::{Callback, Component, El, el, prevent_default, stop_propagation};
use horizon_ui::{Setter, memo, signal};

use horizon_components::{
    self as components, Button, ButtonKind, ButtonSize, Chip, FLOATING, Field,
    Notice as NoticeView, NoticeTone, PickerList, PickerRow, Prompt, stepped,
};
use horizon_ui::keys::Key;
use keyboard_types::Key as Pressed;

use horizon_session_model::agent_display::{
    Approval, Call, CallBody, CallStatus, ComposerMode, DiffKind, Notice, Receipt, SlashCommand,
    Status, Stoppable, Task, Tone, Transcript, Turn, TurnPart, TurnState, Unit,
};
use horizon_session_model::agent_display::{chrome, slash};

const COMPOSER_MAX_ROWS: u32 = 8;

pub(crate) mod styles {
    horizon_ui::css_module! {"
    .agent { display: flex; flex-direction: column; height: 100%; min-width: 240px;
             outline: none; background: var(--background); color: var(--text);
             font-family: var(--font-family); font-size: var(--body-size);
             line-height: var(--body-line);
        .column { flex: 1; min-height: 0; overflow-y: scroll;
                  padding: var(--u24) var(--u16) var(--u32) var(--u16); }
        .unit { padding-bottom: var(--u8); }
        .user { margin-left: auto; width: fit-content; max-width: 80%;
                padding: var(--u8) var(--u16); border-radius: var(--radius);
                background: var(--band); white-space: pre-wrap; }
        .user.muted { color: var(--text-muted); }
        .turn { display: flex; flex-direction: column;
                gap: var(--u4); padding: var(--u8) var(--u16);
                border: var(--line) solid var(--border); border-radius: var(--radius); }
        .notice { padding: 0 var(--u16); }
        .task { padding: 0 var(--u16); font-size: var(--meta-size);
                line-height: var(--meta-line); color: var(--text-muted); }
        .footer { display: flex; flex-direction: column; gap: var(--u8); }
        .line { display: flex; align-items: center; gap: var(--u8); }
        .spacer { flex: 1; min-width: 0; }
        .receipt { display: flex; flex-direction: column; gap: var(--u4); }
        .receipt-line { display: flex; align-items: center; gap: var(--u8); cursor: pointer;
                        font-size: var(--meta-size); line-height: var(--meta-line);
                        color: var(--text-muted); }
        .calls { display: flex; flex-direction: column; gap: var(--u4);
                 margin-left: var(--u8); padding-left: var(--u16);
                 border-left: var(--line) solid var(--border); }
        .call { display: flex; flex-direction: column; gap: var(--u4); }
        .call-row { display: flex; align-items: center; gap: var(--u8);
                    font-size: var(--meta-size); line-height: var(--meta-line); }
        .call-row.opens { cursor: pointer; }
        .dot-cell { flex: none; width: var(--u16); display: flex; align-items: center;
                    justify-content: center; }
        .dot { width: var(--u8); height: var(--u8); border-radius: var(--u4);
               background: var(--text-muted); }
        .dot.failed { background: var(--danger); }
        .dot.running { background: var(--accent); }
        .dot.denied { background: var(--warning); }
        .target { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis;
                  white-space: nowrap; }
        .mono { font-size: var(--meta-size); line-height: var(--meta-line);
                min-height: var(--meta-line); white-space: pre; }
        .diff-line { display: flex; color: var(--text-muted); }
        .diff-line.added { background: var(--diff-added-surface);
                           color: var(--diff-added-text); }
        .diff-line.removed { background: var(--diff-removed-surface);
                             color: var(--diff-removed-text); }
        .mark { flex: none; width: var(--u16); }
        .output { overflow-x: scroll; color: var(--text-muted); }
        .more { font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
        .approval { display: flex; align-items: center; gap: var(--u8);
                    font-size: var(--meta-size); line-height: var(--meta-line); }
        .reason { flex: 1; min-width: 0; }
        .end { display: flex; justify-content: flex-end; align-items: baseline;
               gap: var(--u8); font-size: var(--meta-size); line-height: var(--meta-line);
               color: var(--text-muted); }
        .thinking { display: flex; font-size: var(--micro-size);
                    line-height: var(--micro-line); color: var(--text-muted); }
        .thinking .d { animation: thinking 1.2s linear infinite; }
        .thinking .d1 { animation-delay: -0.8s; }
        .thinking .d2 { animation-delay: -0.4s; }
        .composer { flex: none; position: relative; padding: 0 var(--u16) var(--u12) var(--u16); }
        .slash-commands { position: absolute; z-index: 60; left: var(--u16); right: var(--u16);
                          bottom: 100%; margin-bottom: var(--u4); display: flex;
                          flex-direction: column; max-height: calc(var(--u32) * 8); }
        .box { display: flex; flex-direction: column; gap: var(--u4);
               padding: var(--u8) var(--u16); border: var(--line) solid var(--border);
               border-radius: var(--radius); }
        .field { padding: 6px var(--u12); }
        .hints { display: flex; align-items: center; gap: var(--u4);
                 font-size: var(--micro-size); line-height: var(--micro-line);
                 color: var(--text-muted); }
        .model { cursor: pointer; }
    }
    @keyframes thinking { from { opacity: 1; } to { opacity: 0.25; } }
"}
}

/// What the view asks of whatever holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    Send(String),
    Approve(String),
    Deny(String),
    Stop,
    /// Stop background work of the session.
    StopBackground(Stoppable),
    SwitchModel,
}

/// The view's state: what it reads of the session it is given, and what
/// is its own (which receipts and call bodies are open, what is typed).
#[derive(Clone, Copy)]
struct Agent {
    units: Accessor<Vec<Rc<Unit>>>,
    status: Accessor<Status>,
    model: Accessor<String>,
    tasks: Accessor<Vec<Task>>,
    composer: Accessor<ComposerMode>,
    /// Receipts opened by a click, by their key.
    expanded: Accessor<HashSet<usize>>,
    set_expanded: Setter<HashSet<usize>>,
    /// Call bodies opened by a click, by receipt key and call index.
    open_bodies: Accessor<HashSet<(usize, usize)>>,
    set_open_bodies: Setter<HashSet<(usize, usize)>>,
    /// What the composer holds.
    typed: Accessor<String>,
    set_typed: Setter<String>,
    /// The agent's commands whose names hold the one being typed after a
    /// leading `/`, until Escape puts them away (`docs/agent-pane-design.md`).
    offered: Accessor<Vec<SlashCommand>>,
    /// Which of them the keys are on.
    chosen: Accessor<usize>,
    set_chosen: Setter<usize>,
    /// Escape put the commands away; typing brings them back.
    set_dismissed: Setter<bool>,
    ask: Callback<Asked>,
    /// The column, and the composer's field: what takes the focus when the
    /// view is given it.
    column: El,
    field: El,
}

impl Agent {
    fn ask(&self, asked: Asked) {
        self.ask.run(asked);
    }

    /// Enter in the composer: send what it holds, or, waiting on an
    /// approval with nothing typed, approve.
    fn submit(&self) {
        let text = self.typed.get_untracked().trim().to_string();
        if text.is_empty() {
            if let ComposerMode::Approval { id } = self.composer.get_untracked() {
                self.ask(Asked::Approve(id));
            }
            return;
        }
        self.set_typed.set(String::new());
        self.ask(Asked::Send(text));
    }

    /// Whether Enter and Escape answer an approval: one is waited on, and
    /// nothing is typed. (Followed where it is read.)
    fn answering(&self) -> bool {
        matches!(self.composer.get(), ComposerMode::Approval { .. })
            && self.typed.with(|typed| typed.trim().is_empty())
    }

    /// Whether commands are offered over the composer. (Followed where it
    /// is read.)
    fn offering(&self) -> bool {
        self.offered.with(|offered| !offered.is_empty())
    }

    /// Moves the choice among the commands offered.
    fn step(&self, by: isize) {
        let count = self.offered.with_untracked(Vec::len);
        let at = self.chosen.get_untracked().min(count.saturating_sub(1));
        self.set_chosen.set(stepped(at, count, by));
    }

    /// Puts the command offered at `index` in the composer, for what it
    /// takes to be typed after it. (The list may have grown shorter since
    /// the choice was made: the last is taken then.)
    fn complete(&self, index: usize) {
        let picked = self.offered.with_untracked(|offered| {
            let last = offered.len().checked_sub(1)?;
            offered.get(index.min(last)).cloned()
        });
        if let Some(command) = picked {
            self.set_typed.set(slash::completed(&command));
            self.field.focus();
        }
    }

    /// Denies the pending approval when nothing is typed; whether it did.
    fn deny_pending(&self) -> bool {
        let ComposerMode::Approval { id } = self.composer.get_untracked() else {
            return false;
        };
        if !self.typed.get_untracked().trim().is_empty() {
            return false;
        }
        self.ask(Asked::Deny(id));
        true
    }
}

/// The session as the view is given it: it follows it. (Of this thread:
/// the units are shared, not sent.)
pub type Shown = Accessor<Option<Transcript>>;

/// The view of an agent session.
pub struct AgentView {
    /// The session as it is now: the view follows it.
    pub shown: Shown,
    /// Hears what the owner asks for.
    pub ask: Callback<Asked>,
}

impl Component for AgentView {
    fn view(self) -> El {
        build(self.shown, self.ask)
    }
}

/// Builds the view, empty until `shown` is. Only the units near what is
/// in view are elements.
/// A task's line, told apart by what it says and the approval it carries:
/// a line whose approval comes or goes is built again.
#[derive(Clone, PartialEq)]
struct TaskLine(Task);

impl horizon_ui::Keyed for TaskLine {
    type Key = (String, Option<String>, Option<Stoppable>);

    fn key(&self) -> Self::Key {
        let approval = self.0.approval.as_ref().map(|approval| approval.id.clone());
        (chrome::task_line(&self.0), approval, self.0.stop.clone())
    }
}

/// A unit where it is in the conversation, told apart by its place: the
/// place keeps its element, and with it the height the list read off it,
/// while the unit there changes. (A turn in progress is a new allocation
/// on every update: told apart by that, it would be an element of unknown
/// height each time, which the list guesses at.)
#[derive(Clone)]
struct Placed {
    index: usize,
    unit: Rc<Unit>,
}

impl horizon_ui::Keyed for Placed {
    type Key = usize;

    fn key(&self) -> Self::Key {
        self.index
    }
}

/// (A unit kept from the last update is the allocation it was.)
impl PartialEq for Placed {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && Rc::ptr_eq(&self.unit, &other.unit)
    }
}

/// The unit at a place, told apart by its allocation: one that changed is
/// another, built again.
#[derive(Clone)]
struct Allocated(Rc<Unit>);

impl horizon_ui::Keyed for Allocated {
    type Key = usize;

    fn key(&self) -> Self::Key {
        Rc::as_ptr(&self.0) as usize
    }
}

impl PartialEq for Allocated {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

fn build(shown: Shown, ask: Callback<Asked>) -> El {
    // What the view reads of the session: each tells its readers only of
    // a change of its own.
    let (expanded, set_expanded) = signal(HashSet::new());
    let (open_bodies, set_open_bodies) = signal(HashSet::new());
    let (typed, set_typed) = signal(String::new());
    let (chosen, set_chosen) = signal(0usize);
    let (dismissed, set_dismissed) = signal(false);
    let commands = memo(move |_| {
        shown
            .with(|shown| (shown.as_ref()).map(|shown| shown.commands.clone()))
            .unwrap_or_default()
    });
    let state = Agent {
        units: (move || {
            shown.with(|shown| {
                shown
                    .as_ref()
                    .map(|shown| shown.units.clone())
                    .unwrap_or_default()
            })
        })
        .into(),
        status: memo(move |_| {
            shown.with(|shown| shown.as_ref().map_or(Status::Idle, |shown| shown.status))
        }),
        model: memo(move |_| {
            shown
                .with(|shown| (shown.as_ref()).map(|shown| shown.model.clone()))
                .unwrap_or_default()
        }),
        tasks: memo(move |_| {
            shown
                .with(|shown| (shown.as_ref()).map(|shown| shown.tasks.clone()))
                .unwrap_or_default()
        }),
        composer: memo(move |_| {
            shown.with(|shown| {
                (shown.as_ref()).map_or(ComposerMode::Idle, |shown| shown.composer.clone())
            })
        }),
        expanded,
        set_expanded,
        open_bodies,
        set_open_bodies,
        typed,
        set_typed,
        offered: memo(move |_| match dismissed.get() {
            true => Vec::new(),
            false => typed.with(|typed| match slash::typed_name(typed) {
                Some(name) => commands.with(|commands| slash::matching(commands, name)),
                None => Vec::new(),
            }),
        }),
        chosen,
        set_chosen,
        set_dismissed,
        ask,
        column: el("div").class(styles::COLUMN),
        field: el("textarea"),
    };

    let units = move || {
        (state.units.get().into_iter().enumerate())
            .map(|(index, unit)| Placed { index, unit })
            .collect::<Vec<_>>()
    };
    let unit = move |placed: Accessor<Placed>| {
        let allocated = move || vec![Allocated(placed.with(|placed| placed.unit.clone()))];
        el("div")
            .class(styles::UNIT)
            .children(Accessor::from(allocated).map_keyed(move |unit| {
                let Allocated(unit) = unit.get_untracked();
                match unit.as_ref() {
                    Unit::User(message) => el("div").class(styles::USER).text(&message.text),
                    Unit::Notice(notice) => notice_line(notice),
                    Unit::Turn(turn) => turn_card(turn, state),
                }
            }))
    };
    windowed(state.column, units, unit, true, None);
    state.column.child(
        el("div")
            .class(styles::FOOTER)
            // How the session ended, built again as that changes.
            .children(
                Accessor::from(move || {
                    (session_end(state.status.get()).into_iter())
                        .map(|notice| notice.text.to_string())
                        .collect::<Vec<_>>()
                })
                .map_keyed(move |_| {
                    match session_end(state.status.get_untracked()) {
                        Some(notice) => notice_line(&notice),
                        None => el("div"),
                    }
                }),
            )
            .children(
                Accessor::from(move || state.tasks.get().into_iter().map(TaskLine).collect())
                    .map_keyed(move |line| {
                        let TaskLine(task) = &line.get();
                        let text = el("div").text(chrome::task_line(task));
                        // Background work that can be stopped, with what
                        // stops it beside it.
                        let first = match &task.stop {
                            Some(stoppable) => el("div")
                                .class(styles::LINE)
                                .child(text)
                                .child(stop_background(stoppable.clone(), state)),
                            None => text,
                        };
                        let line = el("div").class(styles::TASK).child(first);
                        // A child's approval, shown here and answered to the
                        // child (`docs/agent-subagent-design.md` decision 4).
                        if let Some(approval) = &task.approval {
                            line.child(approval_block(approval, state));
                        }
                        line
                    }),
            ),
    );

    // The view itself takes the focus, so that a press on the conversation
    // leaves the field and Ctrl+C copies what is selected there. A
    // character key or Enter goes back into the field, and Escape in it
    // comes out again.
    let root = el("div").attr("tabindex", "0");
    // The field is as tall as its lines, up to a bound; the lines are the
    // editor's own, so a wrapped line counts.
    let lines = state.field.lines();
    state
        .field
        .attr("rows", "1")
        .attr("style", move || {
            let rows = lines.get().unwrap_or(1).clamp(1, COMPOSER_MAX_ROWS);
            format!("height: calc(var(--body-line) * {rows})")
        })
        // Waiting on an approval with nothing typed, Enter approves it and
        // Escape denies it; otherwise Enter sends what is typed and Escape
        // leaves the field for the view. The bar says which. While the
        // agent's commands are offered, the keys are theirs: the arrows
        // choose one, Enter or Tab puts it in the field, and Escape puts
        // them away.
        .keys(move || {
            if state.offering() {
                let complete = move || state.complete(state.chosen.get_untracked());
                return vec![
                    Key::group("↑/↓", "choose")
                        .bind("down", move || state.step(1))
                        .bind("up", move || state.step(-1)),
                    Key::group("enter/tab", "complete")
                        .bind("enter", complete)
                        .bind("tab", complete),
                    Key::new("esc", "close", move || state.set_dismissed.set(true)),
                ];
            }
            let answering = state.answering();
            vec![
                // (Shift+Enter is a line.)
                Key::new(
                    "enter",
                    if answering { "approve" } else { "send" },
                    move || state.submit(),
                ),
                Key::new("esc", if answering { "deny" } else { "leave" }, move || {
                    if !state.deny_pending() {
                        root.focus();
                    }
                }),
            ]
        });

    let composer = el("div").class(styles::COMPOSER).child(
        el("div")
            .class(styles::BOX)
            .child(el("div").class(styles::FIELD).child(Field {
                input: state.field,
                prompt: Some(Prompt {
                    text: Accessor::from(move || placeholder(state.status.get()).to_string()),
                    shown: Accessor::from(move || state.typed.get().is_empty()),
                }),
                value: Some(state.typed),
                on_input: Some(Callback::new(move |typed| {
                    state.set_typed.set(typed);
                    state.set_dismissed.set(false);
                    state.set_chosen.set(0);
                })),
            }))
            .child(
                el("div")
                    .class(styles::HINTS)
                    .child(
                        el("span")
                            .class(("chip", styles::MODEL))
                            .text(move || state.model.get())
                            .on("click", move |_| state.ask(Asked::SwitchModel)),
                    )
                    .child(el("span").class(styles::SPACER))
                    .child(el("span").class("chip").text("Enter"))
                    .child(el("span").text(chrome::SEND_HINT)),
            ),
    );
    let composer = composer.when(move || state.offering(), move || commands_offered(state));

    root.class(styles::AGENT)
        // (Escape denies an approval waited on with nothing typed, and is
        // said while it does.)
        .keys(move || {
            let deny = Key::when("esc", "deny", move || state.deny_pending());
            vec![
                Key::new("enter", "write", move || _ = state.field.focus()),
                match state.answering() {
                    true => deny,
                    false => deny.hidden(),
                },
            ]
        })
        // Any character key moves into the field, for the typing that
        // follows.
        .on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            let chord = key.modifiers.ctrl() || key.modifiers.alt() || key.modifiers.meta();
            if event.target == root.0
                && !key.is_composing
                && !chord
                && matches!(key.key, Pressed::Character(_))
            {
                prevent_default();
                state.field.focus();
            }
        })
        .child(state.column)
        .child(composer)
}

/// The agent's commands offered over the composer, floating above it.
fn commands_offered(state: Agent) -> El {
    let rows = Accessor::from(move || {
        state.offered.with(|offered| {
            (offered.iter())
                .map(|command| PickerRow {
                    value: (),
                    name: format!("/{}", command.name),
                    about: command.description.clone(),
                    danger: false,
                    disabled: false,
                })
                .collect::<Vec<_>>()
        })
    });
    el("div")
        .class((FLOATING, styles::SLASH_COMMANDS))
        // A press here would take the focus from the field.
        .on("mousedown", |_| prevent_default())
        .child(PickerList {
            rows,
            chosen: state.chosen,
            on_pick: Callback::new(move |index| state.complete(index)),
            nothing: None,
        })
}

fn placeholder(status: Status) -> &'static str {
    match status {
        Status::Terminated => chrome::PLACEHOLDER_ENDED,
        Status::Unreachable => chrome::PLACEHOLDER_UNREACHABLE,
        _ => chrome::PLACEHOLDER,
    }
}

/// The notice a session that can no longer run ends its column with.
fn session_end(status: Status) -> Option<Notice> {
    let (tone, text) = match status {
        Status::Terminated => (Tone::Muted, chrome::SESSION_ENDED),
        Status::Unreachable => (Tone::Danger, chrome::RUNTIME_UNREACHABLE),
        _ => return None,
    };
    Some(Notice {
        tone,
        text: text.to_string(),
    })
}

fn notice_line(notice: &Notice) -> El {
    let tone = match notice.tone {
        Tone::Muted => NoticeTone::Muted,
        Tone::Warning => NoticeTone::Warning,
        Tone::Danger => NoticeTone::Danger,
    };
    NoticeView {
        tone,
        text: notice.text.as_str().into(),
    }
    .class(styles::NOTICE)
}

/// The running session's state, following it.
fn session_state_chip(state: Agent) -> El {
    Chip {
        tone: components::Tone::Accent.into(),
        text: (move || match state.status.get() {
            Status::WaitingForApproval => chrome::WAITING_FOR_APPROVAL.to_string(),
            _ => chrome::RUNNING.to_string(),
        })
        .into(),
    }
    .view()
}

fn stop_button(state: Agent) -> El {
    Button {
        label: chrome::STOP.into(),
        size: ButtonSize::Small,
        on_press: Some(Callback::new(move |()| {
            stop_propagation();
            state.ask(Asked::Stop);
        })),
        ..Default::default()
    }
    .view()
}

fn thinking() -> El {
    // (The first dot has no delay of its own.)
    el("div")
        .class(styles::THINKING)
        .text(chrome::THINKING)
        .children(
            [None, Some(styles::D1), Some(styles::D2)]
                .map(|dot| el("span").class((styles::D, dot)).text("・")),
        )
}

/// One whole turn: its text and its receipt lines in order, its thinking
/// state last. While it runs, the session's state opens its running
/// receipt line and `Stop` ends it (or, with no running receipt, the
/// thinking line); a finished turn ends with its elapsed time at the right.
fn turn_card(turn: &Turn, state: Agent) -> El {
    let running = turn.state == TurnState::Running;
    let carried = move || running && state.status.get().running();
    let carrier = running_receipt(turn).map(|receipt| receipt.key);
    let card = el("div").class(styles::TURN);
    for part in &turn.parts {
        match part {
            TurnPart::Text(text) => {
                let body = horizon_components::markdown::render(
                    text,
                    horizon_components::markdown::Headings::Scaled,
                    None,
                );
                card.child(el("div").class("text").child(body));
            }
            TurnPart::Receipt(receipt) => {
                let carries = running && carrier == Some(receipt.key);
                card.child(receipt_block(Rc::new(receipt.clone()), carries, state));
            }
            TurnPart::Thinking => {}
        }
    }
    let thinks = turn.parts.contains(&TurnPart::Thinking);
    if running && carrier.is_none() {
        let line = el("div")
            .class(styles::LINE)
            .when(carried, move || session_state_chip(state));
        if thinks {
            line.child(thinking());
        }
        line.child(el("span").class(styles::SPACER))
            .when(carried, move || stop_button(state));
        card.child(line);
    } else if thinks {
        // The state and `Stop` are on the running receipt's line: the
        // thinking is a line of its own.
        card.child(thinking());
    }
    if !running {
        let label = match turn.state {
            TurnState::Stopped => Some((components::Tone::Muted, chrome::STOPPED)),
            TurnState::Failed => Some((components::Tone::Danger, chrome::FAILED)),
            TurnState::Done | TurnState::Running => None,
        };
        let elapsed = turn
            .elapsed
            .as_ref()
            .filter(|_| turn.state == TurnState::Done);
        if label.is_some() || elapsed.is_some() {
            let end = el("div").class(styles::END);
            if let Some((tone, label)) = label {
                end.child(Chip {
                    tone: tone.into(),
                    text: label.into(),
                });
            }
            if let Some(elapsed) = elapsed {
                end.child(el("span").text(elapsed));
            }
            card.child(end);
        }
    }
    card
}

/// The last receipt of `turn`, when a call in it is in flight.
fn running_receipt(turn: &Turn) -> Option<&Receipt> {
    (turn.parts.iter().rev())
        .find_map(|part| match part {
            TurnPart::Receipt(receipt) => Some(receipt),
            _ => None,
        })
        .filter(|receipt| receipt.running)
}

/// What a receipt's line reads: while a call in it is in flight, the last
/// such call that is not waiting on an approval; while the only thing left
/// is a call waiting on an approval, that call's name; otherwise its
/// summary.
fn receipt_line_text(receipt: &Receipt) -> String {
    if !receipt.running {
        return receipt.summary.clone();
    }
    let in_flight = (receipt.calls.iter().rev())
        .find(|call| call.status == CallStatus::Running && call.approval.is_none())
        .map(|call| call.title.clone());
    let awaiting = || {
        (receipt.calls.iter().rev())
            .find(|call| call.approval.is_some())
            .map(|call| call.title.clone())
    };
    in_flight
        .or_else(awaiting)
        .unwrap_or_else(|| receipt.summary.clone())
}

/// A receipt's line and, once a click has opened it, its calls. The
/// session's state and `Stop` sit on the line when it `carries` them.
fn receipt_block(receipt: Rc<Receipt>, carries: bool, state: Agent) -> El {
    let key = receipt.key;
    let expanded = move || state.expanded.get().contains(&key);
    let carried = move || carries && state.status.get().running();
    let failed = (receipt.calls.iter())
        .filter(|call| call.status == CallStatus::Failed)
        .count();
    let line = el("div")
        .class(styles::RECEIPT_LINE)
        .on("click", move |_| {
            state.set_expanded.update(|expanded| {
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
            });
        })
        .when(carried, move || session_state_chip(state))
        .child(el("span").text(receipt_line_text(&receipt)));
    if failed > 0 {
        line.child(Chip {
            tone: components::Tone::Danger.into(),
            text: chrome::failed_calls(failed).into(),
        });
    }
    line.when(carried, || el("span").class(styles::SPACER))
        .when(carried, move || stop_button(state));

    let block = el("div").class(styles::RECEIPT).child(line);
    // A pending approval sits under the line while that is collapsed, and
    // under its call once it is open.
    let approvals: Vec<(usize, Approval)> = (receipt.calls.iter().enumerate())
        .filter_map(|(index, call)| Some((index, call.approval.clone()?)))
        .collect();
    if !approvals.is_empty() {
        let count = approvals.len();
        let shown = move || match expanded() {
            true => Vec::new(),
            false => (0..count).collect::<Vec<_>>(),
        };
        block.children(
            Accessor::from(shown)
                .map_keyed(move |index| approval_block(&approvals[index.get()].1, state)),
        );
    }
    block.when(expanded, move || {
        el("div").class(styles::CALLS).children(
            (receipt.calls.iter().enumerate())
                .map(|(index, call)| call_row(key, index, call, state)),
        )
    })
}

fn call_row(receipt: usize, index: usize, call: &Call, state: Agent) -> El {
    let row = el("div")
        .class((
            styles::CALL_ROW,
            call.body.is_some().then_some(styles::OPENS),
        ))
        .child(el("span").class(styles::DOT_CELL).child(el("span").class((
            styles::DOT,
            match call.status {
                CallStatus::Done | CallStatus::Cancelled => None,
                CallStatus::Failed => Some(styles::FAILED),
                CallStatus::Running => Some(styles::RUNNING),
                CallStatus::Denied => Some(styles::DENIED),
            },
        ))))
        .child(el("span").class(styles::TARGET).text(&call.title));
    let block = el("div").class(styles::CALL).child(row);
    if let Some(body) = call.body.clone() {
        row.on("click", move |_| {
            state.set_open_bodies.update(|open| {
                if !open.remove(&(receipt, index)) {
                    open.insert((receipt, index));
                }
            });
        });
        block.when(
            move || state.open_bodies.get().contains(&(receipt, index)),
            move || call_body(&body),
        );
    }
    if let Some(approval) = &call.approval {
        block.child(approval_block(approval, state));
    }
    block
}

/// What stops background work from its line.
fn stop_background(stoppable: Stoppable, state: Agent) -> El {
    let class = match &stoppable {
        Stoppable::Terminal(_) => "stop-terminal",
        Stoppable::Subagent(_) => "stop-task",
    };
    Button {
        label: chrome::STOP.into(),
        on_press: Some(Callback::new(move |()| {
            stop_propagation();
            state.ask(Asked::StopBackground(stoppable.clone()));
        })),
        ..Default::default()
    }
    .class(class)
}

/// A pending approval, on one line.
fn approval_block(approval: &Approval, state: Agent) -> El {
    let (approve, deny) = (approval.id.clone(), approval.id.clone());
    el("div")
        .class(styles::APPROVAL)
        .child(Chip {
            tone: components::Tone::Accent.into(),
            text: chrome::APPROVAL_NEEDED.into(),
        })
        .child(el("span").class(styles::REASON).text(&approval.reason))
        // (Its keys, Enter and Esc, are said by the bar at the bottom.)
        .child(
            Button {
                label: chrome::APPROVE.into(),
                kind: ButtonKind::Primary,
                on_press: Some(Callback::new(move |()| {
                    stop_propagation();
                    state.ask(Asked::Approve(approve.clone()));
                })),
                ..Default::default()
            }
            .class("approve"),
        )
        .child(
            Button {
                label: chrome::DENY.into(),
                on_press: Some(Callback::new(move |()| {
                    stop_propagation();
                    state.ask(Asked::Deny(deny.clone()));
                })),
                ..Default::default()
            }
            .class("deny"),
        )
}

fn call_body(body: &CallBody) -> El {
    match body {
        CallBody::Diff(lines) => {
            let diff = el("div").class("diff");
            for line in lines {
                let (kind, mark) = match line.kind {
                    DiffKind::Added => (Some(styles::ADDED), "+"),
                    DiffKind::Removed => (Some(styles::REMOVED), "−"),
                    DiffKind::Context => (None, ""),
                };
                diff.child(
                    el("div")
                        .class((styles::DIFF_LINE, kind))
                        .child(el("span").class((styles::MONO, styles::MARK)).text(mark))
                        .child(el("span").class(styles::MONO).text(&line.text)),
                );
            }
            diff
        }
        CallBody::Output { lines, omitted } => {
            let output = el("div").class(styles::OUTPUT).children(
                lines
                    .iter()
                    .map(|line| el("div").class(styles::MONO).text(line)),
            );
            let block = el("div").child(output);
            if *omitted > 0 {
                block.child(
                    el("div")
                        .class(styles::MORE)
                        .text(chrome::more_lines(*omitted)),
                );
            }
            block
        }
        CallBody::Text(text) => NoticeView {
            tone: NoticeTone::Muted,
            text: text.as_str().into(),
        }
        .class(styles::NOTICE),
    }
}
