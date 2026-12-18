//! The shell around the views, over `horizon-workspace`'s model with a
//! real shell in each terminal pane: splits, the mode's cursor, tabs, the
//! palette, a boundary dragged, and what closing and exiting leave.

use horizon_ui::testing::Driven;
use std::time::{Duration, Instant};

use horizon::workspace::{Modal, Opening, Shell};
use horizon_control::contract::{EnvelopeBody, Invoke, Query};
use horizon_control::host::executor::ControlRequest;
use horizon_ui::App;
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{BlitzKeyEvent, BlitzPointerId, KeyState, UiEventData};
use horizon_ui::testing::{Picture, Pointer, click_at, pointer, pointer_with, right_click_at};
use horizon_workspace::{Cursor, PaneId, Workspace};
use keyboard_types::{Key, Modifiers, NamedKey};

mod support;
use support::OnTheShell;

struct Opened {
    app: App,
    shell: Shell,
    /// The element the shell's view returned: what the tests look under.
    root: NodeId,
    /// The test's own directories, dropped after the app and the shell.
    scratch: std::cell::RefCell<Vec<tempfile::TempDir>>,
}

fn open() -> Opened {
    open_with(Opening::default())
}

fn open_with(opening: Opening) -> Opened {
    let (app, shell, root) = support::open_shell(1200, 800, opening);
    Opened {
        app,
        shell,
        root,
        scratch: std::cell::RefCell::new(Vec::new()),
    }
}

impl horizon_ui::testing::Driven for Opened {
    fn app(&self) -> &App {
        &self.app
    }
}

impl support::OnTheShell for Opened {
    fn shell(&self) -> &Shell {
        &self.shell
    }
}
impl Opened {
    /// The active tab's panes, in the order of their places.
    fn panes(&self) -> Vec<PaneId> {
        self.model(|model| model.visible_panes().iter().map(|pane| pane.id).collect())
    }

    fn sessions(&self) -> usize {
        self.model(|model| model.session_summaries().len())
    }

    /// A press in the middle of `pane`, which takes the focus there.
    fn click_pane(&self, pane: PaneId) {
        let index = (self.panes().iter())
            .position(|shown| *shown == pane)
            .expect("the pane is shown");
        let (x, y) = self.middle(self.all("pane")[index]);
        click_at(&self.app, x, y);
        self.settle();
    }

    /// Closes a pane as `x` on it does: the mode's cursor starts on the
    /// pane with the focus.
    fn closing(&self, pane: PaneId) {
        self.click_pane(pane);
        self.chord();
        self.character("x");
    }

    /// The display as it is set: `width` by `height` device pixels, at
    /// `scale` of them to a CSS pixel.
    fn at_scale(&self, width: u32, height: u32, scale: f32) {
        use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};
        (self.app.document().borrow_mut()).set_viewport(Viewport::new(
            width,
            height,
            scale,
            ColorScheme::Light,
        ));
        self.app.resolve();
    }

    fn paint(&self) -> Picture {
        horizon_ui::testing::paint(&self.app)
    }

    fn mode(&self) -> bool {
        self.model(Workspace::is_workspace_mode_active)
    }

    /// The elements of a class, in document order.
    fn all(&self, class: &str) -> Vec<NodeId> {
        horizon_ui::testing::find(&self.app, self.root, class)
    }

    fn named(&self, key: NamedKey) {
        self.key_with(Key::Named(key), Modifiers::default());
    }

    /// Types a command into whatever has the focus, and Enter.
    fn run(&self, command: &str) {
        self.type_text(command);
        self.named(NamedKey::Enter);
    }

    fn text(&self, pane: PaneId) -> String {
        self.shell.terminal(pane).expect("a terminal").text()
    }

    fn wait(&self, pane: PaneId, what: &str, met: impl Fn(&str) -> bool) {
        self.until(what, || met(&self.text(pane)));
    }

    fn prompt(&self, pane: PaneId) {
        self.wait(pane, "a prompt", |text| text.trim_end().ends_with('$'));
    }
}

#[test]
fn a_split_puts_a_second_terminal_beside_the_first_and_the_keys_go_to_it() {
    let opened = open();
    let first = opened.panes()[0];
    opened.prompt(first);

    opened.chord();
    assert!(opened.mode());
    opened.character("s");
    assert!(!opened.mode());
    let panes = opened.panes();
    assert_eq!(panes.len(), 2);
    assert_eq!(panes[0], first);
    let boxes: Vec<_> = (opened.all("pane").into_iter())
        .map(|pane| opened.bounds(pane))
        .collect();
    assert_eq!(boxes.len(), 2);
    let (left, right) = (boxes[0], boxes[1]);
    // Side by side, the boundary's line between them.
    assert!(
        (right.0 - (left.0 + left.2) - 1.).abs() < 0.5,
        "{left:?} {right:?}"
    );
    assert!((left.2 - right.2).abs() < 1., "{left:?} {right:?}");
    assert_eq!(left.1, right.1);

    // The new pane has the focus.
    opened.prompt(panes[1]);
    opened.run("echo second-$((1+1))");
    opened.wait(panes[1], "the output", |text| text.contains("second-2"));
    assert!(!opened.text(first).contains("second"));
}

/// Two panes side by side, the second with the focus, in workspace mode:
/// the shell and the panes.
fn in_the_mode_over_a_split() -> (Opened, Vec<PaneId>) {
    let opened = open();
    opened.chord();
    opened.character("s");
    let panes = opened.panes();
    opened.chord();
    (opened, panes)
}

/// The mode's cursor starts on the pane with the focus, and moves alone,
/// over panes it veils.
#[test]
fn the_modes_cursor_starts_on_the_pane_with_the_focus_and_moves_alone() {
    let (opened, panes) = in_the_mode_over_a_split();
    let elements = opened.all("pane");
    assert_eq!(opened.all("cursor"), vec![elements[1]]);
    opened.character("h");
    assert_eq!(opened.all("cursor"), vec![elements[0]]);
    assert_eq!(opened.all("veil").len(), 2);
    assert!(opened.model(|model| model.is_active_pane(panes[1])));
}

/// `x` closes the pane the cursor is on, which detaches the session shown
/// there: it goes on. The pane that stays has the keys.
#[test]
fn x_closes_the_pane_the_modes_cursor_is_on_and_detaches_its_session() {
    let (opened, panes) = in_the_mode_over_a_split();
    let elements = opened.all("pane");
    opened.character("h");
    opened.character("x");
    assert!(!opened.mode());
    assert_eq!(opened.panes(), vec![panes[1]]);
    assert_eq!(opened.all("pane"), vec![elements[1]]);
    assert_eq!(opened.sessions(), 2);
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
    opened.prompt(panes[1]);
    opened.run("echo stayed");
    opened.wait(panes[1], "the output", |text| {
        text.lines().any(|line| line == "stayed")
    });
}

/// Ending a detached session is a command of its own.
#[test]
fn a_detached_session_is_ended_by_a_command_of_its_own() {
    let (opened, panes) = in_the_mode_over_a_split();
    opened.character("x");
    assert_eq!(opened.panes(), vec![panes[0]]);
    assert_eq!(opened.sessions(), 2);
    opened.chord();
    opened.character(":");
    opened.commit("terminate all");
    opened.named(NamedKey::Enter);
    assert_eq!(opened.sessions(), 1);
}

/// In the mode, Shift and a direction swap what the cursor is on with what
/// it would move to; the cursor goes with it, and the mode stays. At the
/// edge, nothing.
#[test]
fn shift_and_a_direction_swap_the_pane_the_modes_cursor_is_on() {
    let (opened, panes) = in_the_mode_over_a_split();
    opened.key_with(Key::Character("H".into()), Modifiers::SHIFT);
    assert!(opened.mode());
    assert_eq!(opened.panes(), vec![panes[1], panes[0]]);
    let elements = opened.all("pane");
    assert_eq!(opened.all("cursor").len(), 1);
    assert_eq!(
        opened.bounds(opened.all("cursor")[0]),
        opened.bounds(elements[0])
    );
    opened.key_with(Key::Named(NamedKey::ArrowRight), Modifiers::SHIFT);
    assert_eq!(opened.panes(), panes);
    opened.key_with(Key::Character("L".into()), Modifiers::SHIFT);
    assert_eq!(opened.panes(), panes);
}

impl Opened {
    /// Move to Tab, `m`, in the mode, to its first choice, a new tab.
    fn move_to_a_new_tab(&self) {
        self.character("m");
        assert_eq!(self.shell.modal(), Some(Modal::MoveTo));
        self.named(NamedKey::Enter);
        assert_eq!(self.shell.modal(), None);
    }
}

/// Move to Tab, `m`: a new tab of the group first, the pane with the focus
/// a tab of its own there, shown, with the keys. The mode stays.
#[test]
fn m_moves_the_pane_with_the_focus_to_a_new_tab() {
    let (opened, panes) = in_the_mode_over_a_split();
    let tabs = opened.model(Workspace::tab_count);
    opened.move_to_a_new_tab();
    assert_eq!(opened.model(Workspace::tab_count), tabs + 1);
    assert_eq!(opened.panes(), vec![panes[1]]);
    assert!(opened.model(|model| model.is_active_pane(panes[1])));
    assert!(opened.mode());
}

/// Alone in its tab, a new tab leaves a pane where it is.
#[test]
fn a_pane_alone_in_its_tab_moved_to_a_new_tab_stays_where_it_is() {
    let (opened, _) = in_the_mode_over_a_split();
    opened.move_to_a_new_tab();
    let tabs = opened.model(Workspace::tab_count);
    opened.move_to_a_new_tab();
    assert_eq!(opened.model(Workspace::tab_count), tabs);
}

/// To another tab, not shown, after it: the pane goes beside that tab's
/// active pane, and its own tab, empty, goes.
#[test]
fn m_moves_a_pane_beside_the_active_pane_of_another_tab() {
    let (opened, panes) = in_the_mode_over_a_split();
    let tabs = opened.model(Workspace::tab_count);
    opened.move_to_a_new_tab();
    opened.character("m");
    assert_eq!(opened.all("item").len(), 2);
    opened.named(NamedKey::ArrowDown);
    opened.named(NamedKey::Enter);
    assert_eq!(opened.model(Workspace::tab_count), tabs);
    assert_eq!(opened.panes(), panes);
    assert!(opened.model(|model| model.is_active_pane(panes[1])));
}

#[test]
fn a_pane_that_is_all_of_its_tab_has_a_tag_with_its_name() {
    let opened = open();
    assert_eq!(opened.panes().len(), 1);
    // Named by its tab's label, the pane still has its tag laid out --
    // the grip and its name -- to show when the pointer comes over it.
    let tags = opened.all("tag");
    assert_eq!(tags.len(), 1);
    let (_, _, width, height) = opened.bounds(tags[0]);
    assert!(
        width > 0. && height > 0.,
        "the tag is laid out: {width}x{height}"
    );
    // Its name is the pane's label.
    let label = opened.model(|model| model.pane_label(opened.panes()[0]));
    let names = opened.all("tag-name");
    assert_eq!(names.len(), 1);
    assert_eq!(Some(opened.text_of(names[0])), label);
}

impl Opened {
    /// Two panes side by side, each with its tag. The panes.
    fn split_with_tags(&self) -> Vec<PaneId> {
        self.chord();
        self.character("s");
        let panes = self.panes();
        assert_eq!(panes.len(), 2);
        assert_eq!(self.all("tag").len(), 2);
        panes
    }

    /// The first pane taken by its tag, the pointer over it first.
    fn take_by_the_tag(&self) -> (f32, f32) {
        let tag = self.middle(self.all("tag")[0]);
        pointer(&self.app, tag.0, tag.1, Pointer::Move);
        self.settle();
        pointer(&self.app, tag.0, tag.1, Pointer::Down);
        self.settle();
        tag
    }
}

/// A pane of a split tab has a tag -- its tab's label names the other
/// pane, or both -- which shows while the pointer is over the pane. Taken
/// by it and moved over the other pane, a line marks that pane's side
/// nearest the pointer and the view's title goes beside the pointer;
/// dropped there, it goes beside the other pane on that side.
#[test]
fn a_view_dragged_by_its_tag_over_another_goes_beside_it() {
    let opened = open();
    let panes = opened.split_with_tags();
    let hidden = || opened.all("hidden").len();
    let (x, y, width, height) = opened.bounds(opened.all("pane")[1]);
    // Nearer the other pane's right side than any other.
    let to = (x + width * 0.7, y + height / 2.);
    opened.take_by_the_tag();
    assert_eq!(hidden(), 1, "the title waits for a move");
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.all("landing").len(), 1);
    assert_eq!(opened.all("to-right").len(), 1);
    // (The view taken is faded by what is laid over it.)
    assert_eq!(opened.all("lifted").len(), 1);
    assert_eq!(hidden(), 0);
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.panes(), vec![panes[1], panes[0]]);
    assert!(opened.all("landing").is_empty());
    assert_eq!(hidden(), 1);
}

