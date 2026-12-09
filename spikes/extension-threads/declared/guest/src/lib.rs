//! An extension that runs off the UI thread, written with `sdk` as an
//! extension would be: a page with a menu that opens from a button and
//! shuts on esc, a field that what is typed on the page goes into, and a
//! key that computes for a while.

mod sdk;

use sdk::{El, Filter, Key, Place, el, signal};

wit_bindgen::generate!({
    path: "../wit",
    world: "declared",
});

/// A button, as `horizon-components` has it: a press does not move the
/// keys to it, and enter presses it.
struct Button;

impl Button {
    fn new(label: &str, on_press: impl Fn() + Clone + 'static) -> El {
        let by_key = on_press.clone();
        el("button")
            .text(label)
            .filters(vec![
                Filter::pointerdown().prevent(),
                Filter::click().prevent(),
            ])
            .on("click", move |_| on_press())
            .keys(vec![Key::new("enter", "press", by_key)])
    }
}

fn view() -> El {
    let (open, set_open) = signal(false);
    let (crunched, set_crunched) = signal(0u64);
    let (typed, set_typed) = signal(0u32);

    let field = el("input").attr("name", "field");
    let trigger = Button::new("menu", move || set_open.set(!open.get())).attr("name", "trigger");
    let page = el("div").attr("name", "page").attr("h", "300");
    let list = (el("ul").attr("name", "list").attr("h", "100"))
        .attr("hidden", move || (!open.get()).to_string())
        .child(el("li").text("first"))
        .child(el("li").text("second"))
        .place(Place::below(trigger).flip_within(page));

    (page.child(el("p").attr("h", "250").text(move || format!("crunched {}", crunched.get()))))
        .child(trigger)
        .child(list)
        .child(field)
        .keys(vec![
            Key::new("c", "crunch", move || set_crunched.set(crunch())),
            Key::when("esc", "shut", move || open.get(), move || set_open.set(false)),
        ])
        // A character typed on the page itself goes into the field.
        .filters(vec![Filter::keydown().character().at_self().focus(field)])
        .on("keydown", move |_| set_typed.set(typed.get() + 1))
        .attr("data-typed", move || typed.get().to_string())
}

/// Computes for a while without stopping to wait.
fn crunch() -> u64 {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..1_000_000_000u64 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    std::hint::black_box(x) | 1
}

struct Declared;

impl Guest for Declared {
    async fn run() {
        sdk::run(view).await
    }
}

export!(Declared);
