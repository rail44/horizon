//! Workspace mode's cursor state transitions -- see
//! `docs/workspace-mode-design.md` for the design this implements: a
//! persistent modal state (entered by a single reserved chord) in which
//! `hjkl` moves a **cursor** -- Horizon's operation target -- independently
//! of **focus** (where keyboard input actually flows). Outside the mode the
//! cursor is the focused pane by construction (`Workspace::cursor_pane_id`
//! falls back to it, never a separately-tracked value).
//!
//! The cursor rests on a pane, or on a tab group's strip, which is where
//! a group as a whole is pointed at (`docs/workspace-layout-design.md`).

use super::nav::{layout_rects, nearest_in_direction};
use super::types::{PaneId, TabGroupId, Workspace};

/// A cursor movement request, resolved geometrically (bspwm style) rather
/// than by tree structure (`docs/recursive-layout-design.md`'s Focus
/// navigation decision) -- see `workspace::nav::nearest_in_direction`, the
/// pure function [`Workspace::move_cursor`] delegates to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// What the workspace-mode cursor is on.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Cursor {
    Pane(PaneId),
    /// A tab group's strip: the group as a whole.
    Strip(TabGroupId),
}

/// A cursor belongs only to explicit workspace mode. Entry with no panes
/// is valid and has no cursor; implicit empty-workspace mode is derived.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkspaceMode {
    #[default]
    PaneInput,
    Commands {
        cursor: Option<Cursor>,
    },
}

impl WorkspaceMode {
    pub(crate) fn cursor(self) -> Option<Cursor> {
        match self {
            Self::PaneInput => None,
            Self::Commands { cursor } => cursor,
        }
    }
}

impl Workspace {
    /// Active after explicit entry, or whenever there is no pane. An empty
    /// workspace has no pane input to protect, so `:` can always open the
    /// command palette. The shell suppresses mode bindings while a modal
    /// owns keyboard input.
    pub fn is_workspace_mode_active(&self) -> bool {
        matches!(self.workspace_mode, WorkspaceMode::Commands { .. }) || self.is_empty()
    }

    /// What the workspace-mode cursor is on while the mode is active: what
    /// it was put on, while that is on screen, else the focused pane. What
    /// it was put on goes off screen when another tab is shown under it
    /// (`tab` in the mode moves focus to the shown tab's pane), and every
    /// reader of the cursor -- moves, swaps, resizes, the views -- reads it
    /// here, so they all take it to be where it is drawn.
    pub fn workspace_cursor(&self) -> Option<Cursor> {
        let WorkspaceMode::Commands { cursor } = self.workspace_mode else {
            return None;
        };
        let on_screen = |cursor: &Cursor| match *cursor {
            Cursor::Pane(pane) => self.visible_pane_ids().contains(&pane),
            Cursor::Strip(group) => (self.root.visible_groups().iter()).any(|on| on.id == group),
        };
        cursor.filter(on_screen).or(self.focus.map(Cursor::Pane))
    }

    /// Enters workspace mode, seeding the cursor at the currently focused
    /// pane (or `None`, for an empty workspace with nothing to focus). A
    /// no-op if already active -- re-pressing the entry chord while already
    /// in the mode must not reset the cursor back to focus, per
    /// `docs/workspace-mode-design.md`.
    pub fn enter_workspace_mode(&mut self) {
        if matches!(self.workspace_mode, WorkspaceMode::Commands { .. }) {
            return;
        }
        self.workspace_mode = WorkspaceMode::Commands {
            cursor: self.focus.map(Cursor::Pane),
        };
    }

    /// Moves the cursor one step in `direction`, resolved geometrically
    /// (`workspace::nav::nearest_in_direction`) against every pane and
    /// every strip on screen: from a group's top pane up is its strip, and
    /// from a strip left and right are what is nearest at its height. A
    /// no-op when the mode isn't active, or when nothing qualifies in
    /// `direction` -- hitting an edge simply stops there, as vim's window
    /// navigation does.
    pub fn move_cursor(&mut self, direction: Direction) {
        let Some(current) = self.workspace_cursor() else {
            return;
        };
        let rects = layout_rects(&self.root);
        if let Some(next) = nearest_in_direction(&rects, current, direction) {
            self.workspace_mode = WorkspaceMode::Commands { cursor: Some(next) };
        }
    }

