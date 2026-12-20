//! A question asked of the extension's person over the workspace, answered
//! by picking one of a list: the answer is the first given -- a pick, or
//! none as the list goes, whether Escape or anything else takes it away.
//! What is asked, and the rows, are the asker's (`chooser.rs`,
//! `past.rs`). What the pickers share -- narrowing a list by what is
//! typed, and the stages the session's models and options move between
//! (`picker.rs`, `options.rs`) -- is here too.

use std::cell::Cell;
use std::hash::Hash;
use std::rc::Rc;

use horizon_components::{Picker, PickerRow};
use horizon_ui::guest::Close;
use horizon_ui::{Accessor, Callback, Class, Component, Keyed, Setter, el, on_cleanup, signal};

use crate::wait::Slot;

/// Asks over the workspace which of the rows `rows` gives for what is typed
/// is picked, the list in a div of `class`: `enter` says what a pick does,
/// `prompt` what the field says while nothing is typed, and `nothing` what
/// the list says while no row matches. The answer is the first given: a
/// pick, or none as the list goes.
pub async fn ask<T: 'static>(
    class: Class,
    rows: impl Fn(String) -> Vec<PickerRow<T>> + 'static,
    enter: &str,
    prompt: &str,
    nothing: Option<&str>,
) -> Option<T> {
    let picked = Slot::new();
    let waited = picked.clone();
    // The answer is the first given: a pick, or none as the list goes.
    let given = Rc::new(Cell::new(false));
    let answer = move |value: Option<T>| {
        if !given.replace(true) {
            picked.fill(value);
        }
    };
    horizon_ui::guest::modal(move |close| {
        let left = answer.clone();
        on_cleanup(move || left(None));
        let (choosing, leaving) = (close.clone(), close);
        let picker = Picker {
            rows: Callback::new(rows),
            on_pick: Callback::new(move |value: T| {
                answer(Some(value));
                choosing.close();
            }),
            enter: enter.to_string(),
            prompt: prompt.into(),
            nothing: nothing.map(|nothing| nothing.into()),
            escape: (
                "close".to_string(),
                Some(Callback::new(move |()| leaving.close())),
            ),
        };
        el("div").class(class).child(picker)
    });
    waited.take().await
}

/// A picker over the workspace that moves between the stages of a list, in
/// a div of `class`: `rows` gives a stage's rows for what is typed, `pick`
/// says what picking one does (going to a stage, or leaving by the modal
/// it is given), and `escape` the word Escape goes by at a stage and the
/// stage it steps back to (none leaves). A stage is a step of its own:
/// another is made anew, empty of what was typed into the one before.
pub fn stages<S, P>(
    class: Class,
    initial: S,
    prompt: &'static str,
    nothing: &'static str,
    rows: impl Fn(S, String) -> Vec<PickerRow<P>> + 'static,
    pick: impl Fn(P, Setter<S>, &Close) + 'static,
    escape: impl Fn(S) -> (&'static str, Option<S>) + 'static,
) where
    S: Copy + Eq + Hash + 'static,
    P: 'static,
{
    horizon_ui::guest::modal(move |close| {
        let (stage, set_stage) = signal(initial);
        let (rows, pick) = (Rc::new(rows), Rc::new(pick));
        let step = move |at: S| {
            let (closing, leaving) = (close.clone(), close.clone());
            let (rows, pick) = (rows.clone(), pick.clone());
            let (label, back) = escape(at);
            Picker {
                rows: Callback::new(move |query: String| rows(at, query)),
                on_pick: Callback::new(move |chosen: P| pick(chosen, set_stage, &closing)),
                enter: "pick".to_string(),
                prompt: prompt.into(),
                nothing: Some(nothing.into()),
                escape: (
                    label.to_string(),
                    Some(Callback::new(move |()| match back {
                        Some(to) => set_stage.set(to),
                        None => leaving.close(),
                    })),
                ),
            }
        };
        el("div").class(class).children(
            Accessor::from(move || vec![Step(stage.get())])
                .map_keyed(move |at| step(at.get_untracked().0).view()),
        )
    });
}

/// A stage of a staged picker, as an item of the list of steps: told apart
/// by which stage it is.
#[derive(Clone, PartialEq, Eq)]
struct Step<S>(S);

impl<S: Copy + Eq + Hash + 'static> Keyed for Step<S> {
    type Key = S;

    fn key(&self) -> S {
        self.0
    }
}

/// Whether `text` holds `query` in it, as what is typed narrows a list:
/// nothing typed holds every row.
pub fn holds(text: &str, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    query.is_empty() || text.to_ascii_lowercase().contains(&query)
}

/// What a row says under its name where it is the value in use: `current`,
/// and nothing where it is not.
pub fn current_note(is_current: bool) -> String {
    match is_current {
        true => "current".to_string(),
        false => String::new(),
    }
}
