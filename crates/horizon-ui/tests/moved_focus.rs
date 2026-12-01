//! The focus in an element taken out of the page and put back
//! (`El::keep_focus`).

use horizon_ui::{App, El, el};

/// A page of two boxes, the first holding a part with two fields in it.
struct Page {
    app: App,
    part: El,
    fields: (El, El),
    boxes: (El, El),
}

fn open() -> Page {
    let mut parts = None;
    let app = App::new(400, 300, "Test", "", || {
        let first = el("input").attr("type", "text");
        let second = el("input").attr("type", "text");
        let part = el("div").child(first).child(second);
        let one = el("div").child(part);
        let other = el("div");
        parts = Some((part, (first, second), (one, other)));
        el("div").child(one).child(other)
    });
    let (part, fields, boxes) = parts.unwrap();
    app.resolve();
    Page {
        app,
        part,
        fields,
        boxes,
    }
}

impl Page {
    fn settle(&self) {
        self.app.run_effects();
        self.app.resolve();
    }

    fn focused(&self) -> Option<El> {
        let document = self.app.document();
        let focused = document.borrow().get_focussed_node_id();
        focused.map(El)
    }
}

#[test]
fn the_focus_in_a_part_moved_to_another_box_is_where_it_was() {
    let page = open();
    page.fields.1.focus();
    page.settle();
    assert_eq!(page.focused(), Some(page.fields.1));

    page.part.keep_focus().detach();
    page.boxes.1.child(page.part);
    page.settle();
    assert_eq!(page.focused(), Some(page.fields.1));
}

#[test]
fn a_focus_asked_for_before_the_move_is_the_one_carried_out() {
    let page = open();
    page.fields.1.focus();
    page.settle();

    page.fields.0.focus();
    page.part.keep_focus().detach();
    page.boxes.1.child(page.part);
    page.settle();
    assert_eq!(page.focused(), Some(page.fields.0));
}

#[test]
fn nothing_in_a_part_taken_out_and_not_put_back_is_focused() {
    let page = open();
    page.fields.1.focus();
    page.settle();

    page.part.keep_focus().detach();
    page.settle();
    let focused = page.focused();
    assert!(
        focused != Some(page.fields.0) && focused != Some(page.fields.1),
        "{focused:?}"
    );
}

#[test]
fn a_part_without_the_focus_moved_leaves_it_where_it_is() {
    let page = open();
    let outside = el("input").attr("type", "text");
    page.boxes.1.child(outside);
    page.settle();
    outside.focus();
    page.settle();

    page.part.keep_focus().detach();
    page.boxes.1.child(page.part);
    page.settle();
    assert_eq!(page.focused(), Some(outside));
}
