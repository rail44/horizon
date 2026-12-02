//! An element's keys, given as a function: what the bar reads of them
//! and what the element hears follow the state the function reads.

use std::cell::Cell;
use std::rc::Rc;

use horizon_ui::keys::{ATTRIBUTE, Key};
use horizon_ui::{App, el, signal};

#[test]
fn keys_given_as_a_function_follow_what_it_reads() {
    let heard = Rc::new(Cell::new(""));
    let (mut set, mut root) = (None, None);
    let told = heard.clone();
    let app = App::new(400, 300, "Test", "", || {
        let (answering, set_answering) = signal(false);
        set = Some(set_answering);
        let told = told.clone();
        let element = el("div").attr("tabindex", "0").keys(move || {
            let told = told.clone();
            let answering = answering.get();
            vec![Key::new(
                "enter",
                if answering { "approve" } else { "send" },
                move || told.set(if answering { "approve" } else { "send" }),
            )]
        });
        root = Some(element);
        element.focus()
    });
    let (set, root) = (set.unwrap(), root.unwrap());
    app.resolve();
    let said = || {
        let document = app.document();
        let document = document.borrow();
        let node = document.get_node(root.0).unwrap();
        (node.element_data())
            .and_then(|element| element.attr(blitz_dom::LocalName::from(ATTRIBUTE)))
            .map(str::to_string)
            .unwrap_or_default()
    };
    assert!(said().contains("send"), "{}", said());
    horizon_ui::testing::key(
        &app,
        keyboard_types::Key::Named(keyboard_types::NamedKey::Enter),
    );
    assert_eq!(heard.get(), "send");

    set.set(true);
    app.run_effects();
    app.resolve();
    assert!(said().contains("approve"), "{}", said());
    horizon_ui::testing::key(
        &app,
        keyboard_types::Key::Named(keyboard_types::NamedKey::Enter),
    );
    assert_eq!(heard.get(), "approve");
}
