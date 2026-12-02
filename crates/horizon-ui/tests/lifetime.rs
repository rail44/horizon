//! What the layer keeps for an element ends with the element: its
//! handlers, and the work it asked for after each layout.

use std::cell::Cell;
use std::rc::Rc;

use horizon_ui::windowed::windowed;
use horizon_ui::{App, each_layout, el};
use horizon_ui::{Owner, effect, signal};

const CSS: &str = "
    .list { height: 300px; overflow-y: scroll; }
    .row { height: 40px; }
";

#[test]
fn a_dropped_rows_handlers_and_layout_work_go_with_it() {
    let (rows, set_rows) = signal(vec![1u32, 2, 3]);
    let layouts = Rc::new(Cell::new(0));
    let counted = layouts.clone();
    let app = App::new(400, 300, "Test", CSS, move || {
        el("div").children(rows.map_keyed(move |_| {
            let counted = counted.clone();
            // Work a row asks for after each layout, as a view of its
            // own would.
            each_layout(move |_| counted.set(counted.get() + 1));
            el("div")
                .class("row")
                .on("click", |_| {})
                .on_capture("keydown", |_| {})
                .on_paste(|_| {})
                .takes_text(horizon_ui::InputPurpose::Normal, || None)
        }))
    });
    app.resolve();
    assert_eq!(app.kept(), 12);
    assert_eq!(layouts.get(), 3);

    set_rows.set(vec![2]);
    app.run_effects();
    assert_eq!(app.kept(), 4);
    layouts.set(0);
    app.resolve();
    assert_eq!(layouts.get(), 1);

    set_rows.set(Vec::new());
    app.run_effects();
    app.resolve();
    assert_eq!(app.kept(), 0);
    layouts.set(0);
    app.resolve();
    assert_eq!(layouts.get(), 0);
}

#[test]
fn a_long_list_builds_the_rows_near_the_view_and_lays_out_again_within_a_frame() {
    let (built, set_built) = horizon_ui::signal((0, 0));
    let mut list = None;
    let app = App::new(400, 300, "Test", CSS, || {
        let scroller = el("div").class("list");
        windowed(
            scroller,
            || (0..2000u32).collect::<Vec<_>>(),
            |row| el("div").class("row").text(format!("row {}", row.get())),
            false,
            Some(horizon_ui::Callback::new(move |range| set_built.set(range))),
        );
        list = Some(scroller);
        scroller
    });
    let list = list.unwrap();
    // One call lays out as many times as the range needs to settle: the
    // rows in view and the 600 px kept built past each edge.
    app.resolve();
    let (start, end) = built.get_untracked();
    assert_eq!(start, 0);
    assert!((22..=24).contains(&end), "{end}");
    let rows = |app: &App| {
        let document = app.document();
        let document = document.borrow();
        // The rows, between the blank above and the blank below (and a
        // marker the list keeps its place by).
        document.get_node(list.0).unwrap().children.len() - 3
    };
    assert_eq!(rows(&app), end);

    // Scrolled far down: the rows built are the ones there, as few.
    list.scroll_to(0., 40_000.);
    app.run_effects();
    app.resolve();
    let (start, end) = built.get_untracked();
    assert!((984..=986).contains(&start), "{start}");
    assert!((1022..=1024).contains(&end), "{end}");
    assert_eq!(rows(&app), end - start);
}

#[test]
fn a_signal_made_after_a_page_has_gone_is_not_that_pages_to_take_along() {
    // A page that has gone, with something of it still holding its owner
    // (work kept for after a layout, as a list keeps its rows' owner).
    let earlier = App::new(400, 300, "Test", "", || {
        let held = Owner::current();
        each_layout(move |_| {
            let _ = &held;
        });
        el("div")
    });
    earlier.resolve();
    drop(earlier);
    // A signal made now, for the next page to follow.
    let (given, set_given) = signal(0);
    let runs = Rc::new(Cell::new(0));
    let counted = runs.clone();
    let app = App::new(400, 300, "Test", "", move || {
        effect(move |_| {
            given.get();
            counted.set(counted.get() + 1);
        });
        el("div")
    });
    app.run_effects();
    assert_eq!(given.try_get_untracked(), Some(0));
    let before = runs.get();
    set_given.set(1);
    app.run_effects();
    assert_eq!(runs.get(), before + 1);
}

/// Blitz paints from the lists a layout builds (`paint_children`). Work
/// after a layout that removes an element, without asking for another
/// layout, leaves the frame laid out again before it is painted: no list
/// names a node that is gone (board #115, where painting one panicked).
#[test]
fn an_element_removed_after_a_layout_is_in_no_list_painted_from() {
    let removed = std::rc::Rc::new(std::cell::Cell::new(false));
    let once = removed.clone();
    let app = App::new(200, 200, "Test", "div { height: 20px; }", move || {
        let child = el("div");
        each_layout(move |_| {
            if !once.replace(true) {
                child.remove();
            }
        });
        el("div").child(child)
    });
    app.resolve();
    assert!(removed.get());
    let document = app.document();
    let document = document.borrow();
    let mut pending = vec![document.root_node().id];
    while let Some(id) = pending.pop() {
        let node = document.get_node(id).expect("a node in the tree");
        for painted in node.paint_children.borrow().iter().flatten() {
            assert!(
                document.get_node(*painted).is_some(),
                "{id:?} paints {painted:?}, which is gone"
            );
        }
        pending.extend(node.children.iter().copied());
    }
}

