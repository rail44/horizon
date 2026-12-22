//! A turn as the agent view draws it: its card, following it as it goes on
//! (its text, the images it sent, its receipts and their calls, what the
//! system said meanwhile), the line
//! that says what it does now with `Stop`, and how it ended and how long it
//! took. A plan the agent changed, and what an approval asks and what
//! answers it, are here too: they are drawn with the dots and the chips a
//! turn's card is.

use std::collections::HashSet;

use horizon_ui::Accessor;
use horizon_ui::{Callback, Component, El, el, stop_propagation};
use horizon_ui::{Setter, signal};

use horizon_components::{self as components, markdown};
use horizon_components::{Button, ButtonKind, ButtonSize, Chip, Notice as NoticeView, NoticeTone};

use horizon_session_model::agent_display::{
    Approval, ApprovalKind, Call, CallBody, CallStatus, DiffKind, Live, PlanMark, PlanView,
    PlanViewBody, Receipt, Turn, TurnPart, TurnState,
};
use horizon_session_model::agent_display::{Attachment, chrome, local};

use super::{Agent, Asked, built, notice_text, picture, styles, with_urls};

/// What the column has opened: the receipts whose calls are shown, by
/// receipt key, and the call bodies shown, by receipt key and call index.
#[derive(Clone, Copy)]
pub(super) struct Opened {
    receipts: Accessor<HashSet<usize>>,
    set_receipts: Setter<HashSet<usize>>,
    bodies: Accessor<HashSet<(usize, usize)>>,
    set_bodies: Setter<HashSet<(usize, usize)>>,
}

impl Opened {
    /// Nothing open.
    pub(super) fn new() -> Self {
        let (receipts, set_receipts) = signal(HashSet::new());
        let (bodies, set_bodies) = signal(HashSet::new());
        Self {
            receipts,
            set_receipts,
            bodies,
            set_bodies,
        }
    }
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

/// A part of a turn where it is in the turn: the place keeps its element
/// while what it holds changes.
#[derive(Clone, PartialEq)]
struct Part(usize, TurnPart);

impl horizon_ui::Keyed for Part {
    type Key = (usize, std::mem::Discriminant<TurnPart>);

