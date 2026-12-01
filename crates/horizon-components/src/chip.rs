//! A chip: a word or two on a tinted ground, in a tone.

use horizon_ui::{Accessor, Component, El, el};

mod styles {
    horizon_ui::css_module! {"
        :where(.chip) { flex: none; }
        .chip { padding: 0 var(--u4); border-radius: var(--radius-small); font-size: var(--micro-size);
                line-height: var(--micro-line); }
        .chip.muted { background: var(--chip-muted-surface); color: var(--chip-muted-text); }
        .chip.accent { background: var(--chip-accent-surface); color: var(--chip-accent-text); }
        .chip.success { background: var(--chip-success-surface);
                        color: var(--chip-success-text); }
        .chip.info { background: var(--chip-info-surface); color: var(--chip-info-text); }
        .chip.warning { background: var(--chip-warning-surface);
                        color: var(--chip-warning-text); }
        .chip.danger { background: var(--chip-danger-surface); color: var(--chip-danger-text); }
    "}
}

/// What a chip, or a status's dot, is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    #[default]
    Muted,
    Accent,
    Success,
    Info,
    Warning,
    Danger,
}

/// A tone is what it is: another is another chip.
impl horizon_ui::Keyed for Tone {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

/// A tone that does not change, as a prop.
impl From<Tone> for Accessor<Tone> {
    fn from(tone: Tone) -> Self {
        Accessor::value(tone)
    }
}

/// A chip saying `text`, in `tone`.
pub struct Chip {
    pub tone: Accessor<Tone>,
    pub text: Accessor<String>,
}

impl Component for Chip {
    fn view(self) -> El {
        let Chip { tone, text } = self;
        el("span")
            .class(styles::CHIP)
            .class_dyn(move || match tone.get() {
                Tone::Muted => styles::MUTED,
                Tone::Accent => styles::ACCENT,
                Tone::Success => styles::SUCCESS,
                Tone::Info => styles::INFO,
                Tone::Warning => styles::WARNING,
                Tone::Danger => styles::DANGER,
            })
            .text_dyn(move || text.get())
    }
}
