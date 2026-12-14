//! The layer, without a window: a signal's write reaches the document, an
//! input event reaches a handler, and a keyed list keeps the nodes of the
//! items that stay.

use horizon_ui::blitz_dom::NodeId;
use horizon_ui::testing::click_at;
use horizon_ui::{Accessor, signal};
use horizon_ui::{App, El, el};

const CSS: &str = "
    body { margin: 0; font-size: 16px; }
    .column { display: flex; flex-direction: column; gap: 4px; padding: 8px; }
    .button { padding: 4px 8px; background: #356df3; color: white; }
    .row { display: flex; gap: 8px; }
";

/// The text of every text node, in document order. The head's title is
/// the window's name, not words on the page.
fn text(app: &App) -> String {
    let document = app.document();
    let document = document.borrow();
    (document.root_element().children.iter())
        .filter_map(|child| document.get_node(*child))
        .filter(|node| {
            !node
                .element_data()
                .is_some_and(|element| &*element.name.local == "head")
        })
        .map(|node| node.text_content())
        .collect()
}

fn children(app: &App, parent: El) -> Vec<NodeId> {
    let document = app.document();
    let document = document.borrow();
    document.get_node(parent.0).unwrap().children.to_vec()
}

#[test]
fn a_click_writes_a_signal_and_one_text_node_follows() {
    let (count, set_count) = signal(0);
    let app = App::new(800, 600, "Test", CSS, || {
        el("div").class("column").child(
            el("div")
                .class("button")
                .on("click", move |_| set_count.update(|count| *count += 1))
                .text(move || format!("{} clicks", count.get())),
        )
    });
    app.resolve();
    assert_eq!(text(&app), "0 clicks");

    // A real pointer press and release over the button, through the
    // document's own hit testing and dispatch.
    click_at(&app, 20., 20.);
    app.resolve();
    assert_eq!(text(&app), "1 clicks");

    // Outside it, nothing.
    click_at(&app, 20., 400.);
    assert_eq!(text(&app), "1 clicks");
}

#[test]
fn a_click_is_heard_by_what_both_the_press_and_the_release_were_in() {
    use horizon_ui::testing::{Pointer, pointer};
    let ((column, set_column), (first, set_first), (second, set_second)) =
        (signal(0u32), signal(0u32), signal(0u32));
    let mut buttons = None;
    let app = App::new(800, 600, "Test", CSS, || {
        let (one, two) = (
            el("div")
                .class("button")
                .text("one")
                .on("click", move |_| set_first.update(|count| *count += 1)),
            el("div")
                .class("button")
                .text("two")
                .on("click", move |_| set_second.update(|count| *count += 1)),
        );
        buttons = Some((one, two));
        el("div")
            .class("column")
            .on("click", move |_| set_column.update(|count| *count += 1))
            .child(one)
            .child(two)
    });
    app.resolve();
    let middle = |button: El| {
        let document = app.document();
        let bounds = document
            .borrow()
            .get_client_bounding_rect(button.0)
            .unwrap();
        (
            (bounds.x + bounds.width / 2.) as f32,
            (bounds.y + bounds.height / 2.) as f32,
        )
    };
    let (one, two) = buttons.unwrap();
    let (one, two) = (middle(one), middle(two));

    // Pressed on one and released on the other: neither button's click,
    // the column's around both. (No move between: a drag over the text
    // would be a selection, which blitz-dom has no click follow.)
    pointer(&app, one.0, one.1, Pointer::Move);
    pointer(&app, one.0, one.1, Pointer::Down);
    pointer(&app, two.0, two.1, Pointer::Up);
    assert_eq!((column.get(), first.get(), second.get()), (1, 0, 0));

    // Pressed and released on one: its click, and the column's.
    click_at(&app, two.0, two.1);
    assert_eq!((column.get(), first.get(), second.get()), (2, 0, 1));
}

#[test]
fn a_keyed_list_keeps_the_nodes_of_the_items_that_stay() {
    let (items, set_items) = signal(vec![1u32, 2, 3]);
    let mut list = None;
    let app = App::new(800, 600, "Test", CSS, || {
        let column = el("div")
            .class("column")
            .child(el("div").text("before"))
            .children(
                items.map_keyed(|item| el("div").class("row").text(format!("item {}", item.get()))),
            )
            .child(el("div").text("after"));
        list = Some(column);
        column
    });
    let list = list.unwrap();
    app.resolve();
    assert_eq!(text(&app), "beforeitem 1item 2item 3after");
    // The list's own nodes: between what is before it and its marker.
    let rows = |app: &App| children(app, list)[1..4].to_vec();
    let before = rows(&app);

    // One taken out of the middle, one added at the end.
    set_items.set(vec![1, 3, 4]);
    app.run_effects();
    app.resolve();
    assert_eq!(text(&app), "beforeitem 1item 3item 4after");
    let after = rows(&app);
    assert_eq!(after[..2], [before[0], before[2]]);
    assert!(!before.contains(&after[2]));

    // Put in another order: the same nodes, moved.
    set_items.set(vec![4, 1, 3]);
    app.run_effects();
    app.resolve();
    assert_eq!(text(&app), "beforeitem 4item 1item 3after");
    assert_eq!(rows(&app), [after[2], after[0], after[1]]);
}

/// A shell that only remembers where it was told the edited text is.
#[derive(Default)]
struct Areas(std::sync::Mutex<Vec<(f32, f32, f32, f32)>>);

impl horizon_ui::blitz_traits::shell::ShellProvider for Areas {
    fn set_ime_cursor_area(&self, x: f32, y: f32, width: f32, height: f32) {
        self.0.lock().unwrap().push((x, y, width, height));
    }
}

/// A shell that only remembers, of each time it was told to turn the input
/// method on or where the text is, the kind of text it could read then.
#[derive(Default)]
struct Purposes(std::sync::Mutex<Vec<horizon_ui::InputPurpose>>);

impl horizon_ui::blitz_traits::shell::ShellProvider for Purposes {
    fn set_ime_enabled(&self, is_enabled: bool) {
        if is_enabled {
            self.0.lock().unwrap().push(horizon_ui::input_purpose());
        }
    }
    fn set_ime_cursor_area(&self, _: f32, _: f32, _: f32, _: f32) {
        self.0.lock().unwrap().push(horizon_ui::input_purpose());
    }
}

#[test]
fn the_shell_reads_the_kind_of_text_of_what_has_the_focus() {
    use horizon_ui::InputPurpose;

    const TAKES_TEXT: &str = "
        body { margin: 0; font-size: 16px; }
        .column { display: flex; flex-direction: column; gap: 4px; padding: 8px; }
        .screen { height: 80px; }
    ";
    let screen = std::rc::Rc::new(std::cell::Cell::new(None));
    let built = screen.clone();
    let app = App::new(800, 600, "Test", TAKES_TEXT, move || {
        let element = el("div")
            .class("screen")
            .attr("tabindex", "0")
            .takes_text(InputPurpose::Terminal, || Some((0., 0., 8., 16.)));
        built.set(Some(element));
        el("div")
            .class("column")
            .child(el("input").attr("type", "text"))
            .child(element)
    });
    let purposes = std::sync::Arc::new(Purposes::default());
    (app.document().borrow_mut()).set_shell_provider(purposes.clone());
    app.resolve();
    let told = |purposes: &Purposes| std::mem::take(&mut *purposes.0.lock().unwrap());

    // The element that takes a terminal's text: the input method is
    // turned on for it, and told where its text is, as a terminal's.
    screen.get().expect("the screen").focus();
    app.resolve();
    let terminal = told(&purposes);
    assert!(terminal.len() >= 2, "{terminal:?}");
    assert!(
        terminal
            .iter()
            .all(|purpose| *purpose == InputPurpose::Terminal),
        "{terminal:?}"
    );

    // A text field of the document's own: text to read, from the last
    // word the shell is told on.
    click_at(&app, 40., 20.);
    app.resolve();
    let field = told(&purposes);
    assert_eq!(field.last(), Some(&InputPurpose::Normal), "{field:?}");
    app.resolve();
    let field = told(&purposes);
    assert!(!field.is_empty(), "{field:?}");
    assert!(
        field.iter().all(|purpose| *purpose == InputPurpose::Normal),
        "{field:?}"
    );
}

#[test]
fn the_input_methods_area_follows_what_is_typed() {
    use horizon_ui::blitz_traits::events::{BlitzImeEvent, UiEventData};

    let app = App::new(800, 600, "Test", CSS, || {
        el("div")
            .class("column")
            .child(el("input").attr("type", "text"))
    });
    let areas = std::sync::Arc::new(Areas::default());
    (app.document().borrow_mut()).set_shell_provider(areas.clone());
    app.resolve();

    // Focus the input, then commit text twice, as an input method does.
    click_at(&app, 40., 20.);
    app.resolve();
    let last = |areas: &Areas| *areas.0.lock().unwrap().last().expect("an area");
    let focused = last(&areas);
    app.dispatch(UiEventData::Ime(BlitzImeEvent::Commit("日本語".to_owned())));
    app.resolve();
    let once = last(&areas);
    app.dispatch(UiEventData::Ime(BlitzImeEvent::Commit("入力".to_owned())));
    app.resolve();
    let twice = last(&areas);

    // The caret moved right each time, on the same line.
    assert!(once.0 > focused.0, "{focused:?} then {once:?}");
    assert!(twice.0 > once.0, "{once:?} then {twice:?}");
    assert_eq!(once.1, twice.1);

    // And it is inside the input's own box on the page.
    let document = app.document();
    let document = document.borrow();
    let input = document
        .find_element_by_tag_name(&horizon_ui::blitz_dom::LocalName::from("input"))
        .expect("the input");
    let bounds = document.get_client_bounding_rect(input.id).expect("a box");
    let (x, y, _, height) = twice;
    // The line of text is a little taller than the box this style sheet
    // gives the input, so the area may end just below it.
    let top_left_inside = (bounds.x..bounds.x + bounds.width).contains(&(x as f64))
        && (bounds.y..bounds.y + bounds.height).contains(&(y as f64));
    let ends_near = (y + height) as f64 <= bounds.y + bounds.height + 4.;
    assert!(
        top_left_inside && ends_near,
        "{twice:?} in {:?}",
        (bounds.x, bounds.y, bounds.width, bounds.height)
    );
}

#[test]
fn a_click_places_the_caret_on_a_wrapped_line_at_fractional_scales() {
    use horizon_ui::blitz_traits::events::{BlitzImeEvent, UiEventData};
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};

    let css = "body { margin: 0 } textarea { padding: 0; border: 0; width: 120px;
        height: 140px; font: 16px/20px monospace; }";
    for scale in [1.25, 1.5] {
        let app = App::new(400, 300, "Test", css, || el("textarea"));
        app.document().borrow_mut().set_viewport(Viewport::new(
            400,
            300,
            scale,
            ColorScheme::Light,
        ));
        app.resolve();
        click_at(&app, 4., 4.);
        app.dispatch(UiEventData::Ime(BlitzImeEvent::Commit(
            "one two three four five six seven eight nine ten eleven twelve".into(),
        )));
        app.resolve_at(1.);
        click_at(&app, 45., 49.);
        app.resolve_at(1.);
        let doc = app.document_cell().borrow();
        let node = doc.get_node(doc.get_focussed_node_id().unwrap()).unwrap();
        let input = node.element_data().unwrap().text_input_data().unwrap();
        let caret = input.editor.cursor_geometry(1.).unwrap();
        let scale = f64::from(scale);
        assert!(
            (caret.x0 / scale - 45.).abs() < 6.
                && (caret.y0 / scale..=caret.y1 / scale).contains(&49.),
            "scale {scale}: caret {caret:?}"
        );
    }
}

