//! Reordering the workspace's views (`docs/workspace-layout-design.md`):
//! two of them swapped, each in the other's place, and a pane moved into
//! a new tab. A swap leaves the tree's shape as it was; what changes its
//! shape is a split, or a pane moved into a tab.

use std::collections::HashMap;

use super::mode::{Cursor, Direction};
use super::nav::{layout_rects, nearest_in_direction};
use super::operations::Side;
use super::types::{
    LayoutNode, NodeKey, PaneId, SplitAxis, Tab, TabGroup, TabGroupId, TabId, Workspace,
};

impl LayoutNode {
    /// The node `key` names, if one here does.
    fn node(&self, key: NodeKey) -> Option<&Self> {
        if self.is(key) {
            return Some(self);
        }
        match self {
            Self::Pane(_) => None,
            Self::Split { children, .. } => children.iter().find_map(|child| child.node.node(key)),
            Self::Tabs(group) => group.tabs.iter().find_map(|tab| tab.root.node(key)),
        }
    }

    /// Puts `new` in place of the node `key` names. `false` when none here
    /// is.
    fn put(&mut self, key: NodeKey, new: Self) -> bool {
        if self.is(key) {
            *self = new;
            return true;
        }
        match self {
            Self::Pane(_) => false,
            Self::Split { children, .. } => children
                .iter_mut()
                .any(|child| child.node.put(key, new.clone())),
            Self::Tabs(group) => group
                .tabs
                .iter_mut()
                .any(|tab| tab.root.put(key, new.clone())),
        }
    }

    /// The pane that stands for this node where one tab's active pane was:
    /// for a group, the active pane of the tab it shows.
    fn representative(&self) -> Option<PaneId> {
        match self {
            Self::Pane(pane) => Some(*pane),
            Self::Split { .. } => self.first_pane(),
            Self::Tabs(group) => group.shown_tab().map(|tab| tab.active),
        }
    }

    /// Calls `each` on every tab here, however deep.
    fn each_tab_mut(&mut self, each: &mut impl FnMut(&mut Tab)) {
        match self {
            Self::Pane(_) => {}
            Self::Split { children, .. } => {
                for child in children {
                    child.node.each_tab_mut(each);
                }
            }
            Self::Tabs(group) => {
                for tab in &mut group.tabs {
                    each(tab);
                    tab.root.each_tab_mut(each);
                }
            }
        }
    }
}

/// A tab the pane the cursor is on can be moved to.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub tab: TabId,
    pub title: String,
    /// The place of the tab's group among the groups on screen.
    pub group: usize,
}

impl LayoutNode {
    /// The group the tab `tab` is in, if one here has it.
    fn group_with_tab(&self, tab: TabId) -> Option<TabGroupId> {
        match self {
            Self::Pane(_) => None,
            Self::Split { children, .. } => {
                (children.iter()).find_map(|child| child.node.group_with_tab(tab))
            }
            Self::Tabs(group) => match group.tabs.iter().any(|of| of.id == tab) {
                true => Some(group.id),
                false => group.tabs.iter().find_map(|of| of.root.group_with_tab(tab)),
            },
        }
    }
}

impl Cursor {
    /// The node the cursor is on: a pane, or a group as a whole.
    pub(crate) fn key(self) -> NodeKey {
        match self {
            Self::Pane(pane) => NodeKey::Pane(pane),
            Self::Strip(group) => NodeKey::Group(group),
        }
    }
}

impl TabGroup {
    /// Moves the tab at `from` to `at` -- the place between the tabs as
    /// they are, 0 before the first, their count after the last -- and
    /// shows it. `None` when that is the place it is at already; otherwise
    /// the pane the tab has active, which focus goes to.
    fn move_tab_to(&mut self, from: usize, at: usize) -> Option<PaneId> {
        let to = if at > from { at - 1 } else { at }.min(self.tabs.len() - 1);
        if to == from {
            return None;
        }
        let tab = self.tabs.remove(from);
        self.shown = tab.id;
        let active = tab.active;
        self.tabs.insert(to, tab);
        Some(active)
    }
}