    fn key(&self) -> Self::Key {
        (self.0, std::mem::discriminant(&self.1))
    }
}

/// Images in a row, each drawn small and opened over the workspace by a
/// press.
fn pictures(images: &[std::sync::Arc<str>]) -> El {
    el("div")
        .class(styles::ATTACHMENTS)
        .children(images.iter().map(picture))
}

/// What an image the agent's Markdown names is drawn as, by its target.
/// One held in the target itself is drawn small, and so is one in a file
/// under the session's directory; a file elsewhere is not read until it
/// is opened (ACP: no `file:` URI outside the session's roots is read
/// without the person's action), so it is a chip of its name. A press
/// opens each. None for what is no image here: one on the web, which is
/// not fetched, is drawn as a link is.
fn said_image(target: &str, state: Agent) -> Option<El> {
    if target.starts_with("data:") {
        let (kind, _) = target.split_once(';')?;
        let url = Attachment::image("", kind.strip_prefix("data:")?, || target.into()).image?;
        return Some(picture(&url).class(styles::INLINE));
    }
    let path = state.local(target).filter(|path| local::is_image(path))?;
    let under = (state.directory).with_untracked(|directory| {
        directory
            .as_deref()
            .is_some_and(|d| local::within(&path, d))
    });
    let shown = match under {
        true => el("span")
            .class(styles::THUMB)
            .child(el("img").attr("src", local::url(&path))),
        false => {
            let name = path.rsplit('/').next().unwrap_or(&path);
            (el("span").class(styles::ATTACHMENT)).child(el("span").text(name))
        }
    };
    Some(
        shown
            .class((styles::INLINE, styles::OPENED))
            .on("click", move |_| horizon_ui::guest::open_file(&path)),
    )
}

/// One whole turn, following it as it goes on: its text and its receipt
/// lines in order; while it runs, the line that says what it does now,
/// with `Stop`; once it has ended, how, and how long it took, at the right.
pub(super) fn turn_card(turn: Accessor<Turn>, state: Agent, opened: Opened) -> El {
    let parts = move || {
        turn.with(|turn| {
            (turn.parts.iter().cloned().enumerate())
                .map(|(index, part)| Part(index, part))
                .collect::<Vec<_>>()
        })
    };
    el("div")
        .class((styles::TURN, components::CARD))
        .children(Accessor::from(parts).map_keyed(move |part| {
            let part = move || part.with(|Part(_, part)| part.clone());
            match part() {
                TurnPart::Text(_) => el("div").class("text").children(built(
                    move || match part() {
                        TurnPart::Text(text) => Some(text),
                        _ => None,
                    },
                    move |text| {
                        markdown::render_with_bare_urls(
                            &text,
                            markdown::Headings::Scaled,
                            markdown::Links {
                                open: Callback::new(move |target: String| {
                                    match state.local(&target) {
                                        Some(path) => horizon_ui::guest::open_file(&path),
                                        None => horizon_ui::guest::open_url(&target),
                                    }
                                }),
                                target: Callback::new(move |target| {
                                    state.set_link_target.set(target);
                                }),
                                also: Callback::new(move |target: String| {
                                    state.local(&target).is_some()
                                }),
                                image: Callback::new(move |target: String| {
                                    said_image(&target, state)
                                }),
                            },
                        )
                    },
                )),
                TurnPart::Images(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Images(images) => Some(images),
                        _ => None,
                    },
                    |images| pictures(&images),
                )),
                TurnPart::Receipt(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Receipt(receipt) => Some(receipt),
                        _ => None,
                    },
                    move |receipt| receipt_block(receipt, opened),
                )),
                TurnPart::Surface(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Surface(call) => Some(call),
                        _ => None,
                    },
                    move |call| state.surface.run(call),
                )),
                TurnPart::Notice(_) => el("div").children(built(
                    move || match part() {
                        TurnPart::Notice(notice) => Some(notice),
                        _ => None,
                    },
                    |notice| notice_text(&notice),
                )),
            }
        }))
        .children(built(
            move || turn.with(|turn| turn.live.is_some().then_some(())),
            move |()| live_line(turn, state),
        ))
        .children(built(move || turn.with(turn_end), turn_end_line))
}

/// The line of a turn in progress: what it does now, and `Stop` at the
/// right. It is there from the turn's start to its end, in one place; only
/// what is in it changes.
fn live_line(turn: Accessor<Turn>, state: Agent) -> El {
    let live = move || turn.with(|turn| turn.live.clone());
    el("div")
        .class((styles::LINE, styles::LIVE))
        .child(Chip {
            tone: components::Tone::Accent.into(),
            text: (move || match live() {
                Some(Live::Approving(_)) => chrome::APPROVAL_NEEDED.to_string(),
                Some(Live::Unknown) => chrome::UNKNOWN.to_string(),
                Some(Live::Busy) => chrome::BUSY.to_string(),
                _ => chrome::RUNNING.to_string(),
            })
            .into(),
        })
        .child(
            el("div")
                .class(styles::NOW)
                .children(built(live, move |live| match live {
                    Live::Thinking => thinking(),
                    Live::Calling(title) => el("span").class(styles::TARGET).text(title),
                    Live::Approving(approval) => approval_answer(&approval, state),
                    Live::Working | Live::Unknown | Live::Busy => el("span"),
                })),
        )
        .child(stop_button(state))
}

/// How a turn that has ended ended, and how long it took: none for one in
/// progress, or one done with no time.
type Ended = (Option<TurnState>, Option<String>);

fn turn_end(turn: &Turn) -> Option<Ended> {
    let label = (!matches!(turn.state, TurnState::Done | TurnState::Running)).then_some(turn.state);
    let elapsed = (turn.elapsed.clone()).filter(|_| turn.state == TurnState::Done);
    (label.is_some() || elapsed.is_some()).then_some((label, elapsed))
}

