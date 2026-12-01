//! A button: a word or two to press, plain or as the one thing to do
//! next, at the size of a line of actions or small enough to sit in a
//! line of text.
//!
//! It is a `button` element: the keys reach it (Tab), a press is a click
//! or Enter or Space on it, and it is a button to whoever asks what is on
//! the page. Pressing it with the pointer leaves the keys where they
//! were.

use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, el, prevent_default};

mod styles {
    horizon_ui::css_module! {"
        :where(.button) { flex: none; }
        .button { margin: 0; padding: 0 var(--u12); border: none; border-radius: var(--radius);
                  background: transparent; font-family: var(--font-family);
                  font-size: var(--meta-size); line-height: var(--u28); color: var(--text);
                  cursor: pointer; outline: none; }
        .button:hover { background: var(--hover); }
        .button:focus-visible { outline: var(--line-strong) solid var(--focus);
                                outline-offset: var(--line); }
        .button.small { padding: 0 var(--u8); line-height: calc(var(--u4) * 5); }
        .button.primary { background: var(--accent); color: var(--on-accent); }
        .button.primary:hover { background: var(--accent); opacity: 0.9; }
        .button.danger { background: var(--danger); color: var(--on-accent); }
        .button.danger:hover { background: var(--danger); opacity: 0.9; }
        .button.keyed { display: inline-flex; align-items: baseline; }
        .key { margin-right: var(--u8); font-size: var(--micro-size); opacity: 0.7; }
    "}
}

/// What a button is among the ones beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonKind {
    #[default]
    Plain,
    /// The one thing to do next.
    Primary,
    /// The one thing to do next, which ends or takes away something.
    Danger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    #[default]
    Regular,
    /// To sit in a line of text.
    Small,
}

/// When the pointer has pressed a button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Press {
    /// Once it has gone down and come up on it: a click.
    #[default]
    Click,
    /// As it goes down: for what acts on a selection the click itself
    /// would take away.
    Down,
}

/// A button saying `label`.
pub struct Button {
    pub label: Accessor<String>,
    /// The key that does the same, shown in the button before its label,
    /// as a band of keys says a key and then what it does.
    pub key: Option<Accessor<String>>,
    pub kind: ButtonKind,
    pub size: ButtonSize,
    pub press: Press,
    /// Told of a press: by the pointer, or Enter or Space on the button.
    pub on_press: Option<Callback<()>>,
}

/// A button that says nothing yet, of the plain kind, pressed by a click,
/// that does nothing: what a button is made from with `..`.
impl Default for Button {
    fn default() -> Self {
        Self {
            label: Accessor::value(String::new()),
            key: None,
            kind: ButtonKind::default(),
            size: ButtonSize::default(),
            press: Press::default(),
            on_press: None,
        }
    }
}

impl Component for Button {
    fn view(self) -> El {
        let kind = match self.kind {
            ButtonKind::Plain => None,
            ButtonKind::Primary => Some(styles::PRIMARY),
            ButtonKind::Danger => Some(styles::DANGER),
        };
        let size = match self.size {
            ButtonSize::Regular => None,
            ButtonSize::Small => Some(styles::SMALL),
        };
        let keyed = self.key.is_some().then_some(styles::KEYED);
        let button = el("button")
            .class((styles::BUTTON, kind, size))
            .class(keyed);
        let button = match self.key {
            None => button.text(self.label),
            Some(key) => button
                .child(el("span").class(styles::KEY).text(key))
                .child(el("span").text(self.label)),
        };
        let Some(on_press) = self.on_press else {
            return button;
        };
        let by_pointer = match self.press {
            Press::Click => "click",
            Press::Down => "pointerdown",
        };
        button
            .on(by_pointer, move |_| on_press.run(()))
            // A press, and a click, on what the keys can reach move the
            // keys to it, unless that is prevented.
            .on("pointerdown", |_| prevent_default())
            .on("click", |_| prevent_default())
            // blitz-dom does not press a button for a key.
            .keys(vec![
                Key::group("enter", "press")
                    .bind("enter", move || on_press.run(()))
                    .bind("space", move || on_press.run(()))
                    .hidden(),
            ])
    }
}