#[test]
fn a_press_on_a_tag_that_does_not_go_far_moves_nothing() {
    let opened = open();
    let panes = opened.split_with_tags();
    let tag = opened.take_by_the_tag();
    pointer(&opened.app, tag.0 + 1., tag.1, Pointer::Drag);
    pointer(&opened.app, tag.0 + 1., tag.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.panes(), panes);
}

/// On the second half of the group's one label, a line after it: the view
/// dropped there is a new tab of the group.
#[test]
fn a_view_dragged_by_its_tag_onto_the_strip_is_a_new_tab_there() {
    let opened = open();
    let panes = opened.split_with_tags();
    let tabs = opened.model(Workspace::tab_count);
    let (x, y, width, height) = opened.bounds(opened.all("tab-label")[0]);
    let strip = (x + width * 0.75, y + height / 2.);
    opened.take_by_the_tag();
    pointer(&opened.app, strip.0, strip.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.all("landing").len(), 1);
    assert_eq!(opened.all("to-right").len(), 1);
    pointer(&opened.app, strip.0, strip.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), tabs + 1);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    // (The view taken, the first.)
    assert_eq!(opened.panes(), vec![panes[0]]);
}

/// A first tab of two panes, and a second of one, shown: the shell, the
/// first's panes and the second's.
fn two_tabs_the_first_split() -> (Opened, Vec<PaneId>, Vec<PaneId>) {
    let opened = open();
    opened.chord();
    opened.character("s");
    let split = opened.panes();
    assert_eq!(split.len(), 2);
    opened.chord();
    opened.character("t");
    let second = opened.panes();
    (opened, split, second)
}

impl Opened {
    /// The point `share` of the way across `label`, at its middle height.
    fn on(&self, label: NodeId, share: f32) -> (f32, f32) {
        let (x, y, width, height) = self.bounds(label);
        (x + width * share, y + height / 2.)
    }
}

/// The first tab by its label onto the second half of the second's: a
/// line after that label, the tabs on the way as they are, and the tab's
/// title along. Dropped there, the tab is last, shown, with both its
/// views.
#[test]
fn a_tab_dragged_by_its_label_moves_between_the_labels_with_its_views() {
    let (opened, split, second) = two_tabs_the_first_split();
    let labels = opened.all("tab-label");
    let (from, to) = (opened.middle(labels[0]), opened.on(labels[1], 0.75));
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    assert_eq!(opened.panes(), second);
    assert_eq!(opened.all("to-right").len(), 1);
    assert_eq!(opened.all("hidden").len(), 0, "the tab's title goes along");
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    assert_eq!(opened.panes(), split);
}

