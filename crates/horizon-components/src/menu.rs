//! A menu button: a button that opens a list of things to do, each with
//! the key that does it where there is one, so what can be done is on the
//! page rather than known.
//!
//! The button opens the list on a click, or on Enter, Space or the down
//! arrow; open, the arrows, Home and End move along it, Enter or Space
//! does the item the keys are on, and Escape shuts it. Another key shuts
//! it and goes on to the view, so an item's own key does what it says.
//! Whether it is open is its own: a right-click on the element it is of
//! (`opens_on`) opens it too, and the keys come to it as it opens.

use std::cell::Cell;
use std::rc::Rc;

use horizon_ui::Accessor;
use horizon_ui::Chord;
use horizon_ui::blitz_traits::events::{DomEventData, MouseEventButton};
use horizon_ui::keys::Key;
use horizon_ui::{
    Callback, Component, El, each_layout, el, prevent_default, relayout, stop_propagation,
};
use horizon_ui::{effect, signal};

use super::Icon;

mod styles {
    horizon_ui::css_module! {"
    .menu { position: relative; flex: none; align-self: flex-start; width: fit-content;
            outline: none;
            font-size: var(--meta-size);
            line-height: var(--meta-line);
        .trigger { display: flex; align-items: center; justify-content: center;
                   box-sizing: border-box; min-width: calc(var(--u4) * 5);
                   height: calc(var(--u4) * 5); padding: 0 var(--u4);
                   border-radius: var(--radius); color: var(--text-muted);
                   cursor: pointer; }
        .trigger.more { width: calc(var(--u4) * 5); padding: 0; }
        .trigger:hover { background: var(--hover); color: var(--text); }
    }
    .menu.open .trigger { background: var(--hover); color: var(--text); }
    /* What a menu lists, the menu button's or a context menu's: the surface,
       and one item a line, the one the keys are on in the selected ground. */
    .items { position: absolute; z-index: 60; right: 0; top: 100%; margin-top: var(--u4);
             padding: var(--u4); }
    .items.above { top: auto; bottom: 100%; margin-top: 0; margin-bottom: var(--u4); }
    .items.from-pointer { right: auto; left: 0; }
    .item { display: flex; align-items: baseline; justify-content: space-between;
            gap: var(--u24); padding: var(--u4) var(--u8); border-radius: var(--radius);
            white-space: nowrap; color: var(--text); cursor: pointer; }
    .item.active { background: var(--selected); }
    .item.danger { color: var(--danger); }
    .key { color: var(--text-muted); }
    /* A context menu: the menu button's list, opened where the pointer is,
       on no trigger. */
    .context { position: absolute; z-index: 90; outline: none;
               font-size: var(--meta-size); line-height: var(--meta-line); }
"}
}

/// One thing a menu does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MenuItem {
    pub label: String,
    /// The key that does the same where the menu is, shown beside it.
    pub key: Option<String>,
    /// Whether it ends or takes away something: said in the danger color.
    pub danger: bool,
}

/// An item is what it says and does: another is another row.
impl horizon_ui::Keyed for MenuItem {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
    }
}

/// What a menu button shows on itself.
#[derive(Clone, Copy, Default)]
pub enum MenuLabel {
    /// The icon of three dots, for what more there is to do. (A font's
    /// `⋯` is as wide as the font has it, and where.)
    #[default]
    More,
    /// A word or two.
    Text(Accessor<String>),
}

/// A button that opens a list of `items`.
pub struct MenuButton {
    pub label: MenuLabel,
    pub items: Accessor<Vec<MenuItem>>,
    /// An element a right-click on which opens the list too: the row the
    /// menu is of. The list opens by a press on the button or a key, and
    /// shuts by a press outside it, a key or an item chosen.
    pub opens_on: Option<El>,
    /// Told as the list opens.
    pub on_open: Option<Callback<()>>,
    /// Whether the list is open as the menu is made (as a gallery shows
    /// it).
    pub starts_open: bool,
    /// Told of each item chosen, by its place among the items.
    pub on_select: Callback<usize>,
    /// What the list stays inside, where the button is in a scrolled
    /// element: the list opens upward where it would pass that element's
    /// end below. With none it always opens downward.
    pub within: Option<El>,
}

