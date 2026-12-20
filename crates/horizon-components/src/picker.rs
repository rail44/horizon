//! A list to search and pick from: a field, and under it the rows for
//! what is typed into it. The arrows and Tab move the choice, and Enter
//! or a click picks the row chosen. What is typed and which row is chosen
//! are the picker's own: a picker made again starts empty.
//!
//! The rows alone are a [`PickerList`], for a field that is not the
//! picker's own to follow.

use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, Keyed, effect, el, memo, signal, untrack};

use crate::{Field, LIST_ROW, Prompt, ROW_SELECTED};

mod styles {
    horizon_ui::css_module! {"
    .picker { display: flex; flex-direction: column; min-height: 0;
        .search { flex: none; position: relative; display: flex; align-items: center;
                  height: var(--u32); padding: 0 var(--u12);
                  border-bottom: var(--line) solid var(--border); }
        .search > * { flex: 1; font-size: var(--body-size); line-height: calc(var(--u4) * 5); }
    }
    .items { flex: 1; min-height: 0; overflow-y: auto; padding: var(--u4);
        /* Keep the content inset the same after adding the row border. */
        .item { display: block;
                padding: calc(var(--u4) - var(--line)) calc(var(--u8) - var(--line));
                cursor: pointer; }
        .name { line-height: calc(var(--u4) * 5); }
        /* Two lines of it at most: the rest is cut. */
        .about { font-size: var(--meta-size); line-height: var(--meta-line);
                 max-height: calc(var(--meta-line) * 2); overflow: hidden;
                 color: var(--text-muted); }
        .item.danger .name { color: var(--danger); }
        .item.disabled { cursor: default; }
        .item.disabled .name { color: var(--text-muted); }
        .nothing { padding: var(--u4) var(--u8); color: var(--text-muted); }
    }
"}
}

/// One row: its name, what is said under it, and what picking it gives.
#[derive(Clone)]
pub struct PickerRow<T> {
    pub value: T,
    pub name: String,
    /// Said under the name, in two lines at most; with nothing, nothing
    /// is.
    pub about: String,
    /// What it does is undone with difficulty: its name says so.
    pub danger: bool,
    /// It cannot be picked now: shown muted, and not picked.
    pub disabled: bool,
}

/// What a row shows, where it is among the rows.
#[derive(Clone, PartialEq)]
struct Shown {
    index: usize,
    name: String,
    about: String,
    danger: bool,
    disabled: bool,
}

/// A row is told apart by what it says.
impl Keyed for Shown {
    type Key = (String, String);

    fn key(&self) -> Self::Key {
        (self.name.clone(), self.about.clone())
    }
}

/// A list searched by what is typed.
pub struct Picker<T: 'static> {
    /// The rows for what is typed: read again as that changes and as what
    /// they are read from does.
    pub rows: Callback<String, Vec<PickerRow<T>>>,
    /// Told the value of the row picked, by Enter or a click.
    pub on_pick: Callback<T>,
    /// What Enter does, in a word or two, for the keys' hints.
    pub enter: String,
    /// What the field says while nothing is typed.
    pub prompt: Accessor<String>,
    /// What the list says while no row matches; with none, nothing.
    pub nothing: Option<Accessor<String>>,
    /// What Escape does, in a word or two, and what is told of it; with
    /// none told, Escape is left to what the picker is in.
    pub escape: (String, Option<Callback<()>>),
}