impl Workspace {
    /// Puts the view `a` names -- a pane, or a tab group as a whole -- in
    /// the place of the one `b` names, and that one in `a`'s. A group goes
    /// in no tab of another group: one swapped with what is in a group is
    /// swapped with that group as a whole. `false`, a no-op, when either is
    /// not in the tree, they are the same, or one is in the other (a pane
    /// and the group it is in). Focus, and the workspace-mode cursor, stay
    /// on what they were on, which has moved.
    pub fn swap_nodes(&mut self, a: NodeKey, b: NodeKey) -> bool {
        let (a, b) = match (a, b) {
            (NodeKey::Group(_), _) => (a, self.outermost(b)),
            (_, NodeKey::Group(_)) => (self.outermost(a), b),
            _ => (a, b),
        };
        if a == b {
            return false;
        }
        let (Some(first), Some(second)) = (self.root.node(a).cloned(), self.root.node(b).cloned())
        else {
            return false;
        };
        if first.contains(b) || second.contains(a) {
            return false;
        }
        // A tab whose active pane moved away has the one that took its
        // place active instead.
        let mut took_place = HashMap::new();
        if let (NodeKey::Pane(moved), Some(instead)) = (a, second.representative()) {
            took_place.insert(moved, instead);
        }
        if let (NodeKey::Pane(moved), Some(instead)) = (b, first.representative()) {
            took_place.insert(moved, instead);
        }
        let held = NodeKey::Pane(PaneId::new());
        let NodeKey::Pane(holder) = held else {
            unreachable!("a pane's key");
        };
        self.root.put(a, LayoutNode::Pane(holder));
        self.root.put(b, first);
        self.root.put(held, second);
        self.root.each_tab_mut(&mut |tab| {
            if let Some(instead) = took_place.get(&tab.active) {
                tab.active = *instead;
            }
            if !tab.root.pane_ids().contains(&tab.active)
                && let Some(first) = tab.root.first_pane()
            {
                tab.active = first;
            }
        });
        if let Some(focus) = self.focus {
            self.note_focus(focus);
        }
        true
    }

    /// The outermost group `key` is in, as a whole; `key` itself where it
    /// is in none.
    fn outermost(&self, key: NodeKey) -> NodeKey {
        let NodeKey::Pane(pane) = key else {
            return key;
        };
        match self.root.tabs_around(pane).first() {
            Some((group, _)) => NodeKey::Group(*group),
            None => key,
        }
    }

    /// Shift and a direction in workspace mode: swaps what the cursor is on
    /// with what the cursor would move to in `direction`
    /// ([`Self::move_cursor`]). The cursor stays on what it was on, so it
    /// goes with it. `false` at an edge, or where the one is in the other.
    pub fn swap_cursor(&mut self, direction: Direction) -> bool {
        let Some(current) = self.workspace_cursor() else {
            return false;
        };
        let rects = layout_rects(&self.root);
        let Some(next) = nearest_in_direction(&rects, current, direction) else {
            return false;
        };
        self.swap_nodes(current.key(), next.key())
    }

    /// The place among `group`'s tabs of the tab `pane` is all of, if
    /// there is one.
    pub fn alone_in_a_tab_of(&self, pane: PaneId, group: TabGroupId) -> Option<usize> {
        let (_, tab) =
            (self.root.tabs_around(pane).last().copied()).filter(|(around, _)| *around == group)?;
        let tabs = &self.root.group(group)?.tabs;
        (tabs.iter()).position(|kept| kept.id == tab && kept.root == LayoutNode::Pane(pane))
    }

    /// Moves the pane `pane` into a new tab of `group`, last of its tabs,
    /// shown and with focus. `false`, a no-op, when either is unknown, or
    /// the pane is alone in a tab of `group` already (it would be the same
    /// tab), or `group` goes with the pane (the pane is all it has).
    pub fn move_pane_to_new_tab(&mut self, pane: PaneId, group: TabGroupId) -> bool {
        let Some(count) = self.root.group(group).map(|group| group.tabs.len()) else {
            return false;
        };
        if self.alone_in_a_tab_of(pane, group).is_some() {
            return false;
        }
        self.move_pane_to_new_tab_at(pane, group, count)
    }

    /// Moves the pane `pane` into a new tab of `group` at `at`, the place
    /// between its tabs as they are (0 before the first, their count after
    /// the last), shown and with focus. A pane alone in a tab of `group`
    /// already moves that tab there. `false`, a no-op, when either is
    /// unknown, or `group` goes with the pane (the pane is all it has), or
    /// the pane's tab is at that place already.
    pub fn move_pane_to_new_tab_at(&mut self, pane: PaneId, group: TabGroupId, at: usize) -> bool {
        if !self.root.contains(NodeKey::Pane(pane)) || self.root.group(group).is_none() {
            return false;
        }
        if let Some(from) = self.alone_in_a_tab_of(pane, group) {
            let Some(kept) = self.root.group_mut(group) else {
                return false;
            };
            if kept.move_tab_to(from, at).is_none() {
                return false;
            }
            self.note_focus(pane);
            return true;
        }
        let Some(mut rest) = self.root.without_pane(pane) else {
            return false;
        };
        if rest.group(group).is_none() {
            return false;
        }
        rest.flatten();
        self.root = rest;
        let tab = Tab {
            id: TabId::new(),
            root: LayoutNode::Pane(pane),
            active: pane,
        };
        // (The tabs of `group` are those `at` counted: what went with the
        // pane was a split's part in one of them, or not of `group`.)
        if let Some(group) = self.root.group_mut(group) {
            group.shown = tab.id;
            group.tabs.insert(at.min(group.tabs.len()), tab);
        }
        self.dissolve_lone_groups();
        self.note_focus(pane);
        true
    }

