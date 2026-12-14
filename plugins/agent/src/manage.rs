//! The agents a session can be of, to look through and change
//! (`docs/agent-as-extension-design.md`, "Agents from the ACP registry"):
//! those the settings name, Horizon's own first, and under them the rest
//! of the ACP registry's index as it is kept. One of the registry is
//! installed -- made ready to start, and then named in the settings by
//! its id -- or removed, its settings' entry and what was unpacked of it
//! taken away. The index is fetched again to look at beside the one kept,
//! which says what versions the installed would come to, and kept in its
//! place, with each installed made ready as it says, only when asked.
//! What is being done to the registry's files, wherever it was asked,
//! and why the last of an entry failed, are the registry's
//! ([`registry::status`]): each list shows them, and reads the files
//! again as they change.

use std::collections::BTreeMap;

use horizon_components::{
    Button, ButtonKind, ButtonSize, Chip, Field, GivenIcon, Icon, LIST_ROW, Prompt, ROW_SELECTED,
    Tone,
};
use horizon_ui::commands::Command;
use horizon_ui::guest::bindings::horizon::ui::settings;
use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, Keyed, Setter, effect, el, memo, signal};

use crate::agents::Agent;
use crate::registry::{self, Listed, Start, Status};

mod styles {
    horizon_ui::css_module! {"
    .agents { height: 100%; min-width: 0; outline: none; box-sizing: border-box;
              display: flex; flex-direction: column; background: var(--background);
              color: var(--text); font-family: var(--font-family);
              font-size: var(--body-size); line-height: var(--body-line);
        .header { flex: none; display: flex; flex-direction: column; gap: var(--u8);
                  padding: var(--u16) var(--u16) var(--u12);
                  border-bottom: var(--line) solid var(--border-subtle); }
        .top { display: flex; align-items: center; justify-content: space-between;
               gap: var(--u8); }
        .heading { font-size: var(--t2-size); line-height: var(--t2-line); }
        .right { display: flex; align-items: center; gap: var(--u8); min-width: 0; }
        .said { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis;
                font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
        .said.failed { color: var(--danger); }
        .search { height: var(--u28); display: flex; align-items: center;
                  padding: 0 var(--u8); border: var(--line) solid var(--border);
                  border-radius: var(--radius); }
        .search > * { flex: 1; min-width: 0; line-height: calc(var(--u4) * 5); }
        .list { flex: 1; min-height: 0; overflow-y: scroll; padding: var(--u4) var(--u12) var(--u16); }
        .section { padding: var(--u12) var(--u4) var(--u4); font-size: var(--meta-size);
                   line-height: var(--meta-line); color: var(--text-muted); }
        .none { padding: var(--u24) var(--u12); text-align: center; color: var(--text-muted); }
        .row { display: flex; align-items: flex-start; gap: var(--u8); box-sizing: border-box;
               padding: var(--u4) var(--u8); }
        .lead { flex: none; display: flex; align-items: center; height: var(--body-line);
                width: calc(var(--u4) * 5); color: var(--text-muted); }
        .label { flex: 1; min-width: 0; display: flex; flex-direction: column; }
        .line { display: flex; align-items: center; gap: var(--u8); min-width: 0; }
        .name { flex: 0 1 auto; min-width: 0; overflow: hidden; white-space: nowrap;
                text-overflow: ellipsis; }
        .version { flex: none; white-space: nowrap; font-size: var(--micro-size);
                   line-height: var(--micro-line); color: var(--text-muted); }
        .version .newer { color: var(--accent); }
        .about { flex: 1; min-width: 0; overflow: hidden; white-space: nowrap;
                 text-overflow: ellipsis; font-size: var(--meta-size);
                 line-height: var(--meta-line); color: var(--text-muted); }
        .about.failed { color: var(--danger); }
        .under { flex: none; white-space: nowrap; font-size: var(--micro-size);
                 line-height: var(--micro-line); color: var(--text-subtle); }
        .side { flex: none; display: flex; align-items: center; min-height: var(--body-line);
                font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
    }
    "}
}

/// What an agent is to the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    /// Horizon's own.
    Own,
    /// One the settings name by its command.
    Command,
    /// One of the registry the settings name.
    Installed,
    /// One of the registry they do not name.
    Available,
    /// One of the registry with nothing to start on this machine.
    Unavailable,
}

/// A kind is what it is.
impl Keyed for Kind {
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }
}

/// One agent in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    /// What it is told apart by.
    key: String,
    /// The registry's entry it is, by its id.
    id: Option<String>,
    icon: Option<String>,
    name: String,
    version: String,
    /// The version the index looked at names, where that is another.
    newer: Option<String>,
    about: String,
    /// Said small beside what it is about.
    under: String,
    /// What the settings name it, one of the registry they name.
    named: Option<String>,
    kind: Kind,
    /// What is being done to it, in a word.
    doing: Option<&'static str>,
    /// Why the last that was done to it failed.
    failed: Option<String>,
}