/// Beside its own place a tab would stay, and over a view it goes
/// nowhere: no line, and nothing moves.
#[test]
fn a_tab_dragged_beside_its_own_place_or_over_a_view_goes_nowhere() {
    let (opened, _, second) = two_tabs_the_first_split();
    let labels = opened.all("tab-label");
    let from = opened.middle(labels[1]);
    let view = opened.middle(opened.all("pane")[0]);
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    let own = opened.on(labels[0], 0.75);
    pointer(&opened.app, own.0, own.1, Pointer::Drag);
    opened.settle();
    assert!(opened.all("landing").is_empty());
    pointer(&opened.app, view.0, view.1, Pointer::Drag);
    opened.settle();
    assert!(opened.all("landing").is_empty());
    pointer(&opened.app, view.0, view.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert_eq!(opened.panes(), second);
}

#[test]
fn a_tab_dragged_by_its_label_selects_no_text() {
    let opened = open();
    opened.chord();
    opened.character("t");
    let labels = opened.all("tab-label");
    let (from, to) = (opened.middle(labels[0]), opened.middle(labels[1]));
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    opened.settle();
    let selected = opened.app.document().borrow().get_text_selection_ranges();
    assert!(selected.is_empty(), "{selected:?}");
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    opened.settle();
    // (A click on a label still shows its tab.)
    let (x, y) = opened.middle(opened.all("tab-label")[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
}

#[test]
fn a_label_clicked_with_a_move_while_pressed_shows_its_tab() {
    let opened = open();
    opened.chord();
    opened.character("t");
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    // A move in place while the button is down: the press on the label,
    // whose default is prevented, is still where a drag is measured from,
    // so the click that follows shows the tab.
    let (x, y) = opened.middle(opened.all("tab-label")[0]);
    pointer(&opened.app, x, y, Pointer::Move);
    pointer(&opened.app, x, y, Pointer::Down);
    pointer(&opened.app, x, y, Pointer::Drag);
    pointer(&opened.app, x, y, Pointer::Up);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
}

#[test]
fn the_new_tab_button_opens_a_tab_in_its_group() {
    let opened = open();
    let right_group = opened.model(|model| model.current_group().unwrap());
    left_of_the_group(&opened);
    opened.chord();
    opened.character("t");
    assert_ne!(opened.model(Workspace::current_group), Some(right_group));

    let buttons = opened.all("new-tab");
    assert_eq!(buttons.len(), 2);
    let right = buttons[1];
    let (x, y) = opened.middle(right);
    click_at(&opened.app, x, y);
    opened.settle();

    assert_eq!(opened.model(Workspace::current_group), Some(right_group));
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    let counts = opened.model(|model| {
        model
            .tab_groups()
            .iter()
            .map(|group| group.tabs.len())
            .collect::<Vec<_>>()
    });
    assert_eq!(counts, [2, 2]);
    let (x, _, width, _) = opened.bounds(opened.all("tab-label")[3]);
    assert!(opened.bounds(right).0 >= x + width);
}

#[test]
fn a_tab_dragged_onto_another_groups_strip_goes_into_it() {
    let opened = open();
    let first = opened.panes()[0];
    // A group of its own on the left: a pane beside the group, with a
    // tab opened from it.
    let left = left_of_the_group(&opened);
    opened.click_pane(left);
    opened.chord();
    opened.character("t");
    opened.settle();
    assert_eq!(opened.model(|model| model.tab_groups().len()), 2);
    // (The left group's two labels, then the first group's one.)
    let labels = opened.all("tab-label");
    assert_eq!(labels.len(), 3);

    // The first group's one tab onto the first half of the left group's
    // second label: it goes between the two, and its group goes.
    let from = opened.middle(labels[2]);
    let (x, y, width, height) = opened.bounds(labels[1]);
    let to = (x + width * 0.25, y + height / 2.);
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.all("to-left").len(), 1);
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    opened.settle();
    let groups = opened.model(|model| {
        (model.tab_groups().iter())
            .map(|group| group.tabs.len())
            .collect::<Vec<_>>()
    });
    assert_eq!(groups, vec![3]);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    assert_eq!(opened.panes(), vec![first]);
}

#[test]
fn a_view_taken_by_its_tag_goes_into_a_tab_shown_on_the_way() {
    let opened = open();
    let first = opened.panes()[0];
    opened.chord();
    opened.character("t");
    assert_eq!(opened.model(Workspace::tab_count), 2);
    let second = opened.panes()[0];

    // The second tab's view by its tag over the first tab's label: the
    // first tab is shown.
    let from = opened.middle(opened.all("tag")[0]);
    let label = opened.middle(opened.all("tab-label")[0]);
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    opened.settle();
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    pointer(&opened.app, label.0, label.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 0);

    // Still held, onto the lower edge of the first tab's view: the view
    // goes below it, in that tab.
    let (x, y, width, height) = opened.bounds(opened.all("pane")[0]);
    let edge = (x + width / 2., y + height * 0.9);
    pointer(&opened.app, edge.0, edge.1, Pointer::Drag);
    opened.settle();
    assert_eq!(opened.all("to-bottom").len(), 1);
    pointer(&opened.app, edge.0, edge.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 1);
    assert_eq!(opened.panes(), vec![first, second]);
    let panes = opened.all("pane");
    let (above, below) = (opened.bounds(panes[0]), opened.bounds(panes[1]));
    assert!(above.1 + above.3 <= below.1, "{above:?} {below:?}");
    assert_eq!(above.0, below.0);
}

#[test]
fn tabs_open_cycle_and_are_picked_from_the_strip() {
    let opened = open();
    let first = opened.all("pane");
    opened.chord();
    opened.character("t");
    assert!(!opened.mode());
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    let labels = opened.all("tab-label");
    assert_eq!(labels.len(), 2);
    assert_eq!(opened.all("active"), vec![labels[1]]);
    // The tab shown is the new one: the first tab's pane is off the page.
    let second = opened.all("pane");
    assert_eq!(second.len(), 1);
    assert_ne!(second, first);

    // Tab and Shift+Tab go around the strip, and the mode stays on.
    opened.chord();
    opened.named(NamedKey::Tab);
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    assert_eq!(opened.all("pane"), first);
    opened.key_with(Key::Named(NamedKey::Tab), Modifiers::SHIFT);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    assert!(opened.mode());
    opened.named(NamedKey::Escape);
    assert!(!opened.mode());

    let (x, y) = opened.middle(labels[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    assert_eq!(opened.all("active"), vec![labels[0]]);
    // The first tab's terminal is the one it had, and has the keys.
    let pane = opened.panes()[0];
    opened.prompt(pane);
    opened.run("echo back");
    opened.wait(pane, "the output", |text| {
        text.lines().any(|line| line == "back")
    });
}

#[test]
fn the_palette_runs_the_command_chosen_from_what_is_typed() {
    let opened = open();
    opened.chord();
    opened.character(":");
    assert!(opened.shell.modal() == Some(Modal::Palette));
    // The mode stays on under the palette, and Escape goes back to it.
    opened.named(NamedKey::Escape);
    assert_eq!(opened.shell.modal(), None);
    assert!(opened.mode());

    opened.character(":");
    let every = opened.all("item").len();
    assert!(every > 4, "{every} commands");
    // Some cannot be run as things are: a lone pane is not closed from
    // the palette, no session is detached to end, no agent waits.
    let disabled = opened.all("disabled").len();
    assert!((3..every).contains(&disabled), "{disabled} of {every}");
    opened.commit("split d");
    assert_eq!(opened.all("item").len(), 1);
    opened.named(NamedKey::Enter);
    assert_eq!(opened.shell.modal(), None);
    assert!(!opened.mode());
    let boxes: Vec<_> = (opened.all("pane").into_iter())
        .map(|pane| opened.bounds(pane))
        .collect();
    assert_eq!(boxes.len(), 2);
    let (top, bottom) = (boxes[0], boxes[1]);
    assert!(top.1 + top.3 <= bottom.1, "{top:?} {bottom:?}");
    assert_eq!(top.0, bottom.0);
}

#[test]
fn the_palette_keeps_its_width_and_its_rows_their_lines_as_what_is_typed_narrows_it() {
    let opened = open();
    opened.chord();
    opened.character(":");
    let picker = opened.all("picker");
    assert_eq!(picker.len(), 1);
    // Each row's words are laid out in the box the row has: lines broken
    // at another width would be painted out of it, over the rows below.
    let held = || {
        let document = opened.app.document();
        let document = document.borrow();
        for class in ["name", "about"] {
            for node in opened.all(class) {
                let text = (document.get_node(node).and_then(|node| node.element_data()))
                    .and_then(|element| element.inline_layout_data.as_ref())
                    .expect("words");
                let height = document
                    .get_client_bounding_rect(node)
                    .expect("a box")
                    .height;
                assert!(
                    (f64::from(text.layout.height()) - height).abs() < 1.,
                    "{:?}: {} lines in {height}",
                    text.text,
                    text.layout.len()
                );
            }
        }
    };
    held();
    let every = opened.all("item").len();
    for typed in ["s", "p", "l"] {
        opened.commit(typed);
        assert_eq!(opened.bounds(picker[0]).2, 560.);
        held();
    }
    assert!(opened.all("item").len() < every);
}

#[test]
fn a_terminals_commands_are_those_its_view_declares() {
    let opened = open();
    assert!(opened.shell.execute_plugin("copy-terminal-selection"));
    assert!(!opened.shell.execute_plugin("reload-preview"));
    opened.chord();
    opened.character(":");
    opened.commit("copy terminal selection");
    assert_eq!(opened.all("item").len(), 1);
}

#[test]
fn a_boundary_dragged_changes_the_panes_shares_and_builds_nothing() {
    let opened = open();
    opened.chord();
    opened.character("s");
    let panes = opened.all("pane");
    let before = opened.bounds(panes[0]);

    let (x, y) = opened.middle(opened.all("divider")[0]);
    pointer(&opened.app, x, y, Pointer::Move);
    pointer(&opened.app, x, y, Pointer::Down);
    pointer(&opened.app, 500., y + 30., Pointer::Drag);
    // Off the boundary, the drag is still the boundary's (its cursor too).
    let captured = || {
        let document = opened.app.document();
        let document = document.borrow();
        document.pointer_capture_target(BlitzPointerId::MOUSE)
    };
    assert_eq!(captured(), Some(opened.all("divider")[0]));
    pointer(&opened.app, 400., y + 60., Pointer::Drag);
    pointer(&opened.app, 400., y + 60., Pointer::Up);
    assert_eq!(captured(), None);
    opened.settle();
    let after = opened.bounds(panes[0]);
    let card = opened.bounds(opened.all("shown-tab")[0]);
    // (Two panes, each inside the card's border, the boundary's line
    // between them.)
    assert!(
        (before.2 - (card.2 - 3.) / 2.).abs() < 1.,
        "{before:?} {card:?}"
    );
    // Its right edge where the boundary was let go of.
    assert!((after.0 + after.2 - 400.).abs() < 4., "{after:?}");
    assert_eq!(opened.all("pane"), panes);
    // Released: a further move does nothing.
    pointer(&opened.app, 700., y, Pointer::Move);
    opened.settle();
    assert_eq!(opened.bounds(panes[0]), after);
}

/// Three panes side by side, a boundary dragged or not, then the right one
/// closed: the right edge of the panes left, against the card's.
fn right_edges_after_closing_the_right_one_of_three(dragged: bool) -> (f32, f32) {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.chord();
    opened.character("s");
    let panes = opened.panes();
    assert_eq!(panes.len(), 3);
    if dragged {
        let (x, y) = opened.middle(opened.all("divider")[0]);
        pointer(&opened.app, x, y, Pointer::Move);
        pointer(&opened.app, x, y, Pointer::Down);
        pointer(&opened.app, x - 20., y, Pointer::Drag);
        pointer(&opened.app, x - 20., y, Pointer::Up);
        opened.settle();
    }
    opened.closing(panes[2]);
    assert_eq!(opened.panes(), panes[..2]);
    let card = opened.bounds(opened.all("shown-tab")[0]);
    let last = *opened.all("pane").last().expect("a pane");
    let last = opened.bounds(last);
    (last.0 + last.2, card.0 + card.2)
}

#[test]
fn the_panes_left_fill_the_card_once_the_right_one_of_three_is_closed() {
    let (pane, card) = right_edges_after_closing_the_right_one_of_three(false);
    assert!((card - pane).abs() < 4., "{pane} {card}");
    let (pane, card) = right_edges_after_closing_the_right_one_of_three(true);
    assert!((card - pane).abs() < 4., "{pane} {card}");
}

#[test]
fn the_keys_of_the_mode_change_the_shares_of_the_split_around_the_cursor() {
    let opened = open();
    opened.chord();
    opened.character("s");
    let widths = || -> Vec<i64> {
        (opened.all("pane").into_iter())
            .map(|pane| opened.bounds(pane).2.round() as i64)
            .collect()
    };
    let even = widths();
    assert_eq!(even.len(), 2);
    assert!((even[0] - even[1]).abs() <= 1, "{even:?}");
    // In the mode, the cursor on the new pane, the right one: `>` widens
    // it, from the one before it.
    opened.chord();
    opened.character(">");
    let wider = widths();
    assert!(
        wider[1] > even[1] && wider[0] < even[0],
        "{even:?} {wider:?}"
    );
    // No split down around it: `+` changes nothing.
    opened.character("+");
    assert_eq!(widths(), wider);
    // `=` makes them even again.
    opened.character("=");
    assert_eq!(widths(), even);
    assert!(opened.mode());
}

#[test]
fn a_shell_that_exits_takes_its_pane_and_the_last_leaves_an_empty_workspace() {
    let opened = open();
    let pane = opened.panes()[0];
    opened.prompt(pane);
    opened.run("exit");
    opened.until("an empty workspace", || {
        opened.model(Workspace::tab_count) == 0
    });
    assert_eq!(opened.sessions(), 0);
    assert!(opened.all("pane").is_empty());
    assert_eq!(opened.all("empty").len(), 1);

    // With no pane to take the keys, the palette opens without the chord.
    opened.character(":");
    assert!(opened.shell.modal() == Some(Modal::Palette));
    opened.commit("new tab");
    opened.named(NamedKey::Enter);
    assert_eq!(opened.model(Workspace::tab_count), 1);
    assert!(opened.all("empty").is_empty());
    let pane = opened.panes()[0];
    opened.prompt(pane);
    opened.run("echo again");
    opened.wait(pane, "the output", |text| {
        text.lines().any(|line| line == "again")
    });
}

/// The workspace with no tab, its one pane closed.
fn an_empty_workspace() -> Opened {
    let opened = open();
    opened.closing(opened.panes()[0]);
    opened.until("an empty workspace", || {
        opened.model(Workspace::tab_count) == 0
    });
    opened
}

impl Opened {
    /// The names of the views the empty workspace offers.
    fn views_offered(&self) -> Vec<String> {
        let choices = self.all("choices");
        assert_eq!(choices.len(), 1);
        (horizon_ui::testing::find(&self.app, choices[0], "name").into_iter())
            .map(|name| self.text_of(name))
            .collect()
    }
}

/// A workspace with no tab shows the views a tab can show, to pick from,
/// as wide as a list over the workspace is.
#[test]
fn a_workspace_with_no_tab_shows_the_views_a_tab_can_show_to_pick_from() {
    let opened = an_empty_workspace();
    let every = opened.views_offered();
    assert!(every.iter().any(|name| name == "Terminal"), "{every:?}");
    let picker = horizon_ui::testing::find_one(&opened.app, opened.all("choices")[0], "picker");
    assert_eq!(opened.bounds(picker).2, 560.);
}

#[test]
fn the_new_tab_button_works_in_an_empty_workspace() {
    let opened = an_empty_workspace();
    let (x, y) = opened.middle(opened.all("new-tab")[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 1);
    assert!(!opened.mode());
}

/// Over the views of an empty workspace, `:` is still the commands', and
/// what is typed into them is theirs.
#[test]
fn over_an_empty_workspace_the_palette_has_what_is_typed() {
    let opened = an_empty_workspace();
    let every = opened.views_offered();
    opened.character(":");
    assert!(opened.shell.modal() == Some(Modal::Palette));
    opened.commit("split");
    assert_eq!(opened.views_offered(), every);
    opened.named(NamedKey::Escape);
    assert_eq!(opened.shell.modal(), None);
}

/// What is typed searches the views, not the mode's keys (`t`), and Enter
/// opens the one chosen, in a tab.
#[test]
fn what_is_typed_searches_the_views_of_an_empty_workspace_and_enter_opens_one() {
    let opened = an_empty_workspace();
    opened.type_text("ter");
    assert_eq!(opened.views_offered(), ["Terminal"]);
    assert_eq!(opened.model(Workspace::tab_count), 0);
    opened.named(NamedKey::Enter);
    opened.until("a tab", || opened.model(Workspace::tab_count) == 1);
    assert!(opened.all("choices").is_empty());
}

/// The shell with the configuration's chords: Ctrl+Shift+D to split
/// down, Ctrl+Shift+P for the palette, Alt+M for the mode. Its terminal
/// at its prompt.
fn with_the_configurations_chords() -> Opened {
    let opened = open();
    let config = horizon_config::parse(
        r#"
        [keybindings]
        "Ctrl+Shift+D" = "split-down"
        "Ctrl+Shift+P" = "open-palette"
        "Alt+M" = "workspace-mode"
        "#,
    )
    .unwrap();
    opened.shell.apply_config(&config);
    opened.prompt(opened.panes()[0]);
    opened
}

/// A bound chord runs its command with no mode on, and is not typed into
/// the terminal.
#[test]
fn the_configurations_chords_run_their_commands() {
    let opened = with_the_configurations_chords();
    opened.key_with(
        Key::Character("D".into()),
        Modifiers::CONTROL | Modifiers::SHIFT,
    );
    let boxes: Vec<_> = (opened.all("pane").into_iter())
        .map(|pane| opened.bounds(pane))
        .collect();
    assert_eq!(boxes.len(), 2);
    assert!(boxes[0].1 + boxes[0].3 <= boxes[1].1, "{boxes:?}");
    opened.key_with(
        Key::Character("P".into()),
        Modifiers::CONTROL | Modifiers::SHIFT,
    );
    assert_eq!(opened.shell.modal(), Some(Modal::Palette));
}

/// The mode's chord is the configured one, and no longer the built-in.
#[test]
fn the_configurations_chord_for_the_mode_replaces_the_built_in() {
    let opened = with_the_configurations_chords();
    opened.chord();
    assert!(!opened.mode());
    opened.key_with(Key::Character("m".into()), Modifiers::ALT);
    assert!(opened.mode());
}

/// The shell, whose configuration read again sets the font size to 16
/// and the mode's chord to Alt+M, its terminal at its prompt: the shell
/// and the terminal's pane.
fn with_a_configuration_to_read_again() -> (Opened, PaneId) {
    let reload = || {
        horizon_config::parse(
            r#"
            [terminal]
            font_size = 16.0
            [keybindings]
            "Alt+M" = "workspace-mode"
            "#,
        )
    };
    let opened = open_with(Opening {
        reload: Some(Box::new(reload)),
        ..Opening::default()
    });
    let pane = opened.panes()[0];
    opened.prompt(pane);
    (opened, pane)
}

impl Opened {
    fn font_size(&self) -> f32 {
        self.shell.theme.with_untracked(|theme| theme.font_size)
    }

    fn columns(&self, pane: PaneId) -> usize {
        self.shell.terminal(pane).unwrap().size().0
    }

    /// Reload Config, from the palette.
    fn reload_config(&self) {
        self.chord();
        self.character(":");
        self.commit("reload config");
        self.named(NamedKey::Enter);
    }
}

/// The font size steps up and down, and back, and the terminal's cells
/// with it: larger cells, fewer of them across the same pane.
#[test]
fn the_font_size_steps_and_the_terminals_cells_follow() {
    let (opened, pane) = with_a_configuration_to_read_again();
    let at_thirteen = opened.columns(pane);
    opened.key_with(Key::Character("=".into()), Modifiers::CONTROL);
    assert_eq!(opened.font_size(), 14.);
    opened.until("fewer columns", || opened.columns(pane) < at_thirteen);
    opened.key_with(Key::Character("-".into()), Modifiers::CONTROL);
    opened.key_with(Key::Character("-".into()), Modifiers::CONTROL);
    assert_eq!(opened.font_size(), 12.);
    opened.until("more columns", || opened.columns(pane) > at_thirteen);
    opened.key_with(Key::Character("0".into()), Modifiers::CONTROL);
    assert_eq!(opened.font_size(), 13.);
    opened.until("the columns it had", || opened.columns(pane) == at_thirteen);
}

/// Reload Config: the file's font size and chords, in place of those in
/// use.
#[test]
fn reload_config_takes_the_files_font_size_and_chords_in() {
    let (opened, pane) = with_a_configuration_to_read_again();
    let at_thirteen = opened.columns(pane);
    opened.reload_config();
    assert!(!opened.mode());
    assert_eq!(opened.font_size(), 16.);
    opened.until("fewer columns", || opened.columns(pane) < at_thirteen);
    opened.chord();
    assert!(!opened.mode());
    opened.key_with(Key::Character("m".into()), Modifiers::ALT);
    assert!(opened.mode());
}

/// What Reset goes back to, once the configuration is read again, is the
/// file's size.
#[test]
fn the_font_size_reset_is_the_configurations_once_it_is_read_again() {
    let (opened, _) = with_a_configuration_to_read_again();
    opened.reload_config();
    opened.key_with(Key::Character("=".into()), Modifiers::CONTROL);
    opened.key_with(Key::Character("0".into()), Modifiers::CONTROL);
    assert_eq!(opened.font_size(), 16.);
}

/// A tab's label has the icon of the pane it is titled after before its
/// title, and those of its other panes after it.
#[test]
fn a_tabs_label_has_its_titles_pane_before_the_title_and_the_others_after() {
    let opened = open();
    let label = opened.all("tab-label")[0];
    let order = || -> Vec<String> {
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(label).unwrap();
        (node.children.iter())
            .filter_map(|child| {
                let classes = document
                    .get_node(*child)?
                    .attr(horizon_ui::blitz_dom::local_name!("class"))?;
                let first = classes.split_whitespace().next()?;
                Some(first.split("--").next()?.to_string())
            })
            .collect()
    };
    assert_eq!(
        order(),
        ["pane-icon", "title", "pane-icons", "pane-fold", "close"]
    );
    opened.chord();
    opened.character("s");
    opened.settle();
    assert_eq!(
        order(),
        ["pane-icon", "title", "pane-icons", "pane-fold", "close"]
    );
    let group = horizon_ui::testing::find(&opened.app, label, "pane-icons")[0];
    let inside = horizon_ui::testing::find(&opened.app, group, "pane-icon");
    assert_eq!(inside.len(), 1);
}

/// A tab's other panes are a dot each over the close button's place while
/// the label is not hovered, and the row of their icons while it is.
#[test]
fn a_tabs_other_panes_fold_into_dots_until_the_label_is_hovered() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.chord();
    opened.character("s");
    opened.settle();
    let label = opened.all("tab-label")[0];
    let close = opened.all("close")[0];
    let (cx, cy, cw, ch) = opened.bounds(close);
    let fold = horizon_ui::testing::find(&opened.app, label, "pane-fold")[0];
    let dots: Vec<_> = (horizon_ui::testing::find(&opened.app, fold, "dot").iter())
        .map(|dot| opened.bounds(*dot))
        .collect();
    assert_eq!(dots.len(), 2);
    assert!(
        dots.iter()
            .all(|(_, _, width, height)| (*width, *height) == (6., 6.)),
        "{dots:?}"
    );
    let (last_x, last_y, last_width, last_height) = dots[1];
    assert_eq!(
        last_x + last_width,
        cx + cw - 4.,
        "the dots 4px in from the close button's right edge"
    );
    assert_eq!(
        last_y + last_height / 2.,
        cy + ch / 2.,
        "the dots on the line"
    );
    // Hovered: the icons, in a row that ends before the close button.
    let (x, y) = opened.middle(label);
    pointer(&opened.app, x, y, Pointer::Move);
    opened.settle();
    let row = horizon_ui::testing::find(&opened.app, label, "pane-icons")[0];
    let icons: Vec<_> = (horizon_ui::testing::find(&opened.app, row, "pane-icon").iter())
        .map(|icon| opened.bounds(*icon))
        .collect();
    assert_eq!(icons.len(), 2);
    assert!(
        icons.iter().all(|(_, _, width, _)| *width == 24.),
        "{icons:?}"
    );
    assert!(
        icons[1].0 + icons[1].2 < cx,
        "{icons:?} ends before the close button at {cx}"
    );
    let visibility = |node: NodeId| {
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(node).expect("the node");
        let styles = node.primary_styles().expect("its style");
        format!("{:?}", styles.get_inherited_box().visibility)
    };
    assert_eq!(visibility(fold), "Hidden", "the dots hidden while hovered");
    assert_eq!(visibility(row), "Visible", "the icons shown while hovered");
    pointer(&opened.app, 600., 400., Pointer::Move);
    opened.settle();
    assert_eq!(visibility(fold), "Visible", "the dots shown again");
    assert_eq!(visibility(row), "Hidden", "the icons hidden again");
}

/// A ring turning in the folded dots keeps its phase while the label is
/// hovered and left again: the fold is hidden by visibility, not display.
#[test]
fn a_folded_turning_ring_keeps_its_phase_across_a_hover() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.says("working", "", ProgramState::Working);
    opened.chord();
    opened.character("s");
    opened.chord();
    opened.character("s");
    opened.settle();
    let turning = horizon_ui::testing::find(&opened.app, opened.root, "turning");
    let fold_dot = *turning.last().expect("the folded dot");
    let transform = |seconds: f64| -> String {
        opened.app.resolve_at(seconds);
        let document = opened.app.document();
        let document = document.borrow();
        let node = document.get_node(fold_dot).expect("the dot");
        let styles = node.primary_styles().expect("its style");
        format!("{:?}", styles.get_box().transform)
    };
    assert_eq!(transform(0.25), "GenericTransform([Rotate(Angle(90.0))])");
    let label = opened.all("tab-label")[0];
    let (x, y) = opened.middle(label);
    pointer(&opened.app, x, y, Pointer::Move);
    opened.app.run_effects();
    opened.app.resolve_at(0.5);
    pointer(&opened.app, 600., 400., Pointer::Move);
    opened.app.run_effects();
    assert_eq!(transform(0.75), "GenericTransform([Rotate(Angle(270.0))])");
    assert_eq!(transform(1.0), "GenericTransform([Rotate(Angle(360.0))])");
}

/// A folded pane's dot is in the tone of what its session is doing, and
/// the muted one where it is at rest.
#[test]
fn a_folded_panes_dot_is_in_the_tone_of_what_it_is_doing() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.says(
        "blocked",
        ":kind=permission:msg=YXBwcm92ZSBCYXNoOiBscw==",
        ProgramState::Blocked,
    );
    opened.chord();
    opened.character("s");
    opened.chord();
    opened.character("s");
    opened.settle();
    assert_eq!(reporting.dots(0), ["waits"]);
    let label = opened.all("tab-label")[0];
    let fold = horizon_ui::testing::find(&opened.app, label, "pane-fold")[0];
    let tones: Vec<String> = (horizon_ui::testing::find(&opened.app, fold, "dot").iter())
        .map(|dot| {
            let document = opened.app.document();
            let document = document.borrow();
            let classes = document
                .get_node(*dot)
                .unwrap()
                .attr(horizon_ui::blitz_dom::LocalName::from("class"))
                .unwrap_or("")
                .to_string();
            ["muted", "accent", "success", "info", "warning", "danger"]
                .into_iter()
                .find(|tone| {
                    classes
                        .split_whitespace()
                        .any(|class| class.starts_with(tone))
                })
                .unwrap_or("?")
                .to_string()
        })
        .collect();
    assert_eq!(tones, ["warning", "muted"]);
}

/// A pane's icon on a tab's label pressed, while another tab is shown:
/// its tab is shown, with the focus on that pane.
#[test]
fn a_panes_icon_on_its_tabs_label_pressed_shows_it_with_the_focus() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.settle();
    let panes = opened.panes();
    assert!(opened.model(|model| model.is_active_pane(panes[1])));
    opened.chord();
    opened.character("t");
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    // The first tab's label: its focused pane before the title, the other
    // after it, in the row that hovering the label spreads out.
    let label = opened.all("tab-label")[0];
    let icons = horizon_ui::testing::find(&opened.app, label, "pane-icon");
    assert_eq!(icons.len(), 2);
    let (x, y) = opened.middle(label);
    pointer(&opened.app, x, y, Pointer::Move);
    opened.settle();
    let (x, y) = opened.middle(icons[1]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    assert!(opened.model(|model| model.is_active_pane(panes[0])));
}

/// A tab's close button is a square as tall as the label's line, as the
/// ground under a pane's icon after the title is.
#[test]
fn a_tabs_close_button_is_as_square_as_a_panes_icon_after_the_title() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.settle();
    let label = opened.all("tab-label")[0];
    let (x, y) = opened.middle(label);
    pointer(&opened.app, x, y, Pointer::Move);
    opened.settle();
    let icon = horizon_ui::testing::find(&opened.app, label, "pane-icon")[1];
    let close = opened.all("close")[0];
    let document = opened.app.document();
    let document = document.borrow();
    let size = |node| {
        let rect = document.get_client_bounding_rect(node).expect("a box");
        (rect.width, rect.height)
    };
    let (width, height) = size(close);
    assert_eq!(width, height);
    assert_eq!(size(icon), (width, height));
}

/// Paints the strip over tabs of a terminal, of three panes, and of seven,
/// in this machine's theme, to the file `HORIZON_STRIP_OUT` names (a PPM):
/// a picture for a person to look at. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_STRIP_OUT"]
fn paint_the_strip() {
    let out = std::env::var_os("HORIZON_STRIP_OUT").expect("HORIZON_STRIP_OUT");
    let config = horizon_config::RawConfig {
        theme: horizon_config::load().theme.clone(),
        ..Default::default()
    };
    let opened = open_with(Opening {
        config,
        ..Opening::default()
    });
    opened.chord();
    opened.character("t");
    for _ in 0..2 {
        opened.chord();
        opened.character("s");
    }
    opened.chord();
    opened.character("t");
    for _ in 0..6 {
        opened.chord();
        opened.character("s");
    }
    opened.settle();
    opened.paint().write_ppm(out);
}

#[test]
fn a_tabs_close_button_closes_it_and_keeps_its_session() {
    let opened = open();
    opened.chord();
    opened.character("t");
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert_eq!(opened.model(Workspace::active_tab_index), 1);

    // The first tab's, while the second is the one shown.
    let (x, y) = opened.middle(opened.all("close")[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 1);
    assert_eq!(opened.all("tab-label").len(), 1);
    assert_eq!(opened.sessions(), 2);
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
    // The tab that stays is the one that was shown, with the keys.
    let pane = opened.panes()[0];
    opened.prompt(pane);
    opened.run("echo here");
    opened.wait(pane, "the output", |text| {
        text.lines().any(|line| line == "here")
    });
}

/// A tag's close button pressed and dragged away takes no view to move
/// it.
#[test]
fn a_tags_close_button_dragged_away_moves_no_view() {
    let opened = open();
    let panes = opened.split_with_tags();
    let (x, y) = opened.middle(opened.all("tag-close")[0]);
    let to = opened.middle(opened.all("pane")[1]);
    pointer(&opened.app, x, y, Pointer::Move);
    pointer(&opened.app, x, y, Pointer::Down);
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    opened.settle();
    assert!(opened.all("drop").is_empty());
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    opened.settle();
    assert_eq!(opened.panes(), panes);
}

/// The first pane's, while the focus is on the second: the first goes,
/// its session detached, and the tab stays.
#[test]
fn a_tags_close_button_closes_its_pane_and_detaches_its_session() {
    let opened = open();
    let panes = opened.split_with_tags();
    let (x, y) = opened.middle(opened.all("tag-close")[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.panes(), vec![panes[1]]);
    assert_eq!(opened.model(Workspace::tab_count), 1);
    assert_eq!(opened.sessions(), 2);
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
}

/// The tab's last pane's close button closes the tab.
#[test]
fn the_close_button_of_a_tabs_last_pane_closes_the_tab() {
    let opened = open();
    let (x, y) = opened.middle(opened.all("tag-close")[0]);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.model(Workspace::tab_count), 0);
    assert_eq!(opened.sessions(), 1);
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
}

/// The control plane as the socket's listener reaches it: asked from
/// another thread, and answered on the page's at each poll.
struct Control<'a> {
    opened: &'a Opened,
    asking: horizon::control::Asking,
    requests: horizon::control::Requests,
}

impl<'a> Control<'a> {
    fn of(opened: &'a Opened) -> Self {
        let (asking, requests) = horizon::control::bridge();
        Self {
            opened,
            asking,
            requests,
        }
    }

    fn ask(&self, request: ControlRequest) -> EnvelopeBody {
        use horizon_control::host::executor::ControlExecutor;
        std::thread::scope(|scope| {
            let asking = &self.asking;
            let asked = scope.spawn(move || asking.execute(request));
            while !asked.is_finished() {
                (self.requests).answer(std::task::Waker::noop(), &self.opened.shell);
                self.opened.settle();
                std::thread::sleep(Duration::from_millis(1));
            }
            asked.join().unwrap()
        })
    }

    fn invoke(&self, command: &str, args: serde_json::Value) -> EnvelopeBody {
        self.ask(ControlRequest::Invoke(Invoke {
            command: command.to_string(),
            args,
        }))
    }

    fn query(&self, what: &str) -> EnvelopeBody {
        self.ask(ControlRequest::Query(Query {
            what: what.to_string(),
        }))
    }

    /// `horizon new terminal --split <the first pane's session>`: a
    /// terminal beside the first pane, which keeps the focus. Its session.
    fn beside_the_first(&self) -> String {
        let first = self.opened.panes()[0];
        let session = (self.opened)
            .model(|model| model.terminal_session_id(first).unwrap())
            .as_uuid()
            .to_string();
        let made = self.invoke(
            "new",
            serde_json::json!({ "plugin": "terminal", "split": session }),
        );
        let EnvelopeBody::Ok {
            session_id: Some(made),
        } = made
        else {
            panic!("{made:?}");
        };
        made
    }
}

#[test]
fn the_control_plane_makes_a_terminal_beside_another_that_keeps_the_keys() {
    let opened = open();
    let first = opened.panes()[0];
    let made = Control::of(&opened).beside_the_first();
    let panes = opened.panes();
    assert_eq!(panes.len(), 2);
    assert!(opened.model(|model| model.is_active_pane(first)));
    assert_eq!(
        opened
            .model(|model| model.terminal_session_id(panes[1]))
            .map(|session| session.as_uuid().to_string()),
        Some(made)
    );
    opened.prompt(panes[1]);
    // The keys stay with the first, though its pane was taken out of the
    // page and put back beside the new one.
    opened.prompt(first);
    opened.run("echo first-$((1+1))");
    opened.wait(first, "the output", |text| text.contains("first-2"));
    assert!(!opened.text(panes[1]).contains("first"));
}

#[test]
fn the_control_plane_lists_the_sessions_and_says_whether_each_is_attached() {
    let opened = open();
    let control = Control::of(&opened);
    control.beside_the_first();
    let EnvelopeBody::Sessions(listed) = control.query("sessions") else {
        panic!("no sessions");
    };
    assert_eq!(listed.sessions.len(), 2);
    assert!(listed.sessions.iter().all(|session| session.attached));
}

/// The workspace as the agent's `workspace_snapshot` reads it.
#[test]
fn the_control_plane_reads_the_workspace_as_the_agents_snapshot_does() {
    let opened = open();
    let control = Control::of(&opened);
    control.beside_the_first();
    let EnvelopeBody::Workspace(workspace) = control.query("workspace") else {
        panic!("no workspace");
    };
    assert_eq!(
        opened.model(horizon_workspace::snapshot::workspace_snapshot),
        workspace.snapshot
    );
    assert_eq!(
        workspace.snapshot["sessions"].as_array().map(Vec::len),
        Some(2)
    );
}

/// Closed, a session is detached; `attach` puts it back, and
/// `terminate-session` ends it, after which it is not there to end.
#[test]
fn the_control_plane_attaches_a_detached_session_and_ends_it() {
    let opened = open();
    let control = Control::of(&opened);
    let first = opened.panes()[0];
    let made = control.beside_the_first();
    opened.closing(opened.panes()[1]);
    assert_eq!(opened.model(Workspace::detached_session_count), 1);
    let attached = control.invoke(
        "attach",
        serde_json::json!({ "session_id": made, "activate": true }),
    );
    std::assert_matches!(
        attached,
        EnvelopeBody::Ok { session_id: None },
        "{attached:?}"
    );
    assert_eq!(opened.panes().len(), 2);
    assert_eq!(opened.model(Workspace::detached_session_count), 0);
    let ended = control.invoke(
        "terminate-session",
        serde_json::json!({ "session_id": made }),
    );
    std::assert_matches!(ended, EnvelopeBody::Ok { .. }, "{ended:?}");
    assert_eq!(opened.panes(), vec![first]);
    assert_eq!(opened.sessions(), 1);
    let again = control.invoke(
        "terminate-session",
        serde_json::json!({ "session_id": made }),
    );
    std::assert_matches!(again, EnvelopeBody::Error(_), "{again:?}");
}

/// What is not a command, and what this shell has no runtime for.
#[test]
fn what_the_control_plane_cannot_do_is_refused() {
    let opened = open();
    let control = Control::of(&opened);
    for (command, args) in [
        ("no-such-command", serde_json::json!({})),
        ("new", serde_json::json!({ "plugin": "agent" })),
        ("new", serde_json::json!({ "plugin": "no-such-plugin" })),
        // (What a plugin does not take is refused.)
        (
            "new",
            serde_json::json!({ "plugin": "terminal", "arguments": ["extra"] }),
        ),
    ] {
        let answer = control.invoke(command, args);
        std::assert_matches!(answer, EnvelopeBody::Error(_), "{command}: {answer:?}");
    }
}

/// A file whose making tells a program in a test's terminal to go on:
/// `until [ -e FILE ]` waits on it.
fn go_file(opened: &Opened, what: &str) -> std::path::PathBuf {
    let scratch = support::scratch();
    let go = scratch.path().join(what);
    opened.scratch.borrow_mut().push(scratch);
    go
}

/// The notifications posted to the desktop: each with its session, title
/// and body.
type Posted =
    std::rc::Rc<std::cell::RefCell<Vec<(horizon_workspace::SessionId, Option<String>, String)>>>;

/// The shell, telling the test what it posts to the desktop, its first
/// terminal at its prompt: the shell, what it posted, and the first pane
/// and its session.
fn posting() -> (Opened, Posted, PaneId, horizon_workspace::SessionId) {
    let posted = Posted::default();
    let log = posted.clone();
    let opened = open_with(Opening {
        notify: Some(std::rc::Rc::new(move |session, notification| {
            (log.borrow_mut()).push((session, notification.title, notification.body));
        })),
        ..Opening::default()
    });
    let first = opened.panes()[0];
    let session = opened.model(|model| model.terminal_session_id(first).unwrap());
    opened.prompt(first);
    (opened, posted, first, session)
}

/// From the pane that has the keys, in a window that has the focus: the
/// owner is looking at it, and nothing is posted.
#[test]
fn a_notification_from_the_pane_looked_at_is_not_posted() {
    let (opened, posted, first, _) = posting();
    opened.run(r"printf '\033]9;seen\007'; echo told-$((1+1))");
    opened.wait(first, "the command", |text| text.contains("told-2"));
    assert!(posted.borrow().is_empty(), "{:?}", posted.borrow());
}

/// From a pane that no longer has the keys: posted, for its session. (The
/// program says it once the keys have gone, when told to.)
#[test]
fn a_notification_from_a_pane_without_the_keys_is_posted_for_its_session() {
    let (opened, posted, _, session) = posting();
    let go = go_file(&opened, "notify");
    opened.run(&format!(
        r"until [ -e {go} ]; do sleep 0.02; done; printf '\033]777;notify;Build;done\007'",
        go = go.display()
    ));
    opened.chord();
    opened.character("s");
    let second = opened.panes()[1];
    assert!(opened.model(|model| model.is_active_pane(second)));
    std::fs::write(&go, "").unwrap();
    opened.until("the notification", || !posted.borrow().is_empty());
    assert_eq!(
        *posted.borrow(),
        [(session, Some("Build".to_string()), "done".to_string())]
    );
}

/// With the window away, a notification is posted from the pane that has
/// the keys too.
#[test]
fn with_the_window_away_a_notification_from_the_pane_with_the_keys_is_posted() {
    let (opened, posted, _, session) = posting();
    horizon::window::set_active(false);
    opened.run(r"printf '\033]9;away\007'");
    opened.until("the notification", || posted.borrow().len() == 1);
    horizon::window::set_active(true);
    assert_eq!(posted.borrow()[0], (session, None, "away".to_string()));
}

/// A click on a banner brings its session's pane to the front.
#[test]
fn a_click_on_a_notifications_banner_brings_its_pane_to_the_front() {
    let (opened, _, first, session) = posting();
    opened.chord();
    opened.character("s");
    assert!(!opened.model(|model| model.is_active_pane(first)));
    opened.shell.reveal_session(session);
    opened.settle();
    assert!(opened.model(|model| model.is_active_pane(first)));
}

/// The first pane's terminal, at its prompt, for a program in it to say
/// what it is doing (OSC 7501).
struct Reporting<'a> {
    opened: &'a Opened,
    pane: PaneId,
    session: horizon_workspace::SessionId,
}

