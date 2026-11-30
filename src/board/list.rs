//! The board's task list: the tasks as the tree their parents make, in
//! rank order, the finished ones gathered behind one row at the bottom,
//! with a field to add one. Rows are selected, folded and opened from the
//! keyboard, and reordered among their siblings by dragging.

use horizon_ui::Accessor;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::board::chrome;
use crate::board::model::{
    self, DropHalf, Keyed, LIST_KEYS, ListCommand, Row, drop_position_from_half, finished_summary,
    parse_new_task, sibling_move, status_text, step_selection, tree_rows, visible_rows,
};
use horizon_board::{Item, Position};
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::{
    Callback, Component, El, OneOf, dispatched, each_layout, el, prevent_default, relayout,
    stop_propagation,
};
use horizon_ui::{Setter, Stored, effect, memo, signal, untrack};
use keyboard_types::{Key, NamedKey};

use super::activity::task_session_state;
use super::follow;
use super::{Activity, Job, Sessions, Source, activity_chip, run, tone, write_refusal};
use crate::background::Background;
use horizon_components::{Chip, Field, Notice, Prompt, ROW_SELECTED, Tone, list_row};

// The measurements are in the theme's scaled lengths (`--u8` is 8 px at
// the reference type size).
mod styles {
    horizon_ui::css_module! {"
    .board-list { position: relative; display: flex; flex-direction: column; height: 100%;
                  min-width: calc(var(--u28) * 10); outline: none;
                  background: var(--background); color: var(--text);
                  font-family: var(--font-family); font-size: var(--body-size);
                  line-height: var(--body-line);
        .head, .band, .notice { flex: none; padding: var(--u4) var(--u16); }
        .head, .band { font-size: var(--meta-size); line-height: var(--meta-line);
                       color: var(--text-muted); }
        .head { border-bottom: var(--line) solid var(--border); }
        .rows { flex: 1; min-height: 0; overflow-y: scroll; }
        .row { position: relative; display: flex; align-items: center; flex: none;
               box-sizing: border-box; height: calc(var(--u24) * 2); cursor: pointer;
               padding-left: var(--line-strong); }
        .band:hover { background: var(--band); }
        .row.carried { opacity: 0.5; }
        .gutter { flex: none; width: var(--u8); display: flex; align-items: center;
                  justify-content: center; }
        .unread-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--accent); }
        .disclosure { flex: none; width: var(--u12); text-align: center;
                      font-size: var(--micro-size); line-height: var(--micro-line);
                      color: var(--text-muted); }
        .label { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: var(--u2); }
        .title { overflow: hidden; white-space: nowrap; text-overflow: ellipsis;
                 opacity: 0.85; }
        .row.unread .title { opacity: 1; font-weight: 600; }
        .row.finished .title { opacity: 1; color: var(--text-muted); }
        .meta { overflow: hidden; white-space: nowrap; font-size: var(--micro-size);
                line-height: var(--micro-line); color: var(--text-muted); }
        .tail { flex: none; display: flex; align-items: center; gap: var(--u4);
                padding: 0 var(--u16) 0 var(--u4); }
        .status-dot { width: var(--u8); height: var(--u8); border-radius: 50%; opacity: 0.55; }
        .status-dot.muted { background: var(--text-muted); }
        .status-dot.accent { background: var(--accent); }
        .status-dot.success { background: var(--success); }
        .status-dot.info { background: var(--info); }
        .status-dot.warning { background: var(--warning); }
        .line { position: absolute; left: 0; right: 0; height: var(--line-strong);
                background: var(--accent); }
        .line.above { top: calc(-1 * var(--line)); }
        .line.below { bottom: calc(-1 * var(--line)); }
        .band { display: flex; align-items: center; gap: var(--u4); cursor: pointer; }
        .add { flex: none; padding: var(--u4) var(--u16);
               border-top: var(--line) solid var(--border); }
        .ghost { position: absolute; z-index: 10; padding: var(--u4) var(--u8);
                 background: var(--surface-selected); pointer-events: none; }
    }
