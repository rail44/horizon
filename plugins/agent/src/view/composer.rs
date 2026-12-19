//! The agent view's composer: the field a prompt is written in, with its
//! keys and the images pasted into it; above it the plan the agent changed
//! last and where the link under the pointer goes; what is attached, what
//! was refused, and the hints; and the agent's commands and the session's
//! files offered over it.

use horizon_ui::Accessor;
use horizon_ui::signal;
use horizon_ui::{Callback, El, el, prevent_default};

use horizon_components::{FLOATING, Field, PickerList, PickerRow, Prompt};
use horizon_ui::keys::Key;

use horizon_session_model::agent_display::Ended;
use horizon_session_model::agent_display::{chrome, mention};

use super::turn::plan_block;
use super::{Agent, Asked, Attached, Files, attachment, built, styles};

const COMPOSER_MAX_ROWS: u32 = 8;

/// Builds the composer: the field the prompt is written in, with its keys
/// and the images pasted into it, the plan last changed and where the link
/// under the pointer goes above it, what is attached, what was refused, the
/// hints, and the commands and files offered over it.
pub(super) fn composer(
    state: Agent,
    listed: Accessor<Files>,
    takes_images: Accessor<bool>,
    root: El,
) -> El {
    let (chosen, set_chosen) = signal(0usize);
    let (plan_open, set_plan_open) = signal(false);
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
                let complete = move || state.complete(chosen.get_untracked());
                return vec![
                    Key::group("↑/↓", "choose")
                        .bind("down", move || state.step(chosen, set_chosen, 1))
                        .bind("up", move || state.step(chosen, set_chosen, -1)),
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

    let composer = el("div").class(styles::COMPOSER);
    // The plan the agent changed last, kept above the composer.
    composer.children(built(
        move || state.plan.get(),
        move |plan| plan_block(plan, plan_open, set_plan_open),
    ));
    // Where the link under the pointer goes, said over the composer's left
    // end while its text does not say it.
    let composer = composer.children(built(
        move || state.link_target.get(),
        |target| el("div").class(styles::LINK_TARGET).text(target),
    ));
    // An image pasted is attached, where the agent takes one; where it
    // takes none, or the image is too large, that is said until something
    // is typed.
    state.field.on_paste_image(move |pasted| {
        if takes_images.get_untracked() {
            match Attached::pasted(pasted) {
                Some(image) => state.attach(image),
                None => state.set_refused.set(Some(chrome::IMAGE_TOO_LARGE)),
            }
        } else {
            state.set_refused.set(Some(chrome::NO_IMAGES));
        }
    });
    let composer = composer.child(
        el("div")
            .class(styles::BOX)
            .children(built(
                move || Some(state.attached.get()).filter(|attached| !attached.is_empty()),
                move |attached| {
                    let chips = attached.into_iter().enumerate().map(|(index, attached)| {
                        let remove = Callback::new(move |()| {
                            let mut all = state.attached.get_untracked();
                            if index < all.len() {
                                all.remove(index);
                                state.set_attached.set(all);
                            }
                            state.field.focus();
                        });
                        attachment(&attached.shown(), Some(remove))
                    });
                    el("div")
                        .class(styles::ATTACHMENTS)
                        .children(chips.collect::<Vec<_>>())
                },
            ))
            .children(built(
                move || state.refused.get(),
                |refused| el("div").class(styles::REFUSED).text(refused),
            ))
            .child(el("div").class(styles::FIELD).child(Field {
                input: state.field,
                prompt: Some(Prompt {
                    text: Accessor::from(move || placeholder(state.ended.get()).to_string()),
                    shown: Accessor::from(move || state.typed.get().is_empty()),
                }),
                value: Some(state.typed),
                on_input: Some(Callback::new(move |typed: String| {
                    // The files are listed again each time an `@` begins a
                    // path.
                    let began = mention::typed_path(&typed).is_some()
                        && (state.typed).with_untracked(|was| mention::typed_path(was).is_none());
                    if began {
                        state.ask(Asked::ListFiles);
                    }
                    state.set_refused.set(None);
                    state.set_typed.set(typed);
                    state.set_dismissed.set(false);
                    set_chosen.set(0);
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
                    .children(built(
                        move || state.usage.get(),
                        |usage| {
                            el("span")
                                .class((styles::USAGE, usage.warning.then_some(styles::FULL)))
                                .text(format!("{} ·", usage.text))
                        },
                    ))
                    .child(el("span").class("chip").text("Enter"))
                    .child(el("span").text(chrome::SEND_HINT)),
            ),
    );
    let composer = composer.when(
        move || state.offered.with(|offered| !offered.is_empty()),
        move || commands_offered(state, chosen),
    );
    // The files after an `@`, or what there is to say of them while none
    // is offered.
    let naming = move || {
        !state.dismissed.get()
            && state
                .typed
                .with(|typed| mention::typed_path(typed).is_some())
    };
    composer.when(naming, move || files_offered(state, listed, chosen))
}

/// The agent's commands offered over the composer, floating above it.
fn commands_offered(state: Agent, chosen: Accessor<usize>) -> El {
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
            chosen,
            on_pick: Callback::new(move |index| state.complete(index)),
            nothing: None,
        })
}

/// The session's files offered over the composer, as the agent's commands
/// are: each by its whole path.
fn files_offered(state: Agent, listed: Accessor<Files>, chosen: Accessor<usize>) -> El {
    let rows = Accessor::from(move || {
        state.files.with(|files| {
            (files.iter())
                .map(|path| PickerRow {
                    value: (),
                    name: path.clone(),
                    about: String::new(),
                    danger: false,
                    disabled: false,
                })
                .collect::<Vec<_>>()
        })
    });
    let nothing = Accessor::from(move || {
        listed.with(|listed| match (&listed.refused, listed.listing) {
            (Some(why), _) => why.clone(),
            (None, true) => chrome::LISTING_FILES.to_string(),
            (None, false) => chrome::NO_FILES.to_string(),
        })
    });
    el("div")
        .class((FLOATING, styles::SLASH_COMMANDS))
        .on("mousedown", |_| prevent_default())
        .child(PickerList {
            rows,
            chosen,
            on_pick: Callback::new(move |index| state.complete(index)),
            nothing: Some(nothing),
        })
}

fn placeholder(ended: Option<Ended>) -> &'static str {
    match ended {
        Some(Ended::Terminated) => chrome::PLACEHOLDER_ENDED,
        Some(Ended::Unreachable) => chrome::PLACEHOLDER_UNREACHABLE,
        None => chrome::PLACEHOLDER,
    }
}
