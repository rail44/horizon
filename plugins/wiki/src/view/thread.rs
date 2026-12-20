//! A comment thread as the wiki view draws it: its card, closed or open,
//! the field for a comment, and the dialog a thread is read in.

use horizon_ui::{Accessor, Callback, Component, El, el};

use horizon_components::{Button, ButtonSize, Chip, Dialog, Tone, age_sentence, epoch_ms};
use horizon_ui::keys::Key;
use horizon_wiki::anchor::Anchor;
use horizon_wiki::annotation::{AgentType, Annotation};
use horizon_wiki::view_model::PlacedThread;

use super::state::{State, Target};
use super::{COMMENT_ON, one_line, styles};

const CHANGED_SINCE: &str = "changed since";
const TO_SEND: &str = "to send, Esc to cancel";
const REPLYING: &str = "Replying";
const CLOSE: &str = "Close";

/// The field for a comment, with what was typed so far in it.
pub(super) fn composer(state: State) -> El {
    let field = el("textarea").attr("rows", "2");
    // The field's keys are its own; Shift+Enter is a line.
    field
        .keys_alone(vec![
            Key::new("enter", "send", move || state.send()),
            Key::when("esc", "cancel", move || {
                state.cancel();
                false
            }),
        ])
        .focus();
    el("div")
        .class(styles::COMPOSER)
        .child(
            el("div")
                .class(styles::FIELD)
                .child(horizon_components::Field {
                    input: field,
                    prompt: None,
                    // (What was typed so far, in it.)
                    value: Some(state.typed),
                    on_input: Some(horizon_ui::Callback::new(move |typed| {
                        state.set_typed.set(typed)
                    })),
                    rows: None,
                }),
        )
        .child(
            el("div")
                .class(styles::SEND)
                .child(el("span").class(styles::KEY).text("Enter"))
                .child(el("span").class(styles::HINT).text(TO_SEND)),
        )
}

pub(super) fn post(annotation: &Annotation, now: Accessor<u64>) -> El {
    let person = match annotation.creator.kind {
        AgentType::Person => Some((styles::PERSON, horizon_components::CARD_SENT)),
        AgentType::Software => None,
    };
    let stored = annotation.created.clone();
    let at = epoch_ms(&stored);
    el("div")
        .class((styles::POST, horizon_components::CARD, person))
        .child(horizon_components::markdown::render(
            &annotation.body.value,
            horizon_components::markdown::Headings::AsText,
            None,
        ))
        .child(el("div").class(styles::WHEN).text(move || match at {
            Some(at) => age_sentence(at, now.get()),
            None => stored.clone(),
        }))
}

/// What a thread's card shows, as text: the card is built again when any
/// of it changes.
pub(super) fn thread_key(
    placed: &PlacedThread,
    open: bool,
    focused: bool,
    editing: bool,
    replying: bool,
) -> String {
    let changed = matches!(placed.anchor, Anchor::Moved { exact: false, .. });
    format!(
        "{} {open} {focused} {editing} {replying} {changed} {} {} {}",
        placed.thread.root.id,
        placed.thread.replies.len(),
        placed.thread.last().id,
        placed.quote()
    )
}

pub(super) fn replying_line() -> El {
    el("div")
        .class(styles::REPLYING)
        .child(el("div").class(styles::BAR))
        .child(el("span").text(REPLYING))
}

/// The thread or new comment being worked on, over the view: the whole
/// quote, the posts and the field. Escape, `Close` or a press outside
/// closes it.
pub(super) fn dialog(state: State) -> El {
    let Some(page) = state.page.get_untracked() else {
        return el("div");
    };
    let (quote, posts, replying) = match state.target.get_untracked() {
        Some(Target::Selection(chars)) => (
            format!("{COMMENT_ON} “{}”", page.quote_of(chars)),
            Vec::new(),
            false,
        ),
        Some(Target::Thread(root)) => match state.placed(&root) {
            Some(placed) => {
                let posts: Vec<Annotation> = std::iter::once(&placed.thread.root)
                    .chain(&placed.thread.replies)
                    .cloned()
                    .collect();
                (
                    format!("“{}”", placed.quote()),
                    posts,
                    placed.replying(&page.replying),
                )
            }
            None => return el("div"),
        },
        None => return el("div"),
    };
    let list = el("div").class(styles::POSTS).children(
        posts
            .iter()
            .map(|annotation| post(annotation, state.clock.now())),
    );
    if replying {
        list.child(replying_line());
    }
    let content = el("div")
        .class(styles::DIALOG)
        .child(
            el("div")
                .class(styles::TOP)
                .child(el("div").class(styles::PASSAGE).text(&quote))
                .child(el("span").class(styles::KEY).text("Esc"))
                .child(
                    Button {
                        label: CLOSE.into(),
                        size: ButtonSize::Small,
                        on_press: Some(Callback::new(move |()| state.cancel())),
                        ..Default::default()
                    }
                    .class(styles::CLOSE),
                ),
        )
        .child(list)
        .child(composer(state));
    Dialog {
        content,
        on_dismiss: Callback::new(move |()| state.cancel()),
    }
    .view()
}

pub(super) fn thread(state: State, placed: &PlacedThread, replying: bool) -> El {
    let root = placed.thread.root.id.clone();
    let open = !state.in_dialog() && state.expanded.with(|expanded| expanded.contains(&root));
    let focused = state.focused.get_untracked().as_ref() == Some(&root);
    let editing = state.target.get_untracked() == Some(Target::Thread(root.clone()));
    let posts: Vec<&Annotation> = std::iter::once(&placed.thread.root)
        .chain(&placed.thread.replies)
        .collect();
    let count = match posts.len() {
        1 => "1 comment".to_string(),
        count => format!("{count} comments"),
    };
    let toggled = root.clone();
    let head = el("div")
        .class(styles::HEAD)
        .child(el("span").text(if open { "▾" } else { "▸" }))
        .child(
            el("span")
                .class(styles::QUOTE)
                .text(format!("“{}”", one_line(&placed.quote()))),
        )
        .child(el("span").class(styles::COUNT).text(&count))
        .on("click", move |_| state.toggle_thread(toggled.clone()));
    if matches!(placed.anchor, Anchor::Moved { exact: false, .. }) {
        head.child(Chip {
            tone: Tone::Muted.into(),
            text: CHANGED_SINCE.into(),
        });
    }
    if replying && !open {
        head.child(Chip {
            tone: Tone::Accent.into(),
            text: REPLYING.into(),
        });
    }
    let card = el("div")
        .class((
            styles::THREAD,
            horizon_components::CARD,
            focused.then_some(styles::FOCUSED),
        ))
        .child(head);
    if open {
        card.children(
            posts
                .iter()
                .map(|annotation| post(annotation, state.clock.now())),
        );
        if replying {
            card.child(replying_line());
        }
        if editing {
            card.child(composer(state));
        }
    }
    card
}
