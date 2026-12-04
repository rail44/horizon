//! Horizon's theme and its type scale as CSS
//! variables.
//!
//! The colors are `horizon-theme`'s scheme for a config, and the
//! measurements its `spec`. A view's CSS names the variables; a
//! change of theme or of font size is a new set of them on the element the
//! views are under.

use horizon_config::{RawConfig, RawThemeAnsiConfig, RawThemeConfig};
use horizon_theme::spec::{
    self, BAND_TINT, CARD_SENT_TINT, CARD_TINT, CHIP_TINT, DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE,
    SELECTION_TINT,
};
use horizon_theme::written::{Written, WrittenAnsi};
use horizon_theme::{palette, scheme};
use horizon_ui::{El, el};

/// The keys of `[theme]` a seed has. (`text_contrast` and `[theme.ansi]`
/// are fields of the configuration's own.)
const SEED_KEYS: [&str; 2] = ["surface_base", "accent"];

/// The seed a configuration file's `[theme]` has written. A key the seed
/// does not have is said so on stderr and left out.
pub fn written(theme: &RawThemeConfig) -> Written {
    for key in unrecognized(theme) {
        eprintln!(
            "[theme]: unrecognized key {key:?}, ignoring (see config.example.toml for the recognized names)"
        );
    }
    Written {
        surface_base: theme.colors.get("surface_base").cloned(),
        accent: theme.colors.get("accent").cloned(),
        text_contrast: theme.text_contrast,
        ansi: WrittenAnsi {
            red: theme.ansi.red.clone(),
            green: theme.ansi.green.clone(),
            yellow: theme.ansi.yellow.clone(),
            blue: theme.ansi.blue.clone(),
            magenta: theme.ansi.magenta.clone(),
            cyan: theme.ansi.cyan.clone(),
        },
    }
}

/// The keys of `[theme]` that no seed has, in order.
fn unrecognized(theme: &RawThemeConfig) -> Vec<&String> {
    let mut unrecognized: Vec<&String> = (theme.colors.keys())
        .filter(|key| !SEED_KEYS.contains(&key.as_str()))
        .collect();
    unrecognized.sort();
    unrecognized
}

/// A configuration file's `[theme]` with `written` in it.
pub fn theme_of(written: Written) -> RawThemeConfig {
    let colors = [
        ("surface_base", written.surface_base),
        ("accent", written.accent),
    ];
    RawThemeConfig {
        ansi: RawThemeAnsiConfig {
            red: written.ansi.red,
            green: written.ansi.green,
            yellow: written.ansi.yellow,
            blue: written.ansi.blue,
            magenta: written.ansi.magenta,
            cyan: written.ansi.cyan,
        },
        text_contrast: written.text_contrast,
        colors: (colors.into_iter())
            .filter_map(|(key, value)| Some((key.to_string(), value?)))
            .collect(),
    }
}

/// A terminal's colors, font and row height.
#[derive(Clone, Debug)]
pub struct TerminalLook {
    /// The sixteen colors a program names by number.
    pub ansi: [[u8; 3]; 16],
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    pub selection: [u8; 3],
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f64,
}

#[derive(Clone)]
pub struct Theme {
    scheme: scheme::Scheme,
    pub font_size: f32,
    pub font_family: String,
}

impl Theme {
    pub fn from_config(raw: &RawConfig) -> Self {
        Self {
            scheme: scheme::scheme_from(&written(&raw.theme)),
            font_size: raw.terminal.font_size.unwrap_or(DEFAULT_FONT_SIZE),
            font_family: (raw.ui.font_family.clone())
                .unwrap_or_else(|| DEFAULT_FONT_FAMILY.to_string()),
        }
    }

    /// The theme of the config file on this machine.
    pub fn of_this_machine() -> Self {
        Self::from_config(horizon_config::load())
    }

    /// The colors themselves, packed.
    pub fn scheme(&self) -> &scheme::Scheme {
        &self.scheme
    }

    /// The theme with no config file.
    pub fn built_in() -> Self {
        Self::from_config(&RawConfig::default())
    }

    /// A measurement designed at the reference body size, at this size:
    /// `horizon-theme`'s `spec::scaled`.
    pub fn scaled(&self, at_reference: f32) -> f32 {
        spec::scaled(at_reference, self.font_size)
    }

