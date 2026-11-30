//! A class changed is read by the rules that match on it: on the element,
//! and on what is inside it, whether the element is on the page or has
//! been taken out and put back. A rule that applies gives a box a width,
//! which is what is read.

use horizon_ui::{App, El, el};
use reactive_graph::signal::{WriteSignal, signal};
use reactive_graph::traits::Set;

const SHEET: &str = "
    .box { width: 300px; }
    .box.on { width: 350px; }
    .leaf { width: 100px; height: 10px; }
    .on .leaf { width: 150px; }
    .leaf.lit { width: 120px; }
    .other .leaf { width: 180px; }
";

fn width(app: &App, element: El) -> f32 {
    let document = app.document();
    let document = document.borrow();
    document
        .get_node(element.0)
        .unwrap()
        .final_layout()
        .size
        .width
}

struct Page {
    app: App,
    root: El,
    other: El,
    holder: El,
    leaf: El,
    on: WriteSignal<bool>,
    lit: WriteSignal<bool>,
}

/// A page with `holder` (a `.box`, `.on` with `on`) holding `leaf` (`.lit`
/// with `lit`), and an empty `.other` beside it.
fn page() -> Page {
    let mut made = None;
    let app = App::new(600, 400, "Test", SHEET, || {
        let (on, set_on) = signal(false);
        let (lit, set_lit) = signal(false);
        let leaf = el("div")
            .class("leaf")
            .class_dyn(move || reactive_graph::traits::Get::get(&lit).then_some("lit"));
        let holder = el("div")
            .class("box")
            .class_dyn(move || reactive_graph::traits::Get::get(&on).then_some("on"))
            .child(leaf);
        let other = el("div").class("other");
        let root = el("div").child(holder).child(other);
        made = Some((root, other, holder, leaf, set_on, set_lit));
        root
    });
    app.resolve();
    let (root, other, holder, leaf, on, lit) = made.unwrap();
    Page {
        app,
        root,
        other,
        holder,
        leaf,
        on,
        lit,
    }
}

impl Page {
    fn settle(&self) {
        self.app.run_effects();
        self.app.resolve();
    }
}

#[test]
fn a_class_on_the_page_restyles_the_element_and_what_is_inside() {
    let page = page();
    assert_eq!(width(&page.app, page.holder), 300.);
    assert_eq!(width(&page.app, page.leaf), 100.);
    page.on.set(true);
    page.settle();
    assert_eq!(width(&page.app, page.holder), 350.);
    assert_eq!(width(&page.app, page.leaf), 150.);
    page.lit.set(true);
    page.on.set(false);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 120.);
}

#[test]
fn a_class_given_while_out_is_read_once_put_back() {
    let page = page();
    page.holder.detach();
    page.settle();
    page.on.set(true);
    page.settle();
    page.root.child(page.holder);
    page.settle();
    assert_eq!(width(&page.app, page.holder), 350., "the element's own");
    assert_eq!(width(&page.app, page.leaf), 150., "what is inside");
}

#[test]
fn a_class_given_inside_while_out_is_read_once_put_back() {
    let page = page();
    page.holder.detach();
    page.settle();
    page.lit.set(true);
    page.settle();
    page.root.child(page.holder);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 120.);
}

#[test]
fn what_is_moved_under_another_parent_reads_its_rules() {
    let page = page();
    page.leaf.detach();
    page.settle();
    page.other.child(page.leaf);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 180.);
}

#[test]
fn a_class_given_above_while_out_is_read_once_put_back() {
    let page = page();
    page.leaf.detach();
    page.settle();
    page.on.set(true);
    page.settle();
    page.holder.child(page.leaf);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 150.);
}

#[test]
fn out_and_back_with_a_class_between_in_one_frame() {
    let page = page();
    page.holder.detach();
    page.on.set(true);
    page.app.run_effects();
    page.root.child(page.holder);
    page.settle();
    assert_eq!(width(&page.app, page.holder), 350., "the element's own");
    assert_eq!(width(&page.app, page.leaf), 150., "what is inside");
}

#[test]
fn a_class_above_and_a_move_in_one_frame() {
    let page = page();
    page.leaf.detach();
    page.on.set(true);
    page.app.run_effects();
    page.holder.child(page.leaf);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 150.);
    // And off again, the leaf moved once more.
    page.leaf.detach();
    page.on.set(false);
    page.app.run_effects();
    page.holder.child(page.leaf);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 100.);
}