"}
}

/// The class a status's dot has for its tone.
fn dot(tone: Tone) -> Option<horizon_ui::Class> {
    match tone {
        Tone::Muted => Some(styles::MUTED),
        Tone::Accent => Some(styles::ACCENT),
        Tone::Success => Some(styles::SUCCESS),
        Tone::Info => Some(styles::INFO),
        Tone::Warning => Some(styles::WARNING),
        Tone::Danger => None,
    }
}

/// How far the pointer moves with the button held before a press on a row
/// is a drag of it.
const SLOP: f32 = 4.;

/// What the list asks of whatever holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// The selected task's thread.
    OpenThread(u64),
}

/// What the list keeps that is not a signal.
struct Held {
    source: Source,
    background: Background,
    ask: Box<dyn Fn(Asked)>,
}

/// The list as a pane keeps it: the tasks read from the store, which are
/// shown and which selected, what is typed for a new one. Its commands
/// change it; the view ([`BoardListView`]) is given it and follows it.
#[derive(Clone, Copy)]
pub struct BoardList {
    items: Accessor<Vec<Item>>,
    set_items: Setter<Vec<Item>>,
    set_positions: Setter<HashMap<u64, String>>,
    /// The rows, as the tasks, the read positions and what is folded say.
    rows: Accessor<Vec<Row>>,
    /// The parents whose children are folded away.
    pub collapsed: Accessor<HashSet<u64>>,
    set_collapsed: Setter<HashSet<u64>>,
    /// Sets the task chosen, shown or not.
    set_chosen: Setter<Option<u64>>,
    /// The task selected: the one chosen while its row is shown, and the
    /// first shown when it is not.
    pub selected: Accessor<Option<u64>>,
    pub finished_expanded: Accessor<bool>,
    set_finished_expanded: Setter<bool>,
    /// A line above the field: a write refused, a store that did not open.
    pub notice: Accessor<Option<String>>,
    set_notice: Setter<Option<String>>,
    /// What the sessions the tasks are bound to are doing.
    pub activity: Activity,
    typed: Accessor<String>,
    set_typed: Setter<String>,
    /// The task whose row is to be brought into view: the view does, and
    /// takes it.
    reveal: Accessor<Option<u64>>,
    set_reveal: Setter<Option<u64>>,
    held: Stored<Rc<Held>>,
}

/// The store as the list reads it: the tasks, and how far the owner has
/// read each one's posts.
type Read = (Vec<Item>, HashMap<u64, String>);

/// A task's row is the task's, whatever the row shows of it.
impl horizon_ui::Keyed for Row {
    type Key = u64;

    fn key(&self) -> u64 {
        self.item.id
    }
}

/// The tasks whose rows are shown, in order: read `tracked` or not.
fn shown_tasks(rows: Accessor<Vec<Row>>, finished: Accessor<bool>, tracked: bool) -> Vec<u64> {
    let expanded = match tracked {
        true => finished.get(),
        false => finished.get_untracked(),
    };
    let shown = |rows: &Vec<Row>| {
        (visible_rows(rows, expanded).into_iter())
            .filter_map(|index| rows.get(index).map(|row| row.item.id))
            .collect()
    };
    match tracked {
        true => rows.with(shown),
        false => rows.with_untracked(shown),
    }
}

impl BoardList {
    fn held(&self) -> Rc<Held> {
        self.held.with(Rc::clone)
    }

    /// Reads the store again.
    pub fn load(&self) {
        let (this, held) = (*self, self.held());
        let read: fn(horizon_board::Store) -> Job<Read> = |store| {
            Box::pin(async move {
                Ok((
                    store.list(None, true)?.items,
                    store.read_positions("owner")?,
                ))
            })
        };
        run(
            &held.background,
            held.source.clone(),
            read,
            move |read| match read {
                Ok((items, positions)) => {
                    this.set_items.set(items);
                    this.set_positions.set(positions);
                }
                Err(error) => this.set_notice.set(Some(error.to_string())),
            },
        );
    }