    /// `Enter`: focus follows the cursor, then the mode ends -- to the
    /// pane, or, on a strip, to the active pane of the tab the group shows.
    /// Exits the mode unconditionally; with no cursor (an empty workspace)
    /// there is nothing else to do.
    pub fn commit_workspace_mode(&mut self) {
        let mode = std::mem::take(&mut self.workspace_mode);
        match mode.cursor() {
            Some(Cursor::Pane(pane_id)) => {
                self.activate_pane(pane_id);
            }
            Some(Cursor::Strip(group)) => {
                let active = (self.root.group(group))
                    .and_then(|group| group.shown_tab())
                    .map(|tab| tab.active);
                if let Some(active) = active {
                    self.reveal_pane(active);
                }
            }
            None => {}
        }
    }

    /// `Esc`: cancels the mode. Focus never moved while the mode was
    /// active, so simply discarding the cursor is enough to "snap it back".
    pub fn cancel_workspace_mode(&mut self) {
        self.workspace_mode = WorkspaceMode::PaneInput;
    }

    /// A pane click while workspace mode is active: a click always "dives"
    /// into the pane clicked, regardless of where the cursor sits --
    /// moving the cursor to `pane_id` and committing, in one step. A no-op
    /// when the mode isn't active.
    pub fn commit_workspace_mode_to(&mut self, pane_id: PaneId) {
        if self.workspace_mode == WorkspaceMode::PaneInput {
            return;
        }
        self.workspace_mode = WorkspaceMode::Commands {
            cursor: Some(Cursor::Pane(pane_id)),
        };
        self.commit_workspace_mode();
    }

    /// Unconditionally leaves workspace mode, regardless of whether it was
    /// active. Used after a "creating" operation runs from inside the mode
    /// -- `docs/workspace-mode-design.md`'s "creating operations dive"
    /// rule.
    pub fn exit_workspace_mode(&mut self) {
        self.workspace_mode = WorkspaceMode::PaneInput;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionId;
    use crate::types::{SessionKind, SplitAxis};

    #[test]
    fn cursor_follows_focus_outside_the_mode() {
        let mut workspace = Workspace::mvp();
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());

        assert!(!workspace.is_workspace_mode_active());
        assert_eq!(workspace.cursor_pane_id(), Some(second));
        assert!(workspace.is_active_pane(second));
    }

    #[test]
    fn entering_seeds_the_cursor_at_the_focused_pane() {
        let mut workspace = Workspace::mvp();
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());

        workspace.enter_workspace_mode();