#[test]
fn a_class_above_while_the_holder_is_out() {
    let page = page();
    page.holder.detach();
    page.settle();
    // The class is on the page's root, not on what was taken out.
    page.root.class("on");
    page.settle();
    page.root.child(page.holder);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 150.);
}

mod nested {
    horizon_ui::css_module! {"
        .frame { width: 500px;
            &.going .mid > .leaf { width: 150px; }
            .mid > .leaf { width: 100px; height: 10px; }
        }
    "}
}

struct Moving {
    app: App,
    frame: El,
    mid: El,
    leaf: El,
    going: WriteSignal<bool>,
}

/// `.frame` (`.going` with `going`) holding `.mid` holding `.leaf`, the
/// rule on the leaf by the frame's class, as the workspace's tag was.
fn moving(sheet_rules: bool) -> Moving {
    let mut made = None;
    let sheet = if sheet_rules {
        ".frame { width: 500px; } .frame.going .mid > .leaf { width: 150px; } \
         .mid > .leaf { width: 100px; height: 10px; }"
    } else {
        ""
    };
    let app = App::new(600, 400, "Test", sheet, || {
        let built = match sheet_rules {
            true => build(["frame", "mid", "leaf"], "going"),
            false => build([nested::FRAME, nested::MID, nested::LEAF], nested::GOING),
        };
        made = Some(built);
        built.0
    });
    app.resolve();
    let (frame, mid, leaf, going) = made.unwrap();
    Moving {
        app,
        frame,
        mid,
        leaf,
        going,
    }
}

fn build<C>(classes: [C; 3], going_class: C) -> (El, El, El, WriteSignal<bool>)
where
    C: horizon_ui::Classes + Copy + Send + Sync + 'static,
{
    let (going, set_going) = signal(false);
    let [frame_class, mid_class, leaf_class] = classes;
    let leaf = el("div").class(leaf_class);
    let mid = el("div").class(mid_class).child(leaf);
    let frame = el("div")
        .class(frame_class)
        .class_dyn(move || reactive_graph::traits::Get::get(&going).then_some(going_class))
        .child(mid);
    (frame, mid, leaf, set_going)
}

fn each_way(check: impl Fn(&Moving)) {
    for sheet_rules in [true, false] {
        check(&moving(sheet_rules));
    }
}

fn settle(app: &App) {
    app.run_effects();
    app.resolve();
}

#[test]
fn an_ancestors_class_on_and_off() {
    each_way(|page| {
        page.going.set(true);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 150.);
        page.going.set(false);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 100.);
    });
}

#[test]
fn an_ancestors_class_off_while_out_put_back_in_the_same_frame() {
    each_way(|page| {
        page.going.set(true);
        settle(&page.app);
        page.mid.detach();
        page.going.set(false);
        page.app.run_effects();
        page.frame.child(page.mid);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 100.);
    });
}

#[test]
fn an_ancestors_class_off_then_out_and_back_in_the_same_frame() {
    each_way(|page| {
        page.going.set(true);
        settle(&page.app);
        page.going.set(false);
        page.app.run_effects();
        page.mid.detach();
        page.frame.child(page.mid);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 100.);
    });
}

#[test]
fn an_ancestors_class_on_with_a_move_then_off() {
    each_way(|page| {
        page.going.set(true);
        page.app.run_effects();
        page.mid.detach();
        page.frame.child(page.mid);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 150.);
        page.going.set(false);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 100.);
    });
}

#[test]
fn what_is_moved_into_something_new_reads_its_rules_once_that_is_on_the_page() {
    let page = page();
    // A wrapper made off the page, the leaf moved into it, and the
    // wrapper put under `.other`.
    let wrapper = el("div");
    page.leaf.detach();
    wrapper.child(page.leaf);
    page.other.child(wrapper);
    page.settle();
    assert_eq!(width(&page.app, page.leaf), 180.);
}

#[test]
fn an_ancestors_class_off_as_what_is_inside_moves_into_something_new() {
    each_way(|page| {
        page.going.set(true);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 150.);
        // As the workspace's panes are arranged: the class goes, and the
        // styled `.mid` is moved into a new wrapper put on the page.
        page.going.set(false);
        page.app.run_effects();
        let wrapper = el("div");
        page.mid.detach();
        wrapper.child(page.mid);
        page.frame.child(wrapper);
        settle(&page.app);
        assert_eq!(width(&page.app, page.leaf), 100.);
    });
}