    /// What a terminal takes of the theme.
    pub fn terminal(&self) -> TerminalLook {
        let rgb = |color: u32| [(color >> 16) as u8, (color >> 8) as u8, color as u8];
        TerminalLook {
            ansi: self.scheme.ansi.map(rgb),
            foreground: rgb(self.scheme.foreground),
            background: rgb(self.scheme.background),
            cursor: rgb(self.scheme.cursor),
            // `theme::terminal_selection` is the accent; it is drawn here
            // as a tint of it, the text over it staying as it is.
            selection: rgb(palette::blend(
                self.scheme.background,
                self.scheme.accent,
                0.3,
            )),
            font_family: self.font_family.clone(),
            font_size: self.font_size,
            // A row is 18 px at 13.
            line_height: (self.font_size * 18. / 13.).round() as f64,
        }
    }

    /// Every variable, as the declarations of a `style` attribute.
    pub fn variables(&self) -> String {
        let scheme = &self.scheme;
        let mut out = String::new();
        let mut color = |name: &str, value: u32| {
            out += &format!("--{name}: {}; ", palette::hex(value));
        };
        let tint = |tone: u32, alpha: f32| palette::blend(scheme.background, tone, alpha);
        color("background", scheme.background);
        color("text", scheme.foreground);
        color("text-muted", scheme.text_muted);
        color("text-subtle", scheme.text_subtle);
        color("accent", scheme.accent);
        color("danger", scheme.danger);
        color("warning", scheme.warning);
        color("success", scheme.success);
        color("info", scheme.info);
        color("border", scheme.border);
        // Grounds and lines, by what they are for (the scheme's ladder of
        // surfaces is how they are worked out, not what a view reads).
        color("code", scheme.surface_panel);
        color("border-subtle", scheme.surface_chrome);
        color("selected", scheme.surface_selected);
        color("diff-added-surface", scheme.diff_added_surface);
        color("diff-added-text", scheme.diff_added_text);
        color("diff-removed-surface", scheme.diff_removed_surface);
        color("diff-removed-text", scheme.diff_removed_text);
        // A band (a message sent in), and text selected.
        color("band", tint(scheme.foreground, BAND_TINT));
        color("selection", tint(scheme.accent, SELECTION_TINT));
        // A card, and a card the owner sent.
        color("card", tint(scheme.foreground, CARD_TINT));
        color("card-sent", tint(scheme.accent, CARD_SENT_TINT));
        // A chip in each tone: its tint, and the tone made readable on it
        // (a chip).
        for (name, tone) in [
            ("muted", scheme.text_muted),
            ("accent", scheme.accent),
            ("danger", scheme.danger),
            ("warning", scheme.warning),
            ("success", scheme.success),
            ("info", scheme.info),
        ] {
            let surface = tint(tone, CHIP_TINT);
            color(&format!("chip-{name}-surface"), surface);
            color(
                &format!("chip-{name}-text"),
                palette::contrast_snap(tone, surface),
            );
        }
        // The tab strip's track, and an unselected tab's label made
        // readable on it.
        let track = palette::blend(scheme.surface_chrome, scheme.surface_panel, 0.5);
        color("tab-track", track);
        color("tab-text", palette::contrast_snap(scheme.text_muted, track));
        // What is written on the accent itself: a primary button's label.
        color("on-accent", palette::primary_foreground_for(scheme.accent));
        // What an element is in a state: under the pointer, with the keys,
        // not to be used. (Under the pointer, a control and a row alike.)
        color("hover", scheme.hover);
        color("focus", scheme.accent);
        color("text-disabled", scheme.text_muted);

        // The type scale: a size and the line height that goes with it.
        for (name, step) in [
            ("t1", spec::T1),
            ("t2", spec::T2),
            ("body", spec::BODY),
            ("meta", spec::META),
            ("micro", spec::MICRO),
        ] {
            out += &format!(
                "--{name}-size: {}px; --{name}-line: {}px; ",
                self.scaled(step.size),
                self.scaled(step.line_height)
            );
        }
        // Lengths that scale with the type: `--u8` is 8 px at the
        // reference size. The rhythm is 4, 8, 12, 16,
        // 24 and 32 of these.
        for length in [2., 4., 8., 12., 16., 24., 28., 32.] {
            out += &format!("--u{length}: {}px; ", self.scaled(length));
        }
        // What does not scale with the type: a corner, a line, a shadow,
        // and what is over what.
        out += "--radius-small: 2px; --radius: 4px; --radius-large: 6px; ";
        out += "--line: 1px; --line-strong: 2px; ";
        out += "--shadow-popup: 0 4px 16px rgba(0, 0, 0, 0.15); ";
        out += "--shadow-modal: 0 12px 32px rgba(0, 0, 0, 0.18), 0 2px 8px rgba(0, 0, 0, 0.1); ";
        // A card's shadow is deeper on a dark ground, where the light one
        // is not seen.
        out += if scheme.is_dark() {
            "--shadow-card: 0 1px 2px rgba(0, 0, 0, 0.30), 0 1px 4px rgba(0, 0, 0, 0.20); "
        } else {
            "--shadow-card: 0 1px 2px rgba(0, 0, 0, 0.06), 0 1px 4px rgba(0, 0, 0, 0.05); "
        };
        // The glow round the pane that has the keys: the accent, blurred
        // out from its edge.
        let [red, green, blue] = [16, 8, 0].map(|shift| (scheme.accent >> shift) & 0xff);
        out += &format!("--focus-glow: 0 0 8px rgba({red}, {green}, {blue}, 0.6); ");
        out += "--z-raised: 10; --z-modal: 50; --z-popup: 60; ";
        // The font stack, each family named as CSS wants it.
        let families: Vec<String> = (self.font_family.split(','))
            .map(str::trim)
            .filter(|family| !family.is_empty())
            .map(|family| match family {
                "monospace" | "sans-serif" | "serif" => family.to_string(),
                family => format!("\"{family}\""),
            })
            .collect();
        out += &format!("--font-family: {}; ", families.join(", "));
        out
    }
}