impl Component for MenuButton {
    fn view(self) -> El {
        let MenuButton {
            label,
            items,
            opens_on,
            on_open,
            starts_open,
            on_select,
            within,
        } = self;
        let count = move || items.with(Vec::len);
        let (open, set_open_now) = signal(starts_open);
        let set_open = move |to: bool| {
            if to
                && !open.get_untracked()
                && let Some(on_open) = on_open
            {
                on_open.run(());
            }
            set_open_now.set(to);
        };
        if let Some(opens_on) = opens_on {
            // (A right-click on the element it is of: on the button's
            // coming up, and no further out, so what holds the row -- a
            // pane's own menu -- does not open too.)
            opens_on.on("pointerup", move |event| {
                let DomEventData::PointerUp(pointer) = &event.data else {
                    return;
                };
                if pointer.button != MouseEventButton::Secondary {
                    return;
                }
                set_open(true);
                prevent_default();
                stop_propagation();
            });
        }
        // The item the keyboard is on while the list is open.
        let (active, set_active) = signal(0usize);
        let (above, set_above) = signal(false);
        let listed: Rc<Cell<Option<El>>> = Rc::default();
        let root = el("div")
            .class(styles::MENU)
            .class(move || open.get().then_some(styles::OPEN))
            .attr("tabindex", "0");
        let choose = move |index: usize| {
            set_open(false);
            on_select.run(index);
        };
        // The list shuts when the keys leave it: a press outside it. (Not
        // before they have come to it: opened, it is given them.)
        let has_keys = root.has_focus_within();
        effect(move |was: Option<bool>| {
            let now = has_keys.get();
            if was == Some(true) && !now && open.get_untracked() {
                set_open(false);
            }
            now
        });
        // Open, it turns upward where it would pass the end of what it is
        // in.
        let measured = listed.clone();
        each_layout(move |page| {
            if !open.get_untracked() {
                return;
            }
            let bounds = (measured.get().and_then(|list| page.bounds(list)))
                .zip(within.and_then(|within| page.bounds(within)));
            if let Some((list, within)) = bounds
                && !above.get_untracked()
                && list.y + list.height > within.y + within.height
            {
                set_above.set(true);
                relayout();
            }
        });
        // Shut, the keys open it; open, they move along it and choose.
        // (An Escape that shut the list is not the view's to act on.)
        let is_open = move || open.get_untracked();
        let at = move || active.get_untracked();
        let chosen_by_key = choose;
        let taken = ["down", "up", "enter", "space", "home", "end", "esc"];
        let keys = vec![
            Key::group("↑/↓", "choose")
                .bind("down", move || match is_open() {
                    true => set_active.set((at() + 1).min(count() - 1)),
                    false => set_open(true),
                })
                .bind_when("up", move || {
                    is_open() && {
                        set_active.set(at().saturating_sub(1));
                        true
                    }
                }),
            Key::group("enter", "open or choose")
                .bind("enter", move || match is_open() {
                    true => chosen_by_key(at()),
                    false => set_open(true),
                })
                .bind("space", move || match is_open() {
                    true => chosen_by_key(at()),
                    false => set_open(true),
                })
                .hidden(),
            Key::group("home/end", "the first or the last")
                .bind_when("home", move || {
                    is_open() && {
                        set_active.set(0);
                        true
                    }
                })
                .bind_when("end", move || {
                    is_open() && {
                        set_active.set(count() - 1);
                        true
                    }
                })
                .hidden(),
            Key::when("esc", "shut", move || {
                is_open() && {
                    set_open(false);
                    true
                }
            })
            .hidden(),
        ];
        let taken: Vec<Chord> = taken
            .iter()
            .filter_map(|chord| Chord::parse(chord))
            .collect();
        root.keys(keys)
            // Open, another key shuts it, and is the view's. (Any key: not
            // one of its own.)
            .on("keydown", move |event| {
                let DomEventData::KeyDown(key) = &event.data else {
                    return;
                };
                if is_open() && !taken.iter().any(|chord| chord.matches(key)) {
                    set_open(false);
                }
            })
            .child(
                match label {
                    MenuLabel::More => el("div")
                        .class((styles::TRIGGER, styles::MORE))
                        .child(Icon::DotsThree),
                    MenuLabel::Text(text) => el("div").class(styles::TRIGGER).text(text),
                }
                // (A press on the button is not one on what it is in.)
                .on("click", move |_| {
                    set_open(!open.get_untracked());
                    stop_propagation();
                }),
            )
            .when(
                move || open.get(),
                move || {
                    // Opened, the list starts on its first item, downward,
                    // and takes the keys.
                    set_active.set(0);
                    set_above.set(false);
                    root.focus();
                    let listed_items =
                        Accessor::from(move || items.get().into_iter().enumerate().collect());
                    let list = el("div")
                        .class(styles::ITEMS)
                        .class(crate::FLOATING)
                        .class(move || above.get().then_some(styles::ABOVE))
                        .children(listed_items.map_keyed(
                            move |item: Accessor<(usize, MenuItem)>| {
                                let (index, item) = item.get();
                                el("div")
                                    .class((styles::ITEM, item.danger.then_some(styles::DANGER)))
                                    .class(move || {
                                        (active.get() == index).then_some(styles::ACTIVE)
                                    })
                                    .child(el("span").text(&item.label))
                                    .child(
                                        el("span")
                                            .class(styles::KEY)
                                            .text(item.key.as_deref().unwrap_or_default()),
                                    )
                                    .on("pointermove", move |_| set_active.set(index))
                                    .on("click", move |_| {
                                        choose(index);
                                        stop_propagation();
                                    })
                            },
                        ));
                    listed.set(Some(list));
                    list
                },
            )
    }
}

