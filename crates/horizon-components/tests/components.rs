//! The controls a view places (a slider, a select, a color picker),
//! driven with the document's own events, and looked at as pixels where
//! what matters is what is painted.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_components::{
    AlertDialog, Badge, BadgedIcon, ColorPicker, ContextMenu, Field, GivenIcon, Icon, LIST_ROW,
    MenuButton, MenuItem, MenuLabel, Picker, PickerRow, ROW_SELECTED, Range, Select, Slider,
    Switch, Tone,
};
use horizon_theme_css::{Theme, themed};
use horizon_ui::blitz_dom::NodeId;
use horizon_ui::blitz_traits::events::{BlitzImeEvent, BlitzKeyEvent, KeyState, UiEventData};
use horizon_ui::signal;
use horizon_ui::testing::{Pointer, click_at, pointer};
use horizon_ui::{Accessor, App, Callback, Component, El, el};
use keyboard_types::{Key, Modifiers, NamedKey};

const HOST: &str = "
    .host { position: relative; width: 400px; height: 400px; padding: 20px;
            box-sizing: border-box; background: var(--background); }
    .other { width: 40px; height: 20px; margin-top: 240px; outline: none; }
    .within { width: 200px; height: 200px; overflow-y: scroll; }
    .filler { height: 170px; }
";

/// A page with what `build` makes on it, and beside it something else
/// that takes the focus.
fn open(build: impl FnOnce() -> El) -> App {
    open_with(build)
}

/// [`open`], for a test whose own `open` is a signal.
fn open_with(build: impl FnOnce() -> El) -> App {
    let sheet = [horizon_theme_css::CSS, HOST].concat();
    let app = App::new(400, 400, "Test", &sheet, || {
        let host = el("div")
            .class("host")
            .child(build())
            .child(el("div").class("other").attr("tabindex", "0"));
        themed(Theme::built_in, host)
    });
    app.resolve();
    app
}

/// The elements of a class on the page, in document order. (The whole
/// page: what a test puts on it is the component it checks, and an
/// element of its own with no sheet's class.)
fn all(app: &App, class: &str) -> Vec<NodeId> {
    let top = app.document().borrow().root_element().id;
    horizon_ui::testing::find(app, top, class)
}

/// A node's box: x, y, width, height.
fn bounds(app: &App, node: NodeId) -> (f32, f32, f32, f32) {
    let document = app.document();
    let document = document.borrow();
    let bounds = document.get_client_bounding_rect(node).expect("a box");
    (
        bounds.x as f32,
        bounds.y as f32,
        bounds.width as f32,
        bounds.height as f32,
    )
}

/// A point of a node's box, by its shares of the width and the height.
fn point(app: &App, node: NodeId, across: f32, down: f32) -> (f32, f32) {
    let (x, y, width, height) = bounds(app, node);
    (x + width * across, y + height * down)
}

fn click(app: &App, node: NodeId, across: f32, down: f32) {
    let (x, y) = point(app, node, across, down);
    click_at(app, x, y);
    app.resolve();
}

fn key(app: &App, key: Key, modifiers: Modifiers) {
    app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        key,
        code: keyboard_types::Code::Unidentified,
        modifiers,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
        text: None,
    }));
    app.resolve();
}

fn named(app: &App, named: NamedKey) {
    key(app, Key::Named(named), Modifiers::default());
}

/// The page as pixels, and the color at a point of it.
fn painted(app: &App) -> impl Fn(f32, f32) -> [u8; 3] {
    let picture = horizon_ui::testing::paint(app);
    move |x: f32, y: f32| picture.at(x as usize, y as usize)
}

#[test]
fn list_rows_draw_an_accent_border_for_selection_and_the_hover_ground_under_the_pointer() {
    let app = open(|| {
        let row = || {
            el("div")
                .class(LIST_ROW)
                .attr("style", "width: 100px; height: 28px;")
        };
        el("div")
            .attr("style", "--accent: #ff0000; --hover: #00ff00;")
            .child(row())
            .child(row().class(ROW_SELECTED))
    });
    let rows = all(&app, "list-row");
    let [accent, hover] = [[255, 0, 0], [0, 255, 0]];
    let ground = Theme::built_in().terminal().background;
    let color = painted(&app);
    let top = |row| point(&app, row, 0.5, 0.0);
    let middle = |row| point(&app, row, 0.5, 0.5);
    let at = |paint: &dyn Fn(f32, f32) -> [u8; 3], (x, y)| paint(x, y);
    assert_eq!(at(&color, top(rows[0])), ground);
    assert_eq!(at(&color, top(rows[1])), accent);
    assert_eq!(at(&color, point(&app, rows[1], 0.0, 0.0)), ground);
    assert_eq!(at(&color, middle(rows[1])), ground);

    for row in rows.iter().copied() {
        let (x, y) = middle(row);
        pointer(&app, x, y, Pointer::Move);
        app.resolve();
        let color = painted(&app);
        assert_eq!(color(x, y), hover);
        assert_eq!(at(&color, top(rows[1])), accent);
    }
}

/// A switch tells what it is turned to by a press and by Space, and shows
/// what it is over: on, its knob is at the right.
#[test]
fn a_switch_turns_by_a_press_and_by_the_keys() {
    let (on, set_on) = signal(false);
    let made = Rc::new(RefCell::new(None));
    let kept = made.clone();
    let app = open(move || {
        let switch = Switch {
            label: "the sample".into(),
            on,
            on_change: Callback::new(move |to| set_on.set(to)),
        }
        .view();
        *kept.borrow_mut() = Some(switch);
        switch
    });
    let switch = made.borrow().unwrap();
    let knob = |app: &App| bounds(app, all(app, "knob")[0]).0;
    let off = knob(&app);
    let (x, y) = point(&app, switch.0, 0.5, 0.5);
    for step in [Pointer::Move, Pointer::Down, Pointer::Up] {
        pointer(&app, x, y, step);
    }
    app.resolve();
    assert!(on.get_untracked());
    assert!(knob(&app) > off);
    switch.focus();
    app.resolve();
    key(&app, Key::Character(" ".into()), Modifiers::empty());
    assert!(!on.get_untracked());
    assert_eq!(knob(&app), off);
    named(&app, NamedKey::Enter);
    assert!(on.get_untracked());
}

#[test]
fn a_slider_follows_a_press_a_drag_and_the_keys_in_its_steps() {
    let (value, set_value) = signal(5.);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let range = Range {
        min: 0.,
        max: 10.,
        step: 0.5,
    };
    let app = open(|| {
        Slider {
            value,
            range,
            on_change: Callback::new(move |to| {
                log.borrow_mut().push(to);
                set_value.set(to);
            }),
        }
        .view()
    });
    let track = all(&app, "track")[0];
    // The thumb is where the value is along the track.
    let (track_x, _, track_width, _) = bounds(&app, track);
    let thumb_middle = |app: &App| {
        let (x, _, width, _) = bounds(app, all(app, "thumb")[0]);
        x + width / 2.
    };
    assert!((thumb_middle(&app) - (track_x + track_width / 2.)).abs() < 1.);

    // A press goes to the step nearest the point, and a drag goes on
    // from there wherever the pointer is.
    let (x, y) = point(&app, track, 0.26, 0.5);
    pointer(&app, x, y, Pointer::Move);
    pointer(&app, x, y, Pointer::Down);
    app.resolve();
    assert_eq!(value.get_untracked(), 2.5);
    let (x, _) = point(&app, track, 0.8, 0.5);
    pointer(&app, x, y + 120., Pointer::Drag);
    app.resolve();
    assert_eq!(value.get_untracked(), 8.);
    pointer(&app, x, y + 120., Pointer::Up);
    let (x, _) = point(&app, track, 0.1, 0.5);
    pointer(&app, x, y + 120., Pointer::Move);
    app.resolve();
    assert_eq!(value.get_untracked(), 8.);
    assert!((thumb_middle(&app) - (track_x + track_width * 0.8)).abs() < 1.);

    // The press gave it the keys.
    named(&app, NamedKey::ArrowRight);
    assert_eq!(value.get_untracked(), 8.5);
    key(&app, Key::Named(NamedKey::ArrowLeft), Modifiers::SHIFT);
    assert_eq!(value.get_untracked(), 3.5);
    named(&app, NamedKey::End);
    assert_eq!(value.get_untracked(), 10.);
    named(&app, NamedKey::ArrowRight);
    named(&app, NamedKey::Home);
    assert_eq!(value.get_untracked(), 0.);
    assert_eq!(*heard.borrow(), [2.5, 8., 8.5, 3.5, 10., 0.]);
}