impl<'a> Reporting<'a> {
    fn of(opened: &'a Opened) -> Self {
        let pane = opened.panes()[0];
        let session = opened.model(|model| model.terminal_session_id(pane).unwrap());
        opened.prompt(pane);
        Self {
            opened,
            pane,
            session,
        }
    }

    fn activity(&self) -> Option<horizon_workspace::types::SessionActivity> {
        (self.opened).model(|model| model.session_activity(self.session).cloned())
    }

    fn program(&self) -> Option<horizon_workspace::types::ProgramStatus> {
        match self.activity()?.doing {
            horizon_workspace::types::Doing::Program(program) => Some(program),
            horizon_workspace::types::Doing::Hosted(_) => None,
        }
    }

    /// What the program says, once the workspace has taken it in.
    fn says(&self, state: &str, extra: &str, then: horizon_workspace::types::ProgramState) {
        (self.opened).run(&format!(
            r"printf '\033]7501;state={state}:app=claude-code{extra}\033\\'"
        ));
        (self.opened).until(state, || {
            self.program().map(|program| program.state) == Some(then)
        });
    }

    /// The dots on the icons of the label of the tab at `index`, each by
    /// what it says: `waits`, `failed`, `unseen` or `working` (a badge in
    /// the warning's tone, the danger's, the accent's, or the info's
    /// turning).
    fn dots(&self, index: usize) -> Vec<String> {
        let opened = self.opened;
        let label = opened.all("tab-label")[index];
        let document = opened.app.document();
        let document = document.borrow();
        (horizon_ui::testing::find(&opened.app, label, "badge").into_iter())
            .filter_map(|dot| {
                let element = document.get_node(dot)?.element_data()?;
                let classes = element.attr(horizon_ui::blitz_dom::LocalName::from("class"))?;
                // (A class is named with its sheet's mark after `--`.)
                let classes: Vec<&str> = (classes.split_whitespace())
                    .filter_map(|class| class.split("--").next())
                    .collect();
                let said = match () {
                    () if classes.contains(&"warning") => "waits",
                    () if classes.contains(&"danger") => "failed",
                    () if classes.contains(&"accent") => "unseen",
                    () if classes.contains(&"info") && classes.contains(&"turning") => "working",
                    () => return None,
                };
                Some(said.to_string())
            })
            .collect()
    }