impl Keyed for Row {
    type Key = String;

    fn key(&self) -> String {
        self.key.clone()
    }
}

fn holds(row: &Row, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let held = |text: &str| text.to_lowercase().contains(&query);
    query.is_empty() || held(&row.name) || held(&row.about) || held(&row.under)
}

/// What the list reads its rows from.
struct Read<'a> {
    /// Horizon's own agent's name.
    own: &'a str,
    /// The agents a session can be of.
    agents: &'a [Agent],
    /// The registry's entries.
    listed: &'a [Listed],
    /// The versions the index looked at names, by entry.
    newer: &'a BTreeMap<String, String>,
    status: &'a Status,
}

/// How an entry of the registry is said to start.
fn runs(start: Start) -> &'static str {
    match start {
        Start::Binary => "binary",
        Start::Package(runner) => runner,
        Start::None => "nothing for this machine",
    }
}

/// The agents a session can be of, and then the rest of the registry's.
fn rows(read: &Read) -> (Vec<Row>, Vec<Row>) {
    let entry = |id: &str| read.listed.iter().find(|listed| listed.id == id);
    let doing = |id: &str| read.status.doing.get(id).copied();
    let failed = |id: &str| read.status.failed.get(id).cloned();
    // (The settings name each agent once; the registry's entry may be
    // named by more than one.)
    let named_key = |name: &str| format!("agent:{name}");
    let of_entry = |listed: &Listed, kind: Kind, named: Option<&str>| Row {
        key: named.map_or_else(|| format!("registry:{}", listed.id), named_key),
        id: Some(listed.id.clone()),
        icon: listed.icon.clone(),
        name: listed.name.clone(),
        version: listed.version.clone(),
        newer: (read.newer.get(&listed.id))
            .filter(|_| kind == Kind::Installed)
            .cloned(),
        about: listed.description.clone(),
        under: {
            let unpacked = match (kind, listed.start, &listed.unpacked) {
                (Kind::Installed, Start::Binary, None) => " · not unpacked".to_string(),
                (Kind::Installed, Start::Binary, Some(unpacked)) if *unpacked != listed.version => {
                    format!(" · v{unpacked} unpacked")
                }
                _ => String::new(),
            };
            format!("{} · {}{unpacked}", listed.id, runs(listed.start))
        },
        named: named.map(String::from),
        kind,
        doing: doing(&listed.id),
        failed: failed(&listed.id),
    };
    let mut ours = Vec::new();
    for agent in read.agents {
        ours.push(match agent.registry.as_deref() {
            Some(id) => match entry(id) {
                Some(listed) => of_entry(listed, Kind::Installed, Some(&agent.name)),
                None => Row {
                    key: named_key(&agent.name),
                    id: Some(id.to_string()),
                    icon: None,
                    name: crate::agents::display_name(&agent.name).to_string(),
                    version: String::new(),
                    newer: None,
                    about: "The registry's index has no such entry.".to_string(),
                    under: id.to_string(),
                    named: Some(agent.name.clone()),
                    kind: Kind::Installed,
                    doing: doing(id),
                    failed: failed(id),
                },
            },
            None => {
                let own = agent.name == read.own;
                Row {
                    key: named_key(&agent.name),
                    id: None,
                    icon: None,
                    name: crate::agents::display_name(&agent.name).to_string(),
                    version: String::new(),
                    newer: None,
                    about: agent.command.join(" "),
                    under: match own {
                        true => "Horizon's own".to_string(),
                        false => "set in config.toml".to_string(),
                    },
                    named: None,
                    kind: if own { Kind::Own } else { Kind::Command },
                    doing: None,
                    failed: None,
                }
            }
        });
    }
    let named = |id: &str| (read.agents.iter()).any(|agent| agent.registry.as_deref() == Some(id));
    let rest = (read.listed.iter())
        .filter(|listed| !named(&listed.id))
        .map(|listed| match listed.start {
            Start::None => of_entry(listed, Kind::Unavailable, None),
            _ => of_entry(listed, Kind::Available, None),
        });
    (ours, rest.collect())
}

