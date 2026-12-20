//! The address, and the element the program draws.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use horizon_components::Field;
use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::guest::bindings::horizon::ui::{drawing::Drawing, process, settings};
use horizon_ui::{Callback, Component, El, el, signal};
use keyboard_types::{Key, NamedKey};
use serde_json::{Value, json};

mod styles {
    horizon_ui::css_module! {"
        .web { display: flex; flex-direction: column; width: 100%; height: 100%; }
        .bar { flex: none; display: flex; gap: var(--u8); padding: var(--u8); }
        .address { flex: 1; min-width: 0; }
        .said { flex: none; color: var(--text-muted); }
        .page { flex: 1; min-height: 0; outline: none; }
    "}
}

/// The program that draws the page, where the settings name none.
const PROGRAM: &str = "horizon-web-engine";

/// The command the settings name the program by (`program`).
fn program() -> Vec<String> {
    let (own, _) = settings::settings();
    let own: Value = serde_json::from_str(&own).unwrap_or_default();
    let named: Vec<String> = (own["program"].as_array().into_iter().flatten())
        .filter_map(|word| word.as_str().map(str::to_string))
        .collect();
    match named.is_empty() {
        true => vec![PROGRAM.to_string()],
        false => named,
    }
}

/// What is typed as an address, as a URL.
fn url_of(typed: &str) -> String {
    let typed = typed.trim();
    match typed.contains("://") || typed.starts_with("about:") {
        true => typed.to_string(),
        false => format!("https://{typed}"),
    }
}

/// The view of the page at `url`: `on_url` is told where it has gone.
pub(crate) fn page(url: String, on_url: Callback<String>) -> El {
    let (address, set_address) = signal(url.clone());
    // Where the page is; and whether another address is being typed.
    let (at, set_at) = signal(url.clone());
    let typing = Rc::new(Cell::new(false));
    let (title, set_title) = signal(String::new());
    let (said, set_said) = signal("starting".to_string());
    let page = el("div").class(styles::PAGE);
    let drawing = Rc::new(RefCell::new(None::<Drawing>));

    let (drawn, typed_over) = (drawing.clone(), typing.clone());
    horizon_ui::guest::spawn(async move {
        // (Held while the view is there: let go of, the program ends.)
        let process = match process::start("web".to_string(), program(), false).await {
            Ok(process) => process,
            Err(error) => return set_said.set(error),
        };
        let made = Drawing::new(page.0.as_u64(), &process);
        let mut told = made.told();
        if !url.is_empty() {
            made.tell(&json!({ "go": url_of(&url) }).to_string());
        }
        *drawn.borrow_mut() = Some(made);
        set_said.set(String::new());
        while let Some(words) = told.next().await {
            let Ok(words) = serde_json::from_str::<Value>(&words) else {
                continue;
            };
            let text = |name: &str| words[name].as_str().unwrap_or_default().to_string();
            let now = text("url");
            if !now.is_empty() && now != at.get_untracked() {
                if !typed_over.get() {
                    set_address.set(now.clone());
                }
                set_at.set(now.clone());
                on_url.run(now);
            }
            set_title.set(text("title"));
            set_said.set(
                match (words["loading"].as_bool(), words["error"].as_str()) {
                    (_, Some(error)) => error.to_string(),
                    (Some(true), None) => "loading".to_string(),
                    _ => String::new(),
                },
            );
        }
        set_said.set("the program that draws the page has ended".to_string());
        drop(process);
    });

    let typed = el("input").attr("type", "text");
    let (typed_on, left, gone) = (typing.clone(), typing.clone(), typing);
    typed.on("focusout", move |_| left.set(false));
    typed.on("keydown", move |event| {
        if let DomEventData::KeyDown(key) = &event.data
            && key.key == Key::Named(NamedKey::Enter)
            && !key.is_composing
            && let Some(drawing) = &*drawing.borrow()
        {
            gone.set(false);
            let url = url_of(&address.get_untracked());
            drawing.tell(&json!({ "go": url }).to_string());
            page.focus();
        }
    });
    let field = Field {
        input: typed,
        prompt: None,
        value: Some(address),
        on_input: Some(Callback::new(move |now| {
            typed_on.set(true);
            set_address.set(now);
        })),
        rows: None,
    };
    el("div")
        .class(styles::WEB)
        .child(
            el("div")
                .class(styles::BAR)
                .child(field.view().class(styles::ADDRESS))
                .child(el("div").class(styles::SAID).text(move || said.get())),
        )
        .child(page)
        .title(move || match title.get() {
            title if title.is_empty() => at.get(),
            title => title,
        })
}