    /// Writes to the store, then reads it again; a write refused is said
    /// on the notice line.
    fn mutate(&self, job: impl FnOnce(horizon_board::Store) -> Job<()> + Send + 'static) {
        let (this, held) = (*self, self.held());
        run(
            &held.background,
            held.source.clone(),
            job,
            move |wrote| match wrote {
                Ok(()) => {
                    this.set_notice.set(None);
                    this.load();
                }
                Err(error) => this.set_notice.set(Some(write_refusal(&error))),
            },
        );
    }

    /// The tasks whose rows are shown, in order.
    pub fn visible(&self) -> Vec<u64> {
        shown_tasks(self.rows, self.finished_expanded, false)
    }

    fn selected_row(&self) -> Option<Row> {
        let id = self.selected.get_untracked()?;
        (self.rows).with_untracked(|rows| rows.iter().find(|row| row.item.id == id).cloned())
    }

    fn step(&self, forward: bool) {
        let visible = self.visible();
        let selected = self.selected.get_untracked();
        let next = step_selection(&visible, selected, forward);
        if next != selected {
            self.set_chosen.set(next);
            self.set_reveal.set(next);
        }
    }

    pub fn execute(&self, command: ListCommand) {
        match command {
            ListCommand::SelectNext => self.step(true),
            ListCommand::SelectPrevious => self.step(false),
            ListCommand::SelectTask(id) => self.set_chosen.set(Some(id)),
            ListCommand::Expand => {
                if let Some(row) = self.selected_row().filter(|row| row.collapsed) {
                    self.set_collapsed.update(|collapsed| {
                        collapsed.remove(&row.item.id);
                    });
                }
            }
            // A parent closes; a leaf, or a parent closed already, hands
            // the selection to its own parent.
            ListCommand::Collapse => {
                let Some(row) = self.selected_row() else {
                    return;
                };
                if row.has_children && !row.collapsed {
                    self.set_collapsed.update(|collapsed| {
                        collapsed.insert(row.item.id);
                    });
                } else if let Some(parent) = row.item.parent {
                    self.set_chosen.set(Some(parent));
                    self.set_reveal.set(Some(parent));
                }
            }
            ListCommand::ToggleExpansion(id) => {
                let parent = (self.rows).with_untracked(|rows| {
                    rows.iter().any(|row| row.item.id == id && row.has_children)
                });
                if parent {
                    self.set_collapsed.update(|collapsed| {
                        if !collapsed.remove(&id) {
                            collapsed.insert(id);
                        }
                    });
                }
            }
            ListCommand::ToggleFinished => {
                self.set_finished_expanded
                    .update(|expanded| *expanded = !*expanded);
            }
            ListCommand::OpenThread => {
                if let Some(row) = self.selected_row() {
                    (self.held().ask)(Asked::OpenThread(row.item.id));
                }
            }
            ListCommand::MoveUp | ListCommand::MoveDown => {
                let Some(id) = self.selected.get_untracked() else {
                    return;
                };
                let up = command == ListCommand::MoveUp;
                let position = self
                    .items
                    .with_untracked(|items| sibling_move(items, id, up));
                if let Some(position) = position {
                    self.move_task(id, position);
                }
            }
            ListCommand::Type(typed) => self.set_typed.set(typed),
            ListCommand::AddTask => {
                let Some(title) = parse_new_task(&self.typed.get_untracked()) else {
                    return;
                };
                self.set_typed.set(String::new());
                self.mutate(move |store| {
                    Box::pin(async move {
                        (store.add(&title, "", None, Position::Bottom).await).map(|_| ())
                    })
                });
            }
            // A drop: carried out as `MoveTask` where it lands.
            ListCommand::Reorder => {}
            ListCommand::MoveTask(id, position) => self.move_task(id, position),
        }
    }

    /// The moved task stays the selected one.
    fn move_task(&self, id: u64, position: Position) {
        self.set_chosen.set(Some(id));
        self.mutate(move |store| {
            Box::pin(async move { store.move_item(id, position).await.map(|_| ()) })
        });
    }

