//! The views, by name.

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::reactive_graph::signal::{WriteSignal, signal};
use horizon_ui::reactive_graph::traits::{Get, GetUntracked, Set, Update};
use horizon_ui::{El, dispatched, each_layout, el, relayout, stop_propagation};
use keyboard_types::Key;

pub const NAMES: [&str; 12] = [
    "agent",
    "program",
    "terminated",
    "rows",
    "selection",
    "over",
    "stuck",
    "sessions",
    "calls",
    "tally",
    "tally-dropped",
    "added",
];

pub fn view(name: &str) -> Option<El> {
    match name {
        "rows" => Some(rows()),
        "selection" => Some(selection()),
        "over" => Some(over()),
        "tally" | "tally-dropped" | "added" => Some(provided(name)),
        "program" => Some(program()),
        "agent" => Some(agent()),
        // What the provider's hosted sessions were terminated.
        "terminated" => Some(el("div").text(&format!(
            "terminated {}",
            crate::fixture::horizon_ext::fixture_provider::counter::terminated().join(" ")
        ))),
        // Runs one of the fixture's own functions apart from the view.
        "calls" => {
            let note = horizon_ui::guest::wave_string("a \"quoted\" note");
            let said = match horizon_ui::guest::call("wait-for-focus", &[note]) {
                Ok(()) => "called".to_string(),
                Err(error) => error,
            };
            Some(el("div").text(&said))
        }
        // The sessions, which the manifest does not say it uses.
        "sessions" => {
            let sessions = horizon_ui::guest::bindings::horizon::ui::sessions::all();
            Some(el("div").text(&format!("{} sessions", sessions.len())))
        }
        // Never comes back: what the host's limit on a call is for.
        "stuck" => {
            let mut turns = 0u64;
            loop {
                turns = std::hint::black_box(turns.wrapping_add(1));
            }
        }
        _ => None,
    }
}