    /// The program says it is done while a second tab is looked at: told
    /// to once that tab is shown.
    fn done_while_away(&self) {
        use horizon_workspace::types::ProgramState;
        let go = go_file(self.opened, "done");
        self.opened.run(&format!(
            r"until [ -e {go} ]; do sleep 0.02; done; printf '\033]7501;state=done:app=claude-code\033\\'",
            go = go.display()
        ));
        self.opened.chord();
        self.opened.character("t");
        assert_eq!(self.opened.model(Workspace::active_tab_index), 1);
        std::fs::write(&go, "").unwrap();
        (self.opened).until("done", || {
            self.program().map(|program| program.state) == Some(ProgramState::Done)
        });
    }
}

/// A program that says nothing of itself has no dot on its pane's icon on
/// its tab; one that says it is working has the working one.
#[test]
fn a_working_program_s_tab_has_the_working_dot() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    assert!(reporting.dots(0).is_empty(), "{:?}", reporting.dots(0));
    reporting.says("working", "", ProgramState::Working);
    assert_eq!(reporting.dots(0), ["working"]);
}

/// The dot sits on the top right corner of its pane's icon, inside the
/// tab's label: not at the top of the label's line, which is taller than
/// the icon.
#[test]
fn a_dot_is_at_its_icons_corner() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.says("working", "", ProgramState::Working);
    opened.settle();
    let label = opened.all("tab-label")[0];
    let pane_icon = horizon_ui::testing::find(&opened.app, label, "pane-icon")[0];
    let dot = horizon_ui::testing::find(&opened.app, label, "badge")[0];
    let badged = horizon_ui::testing::find(&opened.app, pane_icon, "badged")[0];
    let document = opened.app.document();
    let document = document.borrow();
    let rect = |node| document.get_client_bounding_rect(node).expect("a box");
    let icon = document.get_node(badged).unwrap().children[0];
    let (label, icon, dot) = (rect(label), rect(icon), rect(dot));
    let middle = (dot.x + dot.width / 2., dot.y + dot.height / 2.);
    let corner = (icon.x + icon.width, icon.y);
    assert!(
        (middle.0 - corner.0).abs() <= dot.width / 2.
            && (middle.1 - corner.1).abs() <= dot.height / 2.,
        "the dot's middle {middle:?} is off the icon's corner {corner:?}"
    );
    assert!(
        dot.y >= label.y,
        "the dot {dot:?} is above the label {label:?}"
    );
}

#[test]
fn a_blocked_program_s_tab_has_the_waiting_dot_and_its_session_says_what_it_asks() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.says(
        "blocked",
        ":kind=permission:msg=YXBwcm92ZSBCYXNoOiBscw==",
        ProgramState::Blocked,
    );
    assert_eq!(reporting.dots(0), ["waits"]);
    assert_eq!(
        reporting
            .activity()
            .and_then(|activity| activity.detail)
            .as_deref(),
        Some("approve Bash: ls")
    );
}

/// Done while another tab is the one looked at: news, on its tab alone.
#[test]
fn a_program_done_while_another_tab_is_looked_at_is_news_on_its_tab() {
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.done_while_away();
    assert!(reporting.activity().is_some_and(|activity| !activity.seen));
    assert_eq!(reporting.dots(0), ["unseen"]);
    assert!(reporting.dots(1).is_empty(), "{:?}", reporting.dots(1));
}

/// Looked at, news is news no longer: a program at rest has no dot.
#[test]
fn news_looked_at_has_no_dot() {
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.done_while_away();
    opened.shell.reveal_session(reporting.session);
    opened.until("seen", || {
        reporting.activity().is_some_and(|activity| activity.seen)
    });
    assert!(reporting.dots(0).is_empty(), "{:?}", reporting.dots(0));
}

/// Taken back, as a program does on its way out: no mark.
#[test]
fn a_program_that_takes_its_state_back_has_no_dot() {
    use horizon_workspace::types::ProgramState;
    let opened = open();
    let reporting = Reporting::of(&opened);
    reporting.says("working", "", ProgramState::Working);
    opened.prompt(reporting.pane);
    opened.run(r"printf '\033]7501;state=clear\033\\'");
    opened.until("cleared", || reporting.program().is_none());
    assert!(reporting.dots(0).is_empty(), "{:?}", reporting.dots(0));
}

/// The page painted, as the color at a point of it.
fn painted_at(opened: &Opened) -> impl Fn(f32, f32) -> [u8; 3] {
    let picture = opened.paint();
    move |x: f32, y: f32| picture.at(x as usize, y as usize)
}

#[test]
fn the_modes_cursor_tints_the_pane_it_is_on_as_it_moves() {
    let opened = open();
    opened.chord();
    opened.character("s");
    let elements = opened.all("pane");
    assert_eq!(elements.len(), 2);
    let (left, right) = (opened.middle(elements[0]), opened.middle(elements[1]));

    // In the mode, the cursor on the pane with the focus, the right one: it
    // is tinted, the other veiled alone.
    opened.chord();
    let at = painted_at(&opened);
    let (veiled, tinted) = (at(left.0, left.1), at(right.0, right.1));
    assert_ne!(veiled, tinted);
    // Moved, the tint goes with it.
    opened.character("h");
    let at = painted_at(&opened);
    assert_eq!(at(left.0, left.1), tinted);
    assert_eq!(at(right.0, right.1), veiled);
}

/// How many pixels of the page inside a node's box are not `background`.
fn inked(opened: &Opened, node: NodeId, background: [u8; 3]) -> usize {
    let picture = opened.paint();
    let (x, y, wide, tall) = opened.bounds(node);
    ((y as usize + 2)..((y + tall) as usize - 2))
        .flat_map(|row| {
            ((x as usize + 2)..((x + wide) as usize - 2)).map(move |column| (column, row))
        })
        .filter(|(column, row)| picture.at(*column, *row) != background)
        .count()
}

