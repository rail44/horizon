//! A tab's panes on its label (board #149): the pane the tab is titled
//! after before the title, the others after it in the order they are laid
//! out, five at most and how many more; each by the icon of what it shows,
//! with a dot where its session is doing something.

use horizon_components::{Badge, BadgedIcon, Dot as Mark, GivenIcon, Icon, Tone};
use horizon_ui::{Component, El, el, stop_propagation};
use horizon_workspace::types::{Doing, PaneShows, TabPane};
use horizon_workspace::{PaneId, SessionKind};

use super::activity::{self, Dot};
use super::{Shell, styles};

/// How many of the other panes are drawn.
const MOST: usize = 5;

/// What a pane's icon is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Glyph {
    Terminal,
    /// A session an extension hosts whose program it gives no icon of.
    Hosted,
    /// The icon its session's host gives, an SVG's text.
    Given(String),
    /// A view of no session.
    View,
}

/// One thing drawn of a tab's panes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Drawn {
    Pane(PaneId, Glyph, Option<Dot>),
    /// How many more there are than are drawn.
    More(usize),
}

impl horizon_ui::Keyed for Drawn {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
    }
}

/// What is drawn of `panes`: the active one, or the others; a view's
/// icon is what `icon_of` says of its plugin, where it says one.
pub(super) fn drawn(
    panes: &[TabPane],
    active: bool,
    icon_of: impl Fn(&str) -> Option<String>,
) -> Vec<Drawn> {
    let these: Vec<&TabPane> = (panes.iter())
        .filter(|pane| pane.active == active)
        .collect();
    let mut drawn: Vec<Drawn> = (these.iter().take(MOST))
        .map(|pane| {
            let glyph = match &pane.shows {
                PaneShows::Session(SessionKind::Terminal) => Glyph::Terminal,
                PaneShows::Session(SessionKind::Hosted(_)) => {
                    match pane.activity.as_ref().map(|activity| &activity.doing) {
                        Some(Doing::Hosted(hosted)) => {
                            hosted.icon.clone().map_or(Glyph::Hosted, Glyph::Given)
                        }
                        _ => Glyph::Hosted,
                    }
                }
                PaneShows::View(plugin) => icon_of(plugin).map_or(Glyph::View, Glyph::Given),
            };
            Drawn::Pane(
                pane.pane,
                glyph,
                pane.activity.as_ref().and_then(activity::dot),
            )
        })
        .collect();
    if these.len() > MOST {
        drawn.push(Drawn::More(these.len() - MOST));
    }
    drawn
}

/// `drawn` on the page. A pane's icon pressed shows its pane, with the
/// focus, as a press in the pane does.
pub(super) fn view(drawn: Drawn, shell: Shell) -> El {
    let (pane, glyph, dot) = match drawn {
        Drawn::More(more) => {
            return el("span")
                .class(styles::MORE_PANES)
                .text(format!("+{more}"));
        }
        Drawn::Pane(pane, glyph, dot) => (pane, glyph, dot),
    };
    let icon = match glyph {
        Glyph::Terminal => Icon::TerminalWindow.view(),
        Glyph::Hosted => Icon::Robot.view(),
        Glyph::Given(svg) => GivenIcon(svg).view().unwrap_or_else(|| Icon::Robot.view()),
        Glyph::View => Icon::AppWindow.view(),
    };
    let badged = BadgedIcon {
        icon,
        badge: horizon_ui::Accessor::value(dot.map(Dot::badge)),
    };
    el("span")
        .class(styles::PANE_ICON)
        .child(badged.view())
        .on("click", move |_| {
            shell.change(|model| {
                model.exit_workspace_mode();
                model.reveal_pane(pane);
            });
            stop_propagation();
        })
}

/// What a folded tab shows of one of its other panes: a dot for it, in the
/// tone of what its session is doing, and the muted one where it is at
/// rest; the panes beyond the five drawn, as `+N`.
pub(super) fn folded(drawn: Drawn) -> El {
    match drawn {
        Drawn::Pane(_, _, dot) => Mark(dot.map(Dot::badge).unwrap_or(Badge {
            tone: Tone::Muted,
            turning: false,
        }))
        .view(),
        Drawn::More(more) => el("span")
            .class(styles::MORE_PANES)
            .text(format!("+{more}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_workspace::types::{HostedActivity, SessionActivity};

    fn pane(shows: PaneShows, active: bool, activity: Option<SessionActivity>) -> TabPane {
        TabPane {
            pane: PaneId::new(),
            active,
            shows,
            activity,
        }
    }

    fn terminal(active: bool) -> TabPane {
        pane(PaneShows::Session(SessionKind::Terminal), active, None)
    }

    fn glyphs(drawn: &[Drawn]) -> Vec<String> {
        (drawn.iter())
            .map(|drawn| match drawn {
                Drawn::Pane(_, Glyph::Given(svg), _) => format!("given {svg}"),
                Drawn::Pane(_, glyph, None) => format!("{glyph:?}"),
                Drawn::Pane(_, glyph, Some(dot)) => format!("{glyph:?} {dot:?}"),
                Drawn::More(more) => format!("+{more}"),
            })
            .collect()
    }

    /// The pane the tab is titled after is drawn apart from the others,
    /// which are five at most and how many more.
    #[test]
    fn the_active_pane_apart_and_five_others_at_most() {
        let mut panes = vec![terminal(false), terminal(true)];
        panes.extend((0..6).map(|_| terminal(false)));
        assert_eq!(glyphs(&drawn(&panes, true, none)), ["Terminal"]);
        assert_eq!(
            glyphs(&drawn(&panes, false, none)),
            [
                "Terminal", "Terminal", "Terminal", "Terminal", "Terminal", "+2"
            ]
        );
        assert!(drawn(&[terminal(true)], false, none).is_empty());
    }

    /// No view's icon.
    fn none(_: &str) -> Option<String> {
        None
    }

    /// A pane is drawn by what it shows: a terminal, a session its host
    /// gives an icon for by that icon, one it gives none for as hosted, a
    /// view of no session by the icon its extension says, else as a view;
    /// a dot where its session is doing something.
    #[test]
    fn a_pane_is_drawn_by_what_it_shows() {
        let hosted = |icon: Option<&str>, working: bool| {
            let activity = SessionActivity {
                doing: Doing::Hosted(HostedActivity {
                    app: None,
                    icon: icon.map(str::to_string),
                    state: "running".to_string(),
                    attention: None,
                    working,
                    present: true,
                    finished: false,
                }),
                detail: None,
                since_ms: 0,
                seen: true,
            };
            pane(
                PaneShows::Session(SessionKind::hosted("agent")),
                false,
                Some(activity),
            )
        };
        let panes = [
            hosted(Some("<svg/>"), true),
            hosted(None, false),
            pane(PaneShows::View("wiki".to_string()), false, None),
            pane(PaneShows::View("board".to_string()), false, None),
        ];
        let icon_of = |plugin: &str| (plugin == "wiki").then(|| "<svg>wiki</svg>".to_string());
        assert_eq!(
            glyphs(&drawn(&panes, false, icon_of)),
            ["given <svg/>", "Hosted", "given <svg>wiki</svg>", "View"]
        );
        let Drawn::Pane(_, _, dot) = &drawn(&panes, false, none)[0] else {
            unreachable!()
        };
        assert_eq!(*dot, Some(Dot::Working));
    }
}
