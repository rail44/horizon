//! A menu: a list of things to do, each with the key that does it where
//! there is one, so what can be done is on the page rather than known. A
//! menu button opens the list from a button; a context menu opens it where
//! the pointer is, with no button.
//!
//! The button opens the list on a click, or on Enter, Space or the down
//! arrow; open, the arrows, Home and End move along it, Enter or Space
//! does the item the keys are on, and Escape shuts it. Another key shuts
//! it and goes on to the view, so an item's own key does what it says.
//! Whether a button's list is open is its own: a right-click on the
//! element it is of (`opens_on`) opens it too, and the keys come to it as
//! it opens.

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
    /* The list a menu opens: the surface, and one item a line, the one the
       keys are on in the selected ground. */
    .items { position: absolute; z-index: 60; right: 0; top: 100%; margin-top: var(--u4);
             padding: var(--u4); outline: none; }
    .items.above { top: auto; bottom: 100%; margin-top: 0; margin-bottom: var(--u4); }
    .items.from-pointer { right: auto; left: 0; }
    .item { display: flex; align-items: baseline; justify-content: space-between;
            gap: var(--u24); padding: var(--u4) var(--u8); border-radius: var(--radius);
            white-space: nowrap; color: var(--text); cursor: pointer; }
    .item.active { background: var(--selected); }
    .item.danger { color: var(--danger); }
    .key { color: var(--text-muted); }
    /* A context menu: the list at the pointer, with no button. */
    .context { position: absolute; z-index: 90;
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

/// Where a list is from: the right edge of the place it is put, under a
/// menu button's trigger, or the left, at a context menu's pointer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    End,
    Start,
}

/// The list a menu opens: the surface, the items, the one the keys are on,
/// and the keys while it has them. It takes the keys as it is made. What
/// places it says where it is; it turns above its place where it would
/// pass the end of what it is in.
struct MenuList {
    items: Accessor<Vec<MenuItem>>,
    align: Align,
    /// What it stays inside: it turns above where it would pass its end.
    within: Option<El>,
    /// Told of the item chosen, by its place among the items.
    on_select: Callback<usize>,
    /// Told when it is shut without one: Escape, another key, or the keys
    /// leaving it.
    on_close: Callback<()>,
}

impl Component for MenuList {
    fn view(self) -> El {
        let MenuList {
            items,
            align,
            within,
            on_select,
            on_close,
        } = self;
        let count = move || items.with(Vec::len);
        let (active, set_active) = signal(0usize);
        let (above, set_above) = signal(false);
        let choose = move |index: usize| on_select.run(index);
        let close = move || on_close.run(());
        let listed = Accessor::from(move || items.get().into_iter().enumerate().collect());
        let root = el("div")
            .class(styles::ITEMS)
            .class(crate::FLOATING)
            .class((align == Align::Start).then_some(styles::FROM_POINTER))
            .class(move || above.get().then_some(styles::ABOVE))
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
        // Turned upward where it would pass the end of what it is in.
        each_layout(move |page| {
            let bounds = page
                .bounds(root)
                .zip(within.and_then(|within| page.bounds(within)));
            if let Some((list, within)) = bounds
                && !above.get_untracked()
                && list.y + list.height > within.y + within.height
            {
                set_above.set(true);
                relayout();
            }
        });
        // The keys: the arrows, Home and End move, Enter or Space does the
        // item the keys are on, Escape shuts it; another key shuts it and
        // is not taken.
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
            .on("keydown", move |event| {
                let DomEventData::KeyDown(key) = &event.data else {
                    return;
                };
                if !taken.iter().any(|chord| chord.matches(key)) {
                    close();
                }
            })
            .children(listed.map_keyed(move |item: Accessor<(usize, MenuItem)>| {
                let (index, item) = item.get();
                el("div")
                    .class((styles::ITEM, item.danger.then_some(styles::DANGER)))
                    .class(move || (active.get() == index).then_some(styles::ACTIVE))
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
            }))
            .focus()
    }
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
        let root = el("div")
            .class(styles::MENU)
            .class(move || open.get().then_some(styles::OPEN))
            .attr("tabindex", "0");
        // Shut, the keys open the list; open, the list has them.
        root.keys(move || match open.get() {
            true => Vec::new(),
            false => vec![
                Key::group("↑/↓", "choose").bind("down", move || set_open(true)),
                Key::group("enter", "open or choose")
                    .bind("enter", move || set_open(true))
                    .bind("space", move || set_open(true))
                    .hidden(),
            ],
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
            move || MenuList {
                items,
                align: Align::End,
                within,
                on_select: Callback::new(move |index| {
                    set_open(false);
                    root.focus();
                    on_select.run(index);
                }),
                on_close: Callback::new(move |()| {
                    set_open(false);
                    root.focus();
                }),
            },
        )
    }
}

/// A list of things to do, opened where the pointer is by a right-click on
/// what it is of (a context menu). It has no trigger: the shell opens it,
/// and takes it away once it says it is shut. Its list is the menu
/// button's, from the pointer rather than from a trigger.
pub struct ContextMenu {
    pub items: Accessor<Vec<MenuItem>>,
    /// Where its top left corner goes, in page pixels.
    pub at: (f32, f32),
    /// What it stays inside: it turns above where it would pass its end,
    /// and is moved left where it would pass its side.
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
        let (left, set_left) = signal(0f32);
        let root = el("div")
            .class(styles::CONTEXT)
            .style("left", move || format!("{}px", at.0 + left.get()))
            .style("top", move || format!("{}px", at.1));
        let list = MenuList {
            items,
            align: Align::Start,
            within,
            on_select,
            on_close,
        }
        .view();
        // Moved left where it would pass the side of what it is in.
        each_layout(move |page| {
            let bounds = page
                .bounds(list)
                .zip(within.and_then(|within| page.bounds(within)));
            let Some((list, within)) = bounds else {
                return;
            };
            let beyond = (list.x + list.width) - (within.x + within.width);
            let moved_left = (f64::from(left.get_untracked()) - beyond).min(0.);
            if beyond > 0. && (moved_left - f64::from(left.get_untracked())).abs() > 0.5 {
                set_left.set(moved_left as f32);
                relayout();
            }
        });
        root.child(list)
    }
}