/// A list of things to do, opened where the pointer is by a right-click on
/// what it is of (a context menu). It has no trigger: the shell opens it,
/// and takes it away once it says it is shut.
///
/// Its keys are the menu button's list's: the arrows, Home and End move,
/// Enter or Space does the item the keys are on, and Escape shuts it.
/// Another key shuts it too, and is not taken. A press outside it shuts
/// it, as the keys leaving it does.
pub struct ContextMenu {
    pub items: Accessor<Vec<MenuItem>>,
    /// Where its top left corner goes, in page pixels.
    pub at: (f32, f32),
    /// What it stays inside: it is moved up and left where it would pass
    /// that element's end.
    pub within: Option<El>,
    /// Told of the item chosen, by its place among the items.
    pub on_select: Callback<usize>,
    /// Told when it is shut without an item chosen.
    pub on_close: Callback<()>,
}

impl Component for ContextMenu {
    fn view(self) -> El {
        let ContextMenu {
            items,
            at,
            within,
            on_select,
            on_close,
        } = self;
        let count = move || items.with(Vec::len);
        let (active, set_active) = signal(0usize);
        let (above, set_above) = signal(false);
        let (left, set_left) = signal(0f32);
        let choose = move |index: usize| on_select.run(index);
        let close = move || on_close.run(());
        let root = el("div")
            .class(styles::CONTEXT)
            .style("left", move || format!("{}px", at.0 + left.get()))
            .style("top", move || format!("{}px", at.1))
            .attr("tabindex", "0");
        // Shut when the keys leave it: a press outside it.
        let has_keys = root.has_focus_within();
        effect(move |was: Option<bool>| {
            let now = has_keys.get();
            if was == Some(true) && !now {
                close();
            }
            now
        });
        let listed = Accessor::from(move || items.get().into_iter().enumerate().collect());
        let list = el("div")
            .class(styles::ITEMS)
            .class(styles::FROM_POINTER)
            .class(crate::FLOATING)
            .class(move || above.get().then_some(styles::ABOVE))
            .children(listed.map_keyed(move |item: Accessor<(usize, MenuItem)>| {
                let (index, item) = item.get();
                let row = el("div")
                    .class((styles::ITEM, item.danger.then_some(styles::DANGER)))
                    .class(move || (active.get() == index).then_some(styles::ACTIVE))
                    .child(el("span").text(&item.label));
                // (No key where none does the same.)
                match &item.key {
                    Some(key) => row.child(el("span").class(styles::KEY).text(key)),
                    None => row,
                }
                .on("pointermove", move |_| set_active.set(index))
                .on("click", move |_| {
                    choose(index);
                    stop_propagation();
                })
            }));
        // The menu button's list: turned above the pointer where it would
        // pass the end of what it is in, and moved left where it would pass
        // that element's side.
        each_layout(move |page| {
            let (Some(menu), Some(within)) = (
                page.bounds(list),
                within.and_then(|within| page.bounds(within)),
            ) else {
                return;
            };
            if !above.get_untracked() && menu.y + menu.height > within.y + within.height {
                set_above.set(true);
                relayout();
                return;
            }
            let beyond = (menu.x + menu.width) - (within.x + within.width);
            let moved_left = (f64::from(left.get_untracked()) - beyond).min(0.);
            if beyond > 0. && (moved_left - f64::from(left.get_untracked())).abs() > 0.5 {
                set_left.set(moved_left as f32);
                relayout();
            }
        });
        // The keys, as the menu button's list takes them.
        let at = move || active.get_untracked();
        let chosen_by_key = choose;
        let taken = ["down", "up", "enter", "space", "home", "end", "esc"];
        let keys = vec![
            Key::group("↑/↓", "choose")
                .bind("down", move || {
                    set_active.set((at() + 1).min(count().saturating_sub(1)))
                })
                .bind("up", move || set_active.set(at().saturating_sub(1))),
            Key::group("enter", "choose")
                .bind("enter", move || chosen_by_key(at()))
                .bind("space", move || chosen_by_key(at()))
                .hidden(),
            Key::group("home/end", "the first or the last")
                .bind("home", move || set_active.set(0))
                .bind("end", move || set_active.set(count().saturating_sub(1)))
                .hidden(),
            Key::when("esc", "shut", move || {
                close();
                true
            })
            .hidden(),
        ];
        let taken: Vec<Chord> = taken
            .iter()
            .filter_map(|chord| Chord::parse(chord))
            .collect();
        root.keys(keys)
            // Another key shuts it, and is not taken.
            .on("keydown", move |event| {
                let DomEventData::KeyDown(key) = &event.data else {
                    return;
                };
                if !taken.iter().any(|chord| chord.matches(key)) {
                    close();
                }
            })
            .child(list)
            .focus()
    }
}