#[test]
fn boxes_and_thin_borders_land_on_the_display_pixels_at_a_fractional_scale() {
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};

    const BORDERED: &str = "
        body { margin: 0; font-size: 15px; }
        .column { display: flex; flex-direction: column; gap: 4px; padding: 16px; }
        .row { padding: 4px 8px; border: 1px solid #d0d0d0; }
    ";
    // As a desktop set to 125 %, 150 % and 175 % reports.
    for scale in [1.25f32, 1.5, 1.75] {
        let mut rows = Vec::new();
        let app = App::new(1800, 1350, "Test", BORDERED, || {
            let mut column = el("div").class("column");
            for row in 0..12 {
                let element = el("div").class("row").text(format!("row {row}"));
                rows.push(element);
                column = column.child(element);
            }
            column
        });
        // Laid out once at the scale it is made at, and then at the
        // display's.
        app.resolve();
        (app.document().borrow_mut()).set_viewport(Viewport::new(
            1800,
            1350,
            scale,
            ColorScheme::Light,
        ));
        app.resolve();

        let document = app.document();
        let document = document.borrow();
        // A length in display pixels, which is to be a whole number.
        let pixels = |length: f32| length * scale;
        let whole = |pixels: f32| (pixels - pixels.round()).abs() < 1e-3;
        for (index, row) in rows.iter().enumerate() {
            let node = document.get_node(row.0).unwrap();
            let layout = node.final_layout();
            let border = layout.border;
            let sides = [border.top, border.right, border.bottom, border.left].map(pixels);
            assert!(
                sides.iter().all(|side| (side - 1.).abs() < 1e-3),
                "row {index} at {scale}: its sides are not one display pixel each: {sides:?}"
            );
            let corner = node.absolute_position(0., 0.);
            let edges = [
                pixels(corner.x),
                pixels(corner.y),
                pixels(corner.x + layout.size.width),
                pixels(corner.y + layout.size.height),
            ];
            assert!(
                edges.iter().all(|edge| whole(*edge)),
                "row {index} at {scale}: its edges are between display pixels: {edges:?}"
            );
        }
    }
}

