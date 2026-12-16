//! An icon: a small picture in the color of the text around it, in place
//! of a word or beside one.
//!
//! The pictures are Phosphor's (<https://phosphoricons.com>, MIT), in its
//! regular weight, each the file the set gives out (`icons/phosphor`, with
//! the set's license). One of Phosphor's is one path filled with
//! `currentColor` on a square of 256, so an icon here is that path on an
//! `svg` element of the page.

use horizon_ui::{Accessor, Component, El, el, svg};

use crate::Tone;

mod styles {
    horizon_ui::css_module! {"
        .icon { flex: none; width: var(--u16); height: var(--u16); }
        /* A size up from an icon's own; a badge on its top right corner,
           closer in than the corner so it stays within a line as tall as
           the icon and a little more. The badge is in its tone itself,
           not the tone made readable on a chip's tint: it is on the
           ground. */
        .badged { position: relative; flex: none; display: flex; }
        .badged > svg { width: calc(var(--u4) * 5); height: calc(var(--u4) * 5); }
        .badge { display: none; position: absolute;
                 right: calc(var(--u2) * -1); top: calc(var(--u2) * -0.5);
                 width: calc(var(--u2) * 3); height: calc(var(--u2) * 3);
                 box-sizing: border-box; border-radius: 50%;
                 background: var(--tone); }
        .badge.muted, .dot.muted { --tone: var(--text-muted);
                                   --tone-faint: var(--chip-muted-surface); }
        .badge.accent, .dot.accent { --tone: var(--accent);
                                     --tone-faint: var(--chip-accent-surface); }
        .badge.success, .dot.success { --tone: var(--success);
                                       --tone-faint: var(--chip-success-surface); }
        .badge.info, .dot.info { --tone: var(--info);
                                 --tone-faint: var(--chip-info-surface); }
        .badge.warning, .dot.warning { --tone: var(--warning);
                                       --tone-faint: var(--chip-warning-surface); }
        .badge.danger, .dot.danger { --tone: var(--danger);
                                     --tone-faint: var(--chip-danger-surface); }
        .badge.muted, .badge.accent, .badge.success, .badge.info, .badge.warning,
        .badge.danger { display: block; }
        /* A badge on its own, where there is no icon for it to sit on. */
        .dot { flex: none; width: calc(var(--u2) * 3); height: calc(var(--u2) * 3);
               box-sizing: border-box; border-radius: 50%;
               background: var(--tone); }
        /* At work: a ring a size up, faint, a quarter of it in the tone,
           turning. */
        .badge.turning, .dot.turning {
            width: calc(var(--u2) * 4.5); height: calc(var(--u2) * 4.5);
            border: calc(var(--line) * 2) solid var(--tone-faint);
            border-top-color: var(--tone);
            background: var(--background);
            animation: turning 1s linear infinite; }
        .badge.turning { right: calc(var(--u2) * -1.75); top: calc(var(--u2) * -1.25); }
        @keyframes turning { to { transform: rotate(1turn); } }
    "}
}

/// The icons there are, by Phosphor's names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// Three dots in a row: what more there is to do.
    DotsThree,
    /// Two columns of three dots: a grip, to take something and move it.
    DotsSixVertical,
    /// A cross: something is added.
    Plus,
    /// A terminal's window.
    TerminalWindow,
    /// A robot: an agent.
    Robot,
    /// A warning: something waits on its owner.
    Warning,
    /// A cross in a circle: it failed.
    XCircle,
    /// A circle with a notch: at work.
    CircleNotch,
    /// A circle.
    Circle,
    /// An application's window: a view.
    AppWindow,
}

impl Icon {
    /// The set's file.
    fn file(self) -> &'static str {
        match self {
            Self::DotsThree => include_str!("../icons/phosphor/dots-three.svg"),
            Self::DotsSixVertical => include_str!("../icons/phosphor/dots-six-vertical.svg"),
            Self::Plus => include_str!("../icons/phosphor/plus.svg"),
            Self::TerminalWindow => include_str!("../icons/phosphor/terminal-window.svg"),
            Self::Robot => include_str!("../icons/phosphor/robot.svg"),
            Self::Warning => include_str!("../icons/phosphor/warning.svg"),
            Self::XCircle => include_str!("../icons/phosphor/x-circle.svg"),
            Self::CircleNotch => include_str!("../icons/phosphor/circle-notch.svg"),
            Self::Circle => include_str!("../icons/phosphor/circle.svg"),
            Self::AppWindow => include_str!("../icons/phosphor/app-window.svg"),
        }
    }

    /// The path the file draws.
    fn path(self) -> &'static str {
        let file = self.file();
        (file.split_once(" d=\""))
            .and_then(|(_, rest)| rest.split_once('"'))
            .map_or("", |(path, _)| path)
    }
}

impl Component for Icon {
    fn view(self) -> El {
        svg("svg")
            .class(styles::ICON)
            .attr("viewBox", "0 0 256 256")
            .attr("fill", "currentColor")
            .child(svg("path").attr("d", self.path()))
    }
}

