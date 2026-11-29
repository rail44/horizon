//! `workspace.qnt`'s runs replayed on `Workspace`: after every step, the
//! tabs, the shown tab, the focus, the sessions and what the operation
//! returned must be the model's.

use std::collections::BTreeMap;

use quint_connect::{Driver, Result, State, Step, quint_run, switch};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::super::types::{LayoutNode, TabGroupId};
use super::super::*;
use crate::SessionId;

/// A tab as the model has it: the children of a split along `axis`, each
/// a pane or a split of panes along the other axis.
#[derive(Debug, Deserialize, PartialEq)]
struct Tab {
    axis: String,
    cols: Vec<Vec<i64>>,
    active: i64,
}

/// What an operation returned, panes and sessions by their number, -1 for
/// none.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "tag", content = "value")]
enum Answer {
    Nothing(IgnoredAny),
    Flag(bool),
    NewSession(i64),
    PaneOf(i64),
    Sessions(Vec<i64>),
    SessionOf(i64),
    PaneClosed(i64),
    TabClosed(Vec<i64>),
    NoClose(IgnoredAny),
}

/// What the model holds of the workspace, panes and sessions by their
/// number; a pane of a view shows session -1.
#[derive(Debug, Deserialize, PartialEq)]
struct Seen {
    tabs: Vec<Tab>,
    shown: i64,
    focus: i64,
    sessions: BTreeMap<i64, i64>,
    shows: BTreeMap<i64, i64>,
    answer: Answer,
}

/// What an operation returned, as the workspace returns it.
#[derive(Default)]
enum Returned {
    #[default]
    Nothing,
    Flag(bool),
    NewSession(SessionId),
    Pane(Option<PaneId>),
    Sessions(Vec<SessionId>),
    Session(Option<SessionId>),
    Closed(CloseCursorOutcome),
}

/// The workspace under test, the panes and sessions it has made in the
/// order it made them (the model's numbers), and what the last operation
/// returned.
#[derive(Default)]
struct Replay {
    workspace: Option<Workspace>,
    panes: Vec<PaneId>,
    sessions: Vec<SessionId>,
    returned: Returned,
}

fn view() -> PluginPane {
    PluginPane {
        name: "view".to_string(),
        title: "View".to_string(),
        state: serde_json::Value::Null,
    }
}

fn axis(name: &str) -> SplitAxis {
    match name {
        "H" => SplitAxis::Horizontal,
        _ => SplitAxis::Vertical,
    }
}

impl Replay {
    fn workspace(&mut self) -> &mut Workspace {
        self.workspace.as_mut().expect("init comes first")
    }

    fn pane(&self, number: i64) -> PaneId {
        self.panes[usize::try_from(number).expect("a pane's number")]
    }

    /// The session of `number`; one the workspace never made for a number
    /// past the last.
    fn session(&self, number: i64) -> SessionId {
        let index = usize::try_from(number).expect("a session's number");
        self.sessions
            .get(index)
            .copied()
            .unwrap_or_else(SessionId::new)
    }

    fn pane_number(&self, pane: PaneId) -> Result<i64> {
        number(&self.panes, pane)
    }

    fn session_number(&self, session: SessionId) -> Result<i64> {
        number(&self.sessions, session)
    }

    fn maybe_pane(&self, pane: Option<PaneId>) -> Result<i64> {
        pane.map_or(Ok(-1), |pane| self.pane_number(pane))
    }

    fn maybe_session(&self, session: Option<SessionId>) -> Result<i64> {
        session.map_or(Ok(-1), |session| self.session_number(session))
    }

    fn session_numbers(&self, sessions: &[SessionId]) -> Result<Vec<i64>> {
        (sessions.iter())
            .map(|session| self.session_number(*session))
            .collect()
    }

