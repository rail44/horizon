//! A short notice in the theme's meta text.

use horizon_ui::{Accessor, Component, El, el};

mod styles {
    horizon_ui::css_module! {"
        .notice { font-size: var(--meta-size); line-height: var(--meta-line);
                  color: var(--text-muted); }
        .notice.warning { color: var(--warning); }
        .notice.danger { color: var(--danger); }
    "}
}

/// A notice saying `text`, in `tone`. The view placing it supplies its
/// spacing.
pub struct Notice {
    pub tone: NoticeTone,
    pub text: Accessor<String>,
}

/// What a notice is said in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoticeTone {
    #[default]
    Muted,
    Warning,
    Danger,
}

impl Component for Notice {
    fn view(self) -> El {
        let Notice { tone, text } = self;
        let tone = match tone {
            NoticeTone::Muted => None,
            NoticeTone::Warning => Some(styles::WARNING),
            NoticeTone::Danger => Some(styles::DANGER),
        };
        el("div")
            .class((styles::NOTICE, tone))
            .text_dyn(move || text.get())
    }
}
