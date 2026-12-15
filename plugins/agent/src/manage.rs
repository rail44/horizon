//! The agents a session can be of, to look through and change
//! (`docs/agent-as-extension-design.md`, "Agents from the ACP registry"):
//! those the settings name, Horizon's own first, and under them the rest
//! of the ACP registry's index as it is kept. One of the registry is
//! installed by naming it in the settings by its id, and removed by
//! taking its entries out of them: the registry's files follow the
//! settings (`registry::follow`), whoever changed them. What an entry is
//! -- ready, being made so, failed, or not named -- is the registry's to
//! say ([`registry::State`]), and each list draws it, reading it again as
//! it changes. The index is fetched again to look at beside the one
//! kept, which says what versions the installed would come to, and kept
//! in its place, with each installed made ready as it says, only when
//! asked.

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
                gap: var(--u4);
                font-size: var(--micro-size); line-height: var(--micro-line);
                color: var(--text-muted); }
    }
    "}
}

/// What an agent is to the list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Kind {
    /// Horizon's own.
    Own,
    /// One the settings name by its command.
    Command,
    /// One of the registry, as the registry says it is.
    Of(registry::State),
}

/// A kind is what it is.
impl Keyed for Kind {
    type Key = Self;

    fn key(&self) -> Self {
        self.clone()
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
}

impl Row {
    /// Why it could not be made ready, where it could not.
    fn failed(&self) -> Option<&str> {
        match &self.kind {
            Kind::Of(registry::State::Failed(why)) => Some(why),
            _ => None,
        }
    }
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
}

/// How an entry of the registry is said to start.
fn runs(start: Start) -> &'static str {
    match start {
        Start::Binary => "binary",
        Start::Package(runner) => runner,
        Start::None => "nothing for this machine",
    }
}

/// The agents the settings name, and then the rest of the registry's.
fn rows(read: &Read) -> (Vec<Row>, Vec<Row>) {
    let entry = |id: &str| read.listed.iter().find(|listed| listed.id == id);
    // (The settings name each agent once; the registry's entry may be
    // named by more than one.)
    let named_key = |name: &str| format!("agent:{name}");
    let of_entry = |listed: &Listed, named: Option<&str>| Row {
        key: named.map_or_else(|| format!("registry:{}", listed.id), named_key),
        id: Some(listed.id.clone()),
        icon: listed.icon.clone(),
        name: listed.name.clone(),
        version: listed.version.clone(),
        newer: (read.newer.get(&listed.id))
            .filter(|_| named.is_some())
            .cloned(),
        about: listed.description.clone(),
        under: format!("{} · {}", listed.id, runs(listed.start)),
        named: named.map(String::from),
        kind: Kind::Of(listed.state.clone()),
    };
    let mut ours = Vec::new();
    for agent in read.agents {
        ours.push(match agent.registry.as_deref() {
            Some(id) => match entry(id) {
                Some(listed) => of_entry(listed, Some(&agent.name)),
                None => Row {
                    key: named_key(&agent.name),
                    id: Some(id.to_string()),
                    icon: None,
                    name: crate::agents::display_name(&agent.name).to_string(),
                    version: String::new(),
                    newer: None,
                    about: String::new(),
                    under: id.to_string(),
                    named: Some(agent.name.clone()),
                    kind: Kind::Of(registry::state_unlisted(id)),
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
                }
            }
        });
    }
    let named = |id: &str| (read.agents.iter()).any(|agent| agent.registry.as_deref() == Some(id));
    let rest = (read.listed.iter())
        .filter(|listed| !named(&listed.id))
        .map(|listed| of_entry(listed, None));
    (ours, rest.collect())
}

/// What the list is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    /// Names the registry's entry in the settings: its files follow.
    Install(String),
    /// Takes the registry's entry out of the settings: its files follow.
    Remove(String),
    /// Makes ready again an entry that could not be.
    Retry(String),
    /// Fetches the index to look at beside the one kept; where none is
    /// kept, to keep.
    Look,
    /// Keeps the index looked at, and makes each installed ready as it
    /// says.
    Update,
}

