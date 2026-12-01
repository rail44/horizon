//! A list to search and pick from: what the palette, the view chooser and
//! the model picker are, in a sheet over the workspace (`over`), and what a
//! workspace with no tab shows. The rows follow what is typed and whatever
//! else they are read from; the arrows and Tab move the choice, and Enter
//! confirms it.

use horizon_ui::Accessor;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::keys::Key;
use horizon_ui::{Class, El, el};
use horizon_ui::{Keyed, Setter, memo, signal, untrack};

use super::styles;
use horizon_components::{Field, LIST_ROW, Prompt, ROW_SELECTED};

/// What a list is searched by and where its choice is: a list's own, so
/// that one list does not follow what is typed into another (the sheet's
/// over a workspace with no tab, whose own list is under it).
#[derive(Clone, Copy)]
pub(super) struct Search {
    pub(super) query: Accessor<String>,
    pub(super) set_query: Setter<String>,
    /// The row chosen, by its place among the rows.
    pub(super) chosen: Accessor<usize>,
    pub(super) set_chosen: Setter<usize>,
}

impl Search {
    pub(super) fn new() -> Self {
        let (query, set_query) = signal(String::new());
        let (chosen, set_chosen) = signal(0);
        Self {
            query,
            set_query,
            chosen,
            set_chosen,
        }
    }

    /// Nothing typed, the first row chosen.
    pub(super) fn clear(&self) {
        self.set_query.set(String::new());
        self.set_chosen.set(0);
    }
}

/// One row: its parts as text, each under a class of its own.
#[derive(Clone, PartialEq)]
pub(super) struct Row {
    /// What tells the row from the others: a row with the same key is
    /// that row, changed or not.
    pub(super) key: String,
    /// What kind of row it is, and what state it is in.
    pub(super) class: (Class, Option<Class>),
    pub(super) parts: Vec<(Class, String)>,
    /// How far in the row starts, in CSS pixels.
    pub(super) indent: f32,
}

/// A row where it is among the rows.
#[derive(Clone, PartialEq)]
struct Listed {
    index: usize,
    row: Row,
}

impl Keyed for Listed {
    type Key = String;

    fn key(&self) -> String {
        self.row.key.clone()
    }
}

/// Builds the list: `rows` gives the rows for what is typed, and `picked`
/// is told which of them was confirmed, by Enter or a click, which does
/// `enter` in a few words. Leaving goes back to workspace mode as it was.
pub(super) fn view(
    search: Search,
    rows: impl Fn(&str) -> Vec<Row> + Send + Sync + 'static,
    picked: impl Fn(usize) + Clone + 'static,
    enter: &str,
) -> El {
    list(search, rows, picked, enter, ("close", || false))
}

/// The list, Escape doing `leave` by `back` or else left to the sheet.
fn list(
    search: Search,
    rows: impl Fn(&str) -> Vec<Row> + Send + Sync + 'static,
    picked: impl Fn(usize) + Clone + 'static,
    enter: &str,
    (leave, back): (&str, impl Fn() -> bool + 'static),
) -> El {
    let input = el("input")
        .attr("type", "text")
        .on("input", move |event| {
            if let DomEventData::Input(_) = &event.data {
                search.set_chosen.set(0);
            }
        })
        .focus();
    let rows = memo(move |_| rows(&search.query.get()));
    let clicked = picked.clone();
    let listed = Accessor::from(move || {
        (rows.get().into_iter().enumerate())
            .map(|(index, row)| Listed { index, row })
            .collect::<Vec<_>>()
    });
    let items = el("div")
        .class(styles::ITEMS)
        .children(listed.el_each(move |listed| {
            let clicked = clicked.clone();
            let index = move || listed.with(|listed| listed.index);
            let parts = Accessor::from(move || listed.with(|listed| listed.row.parts.clone()));
            el("div")
                .class(LIST_ROW)
                .class(styles::ITEM)
                .class_dyn(move || listed.with(|listed| listed.row.class))
                .class_dyn(move || (search.chosen.get() == index()).then_some(ROW_SELECTED))
                .attr_dyn("style", move || {
                    let indent = listed.with(|listed| listed.row.indent);
                    format!("padding-left: calc({}px - var(--line))", 12. + indent)
                })
                .on("click", move |_| clicked(untrack(index)))
                .children(parts.el_each(|part| {
                    let (class, text) = part.get();
                    el("div").class(class).text(&text)
                }))
        }));
    // The choice, among the rows there are now.
    let chosen = move || {
        let count = rows.with_untracked(Vec::len);
        (
            search.chosen.get_untracked().min(count.saturating_sub(1)),
            count,
        )
    };
    let step = move |by: isize| {
        let (at, count) = chosen();
        let to = (at as isize + by).clamp(0, count.saturating_sub(1) as isize);
        search.set_chosen.set(to as usize);
    };
    el("div")
        .class(styles::PICKER)
        // Anything else is the field's.
        .keys(vec![
            Key::group("↑/↓", "move")
                .bind("down", move || step(1))
                .bind("up", move || step(-1))
                .bind("tab", move || step(1))
                .bind("shift+tab", move || step(-1)),
            Key::when("enter", enter, move || {
                let (at, count) = chosen();
                if count > 0 {
                    picked(at);
                }
                count > 0
            }),
            Key::when("esc", leave, back),
        ])
        .child(el("div").class(styles::SEARCH).child(Field {
            input,
            prompt: Some(Prompt {
                text: "Search...".into(),
                shown: Accessor::from(move || search.query.get().is_empty()),
            }),
            // (Emptied by whoever takes a step.)
            value: Some(search.query),
            on_input: Some(horizon_ui::Callback::new(move |typed| {
                search.set_query.set(typed)
            })),
        }))
        .child(items)
}