fn turn_end_line((label, elapsed): Ended) -> El {
    let end = el("div").class(styles::END);
    let label = label.map(|state| match state {
        TurnState::Failed => (components::Tone::Danger, chrome::FAILED),
        TurnState::TokenLimit => (components::Tone::Warning, chrome::TOKEN_LIMIT),
        TurnState::RequestLimit => (components::Tone::Warning, chrome::REQUEST_LIMIT),
        TurnState::Refused => (components::Tone::Muted, chrome::REFUSED),
        _ => (components::Tone::Muted, chrome::STOPPED),
    });
    if let Some((tone, label)) = label {
        end.child(Chip {
            tone: tone.into(),
            text: label.into(),
        });
    }
    if let Some(elapsed) = elapsed {
        end.child(el("span").text(elapsed));
    }
    end
}

/// A plan: a line that says where it is, and, once a click has opened it,
/// its entries, each with a dot as a call's (done, under way, waiting), or
/// its Markdown.
pub(super) fn plan_block(
    plan: PlanView,
    plan_open: Accessor<bool>,
    set_plan_open: Setter<bool>,
) -> El {
    let line = el("div")
        .class(styles::PLAN_LINE)
        .on("click", move |_| {
            set_plan_open.update(|open| *open = !*open)
        })
        .child(el("span").class(styles::TARGET).text(&plan.summary));
    if let Some(left) = &plan.left {
        line.child(el("span").text(left));
    }
    let body = plan.body.clone();
    el("div")
        .class(styles::PLAN)
        .child(line)
        .when(move || plan_open.get(), move || plan_body(&body))
}

fn plan_body(body: &PlanViewBody) -> El {
    match body {
        PlanViewBody::Items(items) => {
            el("div")
                .class(styles::PLAN_ITEMS)
                .children((items.iter()).map(|(text, mark)| {
                    let (dot, done) = match mark {
                        PlanMark::Completed => (None, true),
                        PlanMark::Cancelled => (None, true),
                        PlanMark::InProgress => (Some(styles::RUNNING), false),
                        PlanMark::Pending => (Some(styles::UNFINISHED), false),
                    };
                    el("div")
                        .class(styles::CALL_ROW)
                        .child(
                            el("span")
                                .class(styles::DOT_CELL)
                                .child(el("span").class((styles::DOT, dot))),
                        )
                        .child(
                            el("span")
                                .class((styles::TARGET, done.then_some(styles::PLAN_DONE)))
                                .text(text),
                        )
                }))
        }
        PlanViewBody::Markdown(text) => {
            el("div")
                .class(styles::PLAN_ITEMS)
                .child(horizon_components::markdown::render(
                    text,
                    horizon_components::markdown::Headings::Scaled,
                    None,
                ))
        }
    }
}

/// A receipt's line and, once a click has opened it, its calls.
fn receipt_block(receipt: Receipt, opened: Opened) -> El {
    let key = receipt.key;
    let failed = (receipt.calls.iter())
        .filter(|call| call.status == CallStatus::Failed)
        .count();
    let line = el("div")
        .class(styles::RECEIPT_LINE)
        .on("click", move |_| {
            opened.set_receipts.update(|expanded| {
                if !expanded.remove(&key) {
                    expanded.insert(key);
                }
            });
        })
        .child(el("span").text(&receipt.summary));
    if failed > 0 {
        line.child(Chip {
            tone: components::Tone::Danger.into(),
            text: chrome::failed_calls(failed).into(),
        });
    }
    el("div").class(styles::RECEIPT).child(line).when(
        move || opened.receipts.get().contains(&key),
        move || {
            el("div").class(styles::CALLS).children(
                (receipt.calls.iter().enumerate())
                    .map(|(index, call)| call_row(key, index, call, opened)),
            )
        },
    )
}

