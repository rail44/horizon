//! An image pasted from the clipboard: handed to the field the paste was
//! made in, and to no other, while the focus is still there; without its
//! bytes where it is larger than [`horizon_ui::image_paste::LIMIT`].

use std::cell::RefCell;
use std::rc::Rc;

use horizon_ui::image_paste::{self, LIMIT};
use horizon_ui::{App, El, PastedImage, el, signal};

/// A PNG: eight bytes, not one of them to be lost on the way.
const PNG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// What a page's image taker was handed, in its order.
type Heard = Rc<RefCell<Vec<PastedImage>>>;

/// A page of a field and another element, both of which take focus: the
/// field taking an image pasted, and, where `around`, the element around
/// it taking it instead.
struct Page {
    app: App,
    field: El,
    other: El,
    heard: Heard,
}

fn open(around: bool) -> Page {
    let heard: Heard = Rc::default();
    let taken = heard.clone();
    let mut made = None;
    let app = App::new(400, 300, "Test", "", || {
        let taker = move |image: &PastedImage| taken.borrow_mut().push(image.clone());
        let field = el("div").attr("tabindex", "0");
        let holding = match around {
            true => el("div").child(field).on_paste_image(taker),
            false => field.on_paste_image(taker),
        };
        let other = el("div").attr("tabindex", "0");
        made = Some((holding, field, other));
        el("div").child(holding).child(other)
    });
    let (holding, field, other) = made.unwrap();
    app.resolve();
    holding.focus_within();
    app.resolve();
    Page {
        app,
        field,
        other,
        heard,
    }
}

impl Page {
    /// The field an image pasted now would go to, if any.
    fn taking(&self) -> Option<El> {
        image_paste::field().map(El)
    }

    /// Pastes `bytes` at the field that takes an image.
    fn pasted(&self, bytes: Vec<u8>) -> bool {
        let field = self.taking().expect("a field that takes an image");
        image_paste::paste(field.0, "image/png", bytes)
    }
}

#[test]
fn an_image_pasted_is_handed_to_the_field_it_was_pasted_into_with_its_type_and_bytes() {
    let page = open(false);
    assert_eq!(page.taking(), Some(page.field));
    assert!(page.pasted(PNG.to_vec()));
    assert_eq!(
        *page.heard.borrow(),
        [PastedImage {
            mime_type: "image/png".to_string(),
            bytes: Some(PNG.to_vec()),
        }]
    );
    // A second paste is handed over again.
    assert!(page.pasted(PNG.to_vec()));
    assert_eq!(page.heard.borrow().len(), 2);
}

#[test]
fn an_element_around_the_field_takes_the_image_too() {
    let page = open(true);
    assert_eq!(page.taking(), Some(page.field));
    assert!(page.pasted(PNG.to_vec()));
    assert_eq!(page.heard.borrow().len(), 1);
}

#[test]
fn an_image_pasted_is_not_handed_over_once_the_focus_has_moved() {
    let page = open(false);
    let field = page.taking().unwrap();
    // (The paste was asked for at `field`; the focus went elsewhere before
    // the clipboard answered.)
    page.other.focus();
    page.app.resolve();
    assert!(!image_paste::paste(field.0, "image/png", PNG.to_vec()));
    assert!(page.heard.borrow().is_empty());
    // (And an element that does not take an image takes no paste of one.)
    assert_eq!(page.taking(), None);
}

#[test]
fn an_image_pasted_is_not_handed_over_once_the_field_is_gone() {
    let page = open(false);
    let field = page.taking().unwrap();
    field.remove();
    page.app.run_effects();
    page.app.resolve();
    assert!(!image_paste::paste(field.0, "image/png", PNG.to_vec()));
    assert!(page.heard.borrow().is_empty());
}

#[test]
fn an_image_larger_than_the_limit_is_handed_over_without_its_bytes() {
    let page = open(false);
    assert!(page.pasted(vec![0; LIMIT + 1]));
    assert!(page.pasted(vec![0; LIMIT]));
    let held: Vec<_> = (page.heard.borrow().iter())
        .map(|image| image.bytes.as_ref().map(Vec::len))
        .collect();
    assert_eq!(held, [None, Some(LIMIT)]);
}

#[test]
fn what_takes_an_image_at_an_element_goes_with_the_element() {
    let (rows, set_rows) = signal(vec![1u32, 2]);
    let app = App::new(400, 300, "Test", "", move || {
        el("div").children(
            rows.map_keyed(move |_| el("div").attr("tabindex", "0").on_paste_image(|_| {})),
        )
    });
    app.resolve();
    assert_eq!(app.kept(), 2);
    set_rows.set(vec![2]);
    app.run_effects();
    assert_eq!(app.kept(), 1);
    set_rows.set(Vec::new());
    app.run_effects();
    assert_eq!(app.kept(), 0);
}