mod styles {
    horizon_ui::css_module! {"
        .rows { display: flex; flex-direction: column; height: 100%; outline: none;
            .row { display: flex; padding: var(--u4) var(--u8);
                .title { flex: 1; }
                .tail { flex: none; color: var(--text-muted); }
            }
            .row.selected { background: var(--selection); }
            .row.carried { opacity: 0.5; }
            .row.under { background: var(--surface-raised); }
        }
    "}
}

/// Three rows: the keys and a click move which is selected, and a row
/// pressed and carried marks the row the pointer is over, which it asks
/// the page for. Its sheet comes with it: a row is one line, its tail at
/// the far end from its title.
fn rows() -> El {
    let (selected, set_selected) = signal(0usize);
    let (carried, set_carried) = signal(None::<usize>);
    let (under, set_under) = signal(None::<usize>);
    let root = el("div").class(styles::ROWS).attr("tabindex", "0");
    let mut elements = Vec::new();
    for (index, title) in ["first", "second", "third"].into_iter().enumerate() {
        let row = el("div")
            .class(styles::ROW)
            .class_dyn(move || {
                (
                    (selected.get() == index).then_some(styles::SELECTED),
                    (carried.get() == Some(index)).then_some(styles::CARRIED),
                    (under.get() == Some(index)).then_some(styles::UNDER),
                )
            })
            .child(el("span").class(styles::TITLE).text(title))
            .child(el("span").class(styles::TAIL).text("tail"))
            .on("click", move |_| set_selected.set(index))
            .on("pointerdown", move |_| set_carried.set(Some(index)));
        elements.push(row);
        root.child(row);
    }
    let last = elements.len() - 1;
    root.on("keydown", move |event| {
        let DomEventData::KeyDown(key) = &event.data else {
            return;
        };
        match &key.key {
            Key::Character(character) if character == "j" => {
                set_selected.update(|selected| *selected = (*selected + 1).min(last));
            }
            Key::Character(character) if character == "k" => {
                set_selected.update(|selected| *selected = selected.saturating_sub(1));
            }
            _ => {}
        }
    })
    .on("pointermove", move |event| {
        let DomEventData::PointerMove(pointer) = &event.data else {
            return;
        };
        if carried.get_untracked().is_none() {
            return;
        }
        let (x, y) = (pointer.page_x(), pointer.page_y());
        let elements = elements.clone();
        // What is under the pointer, asked of the page once the event is
        // done with.
        dispatched(move |page| {
            let hit = page.under(x, y);
            set_under.set(elements.iter().position(|row| hit.contains(row)));
        });
    })
    .on("pointerup", move |_| {
        set_carried.set(None);
        set_under.set(None);
    })
}

/// Words, and what is selected of them said back: what a guest hears of
/// the page's selection.
fn selection() -> El {
    let (said, set_said) = signal(String::new());
    each_layout(move |page| {
        let selected: String = (page.selection().into_iter())
            .filter_map(|(element, start, end)| {
                let text = page.inline_text(element)?;
                text.get(start..end).map(str::to_string)
            })
            .collect();
        if selected != said.get_untracked() {
            set_said.set(selected);
            relayout();
        }
    });
    let root = el("div");
    root.child(el("p").class("words").text("Some words to select"))
        .child(el("p").class("said").text_dyn(move || said.get()))
}

thread_local! {
    /// How many times a view put over the workspace was let go of, as the
    /// pane's view says it.
    static TAKEN: std::cell::Cell<Option<WriteSignal<usize>>> = const { std::cell::Cell::new(None) };
}

/// Says how many times the view its pane's command puts over the
/// workspace ([`show_over`]) has been taken away.
fn over() -> El {
    let (taken, set_taken) = signal(0usize);
    TAKEN.set(Some(set_taken));
    el("div")
        .attr("tabindex", "0")
        .text_dyn(move || match taken.get() {
            0 => "nothing over".to_string(),
            taken => format!("taken away {taken}"),
        })
        .focus()
}

/// Puts a view over the workspace, which `c` takes away; let go of, it is
/// counted.
/// Puts `words` over the workspace; Escape takes them away.
pub fn show_words_over(words: &str) {
    let words = words.to_string();
    horizon_ui::guest::modal(move |_| el("div").attr("tabindex", "0").text(&words).focus());
}

pub fn show_over() {
    let taken = TAKEN.get();
    horizon_ui::guest::modal(move |close| {
        if let Some(taken) = taken {
            horizon_ui::reactive_graph::owner::on_cleanup(move || {
                taken.update(|taken| *taken += 1)
            });
        }
        el("div")
            .attr("tabindex", "0")
            .text("over the workspace")
            .on("keydown", move |event| {
                if let DomEventData::KeyDown(key) = &event.data
                    && key.key == Key::Character("c".into())
                {
                    close.close();
                    stop_propagation();
                }
            })
            .focus()
    });
}

thread_local! {
    /// The tally a pane of `tally` holds, for as long as the pane is there.
    static TALLY: std::cell::RefCell<Option<counter::Tally>> = const { std::cell::RefCell::new(None) };
}

use crate::fixture::horizon_ext::fixture_provider::counter;

/// What another extension provides (`plugins/fixture-provider`), used:
/// `tally` holds a tally it added 2 to, `tally-dropped` lets go of one and
/// asks how many are held, and `added` waits for a tally to be added to.
fn provided(name: &str) -> El {
    let (said, set_said) = signal(String::new());
    match name {
        "tally" => {
            let tally = counter::open();
            set_said.set(format!("tally {}", tally.add(2)));
            TALLY.with_borrow_mut(|held| *held = Some(tally));
        }
        "tally-dropped" => {
            let tally = counter::open();
            tally.add(1);
            drop(tally);
            set_said.set(format!("held {} after the drop", counter::held()));
        }
        _ => {
            set_said.set("waiting".to_string());
            horizon_ui::guest::spawn(async move {
                let added = counter::added().await;
                set_said.set(format!("added {added}"));
            });
        }
    }
    el("div").text_dyn(move || said.get())
}

/// The agent's program, started: a line sent to it, and what it wrote
/// back, as the test's program (`cat`) writes back what it is sent.
fn program() -> El {
    use horizon_ui::guest::bindings::horizon::ui::agent_program;
    let (said, set_said) = signal("starting".to_string());
    match agent_program::start() {
        Ok(process) => {
            process.send("{\"jsonrpc\":\"2.0\",\"method\":\"hello\"}");
            horizon_ui::guest::spawn(async move {
                let heard = process.receive().await;
                set_said.set(format!("heard {}", heard.unwrap_or_default()));
            });
        }
        Err(error) => set_said.set(error),
    }
    el("div").text_dyn(move || said.get())
}

thread_local! {
    /// The agent session a pane of `agent` holds.
    static SESSION: std::cell::RefCell<Option<crate::fixture::horizon_ext::agent::sessions::Session>> =
        const { std::cell::RefCell::new(None) };
}

/// An agent session, started through the agent extension: its id, and how
/// many messages the agent has sent for it since it was prompted.
fn agent() -> El {
    use crate::fixture::horizon_ext::agent::sessions;
    let (said, set_said) = signal("starting".to_string());
    horizon_ui::guest::spawn(async move {
        let start = sessions::SessionStart {
            directory: "/tmp".to_string(),
            instructions: None,
            read_only_tools: true,
        };
        let session = match sessions::start(start).await {
            Ok(session) => session,
            Err(error) => return set_said.set(format!("refused {error}")),
        };
        let id = session.id();
        let _ = session.messages();
        session.prompt("hello");
        let mut heard = 0;
        set_said.set(format!("session {id} heard {heard}"));
        loop {
            session.changed().await;
            heard += session.messages().len();
            set_said.set(format!("session {id} heard {heard}"));
            if heard > 0 {
                break;
            }
        }
        SESSION.with_borrow_mut(|held| *held = Some(session));
    });
    el("div").text_dyn(move || said.get())
}
