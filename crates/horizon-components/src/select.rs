//! A select: one of a few named options, shown on a button that opens
//! the list of them.

use horizon_ui::Accessor;
use horizon_ui::keys::Key;
use horizon_ui::{Callback, Component, El, el};
use horizon_ui::{effect, signal};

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
    pub options: Accessor<Vec<String>>,
    /// The place of the chosen one among the options: the select follows
    /// it.
    pub chosen: Accessor<usize>,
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
        let count = move || options.with(Vec::len);
        let root = el("div").class(styles::SELECT).attr("tabindex", "0");
        let choose = move |index: usize| {
            set_open.set(false);
            if index != chosen.get_untracked() {
                on_change.run(index);
            }
        };
        // The list shuts when the keys leave it: a press outside it.
        let has_keys = root.has_focus_within();
        effect(move |was: Option<bool>| {
            let now = has_keys.get();
            if was == Some(true) && !now && open.get_untracked() {
                set_open.set(false);
            }
            now
        });
        // Shut, the list opens on the one chosen; open, the keys move
        // along it and choose. (An Escape that shut the list is not the
        // view's to act on.)
        let opens = move || {
            set_active.set(chosen.get_untracked());
            set_open.set(true);
        };
        let is_open = move || open.get_untracked();
        let at = move || active.get_untracked();
        root.keys(vec![
            Key::group("↑/↓", "choose")
                .bind("down", move || match is_open() {
                    true => set_active.set((at() + 1).min(count() - 1)),
                    false => opens(),
                })
                .bind_when("up", move || {
                    is_open() && {
                        set_active.set(at().saturating_sub(1));
                        true
                    }
                }),
            Key::group("enter", "open or choose")
                .bind("enter", move || match is_open() {
                    true => choose(at()),
                    false => opens(),
                })
                .bind("space", move || match is_open() {
                    true => choose(at()),
                    false => opens(),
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
                    set_open.set(false);
                    true
                }
            })
            .hidden(),
        ])
        .child(
            el("div")
                .class(styles::TRIGGER)
                .child(el("span").text(move || {
                    options.with(|options| options.get(chosen.get()).cloned().unwrap_or_default())
                }))
                .child(el("span").class(styles::CHEVRON).text("▾"))
                .on("click", move |_| {
                    set_active.set(chosen.get_untracked());
                    set_open.set(!open.get_untracked());
                }),
        )
        .when(
            move || open.get(),
            move || {
                el("div").class(styles::OPTIONS).children(
                    Accessor::from(move || options.get().into_iter().enumerate().collect())
                        .map_keyed(move |option: Accessor<(usize, String)>| {
                            let (index, option) = option.get();
                            el("div")
                                .class(styles::OPTION)
                                .class(move || {
                                    (
                                        (active.get() == index).then_some(styles::ACTIVE),
                                        (chosen.get() == index).then_some(styles::CHOSEN),
                                    )
                                })
                                .text(option)
                                .on("click", move |_| choose(index))
                        }),
                )
            },
        )
    }
}
