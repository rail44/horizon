//! A field to type in: an `input` or a `textarea` of a view's own, drawn
//! as part of the text around it, with a prompt over it while it is
//! empty.
//!
//! The field is the view's: it made it, hears its events and gives it
//! the keys. `Field` is the box it sits in. blitz-dom does not draw a
//! field's `placeholder`, so the prompt is an element in the same place,
//! there while whoever placed it says the field is empty.
//!
//! What the field holds can be a signal of whoever placed it ([`Field::
//! value`]): typing sets it, and what is set on it is what the field
//! holds -- emptied once what was typed is sent, say.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::reactive_graph::effect::Effect;
use horizon_ui::reactive_graph::signal::RwSignal;
use horizon_ui::reactive_graph::traits::{Get, Set};
use horizon_ui::reactive_graph::wrappers::read::Signal;
use horizon_ui::{Component, El, el};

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
    /// What the field holds: what is typed is set on it, and what is set
    /// on it the field holds. `None` leaves the field's text to the field.
    pub value: Option<RwSignal<String>>,
}

/// What a field says while it is empty.
pub struct Prompt {
    pub text: Signal<String>,
    /// Whether the field is empty: the prompt is there while it is.
    pub shown: Signal<bool>,
}

impl Component for Field {
    fn view(self) -> El {
        let input = self.input;
        if let Some(value) = self.value {
            // What the field holds as last typed: a value set that is not
            // it is put in the field (setting what was typed again would
            // move the caret).
            let typed = Rc::new(RefCell::new(String::new()));
            let heard = typed.clone();
            input.on("input", move |event| {
                if let DomEventData::Input(input) = &event.data {
                    *heard.borrow_mut() = input.value.clone();
                    value.set(input.value.clone());
                }
            });
            Effect::new(move |_| {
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
            move || el("div").class(styles::PROMPT).text_dyn(move || text.get()),
        )
    }
}
