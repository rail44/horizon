//! `workspace.qnt`'s runs replayed on `Workspace`: after every step, the
//! tabs, the shown tab, the focus and the sessions must be the model's.

use std::collections::BTreeMap;

use quint_connect::{Driver, Result, State, Step, quint_run, switch};
use serde::Deserialize;

use super::super::types::{LayoutNode, TabGroupId};
use super::super::*;
use crate::SessionId;

/// A tab as the model has it.
#[derive(Debug, Deserialize, PartialEq)]
struct Tab {
    panes: Vec<i64>,
    active: i64,
}

/// What the model holds of the workspace, panes and sessions by their
/// number.
#[derive(Debug, Deserialize, PartialEq)]
struct Seen {
    tabs: Vec<Tab>,
    shown: i64,
    focus: i64,
    sessions: BTreeMap<i64, i64>,
    shows: BTreeMap<i64, i64>,
}

/// The workspace under test, and the panes and sessions it has made in
/// the order it made them: the model's numbers.
#[derive(Default)]
struct Replay {
    workspace: Option<Workspace>,
    panes: Vec<PaneId>,
    sessions: Vec<SessionId>,
}

impl Replay {
    fn workspace(&mut self) -> &mut Workspace {
        self.workspace.as_mut().expect("init comes first")
    }

    fn pane(&self, number: i64) -> PaneId {
        self.panes[usize::try_from(number).expect("a pane's number")]
    }

    fn session(&self, number: i64) -> SessionId {
        self.sessions[usize::try_from(number).expect("a session's number")]
    }

    fn pane_number(&self, pane: PaneId) -> Result<i64> {
        number(&self.panes, pane)
    }

    fn session_number(&self, session: SessionId) -> Result<i64> {
        number(&self.sessions, session)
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

    fn split(&mut self, target: i64, activate: bool) {
        let target = self.pane(target);
        let workspace = self.workspace();
        let session = (workspace.panes.iter())
            .find(|pane| pane.id == target)
            .and_then(|pane| pane.session_id)
            .expect("every pane of the model shows a session");
        workspace.split_session_with_new_session(
            session,
            SessionKind::Terminal,
            SplitAxis::Horizontal,
            activate,
        );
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
        self.apply(step)?;
        self.number_new();
        Ok(())
    }
}

impl Replay {
    /// Does to the workspace what `step` did to the model.
    fn apply(&mut self, step: &Step) -> Result {
        switch!(step {
            init => *self = Self {
                workspace: Some(Workspace::mvp()),
                ..Self::default()
            },
            OpenTab(activate: bool) => {
                self.workspace().open_tab_with_new_session_activated(SessionKind::Terminal, activate);
            },
            Split(target: i64, activate: bool) => self.split(target, activate),
            ClosePaneOrTab(pane: i64) => {
                let pane = self.pane(pane);
                self.workspace().close_pane_or_tab(pane);
            },
            ClosePane(pane: i64) => {
                let pane = self.pane(pane);
                self.workspace().close_pane(pane);
            },
            CloseTab(index: usize) => {
                let group = self.group();
                self.workspace().close_tab_in(group, index);
            },
            ActivateTab(index: usize) => {
                let group = self.group();
                self.workspace().activate_tab_in(group, index);
            },
            ActivatePane(pane: i64) => {
                let pane = self.pane(pane);
                self.workspace().activate_pane(pane);
            },
            RevealPane(pane: i64) => {
                let pane = self.pane(pane);
                self.workspace().reveal_pane(pane);
            },
            Terminate(session: i64) => {
                let session = self.session(session);
                self.workspace().terminate_session(session);
            },
            Attach(session: i64, activate: bool) => {
                let session = self.session(session);
                self.workspace().attach_existing_session_to_split_activated(session, activate);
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
            .map(|tab| {
                Ok(Tab {
                    panes: (tab.root.pane_ids().into_iter())
                        .map(|pane| replay.pane_number(pane))
                        .collect::<Result<_>>()?,
                    active: replay.pane_number(tab.active)?,
                })
            })
            .collect::<Result<_>>()?;
        let shown = group.shown_index().map_or(Ok(-1), i64::try_from)?;
        let focus = workspace
            .focus
            .map_or(Ok(-1), |pane| replay.pane_number(pane))?;
        let sessions = (workspace.sessions.iter())
            .map(|session| {
                let number = i64::try_from(session.display_number)?;
                Ok((replay.session_number(session.id)?, number))
            })
            .collect::<Result<_>>()?;
        let shows = (workspace.panes.iter())
            .map(|pane| {
                let session = pane
                    .session_id
                    .expect("every pane of the model shows a session");
                Ok((
                    replay.pane_number(pane.id)?,
                    replay.session_number(session)?,
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            tabs,
            shown,
            focus,
            sessions,
            shows,
        })
    }
}

#[quint_run(spec = "src/tests/workspace.qnt", max_samples = 300, max_steps = 20)]
fn the_workspace_does_what_its_model_does() -> impl Driver {
    Replay::default()
}
