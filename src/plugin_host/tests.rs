use super::*;

#[test]
fn every_event_a_plugin_listens_for_is_one_the_layer_dispatches() {
    use horizon_ui::blitz_traits::events::DomEventKind;
    use std::str::FromStr;
    for name in EVENTS {
        assert!(DomEventKind::from_str(name).is_ok(), "{name}");
    }
}

#[test]
fn uses_names_an_interface_whole_or_one_thing_of_it() {
    let uses = Uses::new(vec![
        "workspace".to_string(),
        "session-control.show".to_string(),
    ])
    .unwrap();
    assert!(uses.allows("workspace", "workspace"));
    assert!(uses.allows("workspace", "set-cursor"));
    assert!(uses.allows("session-control", "show"));
    assert!(!uses.allows("session-control", "terminate"));
    assert!(!uses.allows("theme", "theme"));
    assert!(!Uses::default().allows("modal", "modal"));
    // What the host has not is refused, an interface or a thing of one.
    for name in [
        "clipboard",
        "sessions",
        "workspace.focus",
        "session-control.show.now",
    ] {
        assert!(Uses::new(vec![name.to_string()]).is_err(), "{name}");
    }
}

/// What the host says of a component written as text.
fn offered_to(name: &str, component: &str) -> Result<(), String> {
    let file = std::env::temp_dir().join(format!(
        "horizon-offered-{name}-{}.wasm",
        std::process::id()
    ));
    std::fs::write(&file, wat::parse_str(component).unwrap()).unwrap();
    let compiled = compile(&file);
    let _ = std::fs::remove_file(&file);
    offered(&compiled.unwrap_or_else(|error| panic!("{error}")), &[])
}

#[test]
fn what_a_component_imports_is_held_to_what_the_host_offers() {
    // Less than is offered: one function of one interface.
    let fewer = r#"(component
        (import "horizon:ui/desktop" (instance
            (export "open-url" (func (param "url" string))))))"#;
    assert_eq!(offered_to("fewer", fewer), Ok(()));

    // A function the host has with another type.
    let retyped = r#"(component
        (import "horizon:ui/desktop" (instance
            (export "open-url" (func (param "url" u32))))))"#;
    let said = offered_to("retyped", retyped).unwrap_err();
    assert!(said.contains("`open-url` has the wrong type"), "{said}");
    assert!(said.contains("expected `string` found `u32`"), "{said}");

    // A function the host does not have, and an interface it does not.
    let missing = r#"(component
        (import "horizon:ui/desktop" (instance
            (export "open-elsewhere" (func (param "url" string))))))"#;
    let said = offered_to("missing", missing).unwrap_err();
    assert!(said.contains("open-elsewhere"), "{said}");
    let unknown = r#"(component
        (import "horizon:ui/no-such" (instance
            (export "anything" (func)))))"#;
    let said = offered_to("unknown", unknown).unwrap_err();
    assert!(said.contains("horizon:ui/no-such"), "{said}");
}
