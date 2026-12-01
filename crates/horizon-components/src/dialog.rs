//! A dialog: a view over what it is in, framed, with what is behind it
//! dimmed. A click outside it is told; what is in it says how large it
//! is, and draws no frame of its own.

use horizon_ui::{Callback, Component, El, el, stop_propagation};

mod styles {
    horizon_ui::css_module! {"
        .dialog-over { position: absolute; left: 0; top: 0; right: 0; bottom: 0; z-index: var(--z-modal);
                display: flex; justify-content: center; align-items: flex-start;
                padding-top: calc(var(--u24) * 4); }
        .dialog-dim { position: absolute; left: 0; top: 0; right: 0; bottom: 0;
               background: var(--text); opacity: 0.12; pointer-events: none; }
        .dialog-surface { position: relative; display: flex; flex-direction: column; min-height: 0;
                   max-height: calc(100% - var(--u24) * 5); overflow: hidden;
                   background: var(--background); border: var(--line) solid var(--border);
                   border-radius: var(--radius-large); box-shadow: var(--shadow-modal); }
        :where(.dialog-surface > *) { min-height: 0; }
    "}
}

/// A dialog over the element it is put in (which is positioned).
pub struct Dialog {
    /// What is in it.
    pub content: El,
    /// Told of a click outside it. (On the click, not as the button goes
    /// down: gone by then, the dialog would leave the click to what is
    /// under it.)
    pub on_dismiss: Callback<()>,
}

impl Component for Dialog {
    fn view(self) -> El {
        let Dialog {
            content,
            on_dismiss,
        } = self;
        el("div")
            .class(styles::DIALOG_OVER)
            .on("click", move |_| {
                on_dismiss.run(());
                stop_propagation();
            })
            .child(el("div").class(styles::DIALOG_DIM))
            .child(
                el("div")
                    .class(styles::DIALOG_SURFACE)
                    // A click in it is not one outside it.
                    .on("click", |_| stop_propagation())
                    .child(content),
            )
    }
}