        assert!(workspace.is_workspace_mode_active());
        assert_eq!(workspace.cursor_pane_id(), Some(second));
    }

    #[test]
    fn re_entering_while_active_does_not_reset_the_cursor() {
        let mut workspace = Workspace::mvp();
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(workspace.visible_pane_id(0).expect("first pane"));
        workspace.enter_workspace_mode();
        workspace.move_cursor(Direction::Right);
        assert_eq!(workspace.cursor_pane_id(), Some(second));

        workspace.enter_workspace_mode();

        assert_eq!(
            workspace.cursor_pane_id(),
            Some(second),
            "re-entering while already active must be a no-op"
        );
    }

    #[test]
    fn moving_the_cursor_leaves_focus_untouched() {
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        // `split_active` itself focuses the new (second) pane -- reset to
        // the first so this test starts from a known focus position.
        workspace.activate_pane(first);
        workspace.enter_workspace_mode();

        workspace.move_cursor(Direction::Right);

        assert_eq!(workspace.cursor_pane_id(), Some(second));
        assert!(
            workspace.is_active_pane(first),
            "focus must not move while the mode is active"
        );
    }

    /// `tab` in the mode shows another tab, whose pane takes the focus:
    /// the cursor is on that pane, as drawn, and moves from there.
    #[test]
    fn after_showing_another_tab_the_cursor_moves_from_its_focused_pane() {
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.open_tab(crate::operations::Content::Session(
            SessionKind::Terminal,
            SessionId::new(),
        ));
        let fourth = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.enter_workspace_mode();
        assert_eq!(workspace.workspace_cursor(), Some(Cursor::Pane(fourth)));

        assert!(workspace.activate_tab_index(0));

        assert_eq!(workspace.workspace_cursor(), Some(Cursor::Pane(second)));
        workspace.move_cursor(Direction::Left);
        assert_eq!(workspace.workspace_cursor(), Some(Cursor::Pane(first)));
        workspace.move_cursor(Direction::Right);
        assert_eq!(workspace.workspace_cursor(), Some(Cursor::Pane(second)));
    }

    #[test]
    fn cursor_does_not_move_past_either_edge_of_a_horizontal_split() {
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(first);
        workspace.enter_workspace_mode();

        workspace.move_cursor(Direction::Left);
        assert_eq!(
            workspace.cursor_pane_id(),
            Some(first),
            "already at the left edge"
        );

        workspace.move_cursor(Direction::Right);
        workspace.move_cursor(Direction::Right);
        assert_eq!(
            workspace.cursor_pane_id(),
            Some(second),
            "already at the right edge"
        );
    }

    #[test]
    fn vertical_moves_navigate_a_vertical_split() {
        let mut workspace = Workspace::mvp();
        let top = workspace.visible_pane_id(0).expect("first pane");
        let target_session = workspace
            .active_terminal_session_id()
            .expect("mvp() starts with a terminal session");
        workspace.split_session_with_new_session(
            target_session,
            crate::SessionKind::Terminal,
            SplitAxis::Vertical,
            true,
        );
        let bottom = workspace
            .visible_pane_id(1)
            .expect("the vertical split created a second pane");
        workspace.activate_pane(top);
        workspace.enter_workspace_mode();

        workspace.move_cursor(Direction::Down);
        assert_eq!(workspace.cursor_pane_id(), Some(bottom));

        workspace.move_cursor(Direction::Up);
        assert_eq!(workspace.cursor_pane_id(), Some(top));
    }

    #[test]
    fn commit_moves_focus_to_the_cursor_and_exits() {
        let mut workspace = Workspace::mvp();
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(workspace.visible_pane_id(0).expect("first pane"));
        workspace.enter_workspace_mode();
        workspace.move_cursor(Direction::Right);

        workspace.commit_workspace_mode();

        assert!(!workspace.is_workspace_mode_active());
        assert!(workspace.is_active_pane(second));
    }

    #[test]
    fn a_pane_click_dives_into_the_clicked_pane_and_exits_the_mode() {
        // The design's click convention: a click always dives into the
        // pane clicked, not wherever the cursor currently sits -- so
        // clicking the first pane here must win even though the cursor
        // moved to the second (`commit_workspace_mode_to`, which the
        // shell's pane click calls).
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(first);
        workspace.enter_workspace_mode();
        workspace.move_cursor(Direction::Right);
        assert_eq!(workspace.cursor_pane_id(), Some(second));

        workspace.commit_workspace_mode_to(first);

        assert!(!workspace.is_workspace_mode_active());
        assert!(workspace.is_active_pane(first));
    }

    #[test]
    fn commit_workspace_mode_to_is_a_no_op_outside_the_mode() {
        // The caller's own `activate_pane` call already handles an
        // ordinary click-to-focus when the mode isn't active -- this must
        // leave focus untouched rather than double-applying it.
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        let second = workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(first);

        workspace.commit_workspace_mode_to(second);

        assert!(!workspace.is_workspace_mode_active());
        assert!(workspace.is_active_pane(first));
    }

    #[test]
    fn cancel_snaps_the_cursor_back_to_the_untouched_focus() {
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(first);
        workspace.enter_workspace_mode();
        workspace.move_cursor(Direction::Right);

        workspace.cancel_workspace_mode();

        assert!(!workspace.is_workspace_mode_active());
        assert!(workspace.is_active_pane(first));
        assert_eq!(workspace.cursor_pane_id(), Some(first));
    }

    #[test]
    fn move_and_commit_are_no_ops_outside_the_mode() {
        let mut workspace = Workspace::mvp();
        let first = workspace.visible_pane_id(0).expect("first pane");
        workspace.split_active(SessionKind::Terminal, SessionId::new());
        workspace.activate_pane(first);

        workspace.move_cursor(Direction::Right);
        workspace.commit_workspace_mode();

        assert!(!workspace.is_workspace_mode_active());
        assert!(workspace.is_active_pane(first));
    }

    #[test]
    fn exit_workspace_mode_is_a_safe_no_op_when_inactive() {
        let mut workspace = Workspace::mvp();

        workspace.exit_workspace_mode();

        assert!(!workspace.is_workspace_mode_active());
    }

    #[test]
    fn zero_tab_workspace_is_implicitly_in_workspace_mode() {
        // 2026-07-19 owner clarification (superseding the prior "enterable
        // with zero tabs" framing): with no panes at all there is no pane
        // input left to protect, so an empty workspace is *always* a
        // command surface -- `is_workspace_mode_active()` must already
        // report `true` the instant the last tab closes, with no explicit
        // `enter_workspace_mode()` call needed first (that's the whole
        // point: `:` opening the palette, the only reachable path back to
        // `New Tab…`, must not require the entry chord when there is
        // nothing left for it to protect).
        let mut workspace = Workspace::mvp();
        assert!(!workspace.is_workspace_mode_active());

        workspace.terminate_session(workspace.active_session_id().expect("the terminal"));

        assert_eq!(workspace.tab_count(), 0);
        assert!(workspace.is_workspace_mode_active());
        assert_eq!(workspace.cursor_pane_id(), None);
        // Nothing entered the mode: the empty workspace alone is in it, so
        // a tab opened again leaves it.
        workspace.open_tab_with_new_session_activated(crate::SessionKind::Terminal, true);
        assert!(!workspace.is_workspace_mode_active());
    }

    #[test]
    fn toggling_off_is_a_harmless_no_op_on_an_empty_workspace() {
        // Mirrors what the entry chord (`src/workspace/keys.rs`) does on
        // an empty workspace:
        // `is_workspace_mode_active()` is unconditionally `true` there, so
        // the toggle always takes the "cancel" branch -- which must be a
        // true no-op (nothing observable changes, and the workspace stays
        // exactly as implicitly active as before).
        let mut workspace = Workspace::mvp();
        workspace.terminate_session(workspace.active_session_id().expect("the terminal"));

        workspace.cancel_workspace_mode();

        assert!(workspace.is_workspace_mode_active());
        assert_eq!(workspace.cursor_pane_id(), None);
    }

    #[test]
    fn pane_dependent_mode_keys_are_inert_on_an_empty_workspace() {
        // hjkl navigation, `Enter` (commit), and `Esc` (cancel) are
        // pane-dependent (`docs/workspace-mode-design.md`'s v1 keyset) --
        // with no panes at all, moving/committing/canceling must have
        // nothing to act on, even though the mode reads as active
        // throughout (the empty-workspace bypass, not a real cursor).
        let mut workspace = Workspace::mvp();
        workspace.terminate_session(workspace.active_session_id().expect("the terminal"));
        assert!(workspace.is_workspace_mode_active());

        workspace.move_cursor(Direction::Right);
        assert_eq!(workspace.cursor_pane_id(), None);

        workspace.commit_workspace_mode();
        assert!(workspace.is_workspace_mode_active());
        assert_eq!(workspace.tab_count(), 0);

        workspace.cancel_workspace_mode();
        assert!(workspace.is_workspace_mode_active());
        assert_eq!(workspace.tab_count(), 0);
    }

    #[test]
    fn committing_with_no_cursor_still_exits_the_mode() {
        // `Enter` with nothing to commit to (zero tabs) still leaves the
        // mode: the workspace stays in it only while it is empty, and a
        // tab opened afterwards has the keys.
        let mut workspace = Workspace::mvp();
        workspace.terminate_session(workspace.active_session_id().expect("the terminal"));
        workspace.enter_workspace_mode();

        workspace.commit_workspace_mode();

        assert!(workspace.is_workspace_mode_active());
        workspace.open_tab_with_new_session_activated(crate::SessionKind::Terminal, true);
        assert!(!workspace.is_workspace_mode_active());
    }
}