#[test]
fn a_box_at_its_end_is_scrolled_as_far_as_it_can_be_at_a_fractional_scale() {
    use horizon_ui::blitz_dom::ScrollBehavior;
    use horizon_ui::blitz_traits::shell::{ColorScheme, Viewport};

    const SCROLLING: &str = "
        body { margin: 0; }
        .box { height: 301.3px; overflow-y: scroll; }
        .row { height: 23.3px; }
    ";
    for scale in [1.25f32, 1.5, 1.75] {
        let mut made = None;
        let app = App::new(800, 600, "Test", SCROLLING, || {
            let (rows, set_rows) = signal(40usize);
            let scroller = el("div").class("box").children(
                Accessor::from(move || (0..rows.get()).collect::<Vec<_>>())
                    .map_keyed(|_| el("div").class("row")),
            );
            made = Some((scroller, set_rows));
            scroller
        });
        let (scroller, set_rows) = made.unwrap();
        (app.document().borrow_mut()).set_viewport(Viewport::new(
            800,
            600,
            scale,
            ColorScheme::Light,
        ));
        app.resolve();
        // How far the box is scrolled, and how far it can be.
        let scrolled = || {
            let document = app.document();
            let document = document.borrow();
            let node = document.get_node(scroller.0).unwrap();
            (
                node.scroll_offset().y,
                node.final_layout().scroll_height() as f64,
            )
        };
        (app.document().borrow_mut()).scroll_to(scroller.0, 0., 1e6, ScrollBehavior::Instant);
        app.resolve();
        let (at, end) = scrolled();
        assert!(
            end > 0. && at == end,
            "at {scale}, scrolled to the end: {at} of {end}"
        );
        // Shorter content holds the box back to its nearer end.
        for shorter in [39, 37, 30] {
            set_rows.set(shorter);
            app.run_effects();
            app.resolve();
            let (at, end) = scrolled();
            assert!(at == end, "at {scale}, {shorter} rows: {at} of {end}");
        }
    }
}