    /// Numbers the panes and sessions the last step made.
    fn number_new(&mut self) {
        let workspace = self.workspace.as_ref().expect("init comes first");
        for pane in &workspace.panes {
            if !self.panes.contains(&pane.id) {
                self.panes.push(pane.id);
            }
        }
        for session in &workspace.sessions {
            if !self.sessions.contains(&session.id) {
                self.sessions.push(session.id);
            }
        }
    }

    fn group(&mut self) -> TabGroupId {
        match self.workspace().layout() {
            LayoutNode::Tabs(group) => group.id,
            other => panic!("the model's workspace is one group, not {other:?}"),
        }
    }

    /// The session the pane of `number` shows.
    fn session_of(&mut self, number: i64) -> SessionId {
        let pane = self.pane(number);
        (self.workspace().panes.iter())
            .find(|kept| kept.id == pane)
            .and_then(|kept| kept.session_id)
            .expect("the model splits beside a pane of a session")
    }

    fn answer(&self) -> Result<Answer> {
        Ok(match &self.returned {
            Returned::Nothing => Answer::Nothing(IgnoredAny),
            Returned::Flag(done) => Answer::Flag(*done),
            Returned::NewSession(session) => Answer::NewSession(self.session_number(*session)?),
            Returned::Pane(pane) => Answer::PaneOf(self.maybe_pane(*pane)?),
            Returned::Sessions(sessions) => Answer::Sessions(self.session_numbers(sessions)?),
            Returned::Session(session) => Answer::SessionOf(self.maybe_session(*session)?),
            Returned::Closed(CloseCursorOutcome::ClosedPane(session)) => {
                Answer::PaneClosed(self.maybe_session(*session)?)
            }
            Returned::Closed(CloseCursorOutcome::ClosedTab(sessions)) => {
                Answer::TabClosed(self.session_numbers(sessions)?)
            }
            Returned::Closed(CloseCursorOutcome::Noop) => Answer::NoClose(IgnoredAny),
        })
    }

    /// The tab's tree as the model has it.
    fn tab(&self, tab: &super::super::types::Tab) -> Result<Tab> {
        let numbers = |node: &LayoutNode| -> Result<Vec<i64>> {
            match node {
                LayoutNode::Pane(pane) => Ok(vec![self.pane_number(*pane)?]),
                LayoutNode::Split { children, .. } => (children.iter())
                    .map(|child| match child.node {
                        LayoutNode::Pane(pane) => self.pane_number(pane),
                        _ => anyhow::bail!("a tab more than two splits deep"),
                    })
                    .collect(),
                LayoutNode::Tabs(_) => anyhow::bail!("a group in a tab"),
            }
        };
        let (axis, cols) = match &tab.root {
            LayoutNode::Pane(pane) => ("H", vec![vec![self.pane_number(*pane)?]]),
            LayoutNode::Split { axis, children } => (
                match axis {
                    SplitAxis::Horizontal => "H",
                    SplitAxis::Vertical => "V",
                },
                (children.iter())
                    .map(|child| numbers(&child.node))
                    .collect::<Result<_>>()?,
            ),
            LayoutNode::Tabs(_) => anyhow::bail!("a group in a tab"),
        };
        Ok(Tab {
            axis: axis.to_string(),
            cols,
            active: self.pane_number(tab.active)?,
        })
    }
}

fn number<T: PartialEq>(made: &[T], wanted: T) -> Result<i64> {
    let index = (made.iter().position(|kept| *kept == wanted))
        .ok_or_else(|| anyhow::anyhow!("an unnumbered pane or session"))?;
    Ok(i64::try_from(index)?)
}

impl Driver for Replay {
    type State = Seen;

    fn step(&mut self, step: &Step) -> Result {
        self.returned = self.apply(step)?;
        self.number_new();
        Ok(())
    }
}

impl Replay {
    /// Does to the workspace what `step` did to the model, and returns
    /// what the workspace returned.
    fn apply(&mut self, step: &Step) -> Result<Returned> {
        let mut returned = Returned::Nothing;
        self.dispatch(step, &mut returned)?;
        Ok(returned)
    }

