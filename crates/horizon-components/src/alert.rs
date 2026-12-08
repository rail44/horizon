//! An alert dialog: a question to be answered before something that
//! cannot be taken back is done -- what it is, what it does, and two
//! buttons, one to do it and one to keep things as they are.
//!
//! Its keys follow Radix's alert dialog: it opens on the button that keeps
//! things as they are; Tab and Shift+Tab go between the two buttons, Enter
//! or Space presses the one the keys are on, and Escape keeps things as
//! they are. The action's own key, where it has one, does it too. Every
//! key stops here, so what is behind the dialog hears none.
//!
//! It is what is in the dialog: what placed it puts it where it is seen
//! (over the workspace, or over a view), and takes it away once answered.

use horizon_ui::keys::Key;
use horizon_ui::signal;
use horizon_ui::{Accessor, Callback, Component, El, el};

use super::{Button, ButtonKind};

mod styles {
    horizon_ui::css_module! {"
    .alert { box-sizing: border-box; width: calc(var(--u32) * 13); max-width: 100%;
             display: flex; flex-direction: column; gap: var(--u12); padding: var(--u24);
             outline: none; background: var(--background); color: var(--text);
             font-family: var(--font-family); font-size: var(--body-size);
             line-height: var(--body-line);
        .title { flex: none; font-weight: 600; }
        /* Longer than there is room for, it is what scrolls: the answers
           stay in the dialog. */
        .description { min-height: 0; overflow-y: auto; color: var(--text-muted); }
        .answers { flex: none; display: flex; justify-content: flex-end; gap: var(--u8);
                   margin-top: var(--u8); }
        .answer { display: flex; border-radius: var(--radius); }
        .answer.at { outline: var(--line-strong) solid var(--focus); outline-offset: var(--line); }
    }
"}
}

/// A question, and what is done with each answer.
pub struct AlertDialog {
    pub title: Accessor<String>,
    /// What the action does, and what is not taken back.
    pub description: Accessor<String>,
    /// What the button that does it says.
    pub action: Accessor<String>,
    /// The key that does it from the keyboard, shown beside its button:
    /// one of the keys the dialog takes, as it is made.
    pub action_key: Option<String>,
    /// What the button that keeps things as they are says.
    pub cancel: Accessor<String>,
    /// Whether the action ends or takes away something: its button is in
    /// the danger color.
    pub danger: bool,
    pub on_action: Callback<()>,
    /// Told when it is answered with the button that keeps things, or
    /// Escape.
    pub on_cancel: Callback<()>,
}

/// The button the keys are on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Cancel,
    Action,
}

impl Component for AlertDialog {
    fn view(self) -> El {
        let AlertDialog {
            title,
            description,
            action,
            action_key,
            cancel,
            danger,
            on_action,
            on_cancel,
        } = self;
        let (at, set_at) = signal(At::Cancel);
        let typed = action_key.clone();
        let answer = |label: Accessor<String>,
                      key: Option<Accessor<String>>,
                      which: At,
                      kind: ButtonKind,
                      press: Callback<()>| {
            el("span")
                .class(styles::ANSWER)
                .class(move || (at.get() == which).then_some(styles::AT))
                .child(
                    Button {
                        label,
                        key,
                        kind,
                        on_press: Some(press),
                        ..Default::default()
                    }
                    .view(),
                )
        };
        let kind = match danger {
            true => ButtonKind::Danger,
            false => ButtonKind::Primary,
        };
        let answered = move || match at.get_untracked() {
            At::Cancel => on_cancel.run(()),
            At::Action => on_action.run(()),
        };
        let mut keys = Vec::new();
        if let Some(typed) = &action_key {
            let label = action.get_untracked().to_lowercase();
            keys.push(Key::new(typed, &label, move || on_action.run(())));
        }
        keys.extend([
            Key::group("enter", "answer")
                .bind("enter", answered)
                .bind("space", answered),
            Key::new("tab", "switch", move || {
                set_at.set(match at.get_untracked() {
                    At::Cancel => At::Action,
                    At::Action => At::Cancel,
                })
            }),
            Key::new("esc", &cancel.get_untracked().to_lowercase(), move || {
                on_cancel.run(())
            }),
        ]);
        el("div")
            .class(styles::ALERT)
            .attr("tabindex", "0")
            .attr("role", "alertdialog")
            // (Every key is the dialog's: what is behind it hears none.)
            .keys_alone(keys)
            .child(el("div").class(styles::TITLE).text(title))
            .child(el("div").class(styles::DESCRIPTION).text(description))
            .child(
                el("div")
                    .class(styles::ANSWERS)
                    .child(answer(
                        cancel,
                        Some("Esc".into()),
                        At::Cancel,
                        ButtonKind::Plain,
                        on_cancel,
                    ))
                    .child(answer(
                        action,
                        typed.map(Accessor::value),
                        At::Action,
                        kind,
                        on_action,
                    )),
            )
            .focus()
    }
}