#[test]
#[ignore = "hit testing through a clip waits for DioxusLabs/blitz#1324"]
fn rows_scrolled_out_of_a_list_do_not_take_the_clicks_above_it() {
    use horizon_ui::blitz_dom::ScrollBehavior;

    const SCROLLING: &str = "
        body { margin: 0; }
        .bar { height: 40px; }
        .list { height: 100px; overflow-y: scroll; }
        .row { height: 20px; }
    ";
    let ((bar, set_bar), (row, set_row)) = (signal(0u32), signal(0u32));
    let mut list = None;
    let app = App::new(400, 300, "Test", SCROLLING, || {
        let rows =
            el("div")
                .class("list")
                .children(Accessor::value((0..100u32).collect()).map_keyed(move |_| {
                    el("div")
                        .class("row")
                        .on("click", move |_| set_row.update(|count| *count += 1))
                }));
        list = Some(rows);
        el("div")
            .child(
                el("div")
                    .class("bar")
                    .on("click", move |_| set_bar.update(|count| *count += 1)),
            )
            .child(rows)
    });
    app.resolve();
    (app.document().borrow_mut()).scroll_to(list.unwrap().0, 0., 1000., ScrollBehavior::Instant);
    app.resolve();

    // Over the bar: the rows scrolled up behind it are clipped away.
    click_at(&app, 100., 20.);
    assert_eq!((bar.get(), row.get()), (1, 0));
    // Inside the list: a row.
    click_at(&app, 100., 90.);
    assert_eq!((bar.get(), row.get()), (1, 1));
}