/// What the list is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    /// Makes the registry's entry ready, and names it in the settings.
    Install(String),
    /// Takes the registry's entry out of the settings, and what was
    /// unpacked of it away.
    Remove(String),
    /// Fetches the index to look at beside the one kept; where none is
    /// kept, to keep.
    Look,
    /// Keeps the index looked at, and makes each installed ready as it
    /// says.
    Update,
}

/// What the list holds.
#[derive(Clone, Copy)]
struct State {
    /// The extension's settings, JSON.
    settings: Accessor<String>,
    /// The registry's entries, as the index kept has them.
    set_listed: Setter<Vec<Listed>>,
    /// The versions the index looked at names, by entry.
    set_newer: Setter<BTreeMap<String, String>>,
    set_status: Setter<Status>,
    /// How the last thing done here went, and whether it failed.
    set_said: Setter<Option<(String, bool)>>,
    /// The row the keys act on, by its key: the first, where none was
    /// picked or the one picked is gone.
    chosen: Accessor<Option<String>>,
    set_picked: Setter<Option<String>>,
}

impl State {
    /// Reads the index kept, the one looked at, and what is being done,
    /// again.
    fn read(self) {
        self.set_listed.set(registry::listed().unwrap_or_default());
        self.set_newer.set(registry::newer());
        self.set_status.set(registry::status());
    }

    /// Reads again each time the registry's files, or what is being done
    /// to them, change.
    fn follow(self) {
        let moved = registry::moved();
        let mut seen = moved.now();
        horizon_ui::guest::spawn(async move {
            loop {
                moved.past(seen).await;
                seen = moved.now();
                self.read();
            }
        });
    }

    fn agents(self) -> Vec<Agent> {
        crate::agents::of(&self.settings.get())
    }

    /// The registry's entries the settings name.
    fn installed(self) -> Vec<String> {
        let agents = crate::agents::of(&self.settings.get_untracked());
        agents
            .into_iter()
            .filter_map(|agent| agent.registry)
            .collect()
    }

    fn ended(self, how: Result<String, String>) {
        self.set_said.set(Some(match how {
            Ok(said) => (said, false),
            Err(error) => (error, true),
        }));
    }
}

async fn install(state: State, id: String) -> Result<String, String> {
    let agents = crate::agents::of(&state.settings.get_untracked());
    if agents.iter().any(|agent| agent.name == id) {
        return Err(format!("the settings name an agent `{id}` already"));
    }
    registry::ready(&id, "Installing…").await?;
    let entry = serde_json::json!({ "registry": id }).to_string();
    settings::set(vec!["agents".to_string(), id.clone()], entry).await?;
    Ok(format!("Installed {id}"))
}

async fn remove(state: State, id: String) -> Result<String, String> {
    let agents = crate::agents::of(&state.settings.get_untracked());
    for agent in agents {
        if agent.registry.as_deref() == Some(&id) {
            settings::remove(vec!["agents".to_string(), agent.name]).await?;
        }
    }
    registry::discard(&id).await?;
    Ok(format!("Removed {id}"))
}

async fn look(state: State) -> Result<String, String> {
    if !registry::kept() {
        return registry::refresh().await;
    }
    registry::look().await?;
    let newer = registry::newer();
    let ours = state.installed();
    let ours = ours.iter().filter(|id| newer.contains_key(*id)).count();
    Ok(match (newer.len(), ours) {
        (0, _) => "The index is the latest".to_string(),
        (all, 0) => format!("A newer index: {all} agents changed, none of the installed"),
        (all, ours) => format!("A newer index: {all} agents changed, {ours} of the installed"),
    })
}

async fn update(state: State) -> Result<String, String> {
    registry::take(state.installed()).await?;
    Ok("Updated".to_string())
}