/// The theme's own rules: the root's ground and type, and what is written
/// plainly under it looking as the components have it -- a bare `button`
/// is a quiet button, a field takes the text's look, code its ground. Each
/// is under `:where`, of no weight: any class of a view's sheet is over it.
pub const CSS: &str = "
    .themed { height: 100%; background: var(--background); color: var(--text);
              font-family: var(--font-family); font-size: var(--body-size);
              line-height: var(--body-line); }
    :where(.themed button) { margin: 0; padding: 0 var(--u8); border: none;
                             border-radius: var(--radius); background: transparent;
                             color: inherit; font-family: inherit; font-size: inherit;
                             line-height: inherit; cursor: pointer; }
    :where(.themed button:hover) { background: var(--hover); }
    :where(.themed input, .themed textarea) { margin: 0; padding: 0; border: none;
                                              outline: none; resize: none;
                                              background: transparent; color: inherit;
                                              font-family: inherit; font-size: inherit;
                                              line-height: inherit; }
    :where(.themed pre, .themed code) { background: var(--code); }
";

/// Puts `view` under an element that carries `theme`'s variables, and
/// carries the next ones when `theme` gives another: a change of theme or
/// of font size is this one attribute written again.
pub fn themed(theme: impl Fn() -> Theme + 'static, view: El) -> El {
    el("div")
        .class("themed")
        .attr("style", move || theme().variables())
        .child(view)
}

#[cfg(test)]
mod tests {
    use super::{RawThemeConfig, Theme, theme_of, unrecognized, written};

    fn theme(colors: &[(&str, &str)]) -> RawThemeConfig {
        RawThemeConfig {
            colors: (colors.iter())
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_key_no_seed_has_is_told_of_and_left_out() {
        let theme = theme(&[("not_a_real_role", "#ffffff"), ("accent", "#887700")]);
        assert_eq!(unrecognized(&theme), ["not_a_real_role"]);
        let written = written(&theme);
        assert_eq!(written.accent.as_deref(), Some("#887700"));
        assert_eq!(written.surface_base, None);
    }

    #[test]
    fn the_seed_keys_are_recognized() {
        let theme = theme(&[("surface_base", "#a1b2c3"), ("accent", "blue")]);
        assert!(unrecognized(&theme).is_empty());
    }

    /// What is written comes back from a `[theme]` made of it, and what is
    /// not written stays so.
    #[test]
    fn a_theme_made_of_a_seed_as_written_reads_as_it() {
        let mut theme = theme(&[("surface_base", "#f6f6f6")]);
        theme.text_contrast = Some(5.3);
        theme.ansi.blue = Some("#0048b3".to_string());
        let read = written(&theme);
        assert_eq!(theme_of(read.clone()), theme);
        assert_eq!(written(&theme_of(read.clone())), read);
        assert_eq!(read.accent, None);
    }

    /// `variables.txt` is what a view's CSS is checked against
    /// (`horizon-ui-macros`).
    #[test]
    fn the_theme_sets_the_variables_the_list_names_and_no_others() {
        let set = Theme::built_in().variables();
        let mut set: Vec<&str> = (set.split(';'))
            .filter_map(|declaration| declaration.split_once(':'))
            .map(|(name, _)| name.trim())
            .collect();
        let mut listed: Vec<&str> = (include_str!("../variables.txt").lines())
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| name.starts_with("--"))
            .collect();
        set.sort();
        listed.sort();
        assert_eq!(set, listed);
    }
}