#[test]
fn an_element_taken_out_of_the_page_has_no_box_once_the_box_around_it_is_gone() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    let mut parts = None;
    let app = App::new(400, 300, "Test", CSS, || {
        let kept = el("div").class("button").text("kept");
        let around = el("div").class("row").child(kept);
        // What a view of a pane in a tab not shown goes on asking.
        horizon_ui::each_layout(move |page| log.borrow_mut().push(page.bounds(kept)));
        parts = Some((kept, around));
        el("div").class("column").child(around)
    });
    let (kept, around) = parts.unwrap();
    app.resolve();
    assert!(asked.borrow().last().unwrap().is_some());

    // As a tab switched away from does: the pane is kept, the boxes of
    // its split are freed.
    kept.detach();
    around.remove();
    app.run_effects();
    app.resolve();
    assert_eq!(*asked.borrow().last().unwrap(), None);
}

#[test]
fn an_element_taken_out_and_put_back_is_scrolled_where_it_was() {
    use horizon_ui::blitz_dom::ScrollBehavior;

    const SCROLLING: &str = "
        .box { height: 200px; overflow-y: scroll; }
        .row { height: 40px; }
    ";
    let mut parts = None;
    let app = App::new(400, 300, "Test", SCROLLING, || {
        let scroller = el("div")
            .class("box")
            .children((0..20).map(|_| el("div").class("row")));
        // As a pane is: the scrolling box is inside what is taken out.
        let kept = el("div").child(scroller);
        let root = el("div").child(kept);
        parts = Some((root, kept, scroller));
        root
    });
    let (root, kept, scroller) = parts.unwrap();
    app.resolve();
    (app.document().borrow_mut()).scroll_to(scroller.0, 0., 300., ScrollBehavior::Instant);
    app.resolve();
    let scrolled = || {
        let document = app.document();
        let document = document.borrow();
        document.get_node(scroller.0).unwrap().scroll_offset().y
    };
    assert_eq!(scrolled(), 300.);

    // As a tab switched away from and back to does with its pane.
    kept.detach();
    app.run_effects();
    app.resolve();
    root.child(kept);
    app.run_effects();
    app.resolve();
    assert_eq!(scrolled(), 300.);
}

#[test]
fn an_element_taken_out_of_the_page_is_not_scrolled_to_once_the_box_around_it_is_gone() {
    const SCROLLING: &str = "
        .list { height: 100px; overflow-y: scroll; }
        .row { height: 20px; }
    ";
    let mut parts = None;
    let app = App::new(400, 300, "Test", SCROLLING, || {
        let kept = el("div").class("row");
        let list = el("div").class("list").child(kept);
        let around = el("div").class("column").child(list);
        parts = Some((kept, list, around));
        el("div").class("column").child(around)
    });
    let (kept, list, around) = parts.unwrap();
    app.resolve();

    // As a tab switched away from does: the pane is kept, the boxes of
    // its split are freed. A view in it goes on asking for a row in view.
    list.detach();
    around.remove();
    kept.scroll_into_view();
    app.run_effects();
    app.resolve();
}

#[test]
fn what_is_added_to_an_element_while_it_is_out_of_the_page_is_laid_out_when_it_is_back() {
    let (shown, set_shown) = signal(false);
    let mut parts = None;
    let app = App::new(400, 300, "Test", CSS, || {
        let kept = el("div")
            .class("row")
            .child(el("div").class("button").text("first"));
        let kept = kept.when(
            move || shown.get(),
            || el("div").class("button").text("added"),
        );
        let root = el("div").class("column").child(kept);
        parts = Some((root, kept));
        root
    });
    let (root, kept) = parts.unwrap();
    app.resolve();

    kept.detach();
    app.run_effects();
    app.resolve();
    set_shown.set(true);
    app.run_effects();
    app.resolve();
    // Back inside a box that is new.
    root.child(el("div").class("row").child(kept));
    app.run_effects();
    app.resolve();

    assert_eq!(text(&app), "firstadded");
    let document = app.document();
    let document = document.borrow();
    let added = (children(&app, kept).into_iter().rev())
        .find(|id| document.get_node(*id).unwrap().element_data().is_some())
        .unwrap();
    let size = document.get_node(added).unwrap().final_layout().size;
    assert!(size.width > 0. && size.height > 0., "{size:?}");
}