#[test]
fn a_select_opens_its_options_and_one_is_chosen_by_click_or_key() {
    let (chosen, set_chosen) = signal(0usize);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let options = ["red", "green", "custom"].map(String::from).to_vec();
    let app = open(|| {
        Select {
            options: options.into(),
            chosen,
            on_change: Callback::new(move |index| {
                log.borrow_mut().push(index);
                set_chosen.set(index);
            }),
        }
        .view()
    });
    let text = |app: &App, node: NodeId| {
        let document = app.document();
        let document = document.borrow();
        document.get_node(node).unwrap().text_content()
    };
    let trigger = all(&app, "trigger")[0];
    assert!(text(&app, trigger).contains("red"));
    assert!(all(&app, "option").is_empty());

    click(&app, trigger, 0.5, 0.5);
    let listed = all(&app, "option");
    assert_eq!(listed.len(), 3);
    click(&app, listed[2], 0.5, 0.5);
    assert_eq!(chosen.get_untracked(), 2);
    assert!(all(&app, "option").is_empty());
    assert!(text(&app, trigger).contains("custom"));

    // From the keyboard: Enter opens on the chosen one, the arrows move,
    // Enter chooses; Escape leaves it as it was.
    named(&app, NamedKey::Enter);
    assert_eq!(all(&app, "active"), vec![all(&app, "option")[2]]);
    named(&app, NamedKey::ArrowUp);
    named(&app, NamedKey::Enter);
    assert_eq!(chosen.get_untracked(), 1);
    named(&app, NamedKey::Enter);
    named(&app, NamedKey::ArrowUp);
    named(&app, NamedKey::Escape);
    assert_eq!(chosen.get_untracked(), 1);
    assert!(all(&app, "option").is_empty());

    // A press elsewhere shuts the list.
    click(&app, trigger, 0.5, 0.5);
    assert_eq!(all(&app, "option").len(), 3);
    click(&app, all(&app, "other")[0], 0.5, 0.5);
    app.resolve();
    assert!(all(&app, "option").is_empty());
    assert_eq!(*heard.borrow(), [2, 1]);
}

#[test]
fn a_select_with_no_options_takes_the_arrows_and_end_without_underflow() {
    let (chosen, _) = signal(0usize);
    let app = open(|| {
        Select {
            options: Vec::<String>::new().into(),
            chosen,
            on_change: Callback::new(|_| {}),
        }
        .view()
    });
    click(&app, all(&app, "trigger")[0], 0.5, 0.5);
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::End);
    assert!(all(&app, "option").is_empty());
}

#[test]
fn a_menu_button_opens_its_items_and_one_is_done_by_click_or_key() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let clicked = Rc::new(RefCell::new(0));
    let behind = clicked.clone();
    let item = |label: &str, key: &str| MenuItem {
        label: label.to_string(),
        key: Some(key.to_string()),
        danger: label == "Terminate",
    };
    let app = open_with(|| {
        // What it is in hears its own clicks, not the menu's; a row it is
        // of opens it on a right-click.
        let row = el("div").class("row");
        el("div")
            .on("click", move |_| *behind.borrow_mut() += 1)
            .child(row)
            .child(
                MenuButton {
                    label: MenuLabel::More,
                    items: (vec![
                        item("Go to", "Enter"),
                        item("Terminal", "t"),
                        item("Terminate", "x"),
                    ])
                    .into(),
                    opens_on: Some(row),
                    on_open: None,
                    starts_open: false,
                    on_select: Callback::new(move |index| log.borrow_mut().push(index)),
                    within: None,
                }
                .view(),
            )
    });
    let trigger = all(&app, "trigger")[0];
    assert!(all(&app, "item").is_empty());

    click(&app, trigger, 0.5, 0.5);
    let listed = all(&app, "item");
    assert_eq!(listed.len(), 3);
    assert_eq!(all(&app, "danger"), vec![listed[2]]);
    click(&app, listed[1], 0.5, 0.5);
    assert!(all(&app, "item").is_empty());
    assert_eq!(*clicked.borrow(), 0);

    // From the keyboard: Enter opens on the first, the arrows move, Enter
    // does it; Escape shuts it and does nothing.
    named(&app, NamedKey::Enter);
    assert_eq!(all(&app, "active"), vec![all(&app, "item")[0]]);
    named(&app, NamedKey::End);
    named(&app, NamedKey::ArrowUp);
    named(&app, NamedKey::Enter);
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::Escape);
    assert!(all(&app, "item").is_empty());

    // Opened from its row, it takes the keys.
    click(&app, all(&app, "other")[0], 0.5, 0.5);
    let (x, y) = point(&app, all(&app, "row")[0], 0.5, 0.5);
    horizon_ui::testing::right_click_at(&app, x, y);
    app.run_effects();
    app.resolve();
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::Enter);

    // A press elsewhere shuts it.
    click(&app, trigger, 0.5, 0.5);
    assert_eq!(all(&app, "item").len(), 3);
    click(&app, all(&app, "other")[0], 0.5, 0.5);
    app.resolve();
    assert!(all(&app, "item").is_empty());
    assert_eq!(*heard.borrow(), [1, 1, 2]);
}

/// A context menu opens where it is put, and is chosen by click or key;
/// Escape and a press outside shut it without choosing.
#[test]
fn a_context_menu_opens_where_it_is_put_and_is_chosen_by_click_or_key() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let (shown, set_shown) = signal(true);
    let shown_in_the_view = shown;
    let item = |label: &str, key: &str| MenuItem {
        label: label.to_string(),
        key: Some(key.to_string()),
        danger: label == "Terminate",
    };
    let app = open(move || {
        let items = vec![item("Go to", "Enter"), item("Terminate", "x")];
        el("div").class("somewhere").when(
            move || shown_in_the_view.get(),
            move || ContextMenu {
                items: items.clone().into(),
                at: (120., 80.),
                within: None,
                on_select: {
                    let log = log.clone();
                    Callback::new(move |index| {
                        log.borrow_mut().push(index);
                        set_shown.set(false);
                    })
                },
                on_close: Callback::new(move |()| set_shown.set(false)),
            },
        )
    });
    let reopen = || {
        set_shown.set(true);
        app.run_effects();
        app.resolve();
        assert_eq!(all(&app, "item").len(), 2);
    };
    // Where it was put, and what it lists.
    let (x, y, _, _) = bounds(&app, all(&app, "context")[0]);
    assert_eq!((x, y), (120., 80.));
    assert_eq!(all(&app, "item").len(), 2);
    // The arrows move and Enter does it.
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::Enter);
    assert_eq!(*heard.borrow(), [1]);
    assert!(all(&app, "item").is_empty());
    // Escape shuts it, doing nothing.
    reopen();
    named(&app, NamedKey::Escape);
    assert!(all(&app, "item").is_empty());
    assert_eq!(*heard.borrow(), [1]);
    // A press outside shuts it.
    reopen();
    click(&app, all(&app, "other")[0], 0.5, 0.5);
    assert!(all(&app, "item").is_empty());
    // And a press on an item does it.
    reopen();
    click(&app, all(&app, "item")[0], 0.5, 0.5);
    assert_eq!(*heard.borrow(), [1, 0]);
    assert!(all(&app, "item").is_empty());
}