    /// The group the tab `tab` is in, and its place among that group's
    /// tabs.
    pub fn place_of_tab(&self, tab: TabId) -> Option<(TabGroupId, usize)> {
        let group = self.root.group_with_tab(tab)?;
        let tabs = &self.root.group(group)?.tabs;
        Some((group, tabs.iter().position(|kept| kept.id == tab)?))
    }

    /// Moves the tab `tab`, with every pane in it, to `at` among the tabs
    /// of `group` -- the place between them as they are, 0 before the
    /// first, their count after the last -- shown, its active pane with
    /// focus. A group it leaves with no tab goes, as a closed tab's does.
    /// `false`, a no-op, when either is unknown, or the tab is at that
    /// place already, or `group` is in the tab.
    pub fn move_tab(&mut self, tab: TabId, group: TabGroupId, at: usize) -> bool {
        let Some((from_group, from)) = self.place_of_tab(tab) else {
            return false;
        };
        if self.root.group(group).is_none() {
            return false;
        }
        if from_group == group {
            let Some(kept) = self.root.group_mut(group) else {
                return false;
            };
            let Some(active) = kept.move_tab_to(from, at) else {
                return false;
            };
            self.note_focus(active);
            return true;
        }
        let Some(moved) = self.root.tab(tab).cloned() else {
            return false;
        };
        // (Its group goes with it where the tab was all of it.)
        let Some(mut rest) = self.root.without_tab(tab) else {
            return false;
        };
        if rest.group(group).is_none() {
            return false;
        }
        rest.flatten();
        self.root = rest;
        let active = moved.active;
        // (The tabs of `group` are those `at` counted: the tab was not
        // one of them.)
        if let Some(kept) = self.root.group_mut(group) {
            kept.shown = moved.id;
            kept.tabs.insert(at.min(kept.tabs.len()), moved);
        }
        self.dissolve_lone_groups();
        self.note_focus(active);
        true
    }

    /// Moves the pane `pane` into the tab `tab`, beside that tab's active
    /// pane (after it, across), the tab shown and the pane with focus.
    /// `false`, a no-op, when either is unknown, or the pane is in that
    /// tab already.
    pub fn move_pane_to_tab(&mut self, pane: PaneId, tab: TabId) -> bool {
        if !self.root.contains(NodeKey::Pane(pane))
            || self
                .root
                .tabs_around(pane)
                .iter()
                .any(|(_, around)| *around == tab)
        {
            return false;
        }
        let Some(mut rest) = self.root.without_pane(pane) else {
            return false;
        };
        rest.flatten();
        let (Some(group), Some(beside)) = (
            rest.group_with_tab(tab),
            rest.tab(tab).map(|tab| tab.active),
        ) else {
            return false;
        };
        if !rest.split_beside(
            NodeKey::Pane(beside),
            LayoutNode::Pane(pane),
            SplitAxis::Horizontal,
            false,
        ) {
            return false;
        }
        rest.flatten();
        self.root = rest;
        if let Some(group) = self.root.group_mut(group) {
            group.shown = tab;
        }
        self.dissolve_lone_groups();
        self.note_focus(pane);
        true
    }

    /// Moves the pane `pane` beside the pane `target`, on its `side`,
    /// wherever `target` is -- in a tab not its own, too -- with focus.
    /// `false`, a no-op, when either is unknown or they are one.
    pub fn move_pane_beside(&mut self, pane: PaneId, target: PaneId, side: Side) -> bool {
        if pane == target
            || !self.root.contains(NodeKey::Pane(pane))
            || !self.root.contains(NodeKey::Pane(target))
        {
            return false;
        }
        let Some(mut rest) = self.root.without_pane(pane) else {
            return false;
        };
        rest.flatten();
        if !rest.split_beside(
            NodeKey::Pane(target),
            LayoutNode::Pane(pane),
            side.axis(),
            side.before(),
        ) {
            return false;
        }
        rest.flatten();
        self.root = rest;
        self.dissolve_lone_groups();
        self.note_focus(pane);
        true
    }