/// What the list holds.
#[derive(Clone, Copy)]
struct List {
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

impl List {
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

async fn install(state: List, id: String) -> Result<String, String> {
    let agents = crate::agents::of(&state.settings.get_untracked());
    if agents.iter().any(|agent| agent.name == id) {
        return Err(format!("the settings name an agent `{id}` already"));
    }
    let entry = serde_json::json!({ "registry": id }).to_string();
    settings::set(vec!["agents".to_string(), id.clone()], entry).await?;
    // (The row it is now stays chosen.)
    state.set_picked.set(Some(format!("agent:{id}")));
    // (As the files following the settings make it: how that ends.)
    registry::ready(&id, "Installing…").await?;
    Ok(format!("Installed {id}"))
}

async fn retry(id: String) -> Result<String, String> {
    registry::ready(&id, "Installing…").await?;
    Ok(format!("Installed {id}"))
}

async fn remove(state: List, id: String) -> Result<String, String> {
    let agents = crate::agents::of(&state.settings.get_untracked());
    for agent in agents {
        if agent.registry.as_deref() == Some(&id) {
            settings::remove(vec!["agents".to_string(), agent.name]).await?;
        }
    }
    state.set_picked.set(Some(format!("registry:{id}")));
    registry::discard(&id).await?;
    Ok(format!("Removed {id}"))
}

async fn look(state: List) -> Result<String, String> {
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

async fn update(state: List) -> Result<String, String> {
    registry::take(state.installed()).await?;
    Ok("Updated".to_string())
}

/// Does `act`, and says how it went.
fn run(state: List, act: Act) {
    state.set_said.set(None);
    horizon_ui::guest::spawn(async move {
        let how = match act {
            Act::Install(id) => install(state, id).await,
            Act::Remove(id) => remove(state, id).await,
            Act::Retry(id) => retry(id).await,
            Act::Look => look(state).await,
            Act::Update => update(state).await,
        };
        state.read();
        state.ended(how);
    });
}

/// What is at a row's end: what can be done to it, or what is being.
fn side(state: List, row: Accessor<Row>) -> El {
    use registry::State;
    let side = el("div").class(styles::SIDE);
    let shown = memo(move |_| row.with(|row| (row.kind.clone(), row.id.clone())));
    side.children(Accessor::from(move || vec![shown.get()]).map_keyed(
        move |shown: Accessor<(Kind, Option<String>)>| {
            let (kind, id) = shown.get_untracked();
            let button = |label: &str, act: Act| {
                Button {
                    label: label.into(),
                    kind: ButtonKind::Plain,
                    size: ButtonSize::Small,
                    on_press: Some(Callback::new(move |()| run(state, act.clone()))),
                    ..Default::default()
                }
                .view()
            };
            let id = id.unwrap_or_default();
            let all = el("span").class(styles::SIDE);
            match kind {
                Kind::Of(State::Doing(doing)) => all.text(doing),
                Kind::Of(State::Ready) => all.child(button("Remove", Act::Remove(id))),
                Kind::Of(State::Failed(_)) => all
                    .child(button("Retry", Act::Retry(id.clone())))
                    .child(button("Remove", Act::Remove(id))),
                Kind::Of(State::Available) => all.child(button("Install", Act::Install(id))),
                Kind::Of(State::Unavailable) => all.text("Unavailable"),
                Kind::Own | Kind::Command => all,
            }
        },
    ))
}

/// One agent's row.
fn row(state: List, row: Accessor<Row>) -> El {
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
        Accessor::from(move || row.with(|row| vec![(row.kind.clone(), row.named.clone())]))
            .map_keyed(|chip: Accessor<(Kind, Option<String>)>| {
                use registry::State;
                let (kind, named) = chip.get_untracked();
                let named = named.map(|named| format!("as {named}"));
                let (tone, text) = match (kind, named) {
                    (Kind::Own, _) => (Tone::Accent, "built in".to_string()),
                    (Kind::Command, _) => (Tone::Muted, "command".to_string()),
                    (Kind::Of(State::Ready), Some(named)) => (Tone::Success, named),
                    (Kind::Of(State::Failed(_)), Some(named)) => (Tone::Danger, named),
                    (Kind::Of(State::Doing(_)), Some(named)) => (Tone::Muted, named),
                    (Kind::Of(_), _) => return el("span"),
                };
                Chip {
                    tone: tone.into(),
                    text: text.into(),
                }
                .view()
            }),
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
                            row.with(|row| row.failed().is_some())
                                .then_some(styles::FAILED)
                        })
                        .text(move || {
                            row.with(|row| match row.failed() {
                                Some(failed) => failed.to_string(),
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
fn step(order: Accessor<Vec<Row>>, state: List, by: isize) {
    let rows = order.get_untracked();
    let Some(at) = (state.chosen.get_untracked())
        .and_then(|chosen| rows.iter().position(|row| row.key == chosen))
    else {
        return;
    };
    let next = (at as isize + by).clamp(0, rows.len() as isize - 1) as usize;
    state.set_picked.set(Some(rows[next].key.clone()));
}

/// Does to the chosen row what `act` makes of its entry, as the registry
/// says it is, where it makes something of it.
fn run_on_chosen(
    order: Accessor<Vec<Row>>,
    state: List,
    act: fn(&registry::State, String) -> Option<Act>,
) {
    let rows = order.get_untracked();
    let chosen = state.chosen.get_untracked();
    let row = rows.iter().find(|row| Some(&row.key) == chosen.as_ref());
    if let Some(row) = row
        && let (Kind::Of(of), Some(id)) = (&row.kind, &row.id)
        && let Some(act) = act(of, id.clone())
    {
        run(state, act);
    }
}

/// The list's state, and what it reads: the registry's entries as the
/// index kept has them, the versions the index looked at names, how it is
/// being made ready, and what was last said of what was done here.
#[derive(Clone, Copy)]
struct Listing {
    state: List,
    /// The registry's entries, as the index kept has them.
    listed: Accessor<Vec<Listed>>,
    /// The versions the index looked at names, by entry.
    newer: Accessor<BTreeMap<String, String>>,
    /// How the registry is being made ready.
    status: Accessor<Status>,
    /// How the last thing done here went, and whether it failed.
    said: Accessor<Option<(String, bool)>>,
    /// The rows in the order the keys step through them.
    order: Accessor<Vec<Row>>,
    set_order: Setter<Vec<Row>>,
}

impl Listing {
    /// The list's state: the signals the rows are read from, following the
    /// registry's files and the settings, and fetching the icons not kept
    /// yet.
    fn new() -> Self {
        let settings = horizon_ui::guest::state(settings::settings());
        let (listed, set_listed) = signal(Vec::new());
        let (newer, set_newer) = signal(BTreeMap::new());
        let (status, set_status) = signal(Status::default());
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
        let state = List {
            settings,
            set_listed,
            set_newer,
            set_status,
            set_said,
            chosen,
            set_picked,
        };
        registry::follow();
        state.read();
        state.follow();
        // (The icons not kept yet are fetched, and the rows read again.)
        if listed.with_untracked(|listed| listed.iter().any(|listed| listed.icon.is_none())) {
            horizon_ui::guest::spawn(registry::fetch_icons());
        }
        Self {
            state,
            listed,
            newer,
            status,
            said,
            order,
            set_order,
        }
    }
}

/// The rows as the list shows them: those the settings name, and the rest
/// of the registry's, each narrowed by the search; and how many of the
/// registry's the index looked at changed, and how many of the installed
/// that is.
#[derive(Clone, Copy)]
struct Shown {
    /// Both lists as the rows are read from them.
    both: Accessor<(Vec<Row>, Vec<Row>)>,
    /// Those the settings name.
    ours: Accessor<Vec<Row>>,
    /// The rest of the registry's.
    rest: Accessor<Vec<Row>>,
    /// How many entries the index looked at changed, and how many of the
    /// installed that is.
    updates: Accessor<(usize, usize)>,
}

impl Shown {
    /// The rows, from the state `listing` reads and the search `query`:
    /// the two lists, the order the keys step through them, and what the
    /// index looked at says of the installed.
    fn new(listing: Listing, query: Accessor<String>) -> Self {
        let own = crate::agents::default_agent();
        let both = memo(move |_| {
            // (What each entry is changes with what is being done.)
            listing.status.track();
            let (ours, rest) = rows(&Read {
                own: &own,
                agents: &listing.state.agents(),
                listed: &listing.listed.get(),
                newer: &listing.newer.get(),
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
            listing
                .set_order
                .set(ours.into_iter().chain(rest).collect());
        });
        let updates = memo(move |_| {
            let newer = listing.newer.get();
            let agents = listing.state.agents();
            let ours = (agents.iter())
                .filter_map(|agent| agent.registry.as_ref())
                .filter(|id| newer.contains_key(*id));
            (newer.len(), ours.count())
        });
        Self {
            both,
            ours,
            rest,
            updates,
        }
    }
}

/// The list, in a pane.
pub fn view() -> El {
    let listing = Listing::new();
    let (query, set_query) = signal(String::new());
    let shown = Shown::new(listing, query);
    // The root is made before the header: the search field's keys come out
    // to it.
    let element = el("div");
    let (header, field) = header(listing, shown, query, set_query, element);
    let body = body(listing, shown, query);
    let keys = keys(listing, field);
    root(listing, element, keys, header, body)
}

/// Builds the header: what was last said of what was done here, the Update
/// and the Check buttons at its right, and the search field under it; and
/// the field's element, for the key that focuses it.
fn header(
    listing: Listing,
    shown: Shown,
    query: Accessor<String>,
    set_query: Setter<String>,
    root: El,
) -> (El, El) {
    let working = memo(move |_| listing.status.with(|status| status.index));
    let button = move |label: Accessor<String>, kind: ButtonKind, act: Act| {
        Button {
            label,
            kind,
            on_press: Some(Callback::new(move |()| run(listing.state, act.clone()))),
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
                    listing
                        .said
                        .get()
                        .is_some_and(|(_, failed)| failed)
                        .then_some(styles::FAILED)
                })
                .text(move || match (working.get(), listing.said.get()) {
                    (Some(working), _) => working.to_string(),
                    (None, Some((said, _))) => said,
                    (None, None) => String::new(),
                }),
        )
        .when(
            move || working.get().is_none() && shown.updates.get().0 > 0,
            move || {
                let label = Accessor::from(move || match shown.updates.get().1 {
                    0 => "Update".to_string(),
                    ours => format!("Update {ours}"),
                });
                button(label, ButtonKind::Primary, Act::Update)
            },
        )
        .when(
            move || working.get().is_none(),
            move || {
                let label = Accessor::from(move || match listing.listed.with(Vec::is_empty) {
                    true => "Fetch the Registry".to_string(),
                    false => "Check for Updates".to_string(),
                });
                button(label, ButtonKind::Plain, Act::Look)
            },
        );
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
                .child(el("div").class(styles::HEADING).text("Agent Settings"))
                .child(right),
        )
        .child(search);
    (header, field)
}

/// Builds the body: the two sections, those the settings name and the rest
/// of the registry's, and a line for each kind of nothing to show.
fn body(listing: Listing, shown: Shown, query: Accessor<String>) -> El {
    let section = |title: &'static str, rows: Accessor<Vec<Row>>| {
        el("div")
            .when(
                move || rows.with(|rows| !rows.is_empty()),
                move || el("div").class(styles::SECTION).text(title),
            )
            .children(rows.map_keyed(move |item| row(listing.state, item)))
    };
    el("div")
        .class(styles::LIST)
        .child(section("In the Settings", shown.ours))
        .child(section("ACP Registry", shown.rest))
        .when(
            move || {
                shown
                    .both
                    .with(|(ours, rest)| ours.is_empty() && rest.is_empty())
            },
            || el("div").class(styles::NONE).text("No agent matches"),
        )
        .when(
            move || {
                listing.listed.with(Vec::is_empty) && query.with(|query| query.trim().is_empty())
            },
            || {
                el("div")
                    .class(styles::NONE)
                    .text("The ACP registry's index has not been fetched.")
            },
        )
}

/// Builds the keys: j/k and the arrows to step through the rows, Enter to
/// install or retry the chosen, x to remove it, u and U for the index, and
/// `/` for the search field.
fn keys(listing: Listing, field: El) -> Vec<Key> {
    vec![
        Key::group("j/k", "move")
            .bind("j", move || step(listing.order, listing.state, 1))
            .bind("down", move || step(listing.order, listing.state, 1))
            .bind("k", move || step(listing.order, listing.state, -1))
            .bind("up", move || step(listing.order, listing.state, -1)),
        Key::new("enter", "install", move || {
            run_on_chosen(listing.order, listing.state, |of, id| match of {
                registry::State::Available => Some(Act::Install(id)),
                registry::State::Failed(_) => Some(Act::Retry(id)),
                _ => None,
            })
        }),
        Key::new("x", "remove", move || {
            run_on_chosen(listing.order, listing.state, |of, id| match of {
                registry::State::Ready | registry::State::Failed(_) => Some(Act::Remove(id)),
                _ => None,
            })
        }),
        Key::new("u", "check for updates", move || {
            run(listing.state, Act::Look)
        }),
        Key::group("U", "update").bind("shift+u", move || run(listing.state, Act::Update)),
        Key::new("/", "search", move || _ = field.focus()),
    ]
}

/// Builds the root: the list itself, which takes the focus, with its keys,
/// the header and the body, and the commands the header's buttons do.
fn root(listing: Listing, element: El, keys: Vec<Key>, header: El, body: El) -> El {
    element
        .class(styles::AGENTS)
        .attr("tabindex", "0")
        .keys(keys)
        .child(header)
        .child(body)
        .focus()
        .commands(vec![
            Command::new(
                "check-for-agent-updates",
                "Check for Agent Updates",
                move || run(listing.state, Act::Look),
            )
            .description(
                "Fetch the ACP registry's index to look at beside the one kept: \
                 what the installed agents would come to.",
            ),
            Command::new("update-agents", "Update Agents", move || {
                run(listing.state, Act::Update)
            })
            .description(
                "Keep the ACP registry's index last looked at, and make each \
                     installed agent ready as it says.",
            ),
        ])
}