/// A context menu's list is the menu button's: the same items, the same
/// box, and the item the keys are on in the selected ground.
#[test]
fn a_context_menus_list_is_the_menu_buttons() {
    let item = |label: &str, key: &str| MenuItem {
        label: label.to_string(),
        key: Some(key.to_string()),
        danger: label == "Terminate",
    };
    let app = open_with(|| {
        let items = || vec![item("Go to", "Enter"), item("Terminate", "x")];
        let button = MenuButton {
            label: MenuLabel::Text("More".into()),
            items: items().into(),
            opens_on: None,
            on_open: None,
            starts_open: false,
            on_select: Callback::new(|_| {}),
            within: None,
        }
        .view();
        let context = ContextMenu {
            items: items().into(),
            at: (40., 200.),
            within: None,
            on_select: Callback::new(|_| {}),
            on_close: Callback::new(|_| {}),
        }
        .view();
        el("div").child(button).child(context)
    });
    click(&app, all(&app, "trigger")[0], 0.5, 0.5);
    app.resolve();
    // The button's two, then the context menu's.
    let items = all(&app, "item");
    assert_eq!(items.len(), 4);
    let (_, _, button_width, button_height) = bounds(&app, items[0]);
    let (_, _, context_width, context_height) = bounds(&app, items[2]);
    assert_eq!(
        (button_width, button_height),
        (context_width, context_height),
        "the items are not the same box"
    );
    let color = painted(&app);
    let middle = |item| {
        let (x, y) = point(&app, item, 0.5, 0.5);
        color(x, y)
    };
    assert_eq!(middle(items[0]), middle(items[2]), "not the same ground");
    assert_ne!(middle(items[0]), middle(items[1]));
}

#[test]
fn a_menu_button_s_three_dots_are_drawn_in_the_middle_of_its_box() {
    let app = open_with(|| {
        MenuButton {
            label: MenuLabel::More,
            items: (Vec::new()).into(),
            opens_on: None,
            on_open: None,
            starts_open: false,
            on_select: Callback::new(|_| {}),
            within: None,
        }
        .view()
    });
    let trigger = all(&app, "trigger")[0];
    let (_, _, width, height) = bounds(&app, trigger);
    assert_eq!(width, height);
    // The middle dot is in the middle of the box; the dots are in a row
    // across it, the same either side, with none above or below them.
    let color = painted(&app);
    let at = |across: f32, down: f32| {
        let (x, y) = point(&app, trigger, across, down);
        color(x, y)
    };
    let ground = at(0.5, 0.1);
    assert_ne!(at(0.5, 0.5), ground);
    assert_eq!(at(0.5, 0.9), ground);
    let drawn: Vec<f32> = (0..20)
        .filter(|step| at(*step as f32 / 20. + 0.025, 0.5) != ground)
        .map(|step| step as f32 + 0.5)
        .collect();
    assert!(drawn.len() >= 3, "{drawn:?}");
    let middle = drawn.iter().sum::<f32>() / drawn.len() as f32;
    assert!((middle - 10.).abs() <= 1., "{drawn:?}");
}

#[test]
fn a_menu_button_opens_upward_where_below_would_pass_what_it_is_in() {
    let app = open_with(|| {
        let within = el("div").class("within");
        within.child(el("div").class("filler")).child(
            MenuButton {
                label: MenuLabel::Text("More".into()),
                items: (["one", "two", "three"]
                    .map(|label| MenuItem {
                        label: label.to_string(),
                        ..Default::default()
                    })
                    .to_vec())
                .into(),
                opens_on: None,
                on_open: None,
                starts_open: false,
                on_select: Callback::new(|_| {}),
                within: Some(within),
            }
            .view(),
        )
    });
    click(&app, all(&app, "trigger")[0], 0.5, 0.5);
    app.resolve();
    let (_, trigger_y, _, _) = bounds(&app, all(&app, "trigger")[0]);
    let (_, items_y, _, items_height) = bounds(&app, all(&app, "items")[0]);
    assert!(
        items_y + items_height <= trigger_y + 0.5,
        "{items_y} {items_height} {trigger_y}"
    );
}

/// A picker of three words, the last of which cannot be picked: what is
/// picked and each Escape told to `heard`.
fn words(heard: Rc<RefCell<Vec<String>>>) -> El {
    let left = heard.clone();
    Picker {
        rows: Callback::new(|query: String| {
            (["alpha", "beta", "gamma"].into_iter())
                .filter(|name| name.contains(query.as_str()))
                .map(|name| PickerRow {
                    value: name.to_string(),
                    name: name.to_string(),
                    about: String::new(),
                    danger: false,
                    disabled: name == "gamma",
                })
                .collect()
        }),
        on_pick: Callback::new(move |picked| heard.borrow_mut().push(picked)),
        enter: "pick".to_string(),
        prompt: "Search...".into(),
        nothing: Some("Nothing matches".into()),
        escape: (
            "close".to_string(),
            Some(Callback::new(move |()| {
                left.borrow_mut().push("escape".to_string())
            })),
        ),
    }
    .view()
}

#[test]
fn a_picker_narrows_its_rows_by_what_is_typed_and_picks_one_by_key_or_click() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let app = open_with(|| words(heard.clone()));
    let typed = |text: &str| {
        app.dispatch(UiEventData::Ime(BlitzImeEvent::Commit(text.to_string())));
        app.run_effects();
        app.resolve();
    };
    assert_eq!(all(&app, "item").len(), 3);
    // The arrows move the choice and Enter picks it.
    named(&app, NamedKey::ArrowDown);
    named(&app, NamedKey::Enter);
    // What is typed narrows the rows, and the choice is on the first.
    typed("al");
    assert_eq!(all(&app, "item").len(), 1);
    named(&app, NamedKey::Enter);
    typed("x");
    assert!(all(&app, "item").is_empty());
    assert_eq!(all(&app, "nothing").len(), 1);
    named(&app, NamedKey::Escape);
    assert_eq!(*heard.borrow(), ["beta", "alpha", "escape"]);

    // A click picks a row, but not one that cannot be picked.
    let heard = Rc::new(RefCell::new(Vec::new()));
    let app = open_with(|| words(heard.clone()));
    click(&app, all(&app, "item")[2], 0.5, 0.5);
    click(&app, all(&app, "item")[0], 0.5, 0.5);
    assert_eq!(*heard.borrow(), ["alpha"]);
}