    /// The task ids the list was last read with, in store order.
    pub fn tasks(&self) -> Vec<u64> {
        (self.items).with_untracked(|items| items.iter().map(|item| item.id).collect())
    }
}

/// A key as the board's key maps name it.
/// A view's key table as the keys its element takes, each doing its
/// command by `run`.
pub(super) fn keyed<C: Clone + 'static>(
    table: &[Keyed<C>],
    run: impl Fn(C) + Clone + 'static,
) -> Vec<horizon_ui::keys::Key> {
    (table.iter())
        .map(|keyed| {
            let group = horizon_ui::keys::Key::group(keyed.spelled, keyed.label);
            (keyed.bound.iter()).fold(group, |key, bound| {
                let (name, command) = bound.clone();
                let run = run.clone();
                key.bind(name, move || run(command.clone()))
            })
        })
        .collect()
}

/// Which row each of a list's marks is on. A row asks whether it is the
/// one, and is told when that changes: a mark that moves is the business
/// of the row it leaves and the row it reaches, not of every row.
#[derive(Clone)]
struct Marks {
    selected: OneOf<Option<u64>>,
    carried: OneOf<Option<u64>>,
    indicator: OneOf<Option<(u64, DropHalf)>>,
}

fn row(
    state: BoardList,
    execute: impl Fn(ListCommand) + Copy + 'static,
    marks: &Marks,
    row: Accessor<Row>,
) -> El {
    let (marked, above, below) = (marks.clone(), marks.clone(), marks.clone());
    let id = row.with_untracked(|row| row.item.id);
    let has_children = move || row.with(|row| row.has_children);
    let disclosure = el("div")
        .class(styles::DISCLOSURE)
        .text_dyn(move || {
            row.with(|row| match (row.has_children, row.collapsed) {
                (false, _) => "",
                (true, true) => "▸",
                (true, false) => "▾",
            })
            .to_string()
        })
        // The fold alone: not a press that selects or drags the row.
        .on("pointerdown", move |_| {
            if untrack(has_children) {
                stop_propagation();
            }
        })
        .on("click", move |_| {
            if untrack(has_children) {
                execute(ListCommand::ToggleExpansion(id));
            }
        });
    // The unread posts folded away under the row, beside its own.
    let folded_unread =
        move || row.with(|row| (row.subtree_unread > row.unread).then_some(row.subtree_unread));
    let tail = el("div").class(styles::TAIL).children(
        Accessor::from(move || folded_unread().into_iter().collect::<Vec<_>>()).el_each(|count| {
            Chip {
                tone: Tone::Accent,
                text: &chrome::unread_count(count.get()),
            }
            .view()
        }),
    );
    let activity = state.activity;
    activity_chip(tail, move || {
        row.with(|row| activity.with(|states| task_session_state(&row.item, states)))
    });
    // The status: a dot for a finished task or one with none, a chip
    // saying it otherwise.
    let status = move || {
        row.with(|row| {
            let status = status_text(&row.item);
            (row.finished || status.is_empty(), status, tone(&row.item))
        })
    };
    tail.children(Accessor::from(move || vec![status()]).el_each(|status| {
        let (dot_only, status, tone) = status.get();
        match dot_only {
            true => el("div").class((styles::STATUS_DOT, dot(tone))),
            false => Chip {
                tone,
                text: &status,
            }
            .view(),
        }
    }));
    let gutter = el("div").class(styles::GUTTER).when(
        move || row.with(|row| row.subtree_unread > 0),
        || el("div").class(styles::UNREAD_DOT),
    );
    let meta = move || {
        row.with(|row| {
            let item = &row.item;
            let last = item.comments.last().and_then(|comment| comment.at);
            let age = last.map(|at| chrome::relative_time(at, model::now_ms()));
            chrome::row_meta(age.as_deref(), item.comments.len())
        })
    };
    list_row()
        .class(styles::ROW)
        .class_dyn(move || {
            row.with(|row| match (row.unread > 0, row.finished) {
                (true, _) => Some(styles::UNREAD),
                (false, true) => Some(styles::FINISHED),
                (false, false) => None,
            })
        })
        .class_dyn(move || {
            (
                (marked.selected.is(&Some(id))).then_some(ROW_SELECTED),
                (marked.carried.is(&Some(id))).then_some(styles::CARRIED),
            )
        })
        .child(gutter)
        .child(el("div").attr_dyn("style", move || {
            let depth = row.with(|row| row.depth);
            format!("flex: none; width: calc(var(--u16) * {depth})")
        }))
        .child(disclosure)
        .child(
            el("div")
                .class(styles::LABEL)
                .child(
                    el("div")
                        .class(styles::TITLE)
                        .text_dyn(move || row.with(|row| row.item.title.clone())),
                )
                .child(el("div").class(styles::META).text_dyn(meta)),
        )
        .child(tail)
        .when(
            move || above.indicator.is(&Some((id, DropHalf::Above))),
            || el("div").class((styles::LINE, styles::ABOVE)),
        )
        .when(
            move || below.indicator.is(&Some((id, DropHalf::Below))),
            || el("div").class((styles::LINE, styles::BELOW)),
        )
}

