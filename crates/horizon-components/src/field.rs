//! A field to type in: an `input` or a `textarea` of a view's own, drawn
//! as part of the text around it, with a prompt over it while it is
//! empty.
//!
//! The field is the view's: it made it, hears its events and gives it
//! the keys. `Field` is the box it sits in. blitz-dom does not draw a
//! field's `placeholder`, so the prompt is an element in the same place,
//! there while whoever placed it says the field is empty.
//!
//! What the field holds can be whoever placed it's ([`Field::value`]):
//! the field holds what it says, and tells what is typed
//! ([`Field::on_input`]), for whoever placed it to hold -- or to empty
//! once what was typed is sent, say.
//!
//! Given its bounds ([`Field::rows`]), the field grows with its lines:
//! its `rows` is the least it takes, and its height follows how many
//! lines its text takes (a wrapped line counts), up to the most.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_ui::Accessor;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::effect;
use horizon_ui::{Callback, Component, El, el};

mod styles {
    horizon_ui::css_module! {"
        .field { display: grid; }
        .input, .prompt { grid-area: 1 / 1; min-width: 0; }
        .input { width: 100%; box-sizing: border-box; margin: 0; padding: 0; border: none;
                 outline: none; resize: none; background: transparent; color: var(--text);
                 font-family: var(--font-family); font-size: inherit; line-height: inherit; }
        .prompt { color: var(--text-muted); pointer-events: none; }
    "}
}

/// The box `input` is typed in, at the size and in the type of the text
/// around it.
pub struct Field {
    /// The `input` or `textarea`.
    pub input: El,
    pub prompt: Option<Prompt>,
    /// What the field holds: it follows it. `None` leaves the field's
    /// text to the field.
    pub value: Option<Accessor<String>>,
    /// Told what the field holds as it is typed in.
    pub on_input: Option<Callback<String>>,
    /// How many rows the field grows between as its lines change: `None`
    /// leaves its rows and its height to the field.
    pub rows: Option<Rows>,
}

/// The least and the most rows a field takes as it grows with its lines.
pub struct Rows {
    pub min: u32,
    pub max: u32,
}

/// What a field says while it is empty.
pub struct Prompt {
    pub text: Accessor<String>,
    /// Whether the field is empty: the prompt is there while it is.
    pub shown: Accessor<bool>,
}

impl Component for Field {
    fn view(self) -> El {
        let input = self.input;
        if let Some(Rows { min, max }) = self.rows {
            // As tall as its lines, within its bounds; the lines are the
            // editor's own, so a wrapped line counts.
            let lines = input.lines();
            input
                .attr("rows", min.to_string())
                .style("height", move || {
                    let rows = lines.get().unwrap_or(min).clamp(min, max);
                    format!("calc(var(--body-line) * {rows})")
                });
        }
        // What the field holds as last typed: a value that is not it is put
        // in the field (putting what was typed in again would move the
        // caret).
        let typed = Rc::new(RefCell::new(String::new()));
        let heard = typed.clone();
        let on_input = self.on_input;
        input.on("input", move |event| {
            if let DomEventData::Input(input) = &event.data {
                *heard.borrow_mut() = input.value.clone();
                if let Some(on_input) = on_input {
                    on_input.run(input.value.clone());
                }
            }
        });
        if let Some(value) = self.value {
            effect(move |_| {
                let now = value.get();
                if *typed.borrow() != now {
                    *typed.borrow_mut() = now.clone();
                    input.set_value(&now);
                }
            });
        }
        let field = el("div")
            .class(styles::FIELD)
            .child(input.class(styles::INPUT));
        let Some(Prompt { text, shown }) = self.prompt else {
            return field;
        };
        field.when(
            move || shown.get(),
            move || el("div").class(styles::PROMPT).text(move || text.get()),
        )
    }
}