/// A description longer than the dialog has room for is what gives way:
/// the answers stay inside the dialog, where they can be pressed.
#[test]
fn an_alert_dialog_s_answers_stay_in_it_under_a_long_description() {
    let app = open_with(|| {
        horizon_components::Dialog {
            content: AlertDialog {
                title: "Let “Agent” start it?".into(),
                description: "It runs a command with a great many arguments. "
                    .repeat(40)
                    .into(),
                action: "Permit".into(),
                action_key: Some("y".to_string()),
                cancel: "Refuse".into(),
                danger: false,
                on_action: Callback::new(|_| {}),
                on_cancel: Callback::new(|_| {}),
            }
            .view(),
            on_dismiss: Callback::new(|_| {}),
        }
        .view()
    });
    let surface = all(&app, "dialog-surface")[0];
    let (_, top, _, height) = bounds(&app, surface);
    for answer in all(&app, "answer") {
        let (_, y, _, tall) = bounds(&app, answer);
        assert!(
            tall > 0. && y + tall <= top + height,
            "{y}+{tall} in {top}+{height}"
        );
    }
}

#[test]
fn an_alert_dialog_is_answered_by_its_buttons_and_its_keys() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (done, kept) = (heard.clone(), heard.clone());
    let behind = Rc::new(RefCell::new(0));
    let keys_behind = behind.clone();
    let app = open_with(|| {
        // What is behind it hears none of its keys.
        el("div")
            .on("keydown", move |_| *keys_behind.borrow_mut() += 1)
            .child(
                AlertDialog {
                    title: "Terminate “build”?".into(),
                    description: "It ends what runs in it.".into(),
                    action: "Terminate".into(),
                    action_key: Some("y".to_string()),
                    cancel: "Keep".into(),
                    danger: true,
                    on_action: Callback::new(move |_| done.borrow_mut().push("action")),
                    on_cancel: Callback::new(move |_| kept.borrow_mut().push("cancel")),
                }
                .view(),
            )
    });
    let answers = all(&app, "answer");
    assert_eq!(answers.len(), 2);
    // It opens on the button that keeps things as they are.
    assert_eq!(all(&app, "at"), vec![answers[0]]);
    named(&app, NamedKey::Enter);
    // Tab goes to the action, and back.
    named(&app, NamedKey::Tab);
    assert_eq!(all(&app, "at"), vec![answers[1]]);
    named(&app, NamedKey::Enter);
    named(&app, NamedKey::Tab);
    assert_eq!(all(&app, "at"), vec![answers[0]]);
    // Escape keeps; the action's key does it; another key does nothing.
    named(&app, NamedKey::Escape);
    key(&app, Key::Character("y".into()), Modifiers::default());
    key(&app, Key::Character("j".into()), Modifiers::default());
    // The buttons are pressed by the pointer too.
    click(&app, all(&app, "button")[1], 0.5, 0.5);
    click(&app, all(&app, "button")[0], 0.5, 0.5);
    assert_eq!(
        *heard.borrow(),
        ["cancel", "action", "cancel", "action", "action", "cancel"]
    );
    assert_eq!(*behind.borrow(), 0);
}

#[test]
fn a_color_picker_chooses_on_its_area_and_its_bar_of_hues() {
    let (value, set_value) = signal([255, 0, 0]);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let app = open(|| {
        ColorPicker {
            value,
            on_change: Callback::new(move |color| {
                log.borrow_mut().push(color);
                set_value.set(color);
            }),
        }
        .view()
    });
    assert!(all(&app, "panel").is_empty());
    click(&app, all(&app, "swatch")[0], 0.5, 0.5);
    assert_eq!(all(&app, "panel").len(), 1);
    let (area, bar) = (all(&app, "area")[0], all(&app, "hue")[0]);

    // What is painted: the hues along the bar, and on the area the hue
    // at the top right, white at the top left and black along the foot.
    let at = painted(&app);
    let sample = |node: NodeId, across: f32, down: f32| {
        let (x, y) = point(&app, node, across, down);
        at(x, y)
    };
    let [r, g, b] = sample(bar, 1. / 6., 0.2);
    assert!(r > 200 && g > 200 && b < 60, "yellow, not {:?}", [r, g, b]);
    let [r, g, b] = sample(bar, 0.5, 0.2);
    assert!(r < 60 && g > 200 && b > 200, "cyan, not {:?}", [r, g, b]);
    // (Short of the corner itself, where the knob is for a pure hue.)
    let [r, g, b] = sample(area, 0.85, 0.03);
    assert!(r > 220 && g < 60 && b < 60, "the hue, not {:?}", [r, g, b]);
    let [r, g, b] = sample(area, 0.03, 0.03);
    assert!(r > 220 && g > 200 && b > 200, "white, not {:?}", [r, g, b]);
    let [r, g, b] = sample(area, 0.5, 0.97);
    assert!(r < 30 && g < 30 && b < 30, "black, not {:?}", [r, g, b]);

    // The middle of the area: half the saturation, half the brightness.
    click(&app, area, 0.5, 0.5);
    let [r, g, b] = value.get_untracked();
    assert!((r as i32 - 128).abs() <= 3 && (g as i32 - 64).abs() <= 3 && g == b);
    // A third of the way along the bar: green, at the same two.
    click(&app, bar, 1. / 3., 0.5);
    let [r, g, b] = value.get_untracked();
    assert!((g as i32 - 128).abs() <= 3 && (r as i32 - 64).abs() <= 3 && r == b);
    assert_eq!(heard.borrow().len(), 2);
    // The swatch is the color.
    let at = painted(&app);
    let (x, y) = point(&app, all(&app, "swatch")[0], 0.5, 0.5);
    let (shown, chosen) = (at(x, y), value.get_untracked());
    let near = (shown.iter().zip(&chosen)).all(|(shown, chosen)| shown.abs_diff(*chosen) <= 2);
    assert!(near, "{shown:?} for {chosen:?}");

    // A press elsewhere shuts the panel.
    click(&app, all(&app, "other")[0], 0.5, 0.5);
    app.resolve();
    assert!(all(&app, "panel").is_empty());
}

#[test]
fn a_color_picker_is_worked_from_the_keyboard() {
    let (value, set_value) = signal([255, 0, 0]);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = heard.clone();
    let app = open(|| {
        ColorPicker {
            value,
            on_change: Callback::new(move |color| {
                log.borrow_mut().push(color);
                set_value.set(color);
            }),
        }
        .view()
    });
    // The swatch has the keys (a click on it, and its panel shut again).
    click(&app, all(&app, "swatch")[0], 0.5, 0.5);
    named(&app, NamedKey::Escape);
    assert!(all(&app, "panel").is_empty());

    // Enter opens the panel with the keys on the area: the arrows move
    // the color across it and up it.
    named(&app, NamedKey::Enter);
    app.resolve();
    assert_eq!(all(&app, "panel").len(), 1);
    named(&app, NamedKey::ArrowLeft);
    let [r, g, b] = value.get_untracked();
    assert!(
        r == 255 && g == b && (1..=4).contains(&g),
        "{:?}",
        [r, g, b]
    );
    key(&app, Key::Named(NamedKey::ArrowDown), Modifiers::SHIFT);
    let [r, g, b] = value.get_untracked();
    assert!((228..=232).contains(&r) && g == b, "{:?}", [r, g, b]);
    // At the area's edge a key does nothing more.
    for _ in 0..3 {
        key(&app, Key::Named(NamedKey::ArrowRight), Modifiers::SHIFT);
    }
    let [r, g, b] = value.get_untracked();
    assert!(g == 0 && b == 0 && r > 200, "{:?}", [r, g, b]);

    // Tab goes on to the bar of hues, where right turns the hue.
    named(&app, NamedKey::Tab);
    app.resolve();
    let before = value.get_untracked();
    for _ in 0..12 {
        key(&app, Key::Named(NamedKey::ArrowRight), Modifiers::SHIFT);
    }
    let [r, g, b] = value.get_untracked();
    assert_ne!([r, g, b], before);
    assert!(g > 200 && r < 30 && b < 30, "green, not {:?}", [r, g, b]);
    assert!(heard.borrow().len() >= 4);

    // Escape shuts the panel, from wherever in it the keys are.
    named(&app, NamedKey::Escape);
    app.resolve();
    assert!(all(&app, "panel").is_empty());
}