impl BoardList {
    /// The list over `source`'s store, read at once and again whenever
    /// its log takes a write; `ask` hears what the list asks for.
    pub fn new(
        source: Source,
        background: Background,
        sessions: Sessions,
        ask: impl Fn(Asked) + 'static,
    ) -> Self {
        let (items, set_items) = signal(Vec::new());
        let (positions, set_positions) = signal(HashMap::new());
        let (collapsed, set_collapsed) = signal(HashSet::new());
        let (chosen, set_chosen) = signal(None);
        let (finished_expanded, set_finished_expanded) = signal(false);
        let rows = memo(move |_| {
            items.with(|items| {
                positions.with(|positions| {
                    collapsed.with(|collapsed| tree_rows(items, positions, collapsed))
                })
            })
        });
        let selected = memo(move |_| {
            let visible = shown_tasks(rows, finished_expanded, true);
            match chosen.get() {
                Some(id) if visible.contains(&id) => Some(id),
                _ => visible.first().copied(),
            }
        });
        let (notice, set_notice) = signal(None);
        let (typed, set_typed) = signal(String::new());
        let (reveal, set_reveal) = signal(None);
        let list = BoardList {
            items,
            set_items,
            set_positions,
            rows,
            collapsed,
            set_collapsed,
            set_chosen,
            selected,
            finished_expanded,
            set_finished_expanded,
            notice,
            set_notice,
            activity: sessions.activity,
            typed,
            set_typed,
            reveal,
            set_reveal,
            held: Stored::new(Rc::new(Held {
                source: source.clone(),
                background: background.clone(),
                ask: Box::new(ask),
            })),
        };
        // Whoever placed the list is told which sessions its tasks name.
        effect(move |_| {
            (sessions.bound).set(list.items.with(|items| model::bound_sessions(items)));
        });
        list.load();
        if let Source::Root(root) = source {
            let stop = follow(root, background, move || list.load());
            horizon_ui::on_cleanup(move || drop(stop));
        }
        list
    }

    /// Takes in what the background has finished: whether there was any.
    fn take_in(&self) -> bool {
        self.held().background.take_in()
    }
}

/// The list's view, over the list a pane keeps: it reads the list, and
/// tells what is to be done to it.
pub struct BoardListView {
    pub list: BoardList,
    pub on_command: Callback<ListCommand>,
}

impl Component for BoardListView {
    fn view(self) -> El {
        view(self.list, self.on_command)
    }
}