impl<T: 'static> Component for Picker<T> {
    fn view(self) -> El {
        let Picker {
            rows,
            on_pick,
            enter,
            prompt,
            nothing,
            escape: (leave, on_escape),
        } = self;
        let (query, set_query) = signal(String::new());
        let (chosen, set_chosen) = signal(0usize);
        let listed = Accessor::from(move || rows.run(query.get()));
        let pick = move |index: usize| {
            let row = untrack(|| rows.run(query.get_untracked()))
                .into_iter()
                .nth(index);
            if let Some(row) = row.filter(|row| !row.disabled) {
                on_pick.run(row.value);
            }
        };
        let input = el("input").attr("type", "text").focus();
        // The choice, among the rows there are now.
        let now = move || {
            let count = untrack(|| listed.with(Vec::len));
            (chosen.get_untracked().min(count.saturating_sub(1)), count)
        };
        let step = move |by: isize| {
            move || {
                let (at, count) = now();
                set_chosen.set(stepped(at, count, by));
            }
        };
        el("div")
            .class(styles::PICKER)
            // Anything else is the field's.
            .keys(vec![
                Key::group("↑/↓", "move")
                    .bind("down", step(1))
                    .bind("up", step(-1))
                    .bind("tab", step(1))
                    .bind("shift+tab", step(-1)),
                Key::when("enter", &enter, move || {
                    let (at, count) = now();
                    if count > 0 {
                        pick(at);
                    }
                    count > 0
                }),
                Key::when("esc", &leave, move || {
                    on_escape.inspect(|told| told.run(())).is_some()
                }),
            ])
            .child(el("div").class(styles::SEARCH).child(Field {
                input,
                prompt: Some(Prompt {
                    text: prompt,
                    shown: Accessor::from(move || query.get().is_empty()),
                }),
                value: Some(query),
                on_input: Some(Callback::new(move |typed| {
                    set_query.set(typed);
                    set_chosen.set(0);
                })),
                rows: None,
            }))
            .child(PickerList {
                rows: listed,
                chosen,
                on_pick: Callback::new(pick),
                nothing,
            })
    }
}

/// The row `by` rows on from row `at` of `count`, kept among them.
pub fn stepped(at: usize, count: usize, by: isize) -> usize {
    (at as isize + by).clamp(0, count.saturating_sub(1) as isize) as usize
}

/// A picker's rows, one of them chosen: the list under a [`Picker`]'s
/// field, or one that follows a field elsewhere (what is typed into an
/// agent's composer). Which row is chosen, and the keys that move the
/// choice, are whoever holds the list's; the chosen row is scrolled to.
pub struct PickerList<T: 'static> {
    /// The rows, read again as they change.
    pub rows: Accessor<Vec<PickerRow<T>>>,
    /// Where the choice is among them.
    pub chosen: Accessor<usize>,
    /// Told where the row clicked is, unless it is disabled.
    pub on_pick: Callback<usize>,
    /// What the list says while there is no row; with none, nothing.
    pub nothing: Option<Accessor<String>>,
}

impl<T: 'static> Component for PickerList<T> {
    fn view(self) -> El {
        let PickerList {
            rows,
            chosen,
            on_pick,
            nothing,
        } = self;
        let shown = memo(move |_| {
            rows.with(|rows| {
                (rows.iter().enumerate())
                    .map(|(index, row)| Shown {
                        index,
                        name: row.name.clone(),
                        about: row.about.clone(),
                        danger: row.danger,
                        disabled: row.disabled,
                    })
                    .collect::<Vec<_>>()
            })
        });
        let items = el("div")
            .class(styles::ITEMS)
            .children(shown.map_keyed(move |row| {
                let index = move || row.with(|row| row.index);
                let is_chosen = move || chosen.get() == index();
                let item = el("div")
                    .class(LIST_ROW)
                    .class(styles::ITEM)
                    .class(move || {
                        row.with(|row| {
                            (
                                row.danger.then_some(styles::DANGER),
                                row.disabled.then_some(styles::DISABLED),
                            )
                        })
                    })
                    .class(move || is_chosen().then_some(ROW_SELECTED))
                    .on("click", move |_| {
                        if !row.with_untracked(|row| row.disabled) {
                            on_pick.run(untrack(index));
                        }
                    })
                    .child(
                        el("div")
                            .class(styles::NAME)
                            .text(move || row.with(|row| row.name.clone())),
                    )
                    .when(
                        move || row.with(|row| !row.about.is_empty()),
                        move || {
                            el("div")
                                .class(styles::ABOUT)
                                .text(move || row.with(|row| row.about.clone()))
                        },
                    );
                // The keys move the choice past the rows in view.
                effect(move |_| {
                    if is_chosen() {
                        item.scroll_into_view();
                    }
                });
                item
            }));
        match nothing {
            Some(said) => items.when(
                move || shown.with(Vec::is_empty),
                move || el("div").class(styles::NOTHING).text(said),
            ),
            None => items,
        }
    }
}