#[test]
fn a_terminal_that_was_there_before_a_split_is_still_drawn_after_it() {
    let opened = open();
    let first = opened.panes()[0];
    opened.prompt(first);
    opened.run("echo before-the-split");
    opened.wait(first, "the output", |text| {
        text.contains("before-the-split")
    });
    let background = opened
        .shell
        .theme
        .with_untracked(|theme| theme.terminal().background);
    let screen = |at: usize| opened.all("terminal")[at];
    assert!(inked(&opened, screen(0), background) > 50, "drawn before");

    opened.chord();
    opened.character("s");
    let second = opened.panes()[1];
    opened.prompt(second);
    opened.wait(first, "what it showed", |text| {
        text.contains("before-the-split")
    });
    opened.settle();
    assert_eq!(opened.all("terminal").len(), 2);
    let (left, right) = (
        inked(&opened, screen(0), background),
        inked(&opened, screen(1), background),
    );
    assert!(right > 5, "the new terminal is drawn: {right}");
    assert!(left > 50, "the first terminal is still drawn: {left}");
}

#[test]
fn block_art_has_no_seams_in_either_pane_of_a_split_at_a_fractional_scale() {
    let blocks = r"clear; printf '\342\226\210\342\226\210\342\226\210\342\226\210\n\342\226\210\342\226\210\342\226\210\342\226\210\n\342\226\210\342\226\210\342\226\210\342\226\210\n'";
    for scale in [1.25f32, 1.5, 1.75, 2.] {
        let opened = open();
        opened.at_scale(1200, 800, scale);
        let first = opened.panes()[0];
        opened.prompt(first);
        opened.run(blocks);
        opened.wait(first, "the blocks", |text| text.contains("████"));
        opened.chord();
        opened.character("s");
        let second = opened.panes()[1];
        opened.prompt(second);
        opened.run(blocks);
        opened.wait(second, "the blocks", |text| text.contains("████"));
        opened.settle();

        // Painted on the GPU, as the window paints: each terminal's rows
        // come from the texture it keeps them in, a strip each, and the
        // strips meet with nothing between them.
        let picture =
            horizon_ui::testing::paint_with::<anyrender_vello::VelloImageRenderer>(&opened.app);
        if let Some(path) = std::env::var_os("HORIZON_TEST_DUMP") {
            let path = format!("{}-{scale}", path.to_string_lossy());
            std::fs::write(path, &picture.pixels).unwrap();
        }
        let foreground = opened
            .shell
            .theme
            .with_untracked(|theme| theme.terminal().foreground);
        let at = |x: usize, y: usize| picture.at(x, y);
        for (pane, screen) in opened.all("terminal").into_iter().enumerate() {
            let (x, y, wide, _) = opened.bounds(screen);
            // The blocks are at the box's top left: the foreground's box
            // there, in device pixels.
            let (x, y, wide) = (x * scale, y * scale, wide * scale);
            let inked: Vec<(usize, usize)> = ((y as usize)..(y as usize + (50. * scale) as usize))
                .flat_map(|row| {
                    ((x as usize)..((x + wide / 2.) as usize)).map(move |column| (column, row))
                })
                .filter(|(column, row)| at(*column, *row) == foreground)
                .collect();
            assert!(
                inked.len() > 100,
                "pane {pane} at {scale}: {} pixels",
                inked.len()
            );
            let (x0, x1) = (
                inked.iter().map(|(x, _)| *x).min().unwrap(),
                inked.iter().map(|(x, _)| *x).max().unwrap(),
            );
            let (y0, y1) = (
                inked.iter().map(|(_, y)| *y).min().unwrap(),
                inked.iter().map(|(_, y)| *y).max().unwrap(),
            );
            let seams = (y0..=y1)
                .flat_map(|row| (x0..=x1).map(move |column| (column, row)))
                .filter(|(column, row)| at(*column, *row) != foreground)
                .count();
            assert_eq!(
                seams, 0,
                "pane {pane} at scale {scale}: box {x0}..{x1} x {y0}..{y1}"
            );
        }
    }
}

/// The colors across each side of `node`'s box as `picture` has them,
/// from `reach` display pixels outside the side to as many inside, at
/// `along` of the way along it.
fn across_sides(
    opened: &Opened,
    picture: &Picture,
    node: NodeId,
    along: f32,
    reach: i64,
) -> [(&'static str, Vec<[u8; 3]>); 4] {
    let scale = opened.app.document().borrow().viewport().scale();
    let (x, y, wide, tall) = opened.bounds(node);
    let (left, top) = ((x * scale).round() as i64, (y * scale).round() as i64);
    let (right, bottom) = (
        ((x + wide) * scale).round() as i64,
        ((y + tall) * scale).round() as i64,
    );
    let along_x = left + ((right - left) as f32 * along) as i64;
    let along_y = top + ((bottom - top) as f32 * along) as i64;
    let at = |x: i64, y: i64| picture.at(x as usize, y as usize);
    let across = |edge: i64, pixel: &dyn Fn(i64) -> [u8; 3]| {
        (edge - reach..edge + reach).map(pixel).collect::<Vec<_>>()
    };
    [
        ("left", across(left, &|x| at(x, along_y))),
        ("right", across(right, &|x| at(x, along_y))),
        ("top", across(top, &|y| at(along_x, y))),
        ("bottom", across(bottom, &|y| at(along_x, y))),
    ]
}

/// The colors in turn along `pixels`, each with how many pixels it lasts.
fn runs(pixels: &[[u8; 3]]) -> Vec<([u8; 3], usize)> {
    let mut runs: Vec<([u8; 3], usize)> = Vec::new();
    for pixel in pixels {
        match runs.last_mut() {
            Some((color, length)) if color == pixel => *length += 1,
            _ => runs.push((*pixel, 1)),
        }
    }
    runs
}

/// How far `pixel` is from `ground`, channel by channel.
fn distance(pixel: [u8; 3], ground: [u8; 3]) -> u32 {
    (pixel.iter().zip(ground))
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// Whether `pixel` is `color` on every channel, give or take `tolerance`.
fn near(pixel: [u8; 3], color: [u8; 3], tolerance: u8) -> bool {
    (pixel.iter().zip(color)).all(|(a, b)| a.abs_diff(b) <= tolerance)
}

/// `across`, as [`across_sides`] reads the `side`, read outward from the
/// pane's ground: across the left and the top sides runs inward.
fn outward(side: &str, across: &[[u8; 3]]) -> Vec<[u8; 3]> {
    let mut pixels = across.to_vec();
    if matches!(side, "left" | "top") {
        pixels.reverse();
    }
    pixels
}

/// A focused pane's side as the focus draws it, `across` read as
/// [`across_sides`] reads the `side`: from the pane's ground inside it, its
/// line one display pixel wide, and beyond the line the glow round the
/// pane, each pixel nearer the ground than the one before it -- so no
/// other line beside the pane's own. The line's color, or the runs read
/// instead.
fn focus_line(side: &str, across: &[[u8; 3]]) -> Result<[u8; 3], String> {
    let runs = runs(&outward(side, across));
    let [(ground, _), (line, 1), beyond @ ..] = runs.as_slice() else {
        return Err(format!("{runs:?}"));
    };
    let mut nearest = distance(*line, *ground);
    for (pixel, _) in beyond {
        let far = distance(*pixel, *ground);
        if pixel == line || far > nearest {
            return Err(format!("{runs:?}"));
        }
        nearest = far;
    }
    Ok(*line)
}

/// A pane alone in its tab draws the focus as one in a split does: its line
/// in the accent, one display pixel wide, and beyond it the glow out from
/// the line, fading to the ground.
#[test]
fn a_pane_alone_in_a_tab_glows_out_from_its_line_as_one_in_a_split_does() {
    for scale in [1.0f32, 1.5] {
        let opened = open();
        opened.at_scale(1200, 800, scale);
        let picture = opened.paint();
        let pane = opened.all("pane")[0];
        assert!(opened.all("focused").contains(&pane));
        // (Read close to the line: the tab's outline lies beyond the glow.)
        for (side, across) in across_sides(&opened, &picture, pane, 0.5, 3) {
            // The ground, the line, and the glow just beyond it: the
            // ground there is a pane whose glow is cut off at its card.
            let runs = runs(&outward(side, &across));
            let [(ground, _), (_, 1), (beyond, _), ..] = runs.as_slice() else {
                panic!("alone at {scale}, {side}: {runs:?}");
            };
            assert_ne!(*beyond, *ground, "the glow at {scale}, {side}: {runs:?}");
            focus_line(side, &across)
                .unwrap_or_else(|runs| panic!("alone at {scale}, {side}: {runs}"));
        }
    }
}

#[test]
fn the_panes_of_a_split_in_a_tab_have_one_line_between_them_the_focused_ones() {
    for scale in [1.0f32, 1.5] {
        let opened = open();
        opened.at_scale(1200, 800, scale);
        // Split: the new pane, on the right, has the focus.
        opened.chord();
        opened.character("s");
        let picture = opened.paint();
        let at = |x: i64, y: i64| picture.at(x as usize, y as usize);
        let (x, y, wide, tall) = opened.bounds(opened.all("divider")[0]);
        let row = ((y + tall / 2.) * scale) as i64;
        let (from, to) = ((x * scale) as i64 - 2, ((x + wide) * scale) as i64 + 2);
        // Across the boundary from the left pane into the focused one: the
        // focused pane's left side, its line the one line there.
        let across: Vec<_> = (from..to).map(|column| at(column, row)).collect();
        let line = focus_line("left", &across)
            .unwrap_or_else(|runs| panic!("the boundary at {scale}: {runs}"));
        // The focused pane's right side, over the card's.
        let (x, _, wide, _) = opened.bounds(opened.all("shown-tab")[0]);
        let right = ((x + wide) * scale).round() as i64;
        let across: Vec<_> = (right - 4..right + 4)
            .map(|column| at(column, row))
            .collect();
        let side = focus_line("right", &across)
            .unwrap_or_else(|runs| panic!("the card's right side at {scale}: {runs}"));
        assert_eq!(line, side, "the boundary at {scale}");
    }
}

#[test]
fn a_focused_panes_line_lies_on_the_line_beside_it_wherever_the_boundaries_are() {
    use horizon_workspace::commands::CommandId;

    // Arrangements whose edges land on a half display pixel, where two
    // edges meant to meet were once rounded opposite ways: three panes down
    // with the shares moved, at 150 %, and a split in a split at 125 %.
    let arrangements: [(f32, u32, u32, &[CommandId], &str); 2] = [
        (
            1.5,
            1200,
            800,
            &[CommandId::SplitDown, CommandId::SplitDown],
            "--",
        ),
        (
            1.25,
            1201,
            801,
            &[CommandId::SplitRight, CommandId::SplitDown],
            "",
        ),
    ];
    for (scale, width, height, splits, shares) in arrangements {
        let opened = open();
        opened.at_scale(width, height, scale);
        for split in splits {
            opened.shell.execute(*split);
            opened.settle();
        }
        if !shares.is_empty() {
            opened.chord();
            for key in shares.chars() {
                opened.character(&key.to_string());
            }
            opened.named(NamedKey::Escape);
            opened.settle();
        }
        for (index, pane) in opened.panes().into_iter().enumerate() {
            opened.click_pane(pane);
            let element = opened.all("pane")[index];
            assert!(opened.all("focused").contains(&element));
            // Across each side, a third of the way along it (clear of a
            // boundary meeting it from the other side): the pane's ground,
            // its line one display pixel wide, and the glow beyond -- with
            // no other line beside its own.
            let picture = opened.paint();
            for (side, across) in across_sides(&opened, &picture, element, 1. / 3., 4) {
                if let Err(runs) = focus_line(side, &across) {
                    panic!("pane {index}'s {side} side at {scale}: {runs}");
                }
            }
        }
    }
}

#[test]
fn a_tabs_outline_is_one_display_pixel_on_every_side_at_a_fractional_scale() {
    for scale in [1.25f32, 1.5, 1.75] {
        let opened = open();
        opened.at_scale(1200, 800, scale);
        let picture = opened.paint();
        let at = |x: i64, y: i64| picture.at(x as usize, y as usize);
        let label = opened.all("tab-label")[0];
        let (x, y, _, tall) = opened.bounds(label);
        let ground = at(
            (x * scale).round() as i64 - 4,
            ((y + tall / 2.) * scale).round() as i64,
        );
        // Each side, from a few pixels outside the box to a few inside it.
        let sides = across_sides(&opened, &picture, label, 0.5, 3);
        // The line's color, read where the focused pane's glow does not
        // reach the tab (the top side): the one pixel there that is not the
        // page's ground.
        let line = (sides.iter())
            .find(|(side, _)| *side == "top")
            .and_then(|(_, across)| across.iter().copied().find(|pixel| *pixel != ground))
            .unwrap_or_else(|| panic!("the top side at {scale}: {sides:?}"));
        for (side, across) in &sides {
            // One display pixel of the line on every side. The bottom side
            // lies in the focused pane's glow, which tints it a little, so
            // its line is read by its color; the others, nothing but the
            // line is off the ground.
            let inked = (across.iter())
                .filter(|pixel| near(**pixel, line, 2))
                .count();
            assert_eq!(inked, 1, "the {side} side at {scale}: {across:?}");
            if *side != "bottom" {
                let off = (across.iter()).filter(|pixel| **pixel != ground).count();
                assert_eq!(off, 1, "the {side} side at {scale}: {across:?}");
            }
        }
    }
}

#[test]
fn a_terminals_copy_chord_is_not_typed_into_it() {
    let opened = open();
    let pane = opened.panes()[0];
    opened.prompt(pane);
    // Typed into the terminal, the chord would be the program's Ctrl+C,
    // which drops the line begun.
    opened.type_text("echo cop");
    opened.key_with(
        Key::Character("C".into()),
        Modifiers::CONTROL | Modifiers::SHIFT,
    );
    opened.run("ied");
    opened.wait(pane, "the line's output", |text| {
        text.lines().any(|line| line.trim_end() == "copied")
    });
}

#[test]
fn a_chord_bound_to_a_command_that_cannot_run_now_is_the_views_key() {
    let opened = open();
    let config = horizon_config::parse(
        r#"
        [keybindings]
        "z" = "cancel-agent-turn"
        "#,
    )
    .unwrap();
    opened.shell.apply_config(&config);
    let pane = opened.panes()[0];
    opened.prompt(pane);
    // No agent's turn is in flight: the key is typed into the terminal.
    opened.run("echo zz");
    opened.wait(pane, "the line's output", |text| {
        text.lines().any(|line| line.trim_end() == "zz")
    });
}

#[test]
fn the_shown_tab_is_marked_in_the_group_with_the_focus() {
    let opened = open();
    let marked = || -> Vec<NodeId> {
        let active = opened.all("active");
        (opened.all("focused").into_iter())
            .filter(|node| active.contains(node) && opened.all("tab-label").contains(node))
            .collect()
    };
    assert_eq!(marked().len(), 1);
    // A split from the strip goes beside the group: the focus is on a pane
    // in no group, and no tab is marked.
    opened.chord();
    opened.character("k");
    assert!(opened.model(Workspace::cursor_strip).is_some());
    opened.character("s");
    assert!(!opened.mode());
    assert!(marked().is_empty());
    // Back in the group, it is again.
    opened.chord();
    opened.character("h");
    opened.named(NamedKey::Enter);
    assert_eq!(marked().len(), 1);
}

#[test]
fn tabs_are_shown_in_turn_in_the_mode_with_a_split_tab_among_them() {
    use horizon_workspace::commands::CommandId;
    let opened = open();
    for split in [
        CommandId::SplitRight,
        CommandId::SplitDown,
        CommandId::SplitRight,
    ] {
        opened.shell.execute(split);
        opened.settle();
    }
    opened.shell.execute(CommandId::NewTab);
    opened.settle();
    // The mode puts a veil over every pane, those of the tab not shown
    // too: they are not on the page then, and come back to it with what
    // was added inside them.
    opened.chord();
    for _ in 0..3 {
        opened.named(NamedKey::Tab);
    }
    assert_eq!(opened.panes().len(), 4);
    assert_eq!(opened.all("veil").len(), 4);
    let boxes: Vec<_> = (opened.all("veil").into_iter())
        .map(|veil| opened.bounds(veil))
        .collect();
    assert!(
        boxes
            .iter()
            .all(|(_, _, width, height)| *width > 0. && *height > 0.),
        "{boxes:?}"
    );
}

#[test]
fn after_tab_in_the_mode_the_cursor_moves_from_the_shown_tabs_pane() {
    let opened = open();
    opened.chord();
    opened.character("s");
    let panes = opened.panes();
    opened.chord();
    opened.character("t");
    assert_eq!(opened.model(Workspace::tab_count), 2);

    // The cursor starts on the new tab's pane; `tab` shows the split tab,
    // whose right pane has its focus, and the cursor moves from there.
    opened.chord();
    opened.named(NamedKey::Tab);
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(panes[1]));
    opened.character("h");
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(panes[0]));
    opened.character("l");
    assert_eq!(opened.model(Workspace::cursor_pane_id), Some(panes[1]));
}

