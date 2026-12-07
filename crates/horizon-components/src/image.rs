//! An image over the workspace: at its own size, or made smaller, its
//! shape kept, to fit the window. The sheet around it is the shell's,
//! which a press outside or Escape takes away.

use horizon_ui::{El, el};

mod styles {
    horizon_ui::css_module! {"
    .over { display: block; outline: none; }
    .image { display: block; max-width: 90vw; max-height: calc(100vh - 160px); }
    "}
}

/// The view of the image at `src`, a URL the document fetches, for a
/// modal.
pub fn image_over(src: &str) -> El {
    let image = el("img").class(styles::IMAGE).attr("src", src);
    // (With the keys, for the sheet's Escape.)
    el("div")
        .class(styles::OVER)
        .attr("tabindex", "0")
        .child(image)
        .focus()
}