/// A dot on an icon's corner: something said of what the icon stands for,
/// in `tone`; while it is at work, a ring turning in place of the dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Badge {
    pub tone: Tone,
    pub turning: bool,
}

/// `icon` a size up from an icon's own, with a [`Badge`] on its top right
/// corner while `badge` says one.
pub struct BadgedIcon {
    pub icon: El,
    pub badge: Accessor<Option<Badge>>,
}

impl Component for BadgedIcon {
    fn view(self) -> El {
        let BadgedIcon { icon, badge } = self;
        let drawn = el("span").class(styles::BADGE).class(move || {
            let badge = badge.get();
            let tone = badge.map(|badge| match badge.tone {
                Tone::Muted => styles::MUTED,
                Tone::Accent => styles::ACCENT,
                Tone::Success => styles::SUCCESS,
                Tone::Info => styles::INFO,
                Tone::Warning => styles::WARNING,
                Tone::Danger => styles::DANGER,
            });
            let turning = (badge.is_some_and(|badge| badge.turning)).then_some(styles::TURNING);
            (tone, turning)
        });
        el("span").class(styles::BADGED).child(icon).child(drawn)
    }
}

/// A [`Badge`] on its own, where there is no icon for it to sit on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dot(pub Badge);

impl Component for Dot {
    fn view(self) -> El {
        let Dot(badge) = self;
        let tone = match badge.tone {
            Tone::Muted => styles::MUTED,
            Tone::Accent => styles::ACCENT,
            Tone::Success => styles::SUCCESS,
            Tone::Info => styles::INFO,
            Tone::Warning => styles::WARNING,
            Tone::Danger => styles::DANGER,
        };
        el("span")
            .class(styles::DOT)
            .class(tone)
            .class(badge.turning.then_some(styles::TURNING))
    }
}

/// An icon drawn from an SVG's text, as an extension gives one (an ACP
/// registry's agent's): its shapes made again on the page, in the color of
/// the text around it where they say `currentColor`. Only the shapes are
/// taken, and what draws them; nothing that runs, links or loads. Text that
/// is no SVG draws nothing (`GivenIcon::view` gives `None`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GivenIcon(pub String);

/// The elements of an SVG that are taken.
const SHAPES: [&str; 9] = [
    "g", "path", "circle", "ellipse", "rect", "line", "polyline", "polygon", "text",
];

/// The attributes of those that are taken: what a shape is and how it is
/// drawn.
const DRAWN: [&str; 33] = [
    "viewBox",
    "d",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "width",
    "height",
    "points",
    "transform",
    "fill",
    "fill-rule",
    "fill-opacity",
    "clip-rule",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-opacity",
    "opacity",
    "font-size",
    "font-family",
    "font-weight",
    "text-anchor",
];

impl GivenIcon {
    /// The icon on the page, or `None` where the text is no SVG.
    pub fn view(&self) -> Option<El> {
        // (A file may say its DTD first; it is not read.)
        let options = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        };
        let document = roxmltree::Document::parse_with_options(&self.0, options).ok()?;
        let root = document.root_element();
        if root.tag_name().name() != "svg" {
            return None;
        }
        // (Its own size is the page's to say.)
        let made = drawn(svg("svg").class(styles::ICON), root, &["width", "height"]);
        Some(root.children().fold(made, shapes))
    }
}

/// `made` with the attributes of `node` that are taken, but `left`.
fn drawn(made: El, node: roxmltree::Node, left: &[&str]) -> El {
    (node.attributes())
        .filter(|attribute| attribute.namespace().is_none())
        .filter(|attribute| DRAWN.contains(&attribute.name()) && !left.contains(&attribute.name()))
        .fold(made, |made, attribute| {
            made.attr(attribute.name(), attribute.value().to_string())
        })
}

/// `made` with `node`, where it is a shape, and what is in it.
fn shapes(made: El, node: roxmltree::Node) -> El {
    if node.is_text() {
        let text = node.text().unwrap_or_default().trim();
        return match text.is_empty() {
            true => made,
            false => made.text(text.to_string()),
        };
    }
    let name = node.tag_name().name();
    if !node.is_element() || !SHAPES.contains(&name) {
        return made;
    }
    let shape = drawn(svg(name), node, &[]);
    made.child(node.children().fold(shape, shapes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_s_file_has_the_one_path_it_draws() {
        for icon in [
            Icon::DotsThree,
            Icon::DotsSixVertical,
            Icon::Plus,
            Icon::TerminalWindow,
            Icon::Robot,
            Icon::Warning,
            Icon::XCircle,
            Icon::CircleNotch,
            Icon::Circle,
            Icon::AppWindow,
        ] {
            let path = icon.path();
            assert!(path.starts_with('M') && path.ends_with('Z'), "{path}");
            assert_eq!(icon.file().matches("<path").count(), 1);
        }
    }
}