#[test]
fn a_shell_with_nothing_happening_has_nothing_to_draw() {
    use std::task::{Context, Waker};

    use horizon_ui::Live;
    use horizon_ui::blitz_dom::Document;

    let opened = open();
    let pane = opened.panes()[0];
    opened.prompt(pane);
    // The extensions are read off the page's thread from when the shell is
    // drawn, and their coming in is something to draw: waited for here,
    // or it may come while nothing is to happen.
    opened.until("the extensions read", || opened.shell.extensions_read());
    let Opened { app, shell, .. } = opened;
    // As the window's own wiring does: the waker is handed over once.
    let handed = std::cell::Cell::new(false);
    app.on_poll(move |waker| {
        if !handed.replace(true) {
            shell.set_waker(waker.clone());
        }
    });
    let mut live = Live(app);
    // The window's turn: it asks the document whether there is something
    // to draw, and draws if so. It asks again after every draw.
    let turn = |live: &mut Live| {
        let draws = live.poll(Some(Context::from_waker(Waker::noop())));
        if draws {
            live.0.resolve();
        }
        draws
    };
    // What opening left to draw is drawn: the terminal, sized by the
    // first layout, answers with a frame a moment later.
    let (started, mut still) = (Instant::now(), 0);
    while still < 20 {
        assert!(started.elapsed() < Duration::from_secs(5), "never still");
        still = if turn(&mut live) { 0 } else { still + 1 };
        std::thread::sleep(Duration::from_millis(5));
    }
    // Then there is nothing, for as long as nothing happens.
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(5));
        assert!(!turn(&mut live));
    }
    // A frame from the session is something to draw.
    live.0.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text: Some("a".into()),
        key: Key::Character("a".into()),
        code: keyboard_types::Code::Unidentified,
        modifiers: Modifiers::default(),
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
    // The echo is in the view only once a turn said there was something to
    // draw and the draw took it in. It may come in with the draws the key
    // itself asked for: the PTY echoes in well under a millisecond, as fast
    // as those are drawn, so a wait for a draw after them would wait for
    // nothing.
    let terminal = shell.terminal(pane).expect("a terminal");
    let started = Instant::now();
    while !terminal.text().trim_end().ends_with("$ a") {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no echo drawn: {}",
            terminal.text()
        );
        turn(&mut live);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A terminal on a tab that is not shown keeps no terminal of its
/// own, and has one again, with what was written meanwhile, when its tab
/// is back.
#[test]
fn a_terminal_off_the_page_has_no_terminal_of_its_own_until_it_is_back() {
    let opened = open();
    let first = opened.panes()[0];
    opened.prompt(first);
    let terminal = opened.shell.terminal(first).expect("a terminal");
    opened.until("the session's own terminal", || terminal.has_a_terminal());
    opened.run("sleep 1; echo written-meanwhile");

    opened.chord();
    opened.character("t");
    assert_eq!(opened.model(Workspace::active_tab_index), 1);
    assert!(!terminal.has_a_terminal());
    let second = opened.panes()[0];
    opened.prompt(second);
    // What is written to the first is not taken in by anything here.
    std::thread::sleep(Duration::from_millis(1300));
    opened.settle();
    assert!(!terminal.has_a_terminal());

    opened.chord();
    opened.named(NamedKey::Tab);
    opened.named(NamedKey::Escape);
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    opened.until("the session's own terminal again", || {
        terminal.has_a_terminal()
    });
    opened.wait(first, "what was written meanwhile", |text| {
        text.lines().any(|line| line == "written-meanwhile")
    });
    // And the keys go to it as before.
    opened.run("echo back");
    opened.wait(first, "the output", |text| {
        text.lines().any(|line| line == "back")
    });
}

/// A terminal put on the left of the tab group, from the group's strip
/// by the palette's Split Left: what keeps a pane on screen whatever tab
/// is shown (`docs/workspace-layout-design.md`). Returns the new pane.
fn left_of_the_group(opened: &Opened) -> PaneId {
    opened.chord();
    opened.character("k");
    let group = opened.model(|model| model.tab_groups()[0].id);
    assert_eq!(
        opened.model(|model| model.workspace_cursor()),
        Some(Cursor::Strip(group))
    );
    // (The strip is marked while the cursor is on it.)
    let strip = opened.all("tabs")[0];
    assert!(opened.all("cursor").contains(&strip));
    // With nothing but terminals to choose from, a terminal at once, with
    // the focus, and the mode off.
    opened.character(":");
    opened.commit("split left");
    opened.named(NamedKey::Enter);
    assert!(!opened.mode());
    let left = opened.panes()[0];
    assert_eq!(opened.model(|model| model.cursor_pane_id()), Some(left));
    left
}

/// A pane on the left of the tab group, under no group, runs the full
/// height: there is one strip, above the group only, and the pane starts
/// at the top of the window with the strip right of it.
#[test]
fn a_pane_beside_the_tab_group_runs_the_full_height() {
    let opened = open();
    let first = opened.panes()[0];
    let left = left_of_the_group(&opened);
    assert_ne!(left, first);
    assert_eq!(opened.model(|model| model.tab_groups().len()), 1);
    let strips = opened.all("tabs");
    assert_eq!(strips.len(), 1);
    let panes = opened.all("pane");
    assert_eq!(panes.len(), 2);
    let (strip_x, strip_y, _, _) = opened.bounds(strips[0]);
    let (left_x, left_y, left_wide, _) = opened.bounds(panes[0]);
    assert!(left_y <= strip_y + 1., "{left_y} {strip_y}");
    assert!(
        strip_x >= left_x + left_wide - 1.,
        "{strip_x} {left_x} {left_wide}"
    );
}

/// A tab opened from the group's pane goes in the group; the pane on the
/// left stays, whichever tab is shown, as Tab in the mode goes round the
/// group's tabs only.
#[test]
fn a_pane_beside_the_tab_group_stays_across_its_tabs() {
    let opened = open();
    let first = opened.panes()[0];
    let left = left_of_the_group(&opened);
    opened.click_pane(first);
    opened.chord();
    opened.character("t");
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert_eq!(opened.all("tab-label").len(), 2);
    assert!(opened.panes().contains(&left), "{:?}", opened.panes());
    opened.chord();
    opened.named(NamedKey::Tab);
    opened.named(NamedKey::Escape);
    assert_eq!(opened.model(Workspace::active_tab_index), 0);
    assert!(opened.panes().contains(&left));
    assert!(opened.panes().contains(&first));
}

/// Paints the workspace with a terminal on the left of its tab group and,
/// with `HORIZON_LAYOUT_TWO` set, a second group made around that
/// terminal, in this machine's theme, to the file `HORIZON_LAYOUT_OUT`
/// names (a PPM). A picture for a person to look at; run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_LAYOUT_OUT"]
fn paint_the_layout() {
    let out = std::env::var("HORIZON_LAYOUT_OUT").expect("HORIZON_LAYOUT_OUT");
    let opened = open_with(Opening {
        config: horizon_config::load().clone(),
        ..Opening::default()
    });
    let first = opened.panes()[0];
    opened.prompt(first);
    let left = left_of_the_group(&opened);
    opened.prompt(left);
    opened.click_pane(first);
    opened.chord();
    opened.character("t");
    if std::env::var_os("HORIZON_LAYOUT_TWO").is_some() {
        // A tab opened from the pane under no group makes its place a group.
        opened.click_pane(left);
        opened.chord();
        opened.character("t");
    }
    for pane in opened.panes() {
        opened.prompt(pane);
    }
    opened.paint().write_ppm(out);
}

/// The pane left of the group, the group's one tab closed: all there is.
/// The shell and that pane.
fn a_pane_with_no_group_left() -> (Opened, PaneId) {
    let opened = open();
    let first = opened.panes()[0];
    let left = left_of_the_group(&opened);
    opened.closing(first);
    (opened, left)
}

/// The group's one tab closed, the pane on the left is all there is, under
/// no group; no tab is counted, and the workspace is not empty.
#[test]
fn a_pane_with_no_group_left_is_all_there_is_and_no_tab() {
    let (opened, left) = a_pane_with_no_group_left();
    assert_eq!(opened.panes(), [left]);
    assert!(opened.model(|model| model.tab_groups().is_empty()));
    assert_eq!(opened.model(Workspace::tab_count), 0);
    assert!(!opened.model(Workspace::is_empty));
    assert!(opened.all("choices").is_empty());
}

/// The workspace is not empty, so `s` is the mode's: a pane beside the one
/// with no group, under none.
#[test]
fn s_makes_a_pane_beside_a_pane_with_no_group() {
    let (opened, left) = a_pane_with_no_group_left();
    opened.chord();
    opened.character("s");
    assert!(!opened.mode());
    let panes = opened.panes();
    assert_eq!(panes.len(), 2);
    assert_eq!(panes[0], left);
    assert_eq!(opened.model(|model| model.cursor_pane_id()), Some(panes[1]));
    assert!(opened.model(|model| model.tab_groups().is_empty()));
}

