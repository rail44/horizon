//! The theme settings: the seed the theme is derived from, each part of
//! it on a control, applied as it is changed and written to the config
//! file only by Save. Below, the colors derived from it.
//!
//! The seed is the shell's: read from it when the view is made, handed
//! to it to draw as it changes, and handed to it to save
//! (`horizon:ui/theme`). What a seed is, and the colors one comes to, are
//! `horizon-theme`'s.

use horizon_ui::{Accessor, Setter};
use std::rc::Rc;

use horizon_components::{Button, ButtonKind, ColorPicker, Range, Select, Slider};
use horizon_theme::scheme::{Scheme, TEXT_CONTRAST_FLOOR, scheme_from};
use horizon_theme::seed::{AccentValue, HueSlot, Seed};
use horizon_ui::guest::bindings::horizon::ui::theme as host;
use horizon_ui::signal;
use horizon_ui::{Callback, Component, El, el};

mod styles {
    horizon_ui::css_module! {"
    .theme-settings { height: 100%; overflow-y: scroll; outline: none; box-sizing: border-box;
                      display: flex; flex-direction: column; gap: var(--u24);
                      padding: var(--u16); background: var(--background);
                      color: var(--text); font-family: var(--font-family);
                      font-size: var(--body-size); line-height: var(--body-line);
        .header { display: flex; flex-direction: column; gap: var(--u4); }
        .top { display: flex; align-items: center; justify-content: space-between; }
        .heading { font-size: var(--t2-size); line-height: var(--t2-line); }
        .right { display: flex; align-items: center; gap: var(--u8); }
        .save { flex: none; }
        .small { font-size: var(--micro-size); line-height: var(--micro-line);
                 color: var(--text-muted); }
        .path { color: var(--text-subtle); }
        .section { display: flex; flex-direction: column; gap: var(--u12); }
        .section-title { font-size: var(--meta-size); line-height: var(--meta-line);
                         color: var(--text-muted); }
        .row { display: flex; flex-wrap: wrap; align-items: flex-start; gap: var(--u16); }
        .labeled { display: flex; flex-direction: column; gap: var(--u4); }
        .inline { display: flex; align-items: center; gap: var(--u8); }
        .accent .select { width: 140px; }
        .contrast .slider { width: 220px; }
        .group { display: flex; flex-direction: column; gap: var(--u4); }
        .chips { display: flex; flex-wrap: wrap; gap: var(--u8); }
        .chip { display: flex; flex-direction: column; align-items: center; gap: var(--u4); }
        .chip .color-of { width: var(--u28); height: 20px; box-sizing: border-box;
                          border-radius: 3px; border: var(--line) solid var(--border); }
    }
"}
}

/// The accent's choices: the six hues by name, then a color of its own.
const ACCENT_OPTIONS: [&str; 7] = [
    "red", "green", "yellow", "blue", "magenta", "cyan", "custom",
];
/// The choice that is a color of its own.
const CUSTOM_CHOICE: usize = ACCENT_OPTIONS.len() - 1;
/// The slider's top: past it the text hardly changes.
const CONTRAST_MAX: f64 = 15.;

/// A group of the derived colors: its title, and rows of named colors.
type Swatches = (&'static str, Vec<Vec<(&'static str, u32)>>);

/// A change of the seed: what every control calls.
type Change = Rc<dyn Fn(&dyn Fn(&mut Seed))>;

/// Where a hue slot is among the accent's choices.
fn slot_choice(slot: HueSlot) -> usize {
    HueSlot::ALL
        .iter()
        .position(|other| *other == slot)
        .unwrap_or(0)
}

/// The hue slot at one of the accent's choices, or the last where the
/// choice is past them.
fn slot_at(choice: usize) -> HueSlot {
    HueSlot::ALL[choice.min(HueSlot::ALL.len() - 1)]
}

/// A seed as the boundary carries it.
fn carried(seed: &Seed) -> host::Seed {
    host::Seed {
        surface_base: seed.surface_base,
        hues: seed.hues.to_vec(),
        accent: match seed.accent {
            AccentValue::Slot(slot) => host::Accent::Hue(slot_choice(slot) as u8),
            AccentValue::Hex(color) => host::Accent::Color(color),
        },
        text_contrast: seed.text_contrast,
    }
}

/// The seed the shell's theme has now.
fn current() -> Seed {
    let (carried, _) = host::theme();
    let mut hues = [0; 6];
    for (hue, carried) in hues.iter_mut().zip(&carried.hues) {
        *hue = *carried;
    }
    Seed {
        surface_base: carried.surface_base,
        hues,
        accent: match carried.accent {
            host::Accent::Hue(place) => AccentValue::Slot(slot_at(place as usize)),
            host::Accent::Color(color) => AccentValue::Hex(color),
        },
        text_contrast: Seed::clamp_contrast(carried.text_contrast),
    }
}

fn rgb(packed: u32) -> [u8; 3] {
    [(packed >> 16) as u8, (packed >> 8) as u8, packed as u8]
}