#[test]
fn a_button_is_pressed_by_a_click_and_by_enter_or_space_and_leaves_the_keys_where_they_were() {
    use horizon_components::Button;

    let presses = Rc::new(RefCell::new(0));
    let counted = presses.clone();
    let app = open(move || {
        Button {
            label: "Save".into(),
            on_press: Some(Callback::new(move |()| *counted.borrow_mut() += 1)),
            ..Default::default()
        }
        .view()
    });
    let button = all(&app, "button")[0];
    let focused = |app: &App| app.document().borrow().get_focussed_node_id();
    let other = all(&app, "other")[0];
    // The keys are elsewhere, and a press with the pointer leaves them there.
    El(other).focus();
    app.resolve();
    click(&app, button, 0.5, 0.5);
    assert_eq!(*presses.borrow(), 1);
    assert_eq!(focused(&app), Some(other));
    // With the keys on it, Enter and Space press it.
    El(button).focus();
    app.resolve();
    named(&app, NamedKey::Enter);
    key(&app, Key::Character(" ".into()), Modifiers::default());
    assert_eq!(*presses.borrow(), 3);
    // It is a button to whoever asks what is on the page.
    let document = app.document();
    let document = document.borrow();
    let element = document.get_node(button).unwrap().element_data().unwrap();
    assert_eq!(&*element.name.local, "button");
}

/// A button the keys reach (Tab) draws the focus ring; one pressed with
/// the pointer does not, as the keys stay where they were.
#[test]
fn a_button_the_keys_reach_draws_the_focus_ring_and_one_pressed_with_the_pointer_does_not() {
    use horizon_components::Button;

    let app = open(|| {
        el("div").attr("style", "--focus: #ff0000;").child(
            Button {
                label: "Save".into(),
                on_press: Some(Callback::new(|()| {})),
                ..Default::default()
            }
            .view(),
        )
    });
    let button = all(&app, "button")[0];
    let focused = |app: &App| app.document().borrow().get_focussed_node_id();
    let other = all(&app, "other")[0];
    let (x, y, _, height) = bounds(&app, button);
    // Just outside the button's left edge: past the 1px offset and halfway
    // through the 2px line.
    let at_ring = |app: &App| {
        let color = painted(app);
        color(x - 2., y + height / 2.)
    };
    let focus = [255, 0, 0];
    // A press with the pointer leaves the keys where they were, and no ring.
    El(other).focus();
    app.resolve();
    assert_ne!(at_ring(&app), focus);
    click(&app, button, 0.5, 0.5);
    assert_eq!(focused(&app), Some(other));
    assert_ne!(at_ring(&app), focus);
    // Tab brings the keys to it, and the ring with them.
    named(&app, NamedKey::Tab);
    assert_eq!(focused(&app), Some(button));
    assert_eq!(at_ring(&app), focus);
}

/// A button whose picture stands in for the words: nothing is written on
/// it, and the label is the name it is known by.
#[test]
fn a_button_with_a_picture_says_nothing_and_is_known_by_its_label() {
    use horizon_components::{Button, Icon};

    let app = open(|| {
        Button {
            label: "New Tab".into(),
            icon: Some(Icon::Plus),
            ..Default::default()
        }
        .view()
    });
    let button = all(&app, "button")[0];
    assert_eq!(all(&app, "icon").len(), 1);
    let document = app.document();
    let document = document.borrow();
    let node = document.get_node(button).unwrap();
    assert_eq!(node.text_content(), "");
    let element = node.element_data().unwrap();
    let named = element.attr(horizon_ui::blitz_dom::LocalName::from("aria-label"));
    assert_eq!(named, Some("New Tab"));
}

/// Paints the gallery of the components in this machine's theme, to the file
/// `HORIZON_GALLERY_OUT` names (a PPM): a picture for a person to look
/// at. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_GALLERY_OUT"]
fn paint_the_gallery() {
    let out = std::env::var_os("HORIZON_GALLERY_OUT").expect("HORIZON_GALLERY_OUT");
    let (width, height) = (900u32, 840u32);
    let app = App::new(width, height, "Test", horizon_theme_css::CSS, || {
        themed(Theme::of_this_machine, horizon_components::gallery())
    });
    app.resolve();
    horizon_ui::testing::paint(&app).write_ppm(out);
}

/// A field over a value: it holds what the value says, and tells what is
/// typed, which whoever placed it holds.
#[test]
fn a_field_holds_its_value_and_sets_it_as_it_is_typed_in() {
    let made = Rc::new(RefCell::new(None));
    let kept = made.clone();
    let app = open(move || {
        let (value, set_value) = signal("draft".to_string());
        let input = el("input").attr("type", "text");
        *kept.borrow_mut() = Some((value, set_value, input));
        Field {
            input,
            prompt: None,
            value: Some(value),
            on_input: Some(Callback::new(move |typed| set_value.set(typed))),
            rows: None,
        }
        .view()
    });
    let (value, set_value, input) = made.borrow().unwrap();
    let held = || {
        let document = app.document();
        let document = document.borrow();
        let node = document.get_node(input.0).unwrap();
        let data = node.element_data().unwrap().text_input_data().unwrap();
        data.editor.raw_text().to_string()
    };
    app.run_effects();
    app.resolve();
    assert_eq!(held(), "draft");

    // Typed in, the value follows.
    click(&app, input.0, 0.9, 0.5);
    app.dispatch(UiEventData::Ime(BlitzImeEvent::Commit("!".to_string())));
    app.run_effects();
    app.resolve();
    assert_eq!(value.get_untracked(), "draft!");
    assert_eq!(held(), "draft!");

    // Emptied by whoever placed it, so is the field.
    set_value.set(String::new());
    app.run_effects();
    app.resolve();
    assert_eq!(held(), "");
}

/// A field given its bounds takes the least of them as its `rows`, and is
/// as tall as its lines between them.
#[test]
fn a_field_given_its_rows_grows_with_its_lines() {
    use horizon_components::Rows;

    let (value, set_value) = signal(String::new());
    let app = open(move || {
        Field {
            input: el("textarea"),
            prompt: None,
            value: Some(value),
            on_input: None,
            rows: Some(Rows { min: 2, max: 4 }),
        }
        .view()
    });
    app.run_effects();
    app.resolve();
    let input = all(&app, "input")[0];
    let rows = {
        let document = app.document();
        let document = document.borrow();
        let node = document.get_node(input).unwrap();
        node.element_data()
            .unwrap()
            .attr(horizon_ui::blitz_dom::LocalName::from("rows"))
            .map(str::to_string)
    };
    assert_eq!(rows.as_deref(), Some("2"));
    let height = || bounds(&app, input).3;
    // A line's height, as its least of two rows is.
    let line = height() / 2.;
    assert!(line > 0., "a line's height");
    let typed = |lines: usize| {
        set_value.set(vec!["a line"; lines].join("\n"));
        app.run_effects();
        app.resolve();
        height()
    };
    // One line and two are its least; three and four are as tall as they
    // are; more than the most stays at the most.
    for (lines, rows) in [(1, 2.), (2, 2.), (3, 3.), (4, 4.), (6, 4.)] {
        let tall = typed(lines);
        assert!(
            (tall - line * rows).abs() < 1.,
            "{lines} lines: {tall}, {rows} of {line}"
        );
    }
}