    /// Where the pane the cursor is on can be moved to with
    /// [`Self::move_cursor_pane_to_tab`]: every tab on screen but its own,
    /// in the order of their groups, outermost first, and of their strips.
    pub fn tabs_to_move_to(&self) -> Vec<Destination> {
        let Some(pane) = self.cursor_pane_id() else {
            return Vec::new();
        };
        let own = self.root.tabs_around(pane).last().map(|(_, tab)| *tab);
        let groups = self.root.visible_groups();
        (groups.iter().enumerate())
            .flat_map(|(place, group)| {
                (group.tabs.iter())
                    .filter(move |tab| Some(tab.id) != own)
                    .map(move |tab| Destination {
                        tab: tab.id,
                        title: self.tab_title(tab),
                        group: place,
                    })
            })
            .collect()
    }

    /// The Move to Tab command, to a tab of [`Self::tabs_to_move_to`]'s:
    /// the pane the cursor is on (focus, out of workspace mode) into it.
    pub fn move_cursor_pane_to_tab(&mut self, tab: TabId) -> bool {
        let Some(pane) = self.cursor_pane_id() else {
            return false;
        };
        self.move_pane_to_tab(pane, tab)
    }

    /// The Move to New Tab command: the pane the cursor is on (focus, out
    /// of workspace mode) into a new tab of the group it is in; a pane in
    /// no group goes to the group a new tab would ([`Self::open_tab`]'s).
    /// `false` where there is no such pane, or nothing would change.
    pub fn move_cursor_pane_to_new_tab(&mut self) -> bool {
        let Some(pane) = self.cursor_pane_id() else {
            return false;
        };
        let group = match self.root.tabs_around(pane).last() {
            Some((group, _)) => *group,
            None => self.group_for_new_tab(false),
        };
        self.move_pane_to_new_tab(pane, group)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ephyra::Arbitrary;

    use super::*;
    use crate::SessionKind;
    use crate::mode::WorkspaceMode;
    use crate::types::{LayoutChild, Pane, PluginPane, SplitAxis, TabGroup};

    /// A view pane of the workspace's, not yet anywhere in its tree.
    fn pane(workspace: &mut Workspace) -> PaneId {
        let pane = Pane::new(
            PluginPane {
                name: "view".to_string(),
                title: "view".to_string(),
                state: serde_json::Value::Null,
            },
            None,
        );
        let id = pane.id;
        workspace.panes.push(pane);
        id
    }

    /// A row of `left`, a group of two tabs, and `right`: the panes, the
    /// group, and the group's two tabs' panes.
    fn row() -> (Workspace, PaneId, PaneId, TabGroupId, PaneId, PaneId) {
        let mut workspace = Workspace::mvp();
        let (left, right) = (pane(&mut workspace), pane(&mut workspace));
        let (first, second) = (pane(&mut workspace), pane(&mut workspace));
        let mut group = TabGroup::of(LayoutNode::Pane(first), first);
        let second_tab = Tab {
            id: TabId::new(),
            root: LayoutNode::Pane(second),
            active: second,
        };
        group.tabs.push(second_tab);
        let group_id = group.id;
        let child = |node| LayoutChild { node, weight: 1.0 };
        workspace.root = LayoutNode::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                child(LayoutNode::Pane(left)),
                child(LayoutNode::Tabs(group)),
                child(LayoutNode::Pane(right)),
            ],
        };
        workspace.note_focus(left);
        (workspace, left, right, group_id, first, second)
    }

    fn order(workspace: &Workspace) -> Vec<NodeKey> {
        match &workspace.root {
            LayoutNode::Split { children, .. } => children
                .iter()
                .map(|child| child.node.first_key())
                .collect(),
            other => vec![other.first_key()],
        }
    }

    #[test]
    fn a_pane_moves_into_another_tab_beside_its_active_pane() {
        let (mut workspace, left, right, group, first, second) = row();
        let tabs: Vec<TabId> = (workspace.root.group(group).unwrap().tabs.iter())
            .map(|tab| tab.id)
            .collect();
        // From `left`, every tab can be gone to; from `first`, its own is not.
        workspace.workspace_mode = WorkspaceMode::Commands {
            cursor: Some(Cursor::Pane(left)),
        };
        let to: Vec<TabId> = (workspace.tabs_to_move_to().iter())
            .map(|to| to.tab)
            .collect();
        assert_eq!(to, tabs);
        workspace.workspace_mode = WorkspaceMode::Commands {
            cursor: Some(Cursor::Pane(first)),
        };
        let to: Vec<TabId> = (workspace.tabs_to_move_to().iter())
            .map(|to| to.tab)
            .collect();
        assert_eq!(to, [tabs[1]]);

        // `left` into the tab not shown: beside its active pane, the tab
        // shown, the focus on it.
        assert!(workspace.move_pane_to_tab(left, tabs[1]));
        assert_eq!(
            order(&workspace),
            [NodeKey::Group(group), NodeKey::Pane(right)]
        );
        let shown = workspace.root.group(group).unwrap();
        assert_eq!(shown.shown, tabs[1]);
        let LayoutNode::Split { axis, children } = &shown.tabs[1].root else {
            panic!("a split in the tab");
        };
        assert_eq!(*axis, SplitAxis::Horizontal);
        let panes: Vec<NodeKey> = children
            .iter()
            .map(|child| child.node.first_key())
            .collect();
        assert_eq!(panes, [NodeKey::Pane(second), NodeKey::Pane(left)]);
        assert!(workspace.is_active_pane(left));
        assert!(workspace.root.is_canonical());
        // Into the tab it is in already: nothing.
        assert!(!workspace.move_pane_to_tab(left, tabs[1]));
    }

    #[test]
    fn a_pane_moves_beside_another_on_a_side_into_its_tab() {
        let (mut workspace, left, right, group, first, _) = row();
        // `right` above `first`, in the group's first tab.
        assert!(workspace.move_pane_beside(right, first, Side::Up));
        assert_eq!(
            order(&workspace),
            [NodeKey::Pane(left), NodeKey::Group(group)]
        );
        let tab = &workspace.root.group(group).unwrap().tabs[0];
        let LayoutNode::Split { axis, children } = &tab.root else {
            panic!("a split in the tab");
        };
        assert_eq!(*axis, SplitAxis::Vertical);
        let panes: Vec<NodeKey> = children
            .iter()
            .map(|child| child.node.first_key())
            .collect();
        assert_eq!(panes, [NodeKey::Pane(right), NodeKey::Pane(first)]);
        assert!(workspace.is_active_pane(right));
        assert!(workspace.root.is_canonical());
        assert!(!workspace.move_pane_beside(right, right, Side::Left));
    }

    /// What a workspace is made by, each picking its pane or group by a
    /// number counted round.
    #[derive(Clone, Debug, PartialEq, ephyra::Arbitrary)]
    enum Made {
        Split { pane: u8, vertical: bool },
        Tab,
        BesideStrip { group: u8, left: bool },
        TabHere { pane: u8 },
        Focus { pane: u8 },
    }

    fn made(steps: &[Made]) -> Workspace {
        let mut workspace = Workspace::mvp();
        let pick = |all: Vec<PaneId>, at: u8| all[usize::from(at) % all.len()];
        for step in steps {
            let panes = workspace.root.pane_ids();
            match *step {
                Made::Split { pane, vertical } => {
                    let pane = pick(panes, pane);
                    let Some(session) = workspace.pane_session_id(pane) else {
                        continue;
                    };
                    let axis = match vertical {
                        true => SplitAxis::Vertical,
                        false => SplitAxis::Horizontal,
                    };
                    workspace.split_session_with_new_session(
                        session,
                        SessionKind::Terminal,
                        axis,
                        true,
                    );
                }
                Made::Tab => {
                    workspace.open_tab_with_new_session_activated(SessionKind::Terminal, true);
                }
                Made::BesideStrip { group, left } => {
                    let groups: Vec<TabGroupId> = (workspace.root.groups().into_iter())
                        .filter(|group| !group.tabs.is_empty())
                        .map(|group| group.id)
                        .collect();
                    let Some(&group) = groups.get(usize::from(group) % groups.len().max(1)) else {
                        continue;
                    };
                    workspace.workspace_mode = WorkspaceMode::Commands {
                        cursor: Some(Cursor::Strip(group)),
                    };
                    let side = if left { Side::Left } else { Side::Right };
                    workspace.split_cursor_with_new_session(SessionKind::Terminal, side, true);
                    workspace.exit_workspace_mode();
                }
                Made::TabHere { pane } if !panes.is_empty() => {
                    workspace.activate_pane(pick(panes, pane));
                    workspace.new_tab_at_cursor_with_new_session(SessionKind::Terminal);
                }
                Made::Focus { pane } if !panes.is_empty() => {
                    workspace.activate_pane(pick(panes, pane));
                }
                Made::TabHere { .. } | Made::Focus { .. } => {}
            }
        }
        workspace
    }

    /// Where the node `key` names is: the place of each child, or tab, on
    /// the way down to it.
    fn path(node: &LayoutNode, key: NodeKey) -> Option<Vec<usize>> {
        if node.is(key) {
            return Some(Vec::new());
        }
        let below: Vec<&LayoutNode> = match node {
            LayoutNode::Pane(_) => Vec::new(),
            LayoutNode::Split { children, .. } => {
                children.iter().map(|child| &child.node).collect()
            }
            LayoutNode::Tabs(group) => group.tabs.iter().map(|tab| &tab.root).collect(),
        };
        below.into_iter().enumerate().find_map(|(at, node)| {
            let mut path = path(node, key)?;
            path.insert(0, at);
            Some(path)
        })
    }

    /// Two views swapped trade places, and nothing else changes but the
    /// active pane of a tab one of them left, which is then the other;
    /// views that are one, where one is in the other or one is not in the
    /// tree are not swapped. (A group swapped with what is in another
    /// group is swapped with that group: the examples below.)
    #[ephyra::test(
        gen = (ephyra::gens::vec(Made::arbitrary()).len(0..=12), (ephyra::gens::int(0u8..=40), ephyra::gens::int(0u8..=40))),
        tests = 2_000
    )]
    fn swapped_views_trade_places_and_nothing_else_moves(
        input: (Vec<Made>, (u8, u8)),
    ) -> Result<(), String> {
        let (steps, (a, b)) = input;
        let mut workspace = made(&steps);
        let mut keys: Vec<NodeKey> = workspace
            .root
            .pane_ids()
            .into_iter()
            .map(NodeKey::Pane)
            .collect();
        keys.extend(
            workspace
                .root
                .groups()
                .into_iter()
                .map(|group| NodeKey::Group(group.id)),
        );
        keys.push(NodeKey::Pane(PaneId::new()));
        let (a, b) = (
            keys[usize::from(a) % keys.len()],
            keys[usize::from(b) % keys.len()],
        );
        let in_a_group = |key: NodeKey| match key {
            NodeKey::Pane(pane) => !workspace.root.tabs_around(pane).is_empty(),
            NodeKey::Group(_) => false,
        };
        let group = |key: NodeKey| matches!(key, NodeKey::Group(_));
        if (group(a) && in_a_group(b)) || (group(b) && in_a_group(a)) {
            return Ok(());
        }
        let before = workspace.clone();
        let swaps = a != b
            && (before.root.node(a))
                .zip(before.root.node(b))
                .is_some_and(|(first, second)| !first.contains(b) && !second.contains(a));
        let swapped = workspace.swap_nodes(a, b);
        let failure = |what: &str| Err(format!("{what}: {a:?} with {b:?} in {:?}", before.root));
        if swapped != swaps {
            return failure("swapped where it may not, or not where it may");
        }
        if !swapped {
            if workspace.root != before.root || workspace.focus != before.focus {
                return failure("changed without a swap");
            }
            return Ok(());
        }
        if path(&workspace.root, a) != path(&before.root, b)
            || path(&workspace.root, b) != path(&before.root, a)
        {
            return failure("not in each other's place");
        }
        let panes: HashSet<PaneId> = workspace.root.pane_ids().into_iter().collect();
        let were: HashSet<PaneId> = before.root.pane_ids().into_iter().collect();
        if panes != were || workspace.focus != before.focus || !workspace.root.is_canonical() {
            return failure("panes, focus or the tree's form changed");
        }
        let mut tabs = Vec::new();
        workspace
            .root
            .each_tab_mut(&mut |tab| tabs.push(tab.clone()));
        let mut tabs_before = Vec::new();
        before
            .clone()
            .root
            .each_tab_mut(&mut |tab| tabs_before.push(tab.clone()));
        for tab in &tabs {
            if !tab.root.pane_ids().contains(&tab.active) {
                return failure("a tab's active pane is not in it");
            }
            if !tab.root.groups().is_empty() {
                return failure("a group in a tab");
            }
            let Some(was) = tabs_before.iter().find(|was| was.id == tab.id) else {
                continue;
            };
            let (NodeKey::Pane(a), NodeKey::Pane(b)) = (a, b) else {
                continue;
            };
            for (left, took) in [(a, b), (b, a)] {
                if was.active == left && !tab.root.pane_ids().contains(&left) && tab.active != took
                {
                    return failure("a tab one left has not the other active");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_group_swapped_with_what_is_in_another_group_swaps_with_that_group() {
        let (mut workspace, left, right, group, ..) = row();
        // `right` made a group of its own: the row is a pane and two groups.
        let other = TabGroup::of(LayoutNode::Pane(right), right);
        let other_id = other.id;
        workspace.root.replace_pane(right, other);
        assert!(workspace.swap_nodes(NodeKey::Group(group), NodeKey::Pane(right)));
        assert_eq!(
            order(&workspace),
            [
                NodeKey::Pane(left),
                NodeKey::Group(other_id),
                NodeKey::Group(group)
            ]
        );
        // No group is in a tab of another.
        let nested = (workspace.root.groups().into_iter())
            .any(|outer| outer.tabs.iter().any(|tab| !tab.root.groups().is_empty()));
        assert!(!nested);
    }

    #[test]
    fn what_is_in_the_other_or_not_here_is_not_swapped() {
        let (mut workspace, left, _, group, first, _) = row();
        let before = workspace.root.clone();
        assert!(!workspace.swap_nodes(NodeKey::Pane(first), NodeKey::Group(group)));
        assert!(!workspace.swap_nodes(NodeKey::Pane(left), NodeKey::Pane(left)));
        assert!(!workspace.swap_nodes(NodeKey::Pane(left), NodeKey::Pane(PaneId::new())));
        assert_eq!(workspace.root, before);
    }

    #[test]
    fn shift_and_a_direction_swap_with_what_the_cursor_would_move_to() {
        let (mut workspace, left, right, group, first, _) = row();
        workspace.workspace_mode = WorkspaceMode::Commands {
            cursor: Some(Cursor::Pane(left)),
        };
        // Right of `left` is the group's shown pane.
        assert!(workspace.swap_cursor(Direction::Right));
        assert_eq!(order(&workspace)[0], NodeKey::Pane(first));
        // The cursor went with it: on again, it goes on.
        assert_eq!(workspace.workspace_mode.cursor(), Some(Cursor::Pane(left)));
        assert!(!workspace.swap_cursor(Direction::Up));
        // On the strip, the group goes as a whole.
        workspace.workspace_mode = WorkspaceMode::Commands {
            cursor: Some(Cursor::Strip(group)),
        };
        assert!(workspace.swap_cursor(Direction::Right));
        assert_eq!(
            order(&workspace),
            [
                NodeKey::Pane(first),
                NodeKey::Pane(right),
                NodeKey::Group(group)
            ]
        );
        // At the edge, nothing.
        assert!(!workspace.swap_cursor(Direction::Right));
    }

    #[test]
    fn a_pane_moves_into_a_new_tab_of_a_group() {
        let (mut workspace, left, right, group, ..) = row();
        assert!(workspace.move_pane_to_new_tab(right, group));
        assert_eq!(
            order(&workspace),
            [NodeKey::Pane(left), NodeKey::Group(group)]
        );
        let tabs = &workspace.root.group(group).expect("the group").tabs;
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[2].root, LayoutNode::Pane(right));
        assert!(workspace.is_active_pane(right));
        assert!(workspace.root.is_canonical());
        // Alone in a tab of it already: the same tab.
        assert!(!workspace.move_pane_to_new_tab(right, group));
    }

    #[test]
    fn a_pane_moves_into_a_new_tab_at_a_place_between_a_group_s_tabs() {
        let (mut workspace, left, right, group, first, second) = row();
        let tabs = |workspace: &Workspace| -> Vec<LayoutNode> {
            (workspace.root.group(group).expect("the group").tabs.iter())
                .map(|tab| tab.root.clone())
                .collect()
        };
        // Between the two tabs.
        assert!(workspace.move_pane_to_new_tab_at(right, group, 1));
        assert_eq!(
            tabs(&workspace),
            [
                LayoutNode::Pane(first),
                LayoutNode::Pane(right),
                LayoutNode::Pane(second)
            ]
        );
        assert!(workspace.is_active_pane(right));
        assert!(workspace.root.is_canonical());
        // Before the first.
        assert!(workspace.move_pane_to_new_tab_at(left, group, 0));
        assert_eq!(tabs(&workspace)[0], LayoutNode::Pane(left));
        assert_eq!(order(&workspace), [NodeKey::Group(group)]);
    }

    #[test]
    fn a_tab_moves_between_its_group_s_tabs() {
        let (mut workspace, _, right, group, first, second) = row();
        assert!(workspace.move_pane_to_new_tab(right, group));
        let tabs = |workspace: &Workspace| -> Vec<LayoutNode> {
            (workspace.root.group(group).expect("the group").tabs.iter())
                .map(|tab| tab.root.clone())
                .collect()
        };
        let tab = workspace.tab_of(first).expect("the first's tab");
        assert_eq!(workspace.place_of_tab(tab), Some((group, 0)));
        // On either side of its own place, it stays.
        assert!(!workspace.move_tab(tab, group, 0));
        assert!(!workspace.move_tab(tab, group, 1));
        // Last, shown, its pane with focus.
        assert!(workspace.move_tab(tab, group, 3));
        assert_eq!(
            tabs(&workspace),
            [
                LayoutNode::Pane(second),
                LayoutNode::Pane(right),
                LayoutNode::Pane(first)
            ]
        );
        assert_eq!(workspace.place_of_tab(tab), Some((group, 2)));
        assert!(workspace.is_active_pane(first));
        assert!(workspace.root.is_canonical());
    }

    #[test]
    fn a_tab_moves_to_another_group_and_takes_with_it_one_it_was_all_of() {
        let (mut workspace, left, right, group, first, second) = row();
        // `right` in a group of its own, its one tab split.
        let below = pane(&mut workspace);
        let other = TabGroup::of(
            LayoutNode::Split {
                axis: SplitAxis::Vertical,
                children: vec![
                    LayoutChild {
                        node: LayoutNode::Pane(right),
                        weight: 1.0,
                    },
                    LayoutChild {
                        node: LayoutNode::Pane(below),
                        weight: 1.0,
                    },
                ],
            },
            right,
        );
        let other_id = other.id;
        assert!(
            workspace
                .root
                .put(NodeKey::Pane(right), LayoutNode::Tabs(other))
        );
        let tab = workspace.tab_of(below).expect("the split tab");

        // Between the group's two tabs, with both its panes: the group it
        // was all of goes.
        assert!(workspace.move_tab(tab, group, 1));
        assert!(workspace.root.group(other_id).is_none());
        assert_eq!(
            order(&workspace),
            [NodeKey::Pane(left), NodeKey::Group(group)]
        );
        assert_eq!(workspace.place_of_tab(tab), Some((group, 1)));
        let tabs = &workspace.root.group(group).expect("the group").tabs;
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[0].root, LayoutNode::Pane(first));
        assert_eq!(tabs[1].root.pane_ids(), vec![right, below]);
        assert_eq!(tabs[2].root, LayoutNode::Pane(second));
        assert!(workspace.is_active_pane(right));
        assert!(workspace.root.is_canonical());
    }

    #[test]
    fn a_pane_alone_in_a_tab_moves_that_tab_between_the_others() {
        let (mut workspace, _, right, group, first, second) = row();
        assert!(workspace.move_pane_to_new_tab(right, group));
        let tabs = |workspace: &Workspace| -> Vec<LayoutNode> {
            (workspace.root.group(group).expect("the group").tabs.iter())
                .map(|tab| tab.root.clone())
                .collect()
        };
        let three = tabs(&workspace);
        // On either side of its own place, it stays.
        assert!(!workspace.move_pane_to_new_tab_at(first, group, 0));
        assert!(!workspace.move_pane_to_new_tab_at(first, group, 1));
        assert_eq!(tabs(&workspace), three);
        // The first goes last, its tab the one shown.
        assert!(workspace.move_pane_to_new_tab_at(first, group, 3));
        assert_eq!(
            tabs(&workspace),
            [
                LayoutNode::Pane(second),
                LayoutNode::Pane(right),
                LayoutNode::Pane(first)
            ]
        );
        assert!(workspace.is_active_pane(first));
        // And back before the second.
        assert!(workspace.move_pane_to_new_tab_at(first, group, 0));
        assert_eq!(tabs(&workspace)[0], LayoutNode::Pane(first));
    }

    #[test]
    fn move_to_new_tab_takes_the_cursor_s_pane_to_the_group_it_is_in() {
        let (mut workspace, left, _, group, first, _) = row();
        // A pane split in a tab is the group's next tab.
        let beside = pane(&mut workspace);
        let tab = workspace
            .root
            .group(group)
            .and_then(TabGroup::shown_tab)
            .map(|tab| tab.id);
        if let Some(tab) = tab.and_then(|tab| workspace.root.tab_mut(tab)) {
            tab.root.split_pane(first, beside, SplitAxis::Vertical);
        }
        workspace.note_focus(beside);
        assert!(workspace.move_cursor_pane_to_new_tab());
        assert_eq!(
            workspace.root.group(group).expect("the group").tabs.len(),
            3
        );
        assert!(workspace.is_active_pane(beside));
        // A pane in no group goes to the group that last had focus.
        workspace.note_focus(left);
        assert!(workspace.move_cursor_pane_to_new_tab());
        assert_eq!(
            workspace.root.group(group).expect("the group").tabs.len(),
            4
        );
        assert_eq!(order(&workspace)[0], NodeKey::Group(group));
    }
}
