//! The views, by name.

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::{El, dispatched, el, stop_propagation};
use horizon_ui::{Setter, signal};
use keyboard_types::Key;

pub const NAMES: [&str; 27] = [
    "heard",
    "opener",
    "fetched",
    "fetched-elsewhere",
    "credentialed",
    "credentialed-elsewhere",
    "agent",
    "agent-other",
    "program",
    "terminated",
    "rows",
    "selection",
    "over",
    "stuck",
    "control",
    "trapped",
    "themed",
    "job",
    "tally",
    "tally-dropped",
    "added",
    "tail",
    "pair",
    "pasted",
    "summed",
    "drawn-in-background",
    "settings",
];

pub fn view(name: &str) -> Option<El> {
    match name {
        "heard" => Some(heard()),
        "rows" => Some(rows()),
        "selection" => Some(selection()),
        "over" => Some(over()),
        "tail" => Some(tail()),
        "pair" => Some(pair()),
        "pasted" => Some(pasted()),
        "tally" | "tally-dropped" | "added" => Some(provided(name)),
        "summed" | "drawn-in-background" => Some(in_background(name)),
        "settings" => Some(settings()),
        "program" => Some(program()),
        // What a host the manifest names gives, and one it does not.
        "fetched" => Some(fetched("https://first.example/thing")),
        "fetched-elsewhere" => Some(fetched("https://elsewhere.example/thing")),
        // A request sent with a key put on it by the credentials
        // extension, to a host it has a key of and to one it has none of.
        "credentialed" => Some(credentialed("https://api.example/ask")),
        "credentialed-elsewhere" => Some(credentialed("https://elsewhere.example/ask")),
        "agent" => Some(agent(None)),
        // A session of the agent the settings name `other`.
        "agent-other" => Some(agent(Some("other"))),
        // What the provider's hosted sessions were terminated.
        "terminated" => Some(el("div").text(format!(
            "terminated {}",
            crate::fixture::horizon_ext::fixture_provider::counter::terminated().join(" ")
        ))),
        // A job of the fixture's, apart from the view.
        "job" => {
            horizon_ui::guest::job(wait_for_another_session());
            Some(el("div").text("job started"))
        }
        // A session shown, which whoever shows it may not give it.
        "control" => {
            horizon_ui::guest::bindings::horizon::ui::session_control::show("none");
            Some(el("div").text("shown"))
        }
        // A page opened by the view itself, which the shell refuses, and
        // one opened as its person presses the button.
        "opener" => {
            horizon_ui::guest::open_url("https://by-itself.example/");
            Some(
                el("div").child(el("button").class("open").text("open").on("click", |_| {
                    horizon_ui::guest::open_url("https://by-press.example/")
                })),
            )
        }
        // The theme, which its manifest does not say it changes.
        "themed" => {
            horizon_ui::guest::bindings::horizon::ui::theme::path();
            Some(el("div").text("themed"))
        }
        // A node named that is not its own: the host traps it.
        "trapped" => {
            horizon_ui::guest::bindings::horizon::ui::document::set_text(u64::MAX, "trapped");
            Some(el("div").text("shown"))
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
            .row.under { background: var(--hover); }
        }
        .tail-box { display: flex; flex-direction: column; height: 100%; outline: none; }
        .scroller { flex: 1; overflow-y: auto; }
        .heard { width: 200px; height: 100px; }
        .pasted { display: flex; flex-direction: column; }
        .elsewhere { height: 20px; }
        .field { height: 20px; }
    "}
}

/// An image pasted into the field it takes, as it was handed over: its
/// MIME type and its bytes in hex. `elsewhere` is an element that takes
/// the focus instead, taking no image.
fn pasted() -> El {
    let (said, set_said) = signal(String::new());
    let field = el("div")
        .class(styles::FIELD)
        .attr("tabindex", "0")
        .text(move || said.get())
        .on_paste_image(move |image| {
            let hex: String = (image.bytes.iter().flatten())
                .map(|byte| format!("{byte:02x}"))
                .collect();
            set_said.set(format!("{} {hex}", image.mime_type));
        });
    el("div").class(styles::PASTED).child(field.focus()).child(
        el("div")
            .class(styles::ELSEWHERE)
            .attr("tabindex", "0")
            .text("elsewhere"),
    )
}

/// Two boxes as wide as each other, whose sizes the view follows: `j`
/// widens both. Said below is the width each was last seen at, and how
/// many times the view saw them apart -- which it would if the sizes of
/// one layout reached it in two runs of its effects.
fn pair() -> El {
    let (width, set_width) = signal(100u32);
    let boxed = move || {
        el("div")
            .style("width", move || format!("{}px", width.get()))
            .style("height", "10px")
    };
    let (one, two) = (boxed(), boxed());
    let (one_size, two_size) = (one.size(), two.size());
    let (apart, set_apart) = signal(0u32);
    horizon_ui::effect(move |_: Option<()>| {
        if let (Some((one, _)), Some((two, _))) = (one_size.get(), two_size.get())
            && one != two
        {
            set_apart.update(|apart| *apart += 1);
        }
    });
    el("div")
        .attr("tabindex", "0")
        .on("keydown", move |event| {
            if let DomEventData::KeyDown(key) = &event.data
                && key.key == Key::Character("j".into())
            {
                set_width.update(|width| *width += 100);
                stop_propagation();
            }
        })
        .child(one)
        .child(two)
        .child(el("div").text(move || {
            let seen = |size: Option<(f64, f64)>| size.map_or(0., |(width, _)| width);
            format!(
                "widths {:.0} {:.0} apart {}",
                seen(one_size.get()),
                seen(two_size.get()),
                apart.get()
            )
        }))
}

/// Lines in a box kept at its end, and below it how far the box is
/// scrolled of how far it can be: `j` adds lines.
fn tail() -> El {
    let (lines, set_lines) = signal(60usize);
    let scroller = el("div").class(styles::SCROLLER).children(
        horizon_ui::Accessor::from(move || (0..lines.get()).collect::<Vec<_>>())
            .map_keyed(|line| el("div").text(format!("line {}", line.get_untracked()))),
    );
    let scrolled = scroller.scrolled();
    horizon_ui::effect(move |_: Option<()>| {
        if let Some((at, end)) = scrolled.get()
            && at < end
        {
            scroller.scroll_to(0., end);
        }
    });
    el("div")
        .class(styles::TAIL_BOX)
        .attr("tabindex", "0")
        .on("keydown", move |event| {
            if let DomEventData::KeyDown(key) = &event.data
                && key.key == Key::Character("j".into())
            {
                set_lines.update(|lines| *lines += 60);
                stop_propagation();
            }
        })
        .child(scroller)
        .child(el("div").text(move || match scrolled.get() {
            Some((at, end)) => format!("scrolled {at:.0} of {end:.0}"),
            None => "not laid out".to_string(),
        }))
}

/// Three rows: the keys and a click move which is selected, and a row
/// What a box hears of a wheel turned and a press on it, from the data
/// of the events alone: how far the wheel was turned, and where in the
/// box it was pressed.
fn heard() -> El {
    let (said, set_said) = signal(String::new());
    el("div")
        .class(styles::HEARD)
        .text(move || said.get())
        .on("wheel", move |event| {
            if let DomEventData::Wheel(wheel) = &event.data {
                let (x, y) = wheel.delta.to_pixels(1.);
                set_said.set(format!("wheel {x} {y}"));
            }
        })
        .on("pointerdown", move |event| {
            if let DomEventData::PointerDown(pointer) = &event.data {
                let (x, y) = (pointer.element.x.round(), pointer.element.y.round());
                set_said.set(format!("pressed {x} {y}"));
            }
        })
}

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
            .class(move || {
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
    let selection = horizon_ui::guest::selection();
    let said = move || {
        (selection.get().into_iter())
            .filter_map(|selected| {
                (selected
                    .text
                    .get(selected.start as usize..selected.end as usize))
                .map(str::to_string)
            })
            .collect::<String>()
    };
    let root = el("div");
    root.child(el("p").class("words").text("Some words to select"))
        .child(el("p").class("said").text(said))
}

thread_local! {
    /// How many times a view put over the workspace was let go of, as the
    /// pane's view says it.
    static TAKEN: std::cell::Cell<Option<Setter<usize>>> = const { std::cell::Cell::new(None) };
}

/// Says how many times the view its pane's command puts over the
/// workspace ([`show_over`]) has been taken away.
fn over() -> El {
    let (taken, set_taken) = signal(0usize);
    TAKEN.set(Some(set_taken));
    el("div")
        .attr("tabindex", "0")
        .text(move || match taken.get() {
            0 => "nothing over".to_string(),
            taken => format!("taken away {taken}"),
        })
        .focus()
}

/// Puts a view over the workspace, which `c` takes away; let go of, it is
/// counted.
/// Done once the keys have gone to a session, and from it to another.
async fn wait_for_another_session() {
    let (now, mut changes) = horizon_ui::guest::bindings::horizon::ui::workspace::workspace();
    let mut first = None;
    let mut at = Some(now);
    while let Some(now) = at {
        if let Some(focus) = now.focus {
            match &first {
                None => first = Some(focus),
                Some(first) if *first != focus => return,
                Some(_) => {}
            }
        }
        at = changes.next().await;
    }
}

/// Puts `words` over the workspace; Escape takes them away.
pub fn show_words_over(words: &str) {
    let words = words.to_string();
    horizon_ui::guest::modal(move |_| el("div").attr("tabindex", "0").text(&words).focus());
}

pub fn show_over() {
    let taken = TAKEN.get();
    horizon_ui::guest::modal(move |close| {
        if let Some(taken) = taken {
            horizon_ui::on_cleanup(move || taken.update(|taken| *taken += 1));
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
            // (Held for as long as the pane's view is.)
            horizon_ui::on_cleanup(move || drop(tally));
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
    el("div").text(move || said.get())
}

/// What the fixture's second instance answers (`background`), awaited:
/// `summed` says a sum worked out there over 600 ms without a pause, and
/// `drawn-in-background` has it make an element, which it cannot.
fn in_background(name: &str) -> El {
    use crate::fixture::{draw, sum};
    let (said, set_said) = signal("waiting".to_string());
    let summed = name == "summed";
    horizon_ui::guest::spawn(async move {
        match summed {
            true => set_said.set(match sum(10, 600).await {
                Ok(summed) => format!("summed {} of {}", summed.sum, summed.of.len()),
                Err(error) => error,
            }),
            false => {
                draw().await;
                set_said.set("drawn".to_string());
            }
        }
    });
    el("div").text(move || said.get())
}

/// The default agent's program, started as a process: a line written to
/// it, and what it wrote back, as the test's program (`cat`) writes back
/// what it is sent.
fn program() -> El {
    use horizon_ui::guest::bindings::horizon::ui::{agent_program, process};
    let (said, set_said) = signal("starting".to_string());
    let default = agent_program::own_agent();
    horizon_ui::guest::spawn(async move {
        let Some(default) = default else {
            return set_said.set("no agent".to_string());
        };
        let process = match process::start(default.name, default.command, true).await {
            Ok(process) => process,
            Err(error) => return set_said.set(error),
        };
        let (mut input, written) = horizon_ui::guest::bindings::wit_stream::new::<u8>();
        process.write(written);
        let mut output = process.read();
        let line = b"{\"jsonrpc\":\"2.0\",\"method\":\"hello\"}\n".to_vec();
        input.write_all(line).await;
        let mut heard = Vec::new();
        while !heard.ends_with(b"\n") {
            let (_, bytes) = output.read(Vec::with_capacity(1024)).await;
            if bytes.is_empty() {
                return set_said.set("ended".to_string());
            }
            heard.extend(bytes);
        }
        let heard = String::from_utf8_lossy(&heard);
        set_said.set(format!("heard {}", heard.trim_end()));
    });
    el("div").text(move || said.get())
}

/// What `url` names, fetched: its body as text, or why there is none.
fn fetched(url: &'static str) -> El {
    let (said, set_said) = signal("fetching".to_string());
    horizon_ui::guest::spawn(async move {
        let mut body = match horizon_ui::guest::fetch::get(url).await {
            Ok(body) => body,
            Err(error) => return set_said.set(format!("not fetched: {error}")),
        };
        let mut all = Vec::new();
        loop {
            let (_, bytes) = body.read(Vec::with_capacity(1024)).await;
            if bytes.is_empty() {
                break;
            }
            all.extend(bytes);
        }
        set_said.set(format!("fetched {}", String::from_utf8_lossy(&all)));
    });
    el("div").text(move || said.get())
}

/// What a POST to `url` is answered with, sent by the credentials
/// extension with the key of its host: the status and the body, or why
/// it was not sent.
fn credentialed(url: &'static str) -> El {
    use crate::fixture::horizon_ext::credentials::http;
    let (said, set_said) = signal("sending".to_string());
    horizon_ui::guest::spawn(async move {
        let request = http::Request {
            method: "POST".to_string(),
            url: url.to_string(),
            headers: vec![("content-type".to_string(), "text/plain".to_string())],
            body: "question".to_string(),
        };
        set_said.set(match http::send(request).await {
            Ok(answer) => format!("answered {} {}", answer.status, answer.body),
            Err(error) => format!("not sent: {error}"),
        });
    });
    el("div").text(move || said.get())
}

/// A session of `agent` (none, the default), started through the agent
/// extension: its id, and how many messages the agent has sent for it
/// since it was prompted.
fn agent(agent: Option<&'static str>) -> El {
    use crate::fixture::horizon_ext::agent::sessions;
    let (said, set_said) = signal("starting".to_string());
    horizon_ui::guest::spawn(async move {
        let start = sessions::SessionStart {
            agent: agent.map(str::to_string),
            directory: "/tmp".to_string(),
            read_only_tools: true,
        };
        let session = match sessions::start(start).await {
            Ok(session) => session,
            Err(error) => return set_said.set(format!("refused {error}")),
        };
        let id = session.id();
        let (_, mut coming) = session.messages();
        if let Err(error) = session.prompt("hello".to_string()).await {
            return set_said.set(format!("refused {error}"));
        }
        let mut heard = 0;
        set_said.set(format!("session {id} heard {heard}"));
        if coming.next().await.is_some() {
            heard += 1;
            set_said.set(format!("session {id} heard {heard}"));
        }
        // (Held while the task is: for as long as the pane's view is.)
        std::future::pending::<()>().await;
        drop(session);
    });
    el("div").text(move || said.get())
}

/// The fixture's own settings, said as they are and as they come to be:
/// once, where they have no `seen`, `seen.times` is put there and
/// `greeting` taken away.
fn settings() -> El {
    use horizon_ui::guest::bindings::horizon::ui::settings;
    let own = horizon_ui::guest::state(settings::settings());
    if !own.get_untracked().contains("\"seen\"") {
        horizon_ui::guest::spawn(async move {
            let key = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
            let put = settings::set(key(&["seen", "times"]), "1".to_string()).await;
            let taken = settings::remove(key(&["greeting"])).await;
            if let Err(error) = put.and(taken) {
                horizon_ui::guest::bindings::horizon::ui::desktop::open_url(&error);
            }
        });
    }
    el("div").text(move || format!("settings {}", own.get()))
}