/// A Markdown table: its head's cells are head cells, its columns are
/// aligned as the text says, and its lines are one between cells, with a
/// rounded edge round it.
#[test]
fn a_markdown_table_has_a_head_aligned_columns_and_one_line_between_cells() {
    use horizon_components::markdown::{Headings, render};

    let app = open(|| {
        render(
            "| name | lines |\n| --- | ---: |\n| a | 120 |\n",
            Headings::AsText,
            None,
        )
    });
    // The table's cells, by their tag names and their styles, in order.
    let document = app.document();
    let (cells, table) = {
        let document = document.borrow();
        let mut cells = Vec::new();
        let mut table = None;
        let mut next = vec![document.root_element().id];
        while let Some(id) = next.pop() {
            let node = document.get_node(id).unwrap();
            if let Some(element) = node.element_data() {
                let name = element.name.local.to_string();
                if name == "table" {
                    table = Some(id);
                }
                if name == "th" || name == "td" {
                    let style = element.attr(horizon_ui::blitz_dom::LocalName::from("style"));
                    cells.push((id, name, style.map(str::to_string)));
                }
            }
            next.extend(node.children.iter().rev());
        }
        (cells, table.expect("the table"))
    };
    let named: Vec<(&str, Option<&str>)> = (cells.iter())
        .map(|(_, name, style)| (&**name, style.as_deref()))
        .collect();
    assert_eq!(
        named,
        [
            ("th", None),
            ("th", Some("text-align: right")),
            ("td", None),
            ("td", Some("text-align: right")),
        ]
    );

    let color = painted(&app);
    let (x, y, width, height) = bounds(&app, table);
    let ground = color(x - 4., y - 4.);
    // The edge is drawn along the top, and not at the very corner.
    assert_ne!(color(x + width / 2., y), ground);
    assert_eq!(color(x, y), ground);
    // Between the columns, in the middle of the body's row, the line is
    // one: one run of drawn pixels, no wider than two.
    let (row_x, _, row_width, _) = bounds(&app, cells[2].0);
    let row_y = y + height * 0.75;
    let boundary = row_x + row_width;
    let drawn: Vec<i32> = (-6..=6)
        .filter(|step| color(boundary + *step as f32, row_y) != ground)
        .collect();
    assert!(!drawn.is_empty() && drawn.len() <= 2, "{drawn:?}");
    assert_eq!(
        drawn.last().unwrap() - drawn[0] + 1,
        drawn.len() as i32,
        "{drawn:?}"
    );
}

/// Code in Markdown is on a faint ground, the bands' (`--band`), not the
/// panels': in a line of text and as a block, and a block's code on the
/// block's ground with none of its own.
#[test]
fn markdown_code_is_on_the_bands_ground() {
    use horizon_components::markdown::{Headings, render};

    let app = open(|| {
        render(
            "a `word` here\n\n```\nfn a() {}\n```\n",
            Headings::AsText,
            None,
        )
    });
    let document = app.document();
    let (inline, block, inner) = {
        let document = document.borrow();
        let (mut inline, mut block, mut inner) = (None, None, None);
        let mut next = vec![document.root_element().id];
        while let Some(id) = next.pop() {
            let node = document.get_node(id).unwrap();
            if let Some(element) = node.element_data() {
                let in_pre = (node.parent.and_then(|parent| document.get_node(parent)))
                    .and_then(|parent| parent.element_data())
                    .is_some_and(|parent| &*parent.name.local == "pre");
                match &*element.name.local {
                    "pre" => block = Some(id),
                    "code" if in_pre => inner = Some(id),
                    "code" => inline = Some(id),
                    _ => {}
                }
            }
            next.extend(node.children.iter().rev());
        }
        (inline.unwrap(), block.unwrap(), inner.unwrap())
    };
    let band = {
        let theme = horizon_theme_css::Theme::built_in();
        let variables = theme.variables();
        let at = variables.find("--band:").expect("the band") + "--band:".len();
        let (value, _) = variables[at..].split_once(';').expect("the band's end");
        value.trim().to_string()
    };
    let color = painted(&app);
    let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    // The color most of each box is, but the page's ground: the line's
    // code's box is its line's, taller than its ground.
    let ground = {
        let (x, y, _, _) = bounds(&app, block);
        color(x - 4., y - 4.)
    };
    let most = |node| {
        let (x, y, width, height) = bounds(&app, node);
        let mut counts = std::collections::HashMap::<[u8; 3], usize>::new();
        for down in 0..height as usize {
            for across in 0..width as usize {
                let at = color(x + across as f32 + 0.5, y + down as f32 + 0.5);
                if at != ground {
                    *counts.entry(at).or_default() += 1;
                }
            }
        }
        let (most, _) = (counts.into_iter())
            .max_by_key(|(_, count)| *count)
            .unwrap();
        hex(most)
    };
    assert_eq!(most(inline), band);
    assert_eq!(most(block), band);
    assert_eq!(most(inner), band);
}

/// Markdown's headings: drawn scaled, each level a step smaller, the
/// third at the text's size; drawn as text, every level at the text's size.
#[test]
fn markdown_headings_are_a_step_smaller_each_level_unless_drawn_as_text() {
    use horizon_components::markdown::{Headings, render};

    const SOURCE: &str = "# one\n\n## two\n\n### three\n\ntext\n";
    for (headings, step) in [(Headings::Scaled, true), (Headings::AsText, false)] {
        let app = open(|| render(SOURCE, headings, None));
        // Each one's computed font size.
        let sizes: Vec<f32> = ["h1", "h2", "h3", "p"]
            .into_iter()
            .map(|tag| {
                let id = tagged(&app, tag)[0];
                let document = app.document();
                let document = document.borrow();
                let styles = document.get_node(id).unwrap().primary_styles().unwrap();
                styles.get_font().font_size.computed_size().px()
            })
            .collect();
        if step {
            assert!(sizes[0] > sizes[1] && sizes[1] > sizes[2], "{sizes:?}");
            assert_eq!(sizes[2], sizes[3], "{sizes:?}");
        } else {
            assert!(sizes.iter().all(|size| *size == sizes[3]), "{sizes:?}");
        }
    }
}

/// A Markdown task is a box where the item's bullet would be, filled where
/// it is done, and no bracket is written.
#[test]
fn a_markdown_task_is_a_box_in_the_place_of_the_bullet() {
    use horizon_components::markdown::{Headings, render};

    let app = open(|| render("- [x] done\n- [ ] open\n- plain\n", Headings::Scaled, None));
    let items = tagged(&app, "li");
    let text = |id| {
        let document = app.document();
        let document = document.borrow();
        document.get_node(id).unwrap().text_content()
    };
    assert!(!text(items[0]).contains('['), "{}", text(items[0]));
    assert!(!text(items[1]).contains('['), "{}", text(items[1]));
    let boxes = all(&app, "task");
    assert_eq!(boxes.len(), 2);
    assert_eq!(all(&app, "done").len(), 2, "the done box and its item");
    // The tasks' text starts where the plain item's does.
    let starts: Vec<f32> = (items.iter())
        .map(|item| {
            let (x, _, _, _) = bounds(&app, *item);
            x
        })
        .collect();
    assert_eq!(starts[0], starts[2]);
    assert_eq!(starts[1], starts[2]);
    let (task_x, _, task_width, _) = bounds(&app, boxes[1]);
    assert!(
        task_x + task_width <= starts[2],
        "the box hangs before the text"
    );
    // The done box is filled; the open one is not.
    let color = painted(&app);
    let middle = |node| {
        let (x, y, width, height) = bounds(&app, node);
        color(x + 2., y + height / 2.)
            .iter()
            .copied()
            .zip(color(x + width / 2., y - 4.).iter().copied())
            .any(|(inside, outside)| inside != outside)
    };
    assert!(middle(boxes[0]));
    assert!(!middle(boxes[1]));
}