/// Does `act`, and says how it went.
fn run(state: State, act: Act) {
    state.set_said.set(None);
    horizon_ui::guest::spawn(async move {
        // (The row the entry moves to stays chosen.)
        let (how, moved_to) = match act {
            Act::Install(id) => (
                install(state, id.clone()).await,
                Some(format!("agent:{id}")),
            ),
            Act::Remove(id) => (
                remove(state, id.clone()).await,
                Some(format!("registry:{id}")),
            ),
            Act::Look => (look(state).await, None),
            Act::Update => (update(state).await, None),
        };
        if let Some(moved_to) = moved_to.filter(|_| how.is_ok()) {
            state.set_picked.set(Some(moved_to));
        }
        state.read();
        state.ended(how);
    });
}

/// What is at a row's end: what can be done to it, or what is being.
fn side(state: State, row: Accessor<Row>) -> El {
    let side = el("div").class(styles::SIDE);
    let shown = memo(move |_| row.with(|row| (row.kind, row.doing, row.id.clone())));
    side.children(Accessor::from(move || vec![shown.get()]).map_keyed(
        move |shown: Accessor<(Kind, Option<&'static str>, Option<String>)>| {
            let (kind, doing, id) = shown.get_untracked();
            let button = |label: &str, kind: ButtonKind, act: Act| {
                Button {
                    label: label.into(),
                    kind,
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| run(state, act.clone()))),
                    ..Default::default()
                }
                .view()
            };
            let id = id.unwrap_or_default();
            match (doing, kind) {
                (Some(doing), _) => el("span").text(doing),
                (None, Kind::Installed) => button("Remove", ButtonKind::Plain, Act::Remove(id)),
                (None, Kind::Available) => button("Install", ButtonKind::Plain, Act::Install(id)),
                (None, Kind::Unavailable) => el("span").text("Unavailable"),
                (None, Kind::Own | Kind::Command) => el("span"),
            }
        },
    ))
}

/// One agent's row.
fn row(state: State, row: Accessor<Row>) -> El {
    let icon = memo(move |_| row.with(|row| row.icon.clone()));
    let lead =
        el("div")
            .class(styles::LEAD)
            .children(Accessor::from(move || vec![icon.get()]).map_keyed(
                |icon: Accessor<Option<String>>| {
                    (icon.get_untracked())
                        .and_then(|svg| GivenIcon(svg).view())
                        .unwrap_or_else(|| Icon::Robot.view())
                },
            ));
    let version = el("span")
        .class(styles::VERSION)
        .child(el("span").text(move || {
            row.with(|row| match row.version.is_empty() {
                true => String::new(),
                false => format!("v{}", row.version),
            })
        }))
        .child(el("span").class(styles::NEWER).text(move || {
            row.with(|row| (row.newer.as_ref()).map_or_else(String::new, |to| format!(" → v{to}")))
        }));
    let chip = el("span").children(
        Accessor::from(move || row.with(|row| vec![(row.kind, row.named.clone())])).map_keyed(
            |chip: Accessor<(Kind, Option<String>)>| {
                let (kind, named) = chip.get_untracked();
                let (tone, text) = match kind {
                    Kind::Own => (Tone::Accent, "built in".to_string()),
                    Kind::Command => (Tone::Muted, "command".to_string()),
                    Kind::Installed => (
                        Tone::Success,
                        named
                            .map_or_else(|| "installed".to_string(), |named| format!("as {named}")),
                    ),
                    Kind::Available | Kind::Unavailable => return el("span"),
                };
                Chip {
                    tone: tone.into(),
                    text: text.into(),
                }
                .view()
            },
        ),
    );
    let label = el("div")
        .class(styles::LABEL)
        .child(
            el("div")
                .class(styles::LINE)
                .child(
                    el("span")
                        .class(styles::NAME)
                        .text(move || row.with(|row| row.name.clone())),
                )
                .child(version)
                .child(chip),
        )
        .child(
            el("div")
                .class(styles::LINE)
                .child(
                    el("span")
                        .class(styles::ABOUT)
                        .class(move || {
                            row.with(|row| row.failed.is_some())
                                .then_some(styles::FAILED)
                        })
                        .text(move || {
                            row.with(|row| match &row.failed {
                                Some(failed) => failed.clone(),
                                None => row.about.clone(),
                            })
                        }),
                )
                .child(
                    el("span")
                        .class(styles::UNDER)
                        .text(move || row.with(|row| row.under.clone())),
                ),
        );
    let key = row.with_untracked(|row| row.key.clone());
    let (ours, picked) = (key.clone(), key);
    let chosen = memo(move |_| state.chosen.with(|chosen| chosen.as_deref() == Some(&ours)));
    let element = el("div")
        .class((styles::ROW, LIST_ROW))
        .class(move || chosen.get().then_some(ROW_SELECTED))
        .child(lead)
        .child(label)
        .child(side(state, row))
        .on("pointerdown", move |_| {
            state.set_picked.set(Some(picked.clone()))
        });
    // The chosen row is kept in view.
    effect(move |_| {
        if chosen.get() {
            element.scroll_into_view();
        }
    });
    element
}

