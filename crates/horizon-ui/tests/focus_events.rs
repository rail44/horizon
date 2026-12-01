//! Whether a focus given from code is heard as the focus events.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_ui::{App, El, el};

#[test]
fn a_focus_given_from_code_is_heard() {
    let heard = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut fields = None;
    let noted = heard.clone();
    let app = App::new(400, 300, "Test", "", || {
        let heard = noted;
        {
            let note = |name: &'static str, heard: Rc<RefCell<Vec<String>>>| {
                move |event: &horizon_ui::blitz_traits::events::DomEvent| {
                    heard.borrow_mut().push(format!("{name} {}", event.name()));
                }
            };
            let first = el("input").attr("type", "text");
            let second = el("input").attr("type", "text");
            fields = Some((first, second));
            el("div")
                .on("focusin", note("root", heard.clone()))
                .on("focusout", note("root", heard.clone()))
                .child(first)
                .child(second)
        }
    });
    let (first, second): (El, El) = fields.unwrap();
    app.resolve();
    first.focus();
    app.resolve();
    second.focus();
    app.resolve();
    assert_eq!(
        *heard.borrow(),
        vec!["root focusin", "root focusout", "root focusin"]
    );
}
