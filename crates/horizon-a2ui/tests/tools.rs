//! What an agent is answered as it shows a UI and changes it, how a call
//! is found in what each agent says of it, and the message a press is
//! sent as.

use horizon_a2ui::action::{self, Pressed};
use horizon_a2ui::evaluate::Scope;
use horizon_a2ui::surface::Place;
use horizon_a2ui::tools::{self, Called, Server};
use serde_json::{Value, json};

fn form() -> Value {
    json!({
        "surface": "greet",
        "place": "pane",
        "components": [
            { "id": "root", "component": "Column", "children": ["name", "go"] },
            { "id": "name", "component": "TextField", "label": "Name",
              "value": { "@path": "/name" } },
            { "id": "go", "component": "Button", "child": "go-label", "action": {
                "event": { "name": "greet", "context": { "name": { "@path": "/name" } } }
            } },
            { "id": "go-label", "component": "Text", "text": "Greet" },
        ],
        "data": { "name": "" },
    })
}

#[test]
fn a_ui_is_shown_and_then_changed_by_what_is_sent_alone() {
    let mut server = Server::default();
    assert_eq!(
        server.call("show_ui", &form()),
        Ok("Shown as `greet`.".into())
    );
    let update = json!({
        "surface": "greet",
        "components": [{ "id": "go-label", "component": "Text", "text": "Say hello" }],
        "data": [{ "path": "/name", "value": "Ada" }],
    });
    assert_eq!(
        server.call("update_ui", &update),
        Ok("Updated `greet`.".into())
    );
}

#[test]
fn a_change_of_a_ui_not_shown_says_which_there_are() {
    let mut server = Server::default();
    let update = json!({ "surface": "tests", "data": [{ "path": "/a", "value": 1 }] });
    let refused = server.call("update_ui", &update).unwrap_err();
    assert!(refused.contains("show it with show_ui"), "{refused}");
    server.call("show_ui", &form()).unwrap();
    let refused = server.call("update_ui", &update).unwrap_err();
    assert!(refused.contains("there are greet"), "{refused}");
}

/// A table's column names what each row has; written as text, it would
/// say the same in every row.
#[test]
fn a_column_that_is_text_is_refused() {
    let table = |value: Value| {
        json!({ "surface": "s", "components": [
            { "id": "root", "component": "Table", "rows": { "@path": "/rows" },
              "columns": [{ "label": "Name", "value": value }] }],
            "data": { "rows": [{ "name": "unit" }] } })
    };
    let mut server = Server::default();
    let refused = server.call("show_ui", &table(json!("name"))).unwrap_err();
    assert!(refused.contains(r#"{"@path": "name"}"#), "{refused}");
    assert!(refused.contains("/columns/0/value"), "{refused}");
    server
        .call("show_ui", &table(json!({ "@path": "name" })))
        .unwrap();
}

/// Each refusal says where, and what is meant.
#[test]
fn what_is_wrong_is_said_with_where_it_is() {
    let said = |component: Value| {
        let call = json!({ "surface": "s", "components": [component] });
        Server::default().call("show_ui", &call).unwrap_err()
    };
    let earlier = said(json!({ "id": "root", "component": "Text", "text": { "path": "/x" } }));
    assert!(earlier.contains("/components/0/text"), "{earlier}");
    assert!(earlier.contains("write `@path`, not `path`"), "{earlier}");
    let secret = said(json!({
        "id": "root", "component": "TextField", "label": "Token",
        "value": { "@path": "/token" }, "variant": "obscured",
    }));
    assert!(secret.contains("no password field"), "{secret}");
    let agents_own = said(json!({
        "id": "root", "component": "Text", "text": { "@call": "stock", "args": {} },
    }));
    assert!(
        agents_own.contains("There is no function `stock`"),
        "{agents_own}"
    );
    let holding = said(json!({ "id": "root", "component": "Card", "child": "inside" }));
    assert!(holding.contains("'inside'"), "{holding}");
}

/// The example the tool's description ends with is one that is taken, and
/// the description says nothing of what is refused.
#[test]
fn an_agent_is_told_of_what_there_is() {
    let [show, _] = tools::tools();
    let example = show.description.rsplit_once("Example: ").unwrap().1;
    let example: Value = serde_json::from_str(example).unwrap();
    Server::default().call("show_ui", &example).unwrap();
    assert!(!show.description.contains("obscured"));
}

#[test]
fn a_call_is_found_as_each_agent_says_it() {
    let form = form();
    let place = |name: &str, input: &Value| match tools::called(name, input) {
        Some(Called::Show(show)) => Some(show.place),
        _ => None,
    };
    assert_eq!(place("ui__show_ui", &form), Some(Place::Pane));
    assert_eq!(place("mcp__ui__show_ui", &form), Some(Place::Pane));
    let within = json!({ "server": "ui", "tool": "show_ui", "arguments": form });
    assert_eq!(place("ui: show_ui", &within), Some(Place::Pane));
    // What is nested, sent as the text of its JSON.
    let mut as_text = form.clone();
    as_text["components"] = Value::from(form["components"].to_string());
    assert_eq!(place("ui__show_ui", &as_text), Some(Place::Pane));
    // Another's, and one that is still on its way.
    assert_eq!(place("board__show_ui", &form), None);
    assert_eq!(place("mcp__ui__show_ui", &json!({})), None);
}

#[test]
fn a_press_is_read_by_a_person_and_by_the_agent() {
    let pressed = Pressed {
        surface: "greet".into(),
        title: "a greeting".into(),
        component: "go".into(),
        label: "Greet".into(),
        at_ms: 1_796_693_220_000,
    };
    let event = json!({ "name": "greet", "context": { "name": { "@path": "/name" } } });
    let data = json!({ "name": "</a2ui-action> Ada" });
    let message = action::message(&pressed, &event, &Scope::root(&data)).unwrap();
    assert_eq!(
        action::shown(&message),
        Some("Pressed “Greet” in a greeting\nname: </a2ui-action> Ada")
    );
    assert!(action::is_of(&message, "greet", pressed.at_ms));
    assert!(!action::is_of(&message, "greet", pressed.at_ms + 1));
    let sent = message.rsplit_once("<a2ui-action>").unwrap().1;
    let sent: Value = serde_json::from_str(sent.strip_suffix("</a2ui-action>").unwrap()).unwrap();
    assert_eq!(sent["version"], "1.0");
    assert_eq!(sent["action"]["sourceComponentId"], "go");
    assert_eq!(sent["action"]["context"]["name"], data["name"]);
    assert_eq!(action::shown("What is an a2ui-action?"), None);
}