fn packed([r, g, b]: [u8; 3]) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// The derived colors, in groups of rows of named swatches.
fn swatches(scheme: &Scheme) -> Vec<Swatches> {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    const BRIGHT: [&str; 8] = [
        "bright black",
        "bright red",
        "bright green",
        "bright yellow",
        "bright blue",
        "bright magenta",
        "bright cyan",
        "bright white",
    ];
    let ansi = |names: [&'static str; 8], from: usize| {
        (names.into_iter().enumerate())
            .map(|(index, name)| (name, scheme.ansi[from + index]))
            .collect::<Vec<_>>()
    };
    vec![
        ("ANSI 16", vec![ansi(NAMES, 0), ansi(BRIGHT, 8)]),
        (
            "Text",
            vec![vec![
                ("primary", scheme.foreground),
                ("muted", scheme.text_muted),
                ("subtle", scheme.text_subtle),
            ]],
        ),
        (
            "Surfaces + borders",
            vec![vec![
                ("panel", scheme.surface_panel),
                ("chrome", scheme.surface_chrome),
                ("selected", scheme.surface_selected),
                ("raised", scheme.surface_raised),
                ("border", scheme.border),
            ]],
        ),
        (
            "Semantic",
            vec![vec![
                ("danger", scheme.danger),
                ("warning", scheme.warning),
                ("success", scheme.success),
                ("info", scheme.info),
            ]],
        ),
        (
            "Diff",
            vec![vec![
                ("added bg", scheme.diff_added_surface),
                ("added text", scheme.diff_added_text),
                ("removed bg", scheme.diff_removed_surface),
                ("removed text", scheme.diff_removed_text),
            ]],
        ),
    ]
}

fn labeled(label: &str, control: El) -> El {
    el("div")
        .class(styles::LABELED)
        .child(el("div").class(styles::SMALL).text(label))
        .child(control)
}

/// What every part of the view shares: the seed, a change of it that each
/// control calls, whether it is unsaved, and what the last save said.
#[derive(Clone)]
struct Shared {
    seed: Accessor<Seed>,
    dirty: Accessor<bool>,
    set_dirty: Setter<bool>,
    status: Accessor<Option<String>>,
    set_status: Setter<Option<String>>,
    change: Change,
}

/// Builds the view over the theme's seed as it is now.
pub fn view() -> El {
    let (seed, set_seed) = signal(current());
    let (dirty, set_dirty) = signal(false);
    let (status, set_status) = signal(None::<String>);
    // A change of any control: the seed changed, and the theme of it
    // applied. Each control shows what the seed says.
    let change = move |change: &dyn Fn(&mut Seed)| {
        set_seed.update(|seed| change(seed));
        set_dirty.set(true);
        set_status.set(None);
        host::apply(&carried(&seed.get_untracked()));
    };
    let shared = Shared {
        seed,
        dirty,
        set_dirty,
        status,
        set_status,
        change: Rc::new(change),
    };

    let seed_section = seed_section(shared.clone());
    let header = header(shared.clone());
    let preview = preview(shared);

    el("div")
        .class(styles::THEME_SETTINGS)
        .attr("tabindex", "0")
        .child(header)
        .child(seed_section)
        .child(preview)
}

/// Builds the header: the heading, the unsaved mark and the Save button
/// beside it, then the path of the config file and, once a save has been
/// tried, how it went.
fn header(shared: Shared) -> El {
    let dirty = shared.dirty;
    let status = shared.status;
    let path = host::path()
        .unwrap_or_else(|| "no config path resolved (HOME/XDG_CONFIG_HOME unset)".to_string());
    el("div")
        .class(styles::HEADER)
        .child(
            el("div")
                .class(styles::TOP)
                .child(el("div").class(styles::HEADING).text("Theme Settings"))
                .child(
                    el("div")
                        .class(styles::RIGHT)
                        .when(
                            move || dirty.get(),
                            || {
                                el("div")
                                    .class((styles::SMALL, "unsaved"))
                                    .text("● unsaved changes")
                            },
                        )
                        .child(save_button(shared)),
                ),
        )
        .child(el("div").class((styles::SMALL, styles::PATH)).text(&path))
        .when(
            move || status.get().is_some(),
            move || {
                el("div")
                    .class((styles::SMALL, "status"))
                    .text(move || status.get().unwrap_or_default())
            },
        )
}

/// Builds the Save button, whose press has the shell write the seed and
/// the view say how that went.
fn save_button(shared: Shared) -> El {
    let seed = shared.seed;
    let set_dirty = shared.set_dirty;
    let set_status = shared.set_status;
    Button {
        label: "Save".into(),
        kind: ButtonKind::Primary,
        on_press: Some(Callback::new(move |()| {
            // The shell writes it, and says how that went when it has.
            let saving = carried(&seed.get_untracked());
            horizon_ui::guest::spawn(async move {
                match host::save(saving).await {
                    Ok(path) => {
                        set_dirty.set(false);
                        set_status.set(Some(format!("Saved to {path}")));
                    }
                    Err(error) => set_status.set(Some(format!("Save failed: {error}"))),
                }
            });
        })),
        ..Default::default()
    }
    .class(styles::SAVE)
}