/// And `t` a tab, in a group made in the place of the pane it is made
/// from.
#[test]
fn t_makes_a_tab_in_a_group_made_in_the_place_of_a_pane_with_no_group() {
    let (opened, left) = a_pane_with_no_group_left();
    opened.chord();
    opened.character("s");
    let right = opened.panes()[1];
    opened.chord();
    opened.character("t");
    assert!(!opened.mode());
    assert_eq!(opened.model(|model| model.tab_groups().len()), 1);
    assert_eq!(opened.model(Workspace::tab_count), 2);
    assert!(opened.panes().contains(&left));
    assert!(!opened.panes().contains(&right));
}

/// Paints a view being moved over another, near its right side -- or,
/// with `HORIZON_MOVING_TO_STRIP` set, over the second half of the tab's
/// label; or, with `HORIZON_MOVING_TAB` set to a share of a label's width,
/// the first of three tabs taken by its label to that point of the third's,
/// the one shown -- in this machine's theme, to the file
/// `HORIZON_MOVING_OUT` names (a PPM): a picture for a person to look at.
/// Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_MOVING_OUT"]
fn paint_a_view_moving() {
    let out = std::env::var("HORIZON_MOVING_OUT").expect("HORIZON_MOVING_OUT");
    let mine = horizon_config::load();
    let config = horizon_config::RawConfig {
        theme: mine.theme.clone(),
        ui: mine.ui.clone(),
        terminal: mine.terminal.clone(),
        ..horizon_config::RawConfig::default()
    };
    let opened = open_with(Opening {
        config,
        ..Opening::default()
    });
    opened.chord();
    opened.character("s");
    let elements = opened.all("pane");
    let handle = opened.middle(opened.all("tag")[0]);
    let to = {
        let over = match std::env::var_os("HORIZON_MOVING_TO_STRIP") {
            Some(_) => opened.all("tab-label")[0],
            None => elements[1],
        };
        let (x, y, width, height) = opened.bounds(over);
        (x + width * 0.75, y + height / 2.)
    };
    if let Ok(share) = std::env::var("HORIZON_MOVING_TAB") {
        let share: f32 = share.parse().expect("a share of a label's width");
        for _ in 0..2 {
            opened.chord();
            opened.character("t");
        }
        let labels = opened.all("tab-label");
        let from = opened.middle(labels[0]);
        let (x, y, width, height) = opened.bounds(labels[2]);
        let to = (x + width * share, y + height / 2.);
        pointer(&opened.app, from.0, from.1, Pointer::Move);
        pointer(&opened.app, from.0, from.1, Pointer::Down);
        pointer(&opened.app, to.0, to.1, Pointer::Drag);
    } else if std::env::var_os("HORIZON_MOVING_HOVER").is_some() {
        // The pointer near the top edge of the right pane.
        let (x, y, width, _) = opened.bounds(elements[1]);
        pointer(&opened.app, x + width - 60., y + 6., Pointer::Move);
    } else {
        pointer(&opened.app, handle.0, handle.1, Pointer::Move);
        opened.settle();
        pointer(&opened.app, handle.0, handle.1, Pointer::Down);
        pointer(&opened.app, to.0, to.1, Pointer::Drag);
    }
    opened.settle();
    opened.paint().write_ppm(out);
}

#[test]
fn a_focused_panes_line_stays_one_display_pixel_while_the_pointer_is_over_a_pane() {
    use horizon_workspace::commands::CommandId;

    // The pointer over a pane shows its tag. blitz-dom follows the pointer
    // with a hit test at the end of its resolve, and keeps where it found a
    // box over others (the focused pane is one) from the layout before it
    // is rounded to the display's pixels: that focused pane's line was then
    // painted half a pixel off, blurred across two.
    for scale in [1.25f32, 1.5] {
        let opened = open();
        opened.at_scale(1200, 800, scale);
        opened.shell.execute(CommandId::SplitRight);
        opened.settle();
        let panes = opened.all("pane");
        let focused = *(panes.iter())
            .find(|pane| opened.all("focused").contains(pane))
            .expect("a focused pane");
        let over = opened.middle(panes[0]);
        pointer(&opened.app, over.0, over.1, Pointer::Move);
        opened.settle();

        let picture = opened.paint();
        let mut lines = Vec::new();
        for (side, across) in across_sides(&opened, &picture, focused, 1. / 3., 4) {
            // The ground, the line one display pixel wide, the glow.
            let line = focus_line(side, &across)
                .unwrap_or_else(|runs| panic!("the {side} side at {scale}: {runs}"));
            lines.push(line);
        }
        // (Not blurred on one side into another color.)
        assert!(
            lines.iter().all(|line| *line == lines[0]),
            "the sides at {scale}: {lines:?}"
        );
    }
}

#[test]
fn the_pointer_moved_after_a_view_is_dropped_and_before_a_frame_is_heard() {
    use horizon_ui::testing::{Pointer, pointer};
    let opened = open();
    opened.chord();
    opened.character("s");
    let panes = opened.panes();
    let settle = || {
        for _ in 0..2 {
            opened.app.run_effects();
            opened.app.resolve();
        }
    };
    let from = opened.middle(opened.all("tag")[0]);
    let elements = opened.all("pane");
    let (x, y, width, height) = opened.bounds(elements[1]);
    let to = (x + width * 0.7, y + height / 2.);
    let back = opened.middle(elements[0]);
    pointer(&opened.app, from.0, from.1, Pointer::Move);
    settle();
    pointer(&opened.app, from.0, from.1, Pointer::Down);
    settle();
    pointer(&opened.app, to.0, to.1, Pointer::Drag);
    settle();
    // Dropped: the view's pane is put in the tree again, and the boxes of
    // the last layout name the ones it was in. The window hands the page
    // the pointer's next moves before it draws a frame.
    pointer(&opened.app, to.0, to.1, Pointer::Up);
    for at in [to, back, from] {
        pointer(&opened.app, at.0, at.1, Pointer::Move);
    }
    settle();
    assert_eq!(opened.panes(), vec![panes[1], panes[0]]);
}

/// The menu a right-click in a pane opens, at the pointer: the commands
/// the pane's view declares, then the shell's that act on a pane. A
/// command that cannot run now is left out: a pane alone in its tab has
/// none to close or move to another tab, and this session has no
/// directory for a terminal.
#[test]
fn a_right_click_in_a_pane_offers_the_commands_for_that_pane() {
    let opened = open();
    let (x, y) = opened.middle(opened.all("pane")[0]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    let menu = opened.all("context")[0];
    let (menu_x, menu_y, _, _) = opened.bounds(menu);
    assert!(
        (menu_x - x).abs() < 1. && (menu_y - y).abs() < 1.,
        "{menu_x} {menu_y} at {x} {y}"
    );
    let labels: Vec<String> = (opened.all("item").into_iter())
        .map(|item| opened.text_of(item))
        .collect();
    assert_eq!(
        labels,
        [
            "Copy Terminal Selection",
            "Paste into Terminal",
            "Split Right…",
            "Split Down…",
            "Split Left…",
            "Split Up…",
            "Terminate Active Session",
        ]
    );
}

/// A right-click offers a pane's commands and takes neither the focus
/// nor the keys: the pane that had them keeps them, and the menu is of the
/// pane the pointer was in.
#[test]
fn a_right_click_takes_neither_the_focus_nor_the_keys() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.settle();
    let panes = opened.panes();
    opened.click_pane(panes[0]);
    assert_eq!(opened.model(|model| model.cursor_pane_id()), Some(panes[0]));
    let (x, y) = opened.middle(opened.all("pane")[1]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    assert!(!opened.all("context").is_empty());
    assert_eq!(opened.model(|model| model.cursor_pane_id()), Some(panes[0]));
    let focused = opened.all("focused");
    assert!(focused.contains(&opened.all("pane")[0]));
    assert!(!focused.contains(&opened.all("pane")[1]));
}

/// The menu's item acts on the pane it was opened on, the pane made the
/// cursor's first: the right-clicked pane closes, not the one with the
/// keys.
#[test]
fn a_panes_menu_acts_on_the_pane_it_was_opened_on() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.settle();
    let panes = opened.panes();
    opened.click_pane(panes[0]);
    let (x, y) = opened.middle(opened.all("pane")[1]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    let close = (opened.all("item").into_iter())
        .find(|item| opened.text_of(*item) == "Close Active Pane")
        .expect("a close item");
    let (x, y) = opened.middle(close);
    click_at(&opened.app, x, y);
    opened.settle();
    assert_eq!(opened.panes(), vec![panes[0]]);
}

/// A menu opened in workspace mode takes the keys before the mode does:
/// Escape shuts the menu, not the mode.
/// A right-click is the menu's, not a drag's: it neither resizes a
/// boundary nor moves a tab.
#[test]
fn a_right_click_does_not_drag_a_boundary_or_a_tab() {
    let opened = open();
    opened.chord();
    opened.character("s");
    opened.settle();
    let panes = opened.panes();
    let before = opened.bounds(opened.all("pane")[0]);
    let (x, y) = opened.middle(opened.all("divider")[0]);
    right_click_at(&opened.app, x, y);
    pointer_with(&opened.app, x + 100., y, Pointer::Drag, true);
    pointer_with(&opened.app, x + 100., y, Pointer::Up, true);
    opened.settle();
    assert_eq!(opened.bounds(opened.all("pane")[0]), before);
    assert_eq!(opened.panes(), panes);
    // A tab's label is not taken by a right-click either.
    let label = opened.all("tab-label")[0];
    let (x, y) = opened.middle(label);
    right_click_at(&opened.app, x, y);
    pointer_with(&opened.app, x + 100., y, Pointer::Drag, true);
    assert!(opened.all("moving").is_empty(), "the tab was taken");
}

#[test]
fn a_panes_menu_in_the_mode_takes_the_keys_before_the_mode() {
    let opened = open();
    opened.chord();
    assert!(opened.mode());
    let (x, y) = opened.middle(opened.all("pane")[0]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    assert!(!opened.all("context").is_empty());
    opened.named(NamedKey::Escape);
    assert!(opened.all("context").is_empty());
    assert!(opened.mode(), "the mode is still on");
}

/// A menu opened near a corner is moved up and left to stay inside the
/// workspace.
#[test]
fn a_panes_menu_is_kept_inside_the_workspace() {
    let opened = open();
    let (x, y, wide, tall) = opened.bounds(opened.all("pane")[0]);
    let (x, y) = (x + wide - 2., y + tall - 2.);
    right_click_at(&opened.app, x, y);
    opened.until("the menu inside the workspace", || {
        let Some(menu) = opened.all("items").first().copied() else {
            return false;
        };
        let (mx, my, mw, mh) = opened.bounds(menu);
        let (wx, wy, ww, wh) = opened.bounds(opened.all("workspace")[0]);
        mx >= wx - 0.5 && my >= wy - 0.5 && mx + mw <= wx + ww + 0.5 && my + mh <= wy + wh + 0.5
    });
}

#[test]
fn escape_shuts_a_panes_menu() {
    let opened = open();
    let (x, y) = opened.middle(opened.all("pane")[0]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    assert!(!opened.all("context").is_empty());
    opened.named(NamedKey::Escape);
    assert!(opened.all("context").is_empty());
}

/// Ending a session is asked about first: the menu opens the question, and
/// keeping things as they are leaves the session.
#[test]
fn a_panes_menu_asks_before_ending_a_session() {
    let opened = open();
    let session = opened
        .model(|model| model.pane_session_id(opened.panes()[0]))
        .expect("a session");
    let (x, y) = opened.middle(opened.all("pane")[0]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    let terminate = (opened.all("item").into_iter())
        .find(|item| opened.text_of(*item) == "Terminate Active Session")
        .expect("a terminate item");
    let (x, y) = opened.middle(terminate);
    click_at(&opened.app, x, y);
    opened.settle();
    assert!(!opened.all("alert").is_empty());
    assert!(
        opened.model(|model| model.session_summaries().iter().any(|s| s.id == session)),
        "the session is still here"
    );
    opened.named(NamedKey::Escape);
    assert!(opened.all("alert").is_empty());
    assert!(
        opened.model(|model| model.session_summaries().iter().any(|s| s.id == session)),
        "the session is kept"
    );
}

#[test]
fn a_panes_menu_ends_the_session_once_asked() {
    let opened = open();
    let session = opened
        .model(|model| model.pane_session_id(opened.panes()[0]))
        .expect("a session");
    let (x, y) = opened.middle(opened.all("pane")[0]);
    right_click_at(&opened.app, x, y);
    opened.settle();
    let terminate = (opened.all("item").into_iter())
        .find(|item| opened.text_of(*item) == "Terminate Active Session")
        .expect("a terminate item");
    let (x, y) = opened.middle(terminate);
    click_at(&opened.app, x, y);
    opened.settle();
    opened.character("y");
    assert!(opened.all("alert").is_empty());
    assert!(
        !opened.model(|model| model.session_summaries().iter().any(|s| s.id == session)),
        "the session is ended"
    );
}
