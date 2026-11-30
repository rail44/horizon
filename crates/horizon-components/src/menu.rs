//! A menu button: a button that opens a list of things to do, each with
//! the key that does it where there is one, so what can be done is on the
//! page rather than known.
//!
//! The button opens the list on a click, or on Enter, Space or the down
//! arrow; open, the arrows, Home and End move along it, Enter or Space
//! does the item the keys are on, and Escape shuts it. Another key shuts
//! it and goes on to the view, so an item's own key does what it says.
//! What placed it may open it too -- on a right-click, say -- and the
//! keys come to it as it opens.

use std::cell::Cell;
use std::rc::Rc;

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::reactive_graph::effect::Effect;
use horizon_ui::reactive_graph::signal::signal;
use horizon_ui::reactive_graph::traits::{Get, GetUntracked, Set};
use horizon_ui::reactive_graph::wrappers::read::Signal;
use horizon_ui::{
    Callable, Callback, Component, El, each_layout, el, prevent_default, relayout, stop_propagation,
};
use keyboard_types::{Key, NamedKey};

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
        .items { position: absolute; z-index: 60; right: 0; top: 100%; margin-top: var(--u4);
                 padding: var(--u4); border-radius: var(--radius-large);
                 border: var(--line) solid var(--border); background: var(--background);
                 box-shadow: var(--shadow-popup); }
        .items.above { top: auto; bottom: 100%; margin-top: 0; margin-bottom: var(--u4); }
        .item { display: flex; align-items: baseline; justify-content: space-between;
                gap: var(--u24); padding: var(--u4) var(--u8); border-radius: var(--radius);
                white-space: nowrap; color: var(--text); cursor: pointer; }
        .item.active { background: var(--surface-selected); }
        .item.danger { color: var(--danger); }
        .key { color: var(--text-muted); }
    }
    .menu.open .trigger { background: var(--hover); color: var(--text); }
"}
}

/// One thing a menu does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    /// The key that does the same where the menu is, shown beside it.
    pub key: Option<String>,
    /// Whether it ends or takes away something: said in the danger color.
    pub danger: bool,
}

/// What a menu button shows on itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuLabel<'a> {
    /// The icon of three dots, for what more there is to do. (A font's
    /// `⋯` is as wide as the font has it, and where.)
    #[default]
    More,
    /// A word or two.
    Text(&'a str),
}

/// A button that opens a list of `items`.
pub struct MenuButton<'a> {
    pub label: MenuLabel<'a>,
    pub items: Vec<MenuItem>,
    /// Whether the list is open: the keys come to it as it opens.
    pub open: Signal<bool>,
    /// Told the list is to open or shut: a press on the button, a key, a
    /// press outside the list, an item chosen.
    pub on_open_change: Callback<bool>,
    /// Told of each item chosen, by its place among the items.
    pub on_select: Callback<usize>,
    /// What the list stays inside, where the button is in a scrolled
    /// element: the list opens upward where it would pass that element's
    /// end below. With none it always opens downward.
    pub within: Option<El>,
}

impl Component for MenuButton<'_> {
    fn view(self) -> El {
        let MenuButton {
            label,
            items,
            open,
            on_open_change,
            on_select,
            within,
        } = self;
        let count = items.len();
        let set_open = move |to: bool| on_open_change.run(to);
        // The item the keyboard is on while the list is open.
        let (active, set_active) = signal(0usize);
        let (above, set_above) = signal(false);
        let listed: Rc<Cell<Option<El>>> = Rc::default();
        // Whether it has opened and the keys it was given have not come to
        // it yet: they come only before the page is painted, after however
        // many layouts the frame has.
        let opening = Rc::new(Cell::new(false));
        let opened = opening.clone();
        let root = el("div")
            .class(styles::MENU)
            .class_dyn(move || open.get().then_some(styles::OPEN))
            .attr("tabindex", "0");
        Effect::new(move |_| {
            if open.get() {
                set_active.set(0);
                set_above.set(false);
                opened.set(true);
                root.focus();
            }
        });
        let choose = move |index: usize| {
            set_open(false);
            on_select.run(index);
        };
        // The list shuts when the keys go elsewhere: a press outside it.
        // Open, it turns upward where it would pass the end of what it is
        // in.
        let measured = listed.clone();
        each_layout(move |page| {
            if !open.get_untracked() {
                return;
            }
            let focused = page.has_focus_within(root);
            if focused {
                opening.set(false);
            }
            if !focused && !opening.get() {
                set_open(false);
                relayout();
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
        let chosen_by_key = choose;
        root.on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            let space = matches!(&key.key, Key::Character(character) if character == " ");
            let at = active.get_untracked();
            match (&key.key, open.get_untracked()) {
                (Key::Named(NamedKey::Enter | NamedKey::ArrowDown), false) => set_open(true),
                (_, false) if space => set_open(true),
                (Key::Named(NamedKey::ArrowDown), true) => set_active.set((at + 1).min(count - 1)),
                (Key::Named(NamedKey::ArrowUp), true) => set_active.set(at.saturating_sub(1)),
                (Key::Named(NamedKey::Home), true) => set_active.set(0),
                (Key::Named(NamedKey::End), true) => set_active.set(count - 1),
                (Key::Named(NamedKey::Enter), true) => chosen_by_key(at),
                (_, true) if space => chosen_by_key(at),
                (Key::Named(NamedKey::Escape), true) => set_open(false),
                // (Another key shuts it, and is the view's.)
                (_, true) => {
                    set_open(false);
                    return;
                }
                _ => return,
            }
            prevent_default();
            // (An Escape that shut the list is not the view's to act on.)
            stop_propagation();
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
                let list = el("div")
                    .class(styles::ITEMS)
                    .class_dyn(move || above.get().then_some(styles::ABOVE))
                    .children((items.iter().enumerate()).map(|(index, item)| {
                        el("div")
                            .class((styles::ITEM, item.danger.then_some(styles::DANGER)))
                            .class_dyn(move || (active.get() == index).then_some(styles::ACTIVE))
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
                    }));
                listed.set(Some(list));
                list
            },
        )
    }
}
