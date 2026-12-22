//! A surface on a page, with no window: what it shows of its data, what a
//! person puts in it, and what a press gives.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use horizon_a2ui::pointer;
use horizon_a2ui::tools::{self, Called};
use horizon_a2ui::view::{Does, Making, Press, Surface, Written};
use horizon_theme_css::{Theme, themed};
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::testing::{click_at, middle};
use horizon_ui::{Accessor, App, Callback, Component, El, Setter, el, signal};
use keyboard_types::{Key, NamedKey};
use serde_json::{Value, json};

/// This crate's directory, as cargo says it when the test runs.
fn package() -> std::path::PathBuf {
    std::env::var("CARGO_MANIFEST_DIR")
        .expect("cargo sets CARGO_MANIFEST_DIR")
        .into()
}

/// A surface on a page, and what it asked for.
struct Shown {
    app: App,
    data: Accessor<Arc<Value>>,
    set_data: Setter<Arc<Value>>,
    set_sent: Setter<Option<String>>,
    presses: Rc<RefCell<Vec<Press>>>,
    opened: Rc<RefCell<Vec<String>>>,
    over: Rc<RefCell<Option<Making>>>,
}

fn show(components: Value, data: Value) -> Shown {
    show_wide(600, components, data)
}

fn show_wide(width: u32, components: Value, data: Value) -> Shown {
    let call = json!({ "surface": "s", "components": components, "data": data });
    let read = tools::read("show_ui", &call).unwrap();
    let Called::Show(shown) = read else {
        panic!("a surface");
    };
    let presses: Rc<RefCell<Vec<Press>>> = Rc::default();
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let over: Rc<RefCell<Option<Making>>> = Rc::default();
    let (pressed, urls, files, sheet_of) = (
        presses.clone(),
        opened.clone(),
        opened.clone(),
        over.clone(),
    );
    let mut signals = None;
    let held = &mut signals;
    let host = ".host { height: 100%; padding: 16px; box-sizing: border-box; \
                background: var(--background); color: var(--text); \
                font-family: var(--font-family); font-size: var(--body-size); \
                line-height: var(--body-line); }";
    let sheet = [horizon_theme_css::CSS, host].concat();
    let app = App::new(width, 900, "Test", &sheet, move || {
        let (data, set_data) = signal(Arc::new(shown.data));
        let (sent, set_sent) = signal(None::<String>);
        *held = Some((data, set_data, set_sent));
        let written = Written {
            version: 0,
            components: shown.components,
        };
        let surface = Surface {
            written: Accessor::from(move || written.clone()),
            data,
            write: Callback::new(move |(path, value): (String, Value)| {
                let mut changed = data.get_untracked().as_ref().clone();
                pointer::set(&mut changed, &path, value).unwrap();
                set_data.set(Arc::new(changed));
            }),
            sent,
            does: Does {
                press: Callback::new(move |press| pressed.borrow_mut().push(press)),
                open_url: Callback::new(move |url| urls.borrow_mut().push(url)),
                open_file: Callback::new(move |path| files.borrow_mut().push(path)),
                image: Callback::new(|_: String| None::<El>),
                over: Callback::new(move |making| *sheet_of.borrow_mut() = Some(making)),
            },
        };
        let host = el("div").class("host").child(surface.view());
        themed(Theme::built_in, host)
    });
    app.resolve();
    let (data, set_data, set_sent) = signals.unwrap();
    Shown {
        app,
        data,
        set_data,
        set_sent,
        presses,
        opened,
        over,
    }
}

impl Shown {
    fn text(&self) -> String {
        horizon_ui::testing::text(&self.app)
    }

    /// Takes in what the test changed itself.
    fn changed(&self) {
        self.app.run_effects();
        self.app.resolve();
    }

    /// The innermost element that says `text`.
    fn saying(&self, text: &str) -> NodeId {
        let document = self.app.document();
        let document = document.borrow();
        let mut found = None;
        let mut into = vec![document.root_element().id];
        while let Some(id) = into.pop() {
            let Some(node) = document.get_node(id) else {
                continue;
            };
            if node.is_element() && node.text_content().trim() == text {
                found = Some(id);
            }
            into.extend(node.children.iter().copied());
        }
        found.unwrap_or_else(|| panic!("nothing says `{text}`"))
    }

    fn click(&self, text: &str) {
        let (x, y) = middle(&self.app, self.saying(text));
        click_at(&self.app, x, y);
        self.app.resolve();
    }

    fn at(&self, path: &str) -> Value {
        let data = self.data.get_untracked();
        pointer::get(&data, path).cloned().unwrap_or_default()
    }
}

fn button(id: &str, text: &str, event: Value) -> [Value; 2] {
    let label = format!("{id}-label");
    [
        json!({ "id": id, "component": "Button", "child": label, "action": { "event": event } }),
        json!({ "id": label, "component": "Text", "text": text }),
    ]
}

