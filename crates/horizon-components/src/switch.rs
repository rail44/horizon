//! A switch: something that is on or off, changed at once by a press.
//!
//! It is a `button` element with the role of a switch, named by what it
//! turns on; the keys reach it (Tab), and a press is a click or Enter or
//! Space on it. Pressing it with the pointer leaves the keys where they
//! were.

use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, el, prevent_default};

mod styles {
    horizon_ui::css_module! {"
        .switch { flex: none; box-sizing: border-box; display: flex; align-items: center;
                  justify-content: flex-start; width: var(--u28); height: var(--u16);
                  margin: 0; padding: var(--u2); border: none; border-radius: var(--u8);
                  background: var(--text-subtle); cursor: pointer; outline: none; }
        .switch.on { justify-content: flex-end; background: var(--accent); }
        .switch:focus { outline: var(--line-strong) solid var(--focus);
                        outline-offset: var(--line); }
        .knob { width: var(--u12); height: var(--u12); border-radius: var(--u8);
                background: var(--background); }
    "}
}

/// A switch over `on`.
pub struct Switch {
    /// What it turns on, which it is known by: nothing is written.
    pub label: Accessor<String>,
    /// Whether it is on: the switch follows it.
    pub on: Accessor<bool>,
    /// Told what a person turned it to.
    pub on_change: Callback<bool>,
}

impl Component for Switch {
    fn view(self) -> El {
        let Switch {
            label,
            on,
            on_change,
        } = self;
        let turn = move || on_change.run(!on.get_untracked());
        el("button")
            .class(styles::SWITCH)
            .class(move || on.get().then_some(styles::ON))
            .attr("role", "switch")
            .attr("aria-label", label)
            .attr("aria-checked", move || on.get().to_string())
            .child(el("span").class(styles::KNOB))
            .on("click", move |_| {
                turn();
                prevent_default();
            })
            // (A press on what the keys can reach moves them to it, unless
            // that is prevented.)
            .on("pointerdown", |_| prevent_default())
            .keys(vec![
                Key::group("enter", "turn on or off")
                    .bind("enter", turn)
                    .bind("space", turn)
                    .hidden(),
            ])
    }
}