    fn dispatch(&mut self, step: &Step, returned: &mut Returned) -> Result {
        switch!(step {
            init => *self = Self {
                workspace: Some(Workspace::mvp()),
                ..Self::default()
            },
            OpenTab(activate: bool) => {
                let session = (self.workspace())
                    .open_tab_with_new_session_activated(SessionKind::Terminal, activate);
                *returned = Returned::NewSession(session);
            },
            OpenView(activate: bool) => {
                let pane = self.workspace().open_tab_with_view_activated(view(), activate);
                *returned = Returned::Pane(Some(pane));
            },
            Split(target: i64, axis: String, activate: bool) => {
                let target = self.session_of(target);
                let session = self.workspace().split_session_with_new_session(
                    target,
                    SessionKind::Terminal,
                    self::axis(&axis),
                    activate,
                );
                *returned = Returned::NewSession(session.expect("the target has a pane"));
            },
            SplitView(target: i64, axis: String, activate: bool) => {
                let target = self.session_of(target);
                let pane = self.workspace().split_session_with_view(
                    target,
                    view(),
                    self::axis(&axis),
                    activate,
                );
                *returned = Returned::Pane(pane);
            },
            ClosePaneOrTab(pane: i64) => {
                let pane = self.pane(pane);
                *returned = Returned::Closed(self.workspace().close_pane_or_tab(pane));
            },
            ClosePane(pane: i64) => {
                let pane = self.pane(pane);
                *returned = Returned::Session(self.workspace().close_pane(pane));
            },
            CloseTab(index: usize) => {
                let group = self.group();
                *returned = Returned::Sessions(self.workspace().close_tab_in(group, index));
            },
            ActivateTab(index: usize) => {
                let group = self.group();
                *returned = Returned::Flag(self.workspace().activate_tab_in(group, index));
            },
            ActivatePane(pane: i64) => {
                let pane = self.pane(pane);
                *returned = Returned::Flag(self.workspace().activate_pane(pane));
            },
            RevealPane(pane: i64) => {
                let pane = self.pane(pane);
                *returned = Returned::Flag(self.workspace().reveal_pane(pane));
            },
            Terminate(session: i64) => {
                let session = self.session(session);
                *returned = Returned::Flag(self.workspace().terminate_session(session));
            },
            Attach(session: i64, activate: bool) => {
                let session = self.session(session);
                *returned = Returned::Pane(
                    self.workspace().attach_existing_session_to_split_activated(session, activate),
                );
            }
        })
    }
}

impl State<Replay> for Seen {
    fn from_driver(replay: &Replay) -> Result<Self> {
        let workspace = replay.workspace.as_ref().expect("init comes first");
        let LayoutNode::Tabs(group) = workspace.layout() else {
            anyhow::bail!("the model's workspace is one group");
        };
        let tabs = (group.tabs.iter())
            .map(|tab| replay.tab(tab))
            .collect::<Result<_>>()?;
        let shown = group.shown_index().map_or(Ok(-1), i64::try_from)?;
        let focus = replay.maybe_pane(workspace.focus)?;
        let sessions = (workspace.sessions.iter())
            .map(|session| {
                let number = i64::try_from(session.display_number)?;
                Ok((replay.session_number(session.id)?, number))
            })
            .collect::<Result<_>>()?;
        let shows = (workspace.panes.iter())
            .map(|pane| {
                Ok((
                    replay.pane_number(pane.id)?,
                    replay.maybe_session(pane.session_id)?,
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            tabs,
            shown,
            focus,
            sessions,
            shows,
            answer: replay.answer()?,
        })
    }
}

#[quint_run(spec = "src/tests/workspace.qnt", max_samples = 300, max_steps = 20)]
fn the_workspace_does_what_its_model_does() -> impl Driver {
    Replay::default()
}