/// `components` with those of `more`.
fn with(components: Value, more: impl IntoIterator<Item = Value>) -> Value {
    let mut all = components.as_array().unwrap().clone();
    all.extend(more);
    Value::from(all)
}

#[test]
fn what_is_shown_follows_the_data() {
    let shown = show(
        json!([
            { "id": "root", "component": "Column", "children": ["said", "rows"] },
            { "id": "said", "component": "Text", "text": {
                "@call": "formatString", "args": { "value": "${/done} of ${/all} done" } } },
            { "id": "rows", "component": "List",
              "children": { "componentId": "row", "path": "/tests" } },
            { "id": "row", "component": "Text", "text": { "@path": "name" } },
        ]),
        json!({ "done": 1, "all": 3, "tests": [{ "name": "parses" }] }),
    );
    assert!(shown.text().contains("1 of 3 done"), "{}", shown.text());
    assert!(shown.text().contains("parses"));
    shown.set_data.set(Arc::new(json!({
        "done": 2, "all": 3, "tests": [{ "name": "parses" }, { "name": "draws" }],
    })));
    shown.changed();
    assert!(shown.text().contains("2 of 3 done"), "{}", shown.text());
    assert!(shown.text().contains("draws"));
}

#[test]
fn what_a_person_puts_in_is_kept_where_the_input_says() {
    let shown = show(
        json!([
            { "id": "root", "component": "Column",
              "children": ["dry", "level", "one", "count", "said"] },
            { "id": "dry", "component": "CheckBox", "label": "Dry run",
              "value": { "@path": "/dry" } },
            { "id": "level", "component": "ChoicePicker", "variant": "multipleSelection",
              "options": [{ "label": "Unit", "value": "unit" }, { "label": "View", "value": "view" }],
              "value": { "@path": "/kinds" } },
            { "id": "one", "component": "ChoicePicker", "displayStyle": "chips",
              "options": [{ "label": "Low", "value": "low" }, { "label": "High", "value": "high" }],
              "value": { "@path": "/level" } },
            { "id": "count", "component": "TextField", "label": "Count", "variant": "number",
              "value": { "@path": "/count" } },
            { "id": "said", "component": "Text", "text": { "@path": "/count" } },
        ]),
        json!({ "kinds": ["view"], "count": "" }),
    );
    shown.click("Dry run");
    assert_eq!(shown.at("/dry"), true);
    shown.click("Unit");
    assert_eq!(shown.at("/kinds"), json!(["unit", "view"]));
    shown.click("View");
    assert_eq!(shown.at("/kinds"), json!(["unit"]));
    shown.click("Low");
    shown.click("High");
    assert_eq!(shown.at("/level"), json!(["high"]));
    // A number that is none says so, once something is typed.
    let document = shown.app.document();
    let field = document.borrow().query_selector("input").unwrap().unwrap();
    let (x, y) = middle(&shown.app, field);
    click_at(&shown.app, x, y);
    shown.app.resolve();
    assert!(!shown.text().contains("to be a number"));
    horizon_ui::testing::key(&shown.app, Key::Character("x".into()));
    shown.app.resolve();
    assert_eq!(shown.at("/count"), "x");
    assert!(shown.text().contains("to be a number"), "{}", shown.text());
}

#[test]
fn a_press_gives_what_the_button_sends_and_where_it_is() {
    let row = json!([
        { "id": "root", "component": "List",
          "children": { "componentId": "row", "path": "/branches" } },
        { "id": "row", "component": "Row", "children": ["name", "take"] },
        { "id": "name", "component": "Text", "text": { "@path": "name" } },
    ]);
    let event = json!({ "name": "take", "context": { "branch": { "@path": "name" } } });
    let shown = show(
        with(row, button("take", "Take", event.clone())),
        json!({ "branches": [{ "name": "main" }] }),
    );
    shown.click("Take");
    let pressed = shown.presses.borrow()[0].clone();
    assert_eq!(pressed.component, "take");
    assert_eq!(pressed.label, "Take");
    assert_eq!(pressed.path, "/branches/0");
    assert_eq!(pressed.event, event);
    // Until it is answered, it says it was sent, and sends nothing more.
    shown.set_sent.set(Some(pressed.key));
    shown.changed();
    assert!(shown.text().contains("· sent"), "{}", shown.text());
    let (x, y) = middle(&shown.app, shown.saying("Take· sent"));
    click_at(&shown.app, x, y);
    assert_eq!(shown.presses.borrow().len(), 1);
}

#[test]
fn a_button_whose_check_fails_is_not_pressed() {
    let mut go = button("go", "Go", json!({ "name": "go" }));
    go[0]["@checks"] = json!([{
        "condition": { "@call": "required", "args": { "value": { "@path": "/name" } } },
        "message": "Name it first",
    }]);
    let root = json!([{ "id": "root", "component": "Card", "child": "go" }]);
    let shown = show(with(root, go), json!({ "name": "" }));
    assert!(shown.text().contains("Name it first"));
    shown.click("Go");
    assert!(shown.presses.borrow().is_empty());
    shown.set_data.set(Arc::new(json!({ "name": "x" })));
    shown.changed();
    assert!(!shown.text().contains("Name it first"));
    shown.click("Go");
    assert_eq!(shown.presses.borrow().len(), 1);
}