/// The elements of a tag on the page, in document order.
fn tagged(app: &App, tag: &str) -> Vec<NodeId> {
    let document = app.document();
    let document = document.borrow();
    let mut found = Vec::new();
    let mut next = vec![document.root_element().id];
    while let Some(id) = next.pop() {
        let node = document.get_node(id).unwrap();
        if node
            .element_data()
            .is_some_and(|element| &*element.name.local == tag)
        {
            found.push(id);
        }
        next.extend(node.children.iter().rev());
    }
    found
}

/// After a list in a Markdown list's item, the next item is as far from
/// it as any item is from the one before.
#[test]
fn the_item_after_a_nested_markdown_list_is_as_far_as_any_other() {
    use horizon_components::markdown::{Headings, render};

    let app = open(|| {
        render(
            "- one\n- two\n  - nested\n- three\n",
            Headings::Scaled,
            None,
        )
    });
    let items = tagged(&app, "li");
    // one, two, nested, three: the gap from one's bottom to two's top, and
    // from nested's bottom to three's top.
    let bottom = |id| {
        let (_, y, _, height) = bounds(&app, id);
        y + height
    };
    let top = |id| bounds(&app, id).1;
    let between = top(items[1]) - bottom(items[0]);
    let after_nested = top(items[3]) - bottom(items[2]);
    assert_eq!(after_nested, between);
}

/// What lays out a line of Markdown's text keeps the bytes of the source
/// it was drawn from: a paragraph, an item's text in a tight list, a code
/// block's code (without the line ending before its fence).
#[test]
fn markdown_text_keeps_where_in_the_source_it_is() {
    use horizon_components::markdown::{Headings, SOURCE, render};

    const TEXT: &str = "A **bold** one.\n\n- an item\n- another\n\n```rust\nuse x;\n```\n";
    let app = open(|| render(TEXT, Headings::Scaled, None));
    let document = app.document();
    let document = document.borrow();
    let mut kept = Vec::new();
    let mut next = vec![document.root_element().id];
    while let Some(id) = next.pop() {
        let node = document.get_node(id).unwrap();
        if let Some(element) = node.element_data()
            && let Some(at) = element.attr(horizon_ui::blitz_dom::LocalName::from(SOURCE))
        {
            let (start, end) = at.split_once('-').unwrap();
            let range = start.parse::<usize>().unwrap()..end.parse::<usize>().unwrap();
            kept.push((&TEXT[range], node.text_content()));
        }
        next.extend(node.children.iter().rev());
    }
    assert_eq!(
        kept,
        [
            // (A paragraph's bytes run to the end of its line.)
            ("A **bold** one.\n", "A bold one.".to_string()),
            ("an item", "an item".to_string()),
            ("another", "another".to_string()),
            ("```rust\nuse x;\n```", "use x;".to_string()),
        ]
    );
}

/// Markdown asked for its bare URLs tells the URLs written out in it,
/// whole: the emphasis inside one is its text, the emphasis round one is
/// not, an apostrophe within a word is its own, and its code has them too.
/// An explicit link is the author's, and only HTTP(S) is a link; one whose
/// text is not its target tells its target while the pointer is on it.
#[test]
fn markdown_bare_urls_are_links_where_they_are_written_out() {
    use horizon_components::markdown::{Headings, Links, render_with_bare_urls};

    const TEXT: &str = "See https://a.test/_draft_/report and https://a.test/O'Reilly.\n\n\
                        **https://a.test/strong** and *https://a.test/em*.\n\n\
                        `https://a.test/inline`\n\n\
                        ```\nhttps://a.test/code\n```\n\n\
                        [https://a.test/label](https://a.test/target) and \
                        [file](file:///tmp/one).\n\n\
                        [https://a.test/same](https://a.test/same)\n\n\
                        [a file](file:///opened/a.rs) ![held](data:image/png;base64,AAAA) \
                        ![chart](https://a.test/chart.png) ![](https://a.test/bare.png) \
                        ![local](file:///tmp/two.png)\n";
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = told.clone();
    let targets = Rc::new(RefCell::new(Vec::new()));
    let over = targets.clone();
    let app = open(move || {
        render_with_bare_urls(
            TEXT,
            Headings::Scaled,
            Links {
                open: Callback::new(move |url: String| heard.borrow_mut().push(url)),
                target: Callback::new(move |target: Option<String>| {
                    over.borrow_mut().push(target);
                }),
                also: Callback::new(|target: String| target.starts_with("file:///opened/")),
                image: Callback::new(|target: String| {
                    (target.starts_with("data:"))
                        .then(|| el("img").class("drawn").attr("src", target))
                }),
            },
        )
    });
    let links = all(&app, "link");
    let shown = {
        let document = app.document();
        let document = document.borrow();
        (links.iter())
            .map(|link| document.get_node(*link).unwrap().text_content())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown,
        [
            "https://a.test/_draft_/report",
            "https://a.test/O'Reilly",
            "https://a.test/strong",
            "https://a.test/em",
            "https://a.test/inline",
            "https://a.test/code",
            "https://a.test/label",
            "https://a.test/same",
            "a file",
            "chart",
            "https://a.test/bare.png",
        ]
    );
    // An image is what it is said to be drawn as, what it is called not
    // beside it; one that is not is a link by what it is called, or the
    // text it shows where its target is not opened.
    assert_eq!(all(&app, "drawn").len(), 1);
    let said = {
        let document = app.document();
        let document = document.borrow();
        document.root_element().text_content()
    };
    assert!(said.contains("local"), "{said}");
    // The pointer on each link in turn, then off them all: only the link
    // whose text is another URL than its target tells where it goes.
    for link in &links {
        let (x, y) = horizon_ui::testing::middle(&app, *link);
        horizon_ui::testing::move_to(&app, x, y);
    }
    horizon_ui::testing::move_to(&app, 1., 599.);
    assert_eq!(
        *targets.borrow(),
        [
            Some("https://a.test/target".to_string()),
            None,
            Some("file:///opened/a.rs".to_string()),
            None,
            Some("https://a.test/chart.png".to_string()),
            None,
        ]
    );
    for (index, link) in links.iter().enumerate() {
        click(&app, *link, 0.5, 0.5);
        assert_eq!(told.borrow().len(), index + 1, "the link {index}");
    }
    assert_eq!(
        *told.borrow(),
        [
            "https://a.test/_draft_/report",
            "https://a.test/O'Reilly",
            "https://a.test/strong",
            "https://a.test/em",
            "https://a.test/inline",
            "https://a.test/code",
            "https://a.test/target",
            "https://a.test/same",
            "file:///opened/a.rs",
            "https://a.test/chart.png",
            "https://a.test/bare.png",
        ]
    );
}