/// Builds the seed's section: the surface base, a picker for each hue, the
/// accent and the text contrast, each labeled.
fn seed_section(shared: Shared) -> El {
    el("div")
        .class(styles::SECTION)
        .child(el("div").class(styles::SECTION_TITLE).text("Seed"))
        .child(
            el("div")
                .class(styles::ROW)
                .child(labeled("Surface Base", surface_picker(shared.clone()))),
        )
        .child(hue_pickers(shared.clone()))
        .child(labeled("Accent", accent_choice(shared.clone())))
        .child(labeled("Text Contrast", contrast_slider(shared)))
}

/// Builds the picker of the seed's surface base.
fn surface_picker(shared: Shared) -> El {
    let seed = shared.seed;
    let change = shared.change;
    ColorPicker {
        value: Accessor::from(move || rgb(seed.get().surface_base)),
        on_change: Callback::new(move |color| {
            change(&|seed| seed.surface_base = packed(color));
        }),
    }
    .view()
}

/// Builds the pickers of the seed's hues, each labeled, in a row.
fn hue_pickers(shared: Shared) -> El {
    let seed = shared.seed;
    let hues = el("div").class(styles::ROW);
    for slot in HueSlot::ALL {
        let change = shared.change.clone();
        let control = ColorPicker {
            value: Accessor::from(move || rgb(seed.get().hue(slot))),
            on_change: Callback::new(move |color| {
                change(&|seed| *seed = seed.with_hue(slot, packed(color)));
            }),
        }
        .view();
        hues.child(labeled(slot.label(), control));
    }
    hues
}

/// Builds the accent's control: one of the hues by name, or a color of its
/// own, which has its picker only while it is the choice.
fn accent_choice(shared: Shared) -> El {
    let seed = shared.seed;
    let change = shared.change;
    let chosen = Accessor::from(move || match seed.get().accent {
        AccentValue::Slot(slot) => slot_choice(slot),
        AccentValue::Hex(_) => CUSTOM_CHOICE,
    });
    let custom = Accessor::from(move || {
        let seed = seed.get();
        rgb(match seed.accent {
            AccentValue::Hex(color) => color,
            AccentValue::Slot(slot) => seed.hue(slot),
        })
    });
    let options = ACCENT_OPTIONS.map(String::from).to_vec();
    let by_name = change.clone();
    let accent_select = Select {
        options: options.into(),
        chosen,
        on_change: Callback::new(move |index: usize| {
            let accent = match HueSlot::ALL.get(index) {
                Some(slot) => AccentValue::Slot(*slot),
                None => AccentValue::Hex(packed(custom.get_untracked())),
            };
            by_name(&|seed| seed.accent = accent);
        }),
    };
    let by_color = change;
    el("div")
        .class((styles::INLINE, styles::ACCENT))
        .child(accent_select)
        .when(
            move || chosen.get() == CUSTOM_CHOICE,
            move || {
                let change = by_color.clone();
                ColorPicker {
                    value: custom,
                    on_change: Callback::new(move |color| {
                        change(&|seed| seed.accent = AccentValue::Hex(packed(color)));
                    }),
                }
                .view()
            },
        )
}

/// Builds the slider of the seed's text contrast, with what it is at.
fn contrast_slider(shared: Shared) -> El {
    let seed = shared.seed;
    let change = shared.change;
    let contrast = Accessor::from(move || seed.get().text_contrast);
    let range = Range {
        min: TEXT_CONTRAST_FLOOR,
        max: CONTRAST_MAX,
        step: 0.1,
    };
    let slider = Slider {
        value: contrast,
        range,
        on_change: Callback::new(move |value| {
            change(&|seed| seed.text_contrast = Seed::clamp_contrast(value));
        }),
    };
    el("div")
        .class((styles::INLINE, styles::CONTRAST))
        .child(slider)
        .child(
            el("div")
                .class(styles::SMALL)
                .text(move || format!("{:.1}", contrast.get())),
        )
}

/// Builds the preview of the derived colors, which follow the seed: what it
/// comes to is what the shell draws of it.
fn preview(shared: Shared) -> El {
    let seed = shared.seed;
    el("div")
        .class(styles::SECTION)
        .child(el("div").class(styles::SECTION_TITLE).text("Preview"))
        .children(
            Accessor::from(move || swatches(&scheme_from(&seed.get().to_written()))).map_keyed(
                |item| {
                    let (title, rows) = &item.get();
                    let chip = |(name, color): &(&str, u32)| {
                        let color = format!("background: #{color:06x}");
                        el("div")
                            .class(styles::CHIP)
                            .child(el("div").class(styles::COLOR_OF).attr("style", &color))
                            .child(el("div").class(styles::SMALL).text(*name))
                    };
                    el("div")
                        .class(styles::GROUP)
                        .child(el("div").class(styles::SECTION_TITLE).text(*title))
                        .children((rows.iter()).map(|row| {
                            el("div")
                                .class(styles::CHIPS)
                                .children(row.iter().map(chip))
                        }))
                },
            ),
        )
}