fn view(state: BoardList, on_command: Callback<ListCommand>) -> El {
    let execute = move |command: ListCommand| on_command.run(command);
    let root = el("div").class(styles::BOARD_LIST).attr("tabindex", "0");
    let field = el("input").attr("type", "text");
    let scroll = el("div").class(styles::ROWS);
    // The row being dragged, and the row and half it would land by.
    let (carried, set_carried) = signal(None::<u64>);
    let (indicator, set_indicator) = signal(None::<(u64, DropHalf)>);
    // Each task's row on the page.
    let elements: Rc<RefCell<HashMap<u64, El>>> = Rc::default();

    // The row pressed and where, until the button comes up.
    let (pressed, set_pressed) = signal(None::<(u64, f32, f32)>);
    // Where the dragged row's copy is, in the view.
    let (ghost_at, set_ghost_at) = signal((0f32, 0f32));

    let marks = Marks {
        selected: OneOf::new(move || state.selected.get()),
        carried: OneOf::new(move || carried.get()),
        indicator: OneOf::new(move || indicator.get()),
    };
    // The tasks' rows, those of the finished band after the row they are
    // gathered behind.
    let rows_of = move |in_band: bool| {
        Accessor::from(move || {
            let expanded = state.finished_expanded.get();
            state.rows.with(|rows| {
                (visible_rows(rows, expanded).into_iter())
                    .filter_map(|index| rows.get(index))
                    .filter(|row| row.in_finished_band == in_band)
                    .cloned()
                    .collect::<Vec<_>>()
            })
        })
    };
    let (known, known_in_band) = (elements.clone(), elements.clone());
    let task_row = move |known: Rc<RefCell<HashMap<u64, El>>>, marks: Marks| {
        move |task: Accessor<Row>| {
            let id = task.with_untracked(|task| task.item.id);
            let element = row(state, execute, &marks, task).on("pointerdown", move |event| {
                if let DomEventData::PointerDown(pointer) = &event.data {
                    set_pressed.set(Some((id, pointer.page_x(), pointer.page_y())));
                }
            });
            known.borrow_mut().insert(id, element);
            element
        }
    };
    let summary = move || state.rows.with(|rows| finished_summary(rows));
    scroll
        .children(rows_of(false).el_each(task_row(known, marks.clone())))
        .when(
            move || summary().0 > 0,
            move || {
                let unread = move || summary().1;
                el("div")
                    .class(styles::BAND)
                    .child(el("span").text_dyn(move || {
                        let expanded = state.finished_expanded.get();
                        (if expanded { "▾" } else { "▸" }).to_string()
                    }))
                    .child(el("span").text_dyn(move || chrome::done_band(summary().0)))
                    .on("click", move |_| execute(ListCommand::ToggleFinished))
                    .children(
                        Accessor::from(move || {
                            (unread() > 0)
                                .then_some(unread())
                                .into_iter()
                                .collect::<Vec<_>>()
                        })
                        .el_each(|unread| {
                            Chip {
                                tone: Tone::Accent,
                                text: &chrome::unread_count(unread.get()),
                            }
                            .view()
                        }),
                    )
            },
        )
        .children(rows_of(true).el_each(task_row(known_in_band, marks)));

    // The selection is kept in view: a step from the keyboard scrolls the
    // rows as far as its row needs.
    let revealing = elements.clone();
    each_layout(move |page| {
        if state.take_in() {
            relayout();
        }
        let Some(id) = state.reveal.get_untracked() else {
            return;
        };
        // (Taken: what the view writes of the list, until a row can be
        // brought into view as it is chosen.)
        state.set_reveal.set(None);
        let row = revealing.borrow().get(&id).copied();
        let (Some(row), Some(view)) = (row.and_then(|row| page.bounds(row)), page.bounds(scroll))
        else {
            return;
        };
        let above = row.y - view.y;
        let below = (row.y + row.height) - (view.y + view.height);
        if above < 0. {
            scroll.scroll_by(0., above);
        } else if below > 0. {
            scroll.scroll_by(0., below);
        }
    });

    let dragged = elements.clone();
    root.keys(keyed(LIST_KEYS, execute))
        .on("pointermove", move |event| {
            let DomEventData::PointerMove(pointer) = &event.data else {
                return;
            };
            let Some((id, from_x, from_y)) = pressed.get_untracked() else {
                return;
            };
            let (x, y) = (pointer.page_x(), pointer.page_y());
            if carried.get_untracked().is_none() {
                if (x - from_x).abs().max((y - from_y).abs()) < SLOP {
                    return;
                }
                set_carried.set(Some(id));
            }
            let dragged = dragged.clone();
            // What is under the pointer and where its box is, asked of the
            // page once the event is done with.
            dispatched(move |page| {
                if let Some(origin) = page.bounds(root) {
                    set_ghost_at.set((x - origin.x as f32 + 12., y - origin.y as f32 + 12.));
                }
                let rows = dragged.borrow();
                let over = page.under(x, y).into_iter().find_map(|element| {
                    let (target, _) = rows.iter().find(|(_, row)| **row == element)?;
                    Some((element, *target))
                });
                // A row lands among its own siblings only.
                let next = over.and_then(|(row, target)| {
                    let bounds = page.bounds(row)?;
                    let half = match (y as f64) < bounds.y + bounds.height / 2. {
                        true => DropHalf::Above,
                        false => DropHalf::Below,
                    };
                    (state.items)
                        .with_untracked(|items| drop_position_from_half(id, items, target, half))
                        .map(|_| (target, half))
                });
                if indicator.get_untracked() != next {
                    set_indicator.set(next);
                }
            });
        })
        .on("pointerup", move |_| {
            let Some((id, ..)) = pressed.get_untracked() else {
                return;
            };
            set_pressed.set(None);
            if carried.get_untracked().is_none() {
                // A press and a release in place: a click on the row,
                // which takes the keys.
                execute(ListCommand::SelectTask(id));
                root.focus();
                return;
            }
            let landing = indicator.get_untracked();
            set_carried.set(None);
            set_indicator.set(None);
            let position = landing.and_then(|(target, half)| {
                (state.items)
                    .with_untracked(|items| drop_position_from_half(id, items, target, half))
            });
            if let Some(position) = position {
                execute(ListCommand::MoveTask(id, position));
            }
        })
        .child(el("div").class(styles::HEAD).text_dyn(move || {
            state.rows.with(|rows| {
                let unread = rows.iter().map(|row| row.unread).sum();
                chrome::list_header_text(rows.len(), unread)
            })
        }))
        .child(scroll)
        .when(
            move || state.notice.with(Option::is_some),
            move || {
                Notice::Muted
                    .view()
                    .class(styles::NOTICE)
                    .text_dyn(move || state.notice.get().unwrap_or_default())
            },
        )
        .child(
            el("div").class(styles::ADD).child(Field {
                input: field
                    // The field's keys are its own: Enter adds the task,
                    // Escape goes back to the rows.
                    .on("keydown", move |event| {
                        let DomEventData::KeyDown(key) = &event.data else {
                            return;
                        };
                        match &key.key {
                            Key::Named(NamedKey::Enter) => {
                                execute(ListCommand::AddTask);
                                prevent_default();
                            }
                            Key::Named(NamedKey::Escape) => {
                                root.focus();
                            }
                            _ => {}
                        }
                        stop_propagation();
                    }),
                prompt: Some(Prompt {
                    text: chrome::ADD_TASK.into(),
                    shown: Accessor::from(move || state.typed.with(String::is_empty)),
                }),
                value: Some(state.typed),
                on_input: Some(horizon_ui::Callback::new(move |typed| {
                    execute(ListCommand::Type(typed))
                })),
            }),
        )
        .when(
            move || carried.get().is_some(),
            move || {
                el("div")
                    .class(styles::GHOST)
                    .style_dyn("left", move || format!("{}px", ghost_at.get().0))
                    .style_dyn("top", move || format!("{}px", ghost_at.get().1))
                    .text_dyn(move || {
                        let carried = carried.get();
                        state.items.with(|items| {
                            (items.iter().find(|item| Some(item.id) == carried))
                                .map(|item| item.title.clone())
                                .unwrap_or_default()
                        })
                    })
            },
        )
}