#[test]
fn only_the_rows_a_mark_leaves_and_reaches_are_told_of_it() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use horizon_ui::OneOf;

    let (chosen, set_chosen) = signal(0usize);
    // How many times each row worked its class out.
    let runs = Rc::new(RefCell::new(vec![0usize; 5]));
    let counted = runs.clone();
    let mut rows = Vec::new();
    let app = App::new(400, 300, "Test", CSS, || {
        let one = OneOf::new(move || chosen.get());
        let column = el("div").class("column");
        for index in 0..5 {
            let (one, counted) = (one.clone(), counted.clone());
            let row = el("div").class(move || {
                counted.borrow_mut()[index] += 1;
                match one.is(&index) {
                    true => "row chosen".to_string(),
                    false => "row".to_string(),
                }
            });
            rows.push(row);
            column.child(row);
        }
        column
    });
    app.resolve();
    let class = |row: El| {
        let document = app.document();
        let document = document.borrow();
        let node = document.get_node(row.0).unwrap();
        node.attr(horizon_ui::blitz_dom::local_name!("class"))
            .unwrap()
            .to_string()
    };
    assert_eq!(class(rows[0]), "row chosen");
    assert_eq!(class(rows[3]), "row");
    let before = runs.borrow().clone();

    set_chosen.set(3);
    app.run_effects();
    assert_eq!(class(rows[0]), "row");
    assert_eq!(class(rows[3]), "row chosen");
    let ran: Vec<usize> = (runs.borrow().iter().zip(&before))
        .map(|(now, before)| now - before)
        .collect();
    assert_eq!(ran, [1, 0, 0, 1, 0]);
}

#[test]
fn an_element_scrolled_into_view_is_in_its_scrolling_box_and_no_further() {
    const CSS: &str = "
        .list { height: 100px; overflow-y: scroll; }
        .row { height: 20px; }
    ";
    let mut found = None;
    let app = App::new(400, 300, "Test", CSS, || {
        let rows: Vec<El> = (0..50).map(|_| el("div").class("row")).collect();
        found = Some((rows[30], rows[2]));
        el("div").class("list").children(rows)
    });
    let (far, near) = found.unwrap();
    app.resolve();
    let scrolled = |app: &App| {
        let document = app.document();
        let document = document.borrow();
        let list = document.get_node(far.0).unwrap().parent.unwrap();
        document.get_node(list).unwrap().scroll_offset().y
    };
    assert_eq!(scrolled(&app), 0.);

    // The row's bottom at the box's bottom: rows 26 to 30 in view.
    far.scroll_into_view();
    app.resolve();
    assert_eq!(scrolled(&app), 31. * 20. - 100.);

    // A row above: its top at the box's top.
    near.scroll_into_view();
    app.resolve();
    assert_eq!(scrolled(&app), 2. * 20.);

    // One in view already: nothing moves.
    let in_view = near;
    in_view.scroll_into_view();
    app.resolve();
    assert_eq!(scrolled(&app), 2. * 20.);
}

#[test]
fn an_elements_size_follows_its_layout_and_what_reads_it_is_laid_out_in_the_same_frame() {
    let (wide, set_wide) = signal(false);
    let mut found = None;
    let app = App::new(400, 300, "Test", "", || {
        let boxed = el("div").style("height", "10px").style("width", move || {
            if wide.get() { "300px" } else { "100px" }.to_string()
        });
        let size = boxed.size();
        // What follows the width, laid out with it.
        let follower = el("div").style("height", move || {
            format!("{}px", size.get().map_or(0., |(width, _)| width / 10.))
        });
        found = Some((size, follower));
        el("div").child(boxed).child(follower)
    });
    let (size, follower) = found.unwrap();
    let height = |app: &App| {
        let document = app.document();
        let document = document.borrow();
        document
            .get_node(follower.0)
            .unwrap()
            .final_layout()
            .size
            .height
    };
    app.resolve();
    assert_eq!(size.get_untracked(), Some((100., 10.)));
    assert_eq!(height(&app), 10.);
    set_wide.set(true);
    app.run_effects();
    app.resolve();
    assert_eq!(size.get_untracked(), Some((300., 10.)));
    assert_eq!(height(&app), 30.);
}