#[test]
fn links_open_and_nothing_on_the_web_is_fetched() {
    let shown = show(
        json!([
            { "id": "root", "component": "Column", "children": ["file", "image", "page"] },
            { "id": "file", "component": "FileLink", "path": "src/main.rs" },
            { "id": "image", "component": "Image", "url": "https://example.com/a.png",
              "description": "A picture" },
            { "id": "page", "component": "Button", "child": "page-label", "action": {
                "functionCall": { "@call": "openUrl",
                                  "args": { "url": { "@path": "/url" } } } } },
            { "id": "page-label", "component": "Text", "text": "Open" },
        ]),
        json!({ "url": "javascript:alert(1)" }),
    );
    shown.click("src/main.rs");
    shown.click("A picture");
    // One that is not of the web, or mail, is not opened.
    shown.click("Open");
    assert_eq!(
        *shown.opened.borrow(),
        ["src/main.rs", "https://example.com/a.png"]
    );
}

#[test]
fn a_modals_trigger_opens_it_and_sends_nothing() {
    let shown = show(
        with(
            json!([
                { "id": "root", "component": "Modal", "trigger": "more", "content": "inside" },
                { "id": "inside", "component": "Text", "text": "All of it" },
            ]),
            button("more", "More", json!({ "name": "more" })),
        ),
        json!({}),
    );
    shown.click("More");
    assert!(shown.over.borrow().is_some());
    assert!(shown.presses.borrow().is_empty());
}

#[test]
fn a_tab_shows_its_own_by_the_keys_too() {
    let shown = show(
        json!([
            { "id": "root", "component": "Tabs", "tabs": [
                { "title": "First", "child": "a" }, { "title": "Second", "child": "b" }] },
            { "id": "a", "component": "Text", "text": "one" },
            { "id": "b", "component": "Table", "rows": { "@path": "/rows" }, "columns": [
                { "label": "Name", "value": { "@path": "name" } },
                { "label": "Took", "value": { "@call": "formatNumber",
                  "args": { "value": { "@path": "ms" } } }, "align": "end" }] },
        ]),
        json!({ "rows": [{ "name": "parses", "ms": 1200 }] }),
    );
    assert!(shown.text().contains("one"));
    shown.click("Second");
    assert!(!shown.text().contains("one"));
    assert!(shown.text().contains("1,200"), "{}", shown.text());
    horizon_ui::testing::key(&shown.app, Key::Named(NamedKey::Tab));
    horizon_ui::testing::key(&shown.app, Key::Named(NamedKey::Enter));
    shown.app.resolve();
    assert!(shown.text().contains("one"), "{}", shown.text());
}

/// Draws each of upstream's examples that is taken, and gives it to `look`
/// with its name.
fn each_example(look: impl Fn(&str, &Shown)) {
    let directory = package().join("tests/conformance/examples");
    for file in std::fs::read_dir(directory).unwrap() {
        let path = file.unwrap().path();
        let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let sent = written
            .as_array()
            .or(written["messages"].as_array())
            .unwrap();
        let mut components = std::collections::BTreeMap::new();
        let mut data = json!({});
        for message in sent {
            let parts = ["createSurface", "updateComponents"].map(|kind| &message[kind]);
            for component in (parts.iter())
                .filter_map(|part| part["components"].as_array())
                .flatten()
            {
                components.insert(component["id"].to_string(), component.clone());
            }
            if let Some(whole) = message["createSurface"].get("dataModel") {
                data = whole.clone();
            }
            if let Some(update) = message.get("updateDataModel") {
                let path = update.get("path").and_then(Value::as_str).unwrap_or("/");
                let path = pointer::normalized(path);
                pointer::set(&mut data, &path, update["value"].clone()).unwrap();
            }
        }
        let components: Vec<Value> = components.into_values().collect();
        let call = json!({ "surface": "s", "components": components, "data": data });
        if tools::read("show_ui", &call).is_err() {
            continue;
        }
        let shown = show(Value::from(components), data);
        look(&path.file_stem().unwrap().to_string_lossy(), &shown);
    }
}

#[test]
fn the_catalogs_examples_draw() {
    each_example(|name, shown| assert!(!shown.text().trim().is_empty(), "{name}"));
}

/// Paints each example into the directory `HORIZON_A2UI_OUT` names, to be
/// looked at.
#[test]
#[ignore = "paints pictures to look at"]
fn paint_the_examples() {
    let out = std::path::PathBuf::from(std::env::var_os("HORIZON_A2UI_OUT").unwrap());
    each_example(|name, shown| {
        let picture = horizon_ui::testing::paint(&shown.app);
        picture.write_ppm(out.join(format!("{name}.ppm")));
    });
}