/// The parts of the source a highlight names are drawn in its class, cut
/// where the Markdown's own elements are; the later of two covering a
/// character wins.
#[test]
fn markdown_draws_the_highlighted_parts_of_the_source_in_their_class() {
    use horizon_components::markdown::{Headings, Highlight, render_highlighted};

    mod styles {
        horizon_ui::css_module! {"
            .hit { font-weight: 600; }
            .focus { font-style: italic; }
        "}
    }
    // "bold** wo": from inside the strong to inside the next word.
    const TEXT: &str = "a **bold** word";
    let app = open(|| {
        render_highlighted(
            TEXT,
            Headings::Scaled,
            None,
            &[
                Highlight {
                    source: 4..13,
                    classes: vec![styles::HIT],
                },
                Highlight {
                    source: 11..12,
                    classes: vec![styles::HIT, styles::FOCUS],
                },
            ],
        )
    });
    let text = |class| -> Vec<String> {
        let document = app.document();
        let document = document.borrow();
        (all(&app, class).into_iter())
            .map(|id| document.get_node(id).unwrap().text_content())
            .collect()
    };
    assert_eq!(text("hit"), ["bold", " ", "w", "o"]);
    assert_eq!(text("focus"), ["w"]);
}

/// A list numbered from another number than one starts from it.
#[test]
fn a_markdown_list_starts_from_its_first_number() {
    use horizon_components::markdown::{Headings, render};

    let app = open(|| render("3. three\n4. four\n", Headings::Scaled, None));
    let lists = tagged(&app, "ol");
    let document = app.document();
    let document = document.borrow();
    let list = document.get_node(lists[0]).unwrap().element_data().unwrap();
    assert_eq!(
        list.attr(horizon_ui::blitz_dom::LocalName::from("start")),
        Some("3")
    );
}

/// The elements under the page's root, in document order, each with its
/// attributes and its text, written `name[attribute=value ...] text`.
fn elements(app: &App) -> Vec<String> {
    let document = app.document();
    let document = document.borrow();
    let mut found = Vec::new();
    let mut next = vec![document.root_element().id];
    while let Some(id) = next.pop() {
        let node = document.get_node(id).unwrap();
        if let Some(element) = node.element_data() {
            let mut attributes: Vec<String> = (element.attrs.iter())
                .map(|attribute| format!("{}={}", attribute.name.local, attribute.value))
                .filter(|attribute| !attribute.starts_with("class="))
                .collect();
            attributes.sort();
            let own: String = (node.children.iter())
                .filter_map(|child| document.get_node(*child).unwrap().text_data())
                .map(|text| text.content.to_string())
                .collect();
            found.push(format!(
                "{}[{}] {own}",
                element.name.local,
                attributes.join(" ")
            ));
        }
        next.extend(node.children.iter().rev());
    }
    found
}

/// An icon an extension gives as an SVG's text is its shapes, made again
/// on the page: what draws them is kept, and nothing that runs, links or
/// loads, nor its own size.
#[test]
fn a_given_icon_is_its_shapes_and_nothing_else() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"
        viewBox="0 0 16 16" fill="currentColor" onload="x()">
        <title>Agent</title>
        <script>x()</script>
        <g transform="translate(1 1)">
          <circle cx="4" cy="4" r="3" stroke="currentColor"/>
          <a href="https://example.com"><path d="M0 0h1z"/></a>
        </g>
        <image href="https://example.com/x.png"/>
        <text x="8" y="12">A</text>
    </svg>"##;
    let app = open_with(|| GivenIcon(svg.to_string()).view().unwrap());
    let found: Vec<String> = (elements(&app).into_iter())
        .skip_while(|element| !element.starts_with("svg"))
        .take_while(|element| !element.starts_with("div"))
        .collect();
    assert_eq!(
        found,
        [
            "svg[fill=currentColor viewBox=0 0 16 16] ",
            "g[transform=translate(1 1)] ",
            "circle[cx=4 cy=4 r=3 stroke=currentColor] ",
            "text[x=8 y=12] A",
        ]
    );
    assert_eq!(GivenIcon("<html></html>".to_string()).view(), None);
    assert_eq!(GivenIcon("not an svg".to_string()).view(), None);
}

/// A badge at rest is a disc of its tone in the whole of its box; at work
/// it is a ring a size up, with a stroke and the ground inside.
#[test]
fn a_badge_at_rest_is_a_disc_of_its_tone_and_at_work_a_ring() {
    let badged = |turning: bool| {
        open(move || {
            BadgedIcon {
                icon: Icon::TerminalWindow.view(),
                badge: Accessor::value(Some(Badge {
                    tone: if turning { Tone::Info } else { Tone::Accent },
                    turning,
                })),
            }
            .view()
        })
    };
    let theme = Theme::built_in();
    let scheme = theme.scheme();
    let accent = [
        (scheme.accent >> 16) as u8,
        (scheme.accent >> 8) as u8,
        scheme.accent as u8,
    ];
    let ground = theme.terminal().background;

    // At rest: a 6px box, the tone across it, no rim of the ground.
    let app = badged(false);
    let dot = all(&app, "badge")[0];
    let (x, y, width, height) = bounds(&app, dot);
    assert_eq!((width, height), (6., 6.));
    let color = painted(&app);
    let tone = (0..6)
        .flat_map(|across| (0..6).map(move |down| (across, down)))
        .filter(|(across, down)| color(x + *across as f32 + 0.5, y + *down as f32 + 0.5) == accent)
        .count();
    assert!(tone >= 12, "{tone} of 36 pixels in the tone");

    // At work: a 9px ring, its middle the ground.
    let app = badged(true);
    let ring = all(&app, "badge")[0];
    let (x, y, width, height) = bounds(&app, ring);
    assert_eq!((width, height), (9., 9.));
    let color = painted(&app);
    assert_eq!(color(x + 4.5, y + 4.5), ground);
}

/// Paints the icons of the directory `HORIZON_ICONS_IN` names (an ACP
/// registry's, say) in rows, to the file `HORIZON_ICONS_OUT` names (a
/// PPM): a picture for a person to look at. Run by hand.
#[test]
#[ignore = "writes a picture for a person: set HORIZON_ICONS_IN and HORIZON_ICONS_OUT"]
fn paint_given_icons() {
    let directory = std::env::var_os("HORIZON_ICONS_IN").expect("HORIZON_ICONS_IN");
    let out = std::env::var_os("HORIZON_ICONS_OUT").expect("HORIZON_ICONS_OUT");
    let mut files: Vec<_> = (std::fs::read_dir(directory).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let sheet = [
        horizon_theme_css::CSS,
        ".icons { display: flex; flex-wrap: wrap; gap: 6px 12px; padding: 12px;
                  background: var(--background); color: var(--text);
                  font-family: var(--font-family); font-size: 11px; }
         .one { display: flex; align-items: center; gap: 4px; width: 200px; }",
    ]
    .concat();
    let app = App::new(900, 560, "Test", &sheet, move || {
        let icons = files.iter().fold(el("div").class("icons"), |icons, file| {
            let svg = std::fs::read_to_string(file).unwrap();
            let name = file.file_stem().unwrap().to_string_lossy().into_owned();
            let icon = GivenIcon(svg)
                .view()
                .unwrap_or_else(|| el("span").text("?"));
            icons.child(
                el("div")
                    .class("one")
                    .child(icon)
                    .child(el("span").text(name)),
            )
        });
        themed(Theme::of_this_machine, icons)
    });
    app.resolve();
    horizon_ui::testing::paint(&app).write_ppm(out);
}
