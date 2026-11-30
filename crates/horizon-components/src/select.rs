//! A select: one of a few named options, shown on a button that opens
//! the list of them.

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::reactive_graph::signal::signal;
use horizon_ui::reactive_graph::traits::{Get, GetUntracked, Set};
use horizon_ui::reactive_graph::wrappers::read::Signal;
use horizon_ui::{
    Callable, Callback, Component, El, each_layout, el, prevent_default, relayout, stop_propagation,
};
use keyboard_types::{Key, NamedKey};

mod styles {
    horizon_ui::css_module! {"
    .select { position: relative; outline: none; font-size: var(--meta-size);
              line-height: var(--meta-line);
        .trigger { display: flex; align-items: center; justify-content: space-between;
                   gap: var(--u8); padding: var(--u4) var(--u8); border-radius: var(--radius);
                   border: var(--line) solid var(--border); background: var(--background);
                   cursor: pointer; }
        .chevron { color: var(--text-muted); }
        .options { position: absolute; z-index: 60; left: 0; right: 0; top: 100%;
                   margin-top: var(--u4); padding: var(--u4); border-radius: var(--radius-large);
                   border: var(--line) solid var(--border); background: var(--background);
                   box-shadow: var(--shadow-popup); }
        .option { padding: var(--u4) var(--u8); border-radius: var(--radius); cursor: pointer; }
        .option.active { background: var(--surface-selected); }
        .option.chosen { font-weight: 600; }
    }
    .select:focus .trigger { border-color: var(--accent); }
"}
}

/// A select over `chosen`, the place of the chosen one among `options`.
pub struct Select {
    pub options: Vec<String>,
    /// The place of the chosen one among the options: the select follows
    /// it.
    pub chosen: Signal<usize>,
    /// Told of each option a person chose.
    pub on_change: Callback<usize>,
}

impl Component for Select {
    fn view(self) -> El {
        let Select {
            options,
            chosen,
            on_change,
        } = self;
        let (open, set_open) = signal(false);
        // The option the keyboard is on while the list is open.
        let (active, set_active) = signal(0usize);
        let count = options.len();
        let root = el("div").class(styles::SELECT).attr("tabindex", "0");
        let choose = move |index: usize| {
            set_open.set(false);
            if index != chosen.get_untracked() {
                on_change.run(index);
            }
        };
        let shown = options.clone();
        let listed = options.clone();
        // The list shuts when the keys go elsewhere: a press outside it.
        each_layout(move |page| {
            if open.get_untracked() && !page.has_focus_within(root) {
                set_open.set(false);
                relayout();
            }
        });
        root.on("keydown", move |event| {
            let DomEventData::KeyDown(key) = &event.data else {
                return;
            };
            let space = matches!(&key.key, Key::Character(character) if character == " ");
            let at = active.get_untracked();
            match (&key.key, open.get_untracked()) {
                (Key::Named(NamedKey::Enter | NamedKey::ArrowDown), false) => {
                    set_active.set(chosen.get_untracked());
                    set_open.set(true);
                }
                (_, false) if space => {
                    set_active.set(chosen.get_untracked());
                    set_open.set(true);
                }
                (Key::Named(NamedKey::ArrowDown), true) => set_active.set((at + 1).min(count - 1)),
                (Key::Named(NamedKey::ArrowUp), true) => set_active.set(at.saturating_sub(1)),
                (Key::Named(NamedKey::Home), true) => set_active.set(0),
                (Key::Named(NamedKey::End), true) => set_active.set(count - 1),
                (Key::Named(NamedKey::Enter), true) => choose(at),
                (_, true) if space => choose(at),
                (Key::Named(NamedKey::Escape), true) => set_open.set(false),
                _ => return,
            }
            prevent_default();
            // (An Escape that shut the list is not the view's to act on.)
            stop_propagation();
        })
        .child(
            el("div")
                .class(styles::TRIGGER)
                .child(
                    el("span")
                        .text_dyn(move || shown.get(chosen.get()).cloned().unwrap_or_default()),
                )
                .child(el("span").class(styles::CHEVRON).text("▾"))
                .on("click", move |_| {
                    set_active.set(chosen.get_untracked());
                    set_open.set(!open.get_untracked());
                }),
        )
        .when(
            move || open.get(),
            move || {
                el("div")
                    .class(styles::OPTIONS)
                    .children((listed.iter().enumerate()).map(|(index, option)| {
                        el("div")
                            .class(styles::OPTION)
                            .class_dyn(move || {
                                (
                                    (active.get() == index).then_some(styles::ACTIVE),
                                    (chosen.get() == index).then_some(styles::CHOSEN),
                                )
                            })
                            .text(option)
                            .on("click", move |_| choose(index))
                    }))
            },
        )
    }
}