fn call_row(receipt: usize, index: usize, call: &Call, opened: Opened) -> El {
    let row = el("div")
        .class((
            styles::CALL_ROW,
            (call.body.is_some() || !call.images.is_empty()).then_some(styles::OPENS),
        ))
        .child(el("span").class(styles::DOT_CELL).child(el("span").class((
            styles::DOT,
            match call.status {
                CallStatus::Done | CallStatus::Cancelled => None,
                CallStatus::Failed => Some(styles::FAILED),
                CallStatus::Running => Some(styles::RUNNING),
                CallStatus::Denied => Some(styles::DENIED),
                CallStatus::Paused | CallStatus::Unfinished => Some(styles::UNFINISHED),
            },
        ))))
        .child(el("span").class(styles::TARGET).text(&call.title));
    if call.status == CallStatus::Paused {
        row.child(Chip {
            tone: components::Tone::Muted.into(),
            text: chrome::PAUSED.into(),
        });
    }
    let block = el("div").class(styles::CALL).child(row);
    let (body, images) = (call.body.clone(), call.images.clone());
    if body.is_some() || !images.is_empty() {
        row.on("click", move |_| {
            opened.set_bodies.update(|open| {
                if !open.remove(&(receipt, index)) {
                    open.insert((receipt, index));
                }
            });
        });
        block.when(
            move || opened.bodies.get().contains(&(receipt, index)),
            move || {
                let produced = el("div");
                if let Some(body) = &body {
                    produced.child(call_body(body));
                }
                if !images.is_empty() {
                    produced.child(pictures(&images).class(styles::CALL_PICTURES));
                }
                produced
            },
        );
    }
    block
}

/// A pending approval, on one line: for a background task's line.
pub(super) fn approval_block(approval: &Approval, state: Agent) -> El {
    el("div")
        .class(styles::LINE)
        .child(Chip {
            tone: components::Tone::Accent.into(),
            text: chrome::APPROVAL_NEEDED.into(),
        })
        .child(approval_answer(approval, state))
}

/// What an approval asks, and what answers it: why it is asked, the
/// command it would run, in full, and where, and a button for each answer
/// the agent offers, by its name, the first that allows the primary one.
/// (Its keys, Enter and Esc, are said by the bar at the bottom: Enter with
/// nothing typed is still an approval, and a reason typed a denial.)
fn approval_answer(approval: &Approval, state: Agent) -> El {
    let answer = el("div")
        .class(styles::APPROVAL)
        .child(el("span").class(styles::REASON).text(&approval.reason));
    if let Some((command, cwd)) = &approval.command {
        answer.child(
            el("div")
                .class(styles::ASKED)
                .child(el("code").text(command))
                .child(
                    el("span")
                        .class(styles::WHERE)
                        .text(chrome::in_directory(cwd)),
                ),
        );
    }
    let primary = (approval.options.iter()).position(|option| option.kind == ApprovalKind::Allow);
    for (index, option) in approval.options.iter().enumerate() {
        let (id, chosen) = (approval.id.clone(), option.id.clone());
        answer.child(
            Button {
                label: option.name.clone().into(),
                kind: match Some(index) == primary {
                    true => ButtonKind::Primary,
                    false => ButtonKind::default(),
                },
                on_press: Some(Callback::new(move |()| {
                    stop_propagation();
                    state.ask(Asked::Choose(id.clone(), chosen.clone()));
                })),
                ..Default::default()
            }
            .class(match option.kind {
                ApprovalKind::Allow => "approve",
                ApprovalKind::Reject => "deny",
                ApprovalKind::Other => "answer",
            }),
        );
    }
    answer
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
                        .child(with_urls(el("span").class(styles::MONO), &line.text)),
                );
            }
            diff
        }
        CallBody::Output { lines, omitted } => {
            let output = el("div").class(styles::OUTPUT).children(
                lines
                    .iter()
                    .map(|line| with_urls(el("div").class(styles::MONO), line)),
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
        CallBody::Text(text) => with_urls(
            NoticeView {
                tone: NoticeTone::Muted,
                text: "".into(),
            }
            .class(styles::NOTICE),
            text,
        ),
    }
}