/// Steps the choice `by` rows, stopping at the list's ends.
fn step(order: Accessor<Vec<Row>>, state: State, by: isize) {
    let rows = order.get_untracked();
    let Some(at) = (state.chosen.get_untracked())
        .and_then(|chosen| rows.iter().position(|row| row.key == chosen))
    else {
        return;
    };
    let next = (at as isize + by).clamp(0, rows.len() as isize - 1) as usize;
    state.set_picked.set(Some(rows[next].key.clone()));
}

/// Does to the chosen row what `act` makes of its entry, where it is of
/// the `kind` that is done to.
fn run_on_chosen(order: Accessor<Vec<Row>>, state: State, kind: Kind, act: fn(String) -> Act) {
    let rows = order.get_untracked();
    let chosen = state.chosen.get_untracked();
    let row = rows.iter().find(|row| Some(&row.key) == chosen.as_ref());
    if let Some(row) = row.filter(|row| row.kind == kind && row.doing.is_none())
        && let Some(id) = &row.id
    {
        run(state, act(id.clone()));
    }
}

/// The list, in a pane.
pub fn view() -> El {
    let settings = horizon_ui::guest::state(settings::settings());
    let (listed, set_listed) = signal(Vec::new());
    let (newer, set_newer) = signal(BTreeMap::new());
    let (status, set_status) = signal(Status::default());
    let working = memo(move |_| status.with(|status| status.index));
    let (said, set_said) = signal(None);
    let (picked, set_picked) = signal(None::<String>);
    let (order, set_order) = signal(Vec::<Row>::new());
    let chosen = memo(move |_| {
        let picked = picked.get();
        order.with(|order| {
            let stands = |key: &&String| order.iter().any(|row| &row.key == *key);
            (picked.as_ref().filter(stands).cloned())
                .or_else(|| order.first().map(|row| row.key.clone()))
        })
    });
    let state = State {
        settings,
        set_listed,
        set_newer,
        set_status,
        set_said,
        chosen,
        set_picked,
    };
    state.read();
    state.follow();
    // (The icons not kept yet are fetched, and the rows read again.)
    if listed.with_untracked(|listed| listed.iter().any(|listed| listed.icon.is_none())) {
        horizon_ui::guest::spawn(registry::fetch_icons());
    }
    let (query, set_query) = signal(String::new());
    let own = crate::agents::default_agent();
    let both = memo(move |_| {
        let (ours, rest) = rows(&Read {
            own: &own,
            agents: &state.agents(),
            listed: &listed.get(),
            newer: &newer.get(),
            status: &status.get(),
        });
        let query = query.get();
        let narrowed = |rows: Vec<Row>| -> Vec<Row> {
            rows.into_iter().filter(|row| holds(row, &query)).collect()
        };
        (narrowed(ours), narrowed(rest))
    });
    let ours = Accessor::from(move || both.get().0);
    let rest = Accessor::from(move || both.get().1);
    effect(move |_| {
        let (ours, rest) = both.get();
        set_order.set(ours.into_iter().chain(rest).collect());
    });

    let updates = memo(move |_| {
        let newer = newer.get();
        let agents = state.agents();
        let ours = (agents.iter())
            .filter_map(|agent| agent.registry.as_ref())
            .filter(|id| newer.contains_key(*id));
        (newer.len(), ours.count())
    });
    let button = move |label: Accessor<String>, kind: ButtonKind, act: Act| {
        Button {
            label,
            kind,
            on_press: Some(Callback::new(move |()| run(state, act.clone()))),
            ..Default::default()
        }
        .view()
    };
    let right = el("div")
        .class(styles::RIGHT)
        .child(
            el("div")
                .class(styles::SAID)
                .class(move || {
                    said.get()
                        .is_some_and(|(_, failed)| failed)
                        .then_some(styles::FAILED)
                })
                .text(move || match (working.get(), said.get()) {
                    (Some(working), _) => working.to_string(),
                    (None, Some((said, _))) => said,
                    (None, None) => String::new(),
                }),
        )
        .when(
            move || working.get().is_none() && updates.get().0 > 0,
            move || {
                let label = Accessor::from(move || match updates.get().1 {
                    0 => "Update".to_string(),
                    ours => format!("Update {ours}"),
                });
                button(label, ButtonKind::Primary, Act::Update)
            },
        )
        .when(
            move || working.get().is_none(),
            move || {
                let label = Accessor::from(move || match listed.with(Vec::is_empty) {
                    true => "Fetch the Registry".to_string(),
                    false => "Check for Updates".to_string(),
                });
                button(label, ButtonKind::Plain, Act::Look)
            },
        );
    let root = el("div");
    let field = el("input").attr("type", "text").keys(vec![
        Key::new("enter", "done", move || _ = root.focus()),
        Key::when("esc", "clear", move || {
            set_query.set(String::new());
            root.focus();
            true
        }),
    ]);
    let search = el("div").class(styles::SEARCH).child(Field {
        input: field,
        prompt: Some(Prompt {
            text: "Search agents".to_string().into(),
            shown: Accessor::from(move || query.with(String::is_empty)),
        }),
        value: Some(query),
        on_input: Some(Callback::new(move |typed| set_query.set(typed))),
    });
    let header = el("div")
        .class(styles::HEADER)
        .child(
            el("div")
                .class(styles::TOP)
                .child(el("div").class(styles::HEADING).text("Agents"))
                .child(right),
        )
        .child(search);

    let section = |title: &'static str, rows: Accessor<Vec<Row>>| {
        el("div")
            .when(
                move || rows.with(|rows| !rows.is_empty()),
                move || el("div").class(styles::SECTION).text(title),
            )
            .children(rows.map_keyed(move |item| row(state, item)))
    };
    let body = el("div")
        .class(styles::LIST)
        .child(section("Installed", ours))
        .child(section("ACP Registry", rest))
        .when(
            move || both.with(|(ours, rest)| ours.is_empty() && rest.is_empty()),
            || el("div").class(styles::NONE).text("No agent matches"),
        )
        .when(
            move || listed.with(Vec::is_empty) && query.with(|query| query.trim().is_empty()),
            || {
                el("div")
                    .class(styles::NONE)
                    .text("The ACP registry's index has not been fetched.")
            },
        );
    let keys = vec![
        Key::group("j/k", "move")
            .bind("j", move || step(order, state, 1))
            .bind("down", move || step(order, state, 1))
            .bind("k", move || step(order, state, -1))
            .bind("up", move || step(order, state, -1)),
        Key::new("enter", "install", move || {
            run_on_chosen(order, state, Kind::Available, Act::Install)
        }),
        Key::new("x", "remove", move || {
            run_on_chosen(order, state, Kind::Installed, Act::Remove)
        }),
        Key::new("u", "check for updates", move || run(state, Act::Look)),
        Key::group("U", "update").bind("shift+u", move || run(state, Act::Update)),
        Key::new("/", "search", move || _ = field.focus()),
    ];
    root.class(styles::AGENTS)
        .attr("tabindex", "0")
        .keys(keys)
        .child(header)
        .child(body)
        .focus()
        .commands(vec![
            Command::new(
                "check-for-agent-updates",
                "Check for Agent Updates",
                move || run(state, Act::Look),
            )
            .description(
                "Fetch the ACP registry's index to look at beside the one kept: \
                 what the installed agents would come to.",
            ),
            Command::new("update-agents", "Update Agents", move || {
                run(state, Act::Update)
            })
            .description(
                "Keep the ACP registry's index last looked at, and make each \
                     installed agent ready as it says.",
            ),
        ])
}