/// An item of a list, told apart by its id.
#[derive(Clone, PartialEq)]
struct Task {
    id: u32,
    title: String,
}

impl horizon_ui::Keyed for Task {
    type Key = u32;

    fn key(&self) -> u32 {
        self.id
    }
}

#[test]
fn a_row_whose_item_changes_keeps_its_element_and_follows_it() {
    let task = |id, title: &str| Task {
        id,
        title: title.to_string(),
    };
    let (tasks, set_tasks) = signal(vec![task(1, "one"), task(2, "two")]);
    let (built, reads) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (counted, read) = (built.clone(), reads.clone());
    let mut list = None;
    let app = App::new(400, 300, "Test", CSS, || {
        let rows = el("div").children(tasks.map_keyed(move |task| {
            counted.set(counted.get() + 1);
            let read = read.clone();
            el("div").class("row").text(move || {
                read.set(read.get() + 1);
                task.with(|task| task.title.clone())
            })
        }));
        list = Some(rows);
        rows
    });
    app.resolve();
    let list = list.unwrap();
    let texts = |app: &App| {
        let document = app.document();
        let document = document.borrow();
        let node = document.get_node(list.0).unwrap();
        (node.children.iter())
            .filter_map(|child| {
                let child = document.get_node(*child)?;
                child
                    .element_data()
                    .map(|_| (child.id, child.text_content()))
            })
            .collect::<Vec<_>>()
    };
    let before = texts(&app);
    assert_eq!((built.get(), reads.get()), (2, 2));

    // The second task's title changes, and the first stays as it was.
    set_tasks.set(vec![task(1, "one"), task(2, "deux")]);
    app.run_effects();
    let after = texts(&app);
    assert_eq!(built.get(), 2, "no row is built again");
    assert_eq!(reads.get(), 3, "only the changed row reads again");
    assert_eq!(after[0], before[0]);
    assert_eq!((after[1].0, after[1].1.as_str()), (before[1].0, "deux"));
}

#[test]
fn what_map_keyed_makes_is_made_once_for_a_key_and_let_go_of_with_it() {
    let (keys, set_keys) = signal(vec![1u32, 2]);
    let made = Rc::new(Cell::new(0));
    let let_go = Rc::new(Cell::new(0));
    let (making, going) = (made.clone(), let_go.clone());
    let mut values = None;
    let _app = App::new(400, 300, "Test", CSS, || {
        // Not elements: a value for each key, with what it holds.
        let mapped = keys.map_keyed(move |key| {
            making.set(making.get() + 1);
            let going = going.clone();
            horizon_ui::on_cleanup(move || going.set(going.get() + 1));
            key.get_untracked() * 10
        });
        values = Some(mapped);
        el("div")
    });
    let values = values.unwrap();
    assert_eq!(values.get(), vec![10, 20]);
    assert_eq!(values.get(), vec![10, 20]);
    assert_eq!(made.get(), 2);
    set_keys.set(vec![2, 3]);
    assert_eq!(values.get(), vec![20, 30]);
    assert_eq!((made.get(), let_go.get()), (3, 1));
}

#[test]
fn children_that_are_not_mapped_are_made_anew_and_the_ones_gone_are_let_go_of() {
    let (count, set_count) = signal(2usize);
    let app = App::new(400, 300, "Test", CSS, move || {
        el("div").children(horizon_ui::Accessor::from(move || {
            (0..count.get())
                .map(|index| el("div").class("row").text(format!("row {index}")))
                .collect::<Vec<_>>()
        }))
    });
    let rows = || horizon_ui::testing::text(&app).matches("row ").count();
    assert_eq!(rows(), 2);
    set_count.set(3);
    app.run_effects();
    app.resolve();
    assert_eq!(rows(), 3);
    set_count.set(1);
    app.run_effects();
    app.resolve();
    assert_eq!(rows(), 1);
}

/// What the effects' work spawns takes its first turn in the frame that
/// spawned it: spawning wakes nothing, and nothing may wake the page
/// again for a while.
#[test]
fn what_an_effects_work_spawns_runs_in_the_same_frame() {
    let ran = Rc::new(Cell::new(false));
    let told = ran.clone();
    // (Spawned once the page is made, at a frame of the test's own.)
    let go = Rc::new(Cell::new(false));
    let going = go.clone();
    let app = App::new(400, 300, "Test", "", move || {
        horizon_ui::each_effects(move || {
            if going.replace(false) {
                let told = told.clone();
                horizon_ui::spawn(async move { told.set(true) });
            }
        });
        el("div")
    });
    app.run_effects();
    go.set(true);
    app.run_effects();
    assert!(ran.get(), "it waited for another frame");
}
