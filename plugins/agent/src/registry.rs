//! Agents of the ACP registry (`docs/agent-as-extension-design.md`,
//! "Agents from the ACP registry"): the configuration names one by its
//! entry's id, and the entry says how it is started. The registry's index
//! is kept in Horizon's data and fetched again only when asked
//! (`refresh`), so a start never takes a release unseen; an agent the
//! entry gives as a binary is downloaded, checked against its digest
//! where the entry has one, and unpacked beside the index, where it is
//! kept until the index names another version. The list of agents
//! (`manage.rs`) reads the index's entries ([`listed`]), fetches one to
//! look at beside the one kept ([`look`]), and keeps that in its place
//! ([`take`]).
//!
//! The fetching and the unpacking are done off the thread the
//! extension's views are on (`crate::agent`'s `#[background]`
//! functions), where what is asked goes on side by side. The functions
//! here that call them are on the views' thread.
//!
//! The settings say which entries are to be there, and the files follow
//! them ([`follow`]): an entry they name whose binary is not unpacked as
//! the index kept says is made ready, and what is unpacked of an entry
//! they do not name is taken away, as the settings are first read and as
//! they change, whoever changed them. What an entry is to its person is
//! one [`State`], told from the settings, the files and what is being
//! done.
//!
//! The functions on the views' thread do what changes an
//! entry's files in turn, by entry, and what changes the index in turn
//! ([`Turns`]): where two would write one file, the second waits. What is
//! being done, and why the last of an entry failed, is kept there too
//! ([`status`]), and each change of it or of the files told ([`moved`]),
//! so every list shows it as it is. The work off the thread is done in
//! pieces, each yielding, so that what else is asked there goes on
//! beside it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use horizon_ui::guest::bindings::horizon::ui::{files, settings};
use serde::Deserialize;

use crate::agent::Ready;
use crate::wait::{Changes, Doing, Turns};

/// Where the registry's index is.
const INDEX: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

/// How much is read or written at once, and between yields: each read or
/// write of a file, or of what is downloaded, waits for a turn of the
/// instance's, so a large one is fewer turns. (The shell takes as much in
/// one, `src/extension.rs`'s `IO_MOST`.)
const PIECE: usize = 1 << 20;

#[derive(Deserialize)]
struct Index {
    agents: Vec<Entry>,
}

/// An agent as the registry lists it.
#[derive(Clone, Deserialize)]
struct Entry {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    description: String,
    /// Where its icon is: an SVG.
    icon: Option<String>,
    #[serde(default)]
    distribution: Distribution,
}

#[derive(Clone, Default, Deserialize)]
struct Distribution {
    /// By the platform it is built for.
    #[serde(default)]
    binary: BTreeMap<String, Binary>,
    npx: Option<Package>,
    uvx: Option<Package>,
}

#[derive(Clone, Deserialize)]
struct Binary {
    archive: String,
    /// What is run, in the archive.
    cmd: String,
    #[serde(default)]
    args: Vec<String>,
    sha256: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize)]
struct Package {
    package: String,
    #[serde(default)]
    args: Vec<String>,
}

/// What a session of an agent of the registry is shown as.
#[derive(Clone, Default)]
pub struct Shown {
    /// Its entry's name.
    pub name: Option<String>,
    /// Its entry's icon, an SVG's text.
    pub icon: Option<String>,
}

thread_local! {
    /// By the configuration's name of the agent, as each was last started.
    static SHOWN: RefCell<BTreeMap<String, Shown>> = RefCell::default();
    /// The index being fetched: one fetch at a time, as it is written to
    /// one place.
    static FETCHING: Doing<(), Result<String, String>> = Doing::default();
    /// The entries being made ready to start, by their ids: whoever asks
    /// while one is is given how it ends.
    static READYING: Doing<String, Result<Ready, String>> = Doing::default();
    /// What changes the files, in turn.
    static TURNS: Turns<Lane> = Turns::default();
    static STATUS: RefCell<Status> = RefCell::default();
    /// The entries the settings name, once they are followed ([`follow`]).
    static WANTED: RefCell<Option<BTreeSet<String>>> = RefCell::default();
    /// Moved by each change of [`STATUS`], or of the files.
    static MOVED: Rc<Changes> = Rc::default();
}

/// What is done in turn: what writes an entry's files, the index, or the
/// icons.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Lane {
    Entry(String),
    Index,
    Icons,
}

/// What is being done to the registry's files, and how it went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// By entry: what is being done to it, in a word.
    pub doing: BTreeMap<String, &'static str>,
    /// By entry: why the last that was done to it failed.
    pub failed: BTreeMap<String, String>,
    /// What is being done to the index, in a word.
    pub index: Option<&'static str>,
}

/// What is being done, and how it went.
pub fn status() -> Status {
    STATUS.with(|status| status.borrow().clone())
}

/// What an entry of the registry is to its person.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// The settings do not name it: it can be installed.
    Available,
    /// The settings do not name it, and it has nothing to start on this
    /// machine.
    Unavailable,
    /// Its files are being changed: what is being done, in a word.
    Doing(&'static str),
    /// The settings name it, and it could not be made ready: why.
    Failed(String),
    /// The settings name it, and it can be started.
    Ready,
}

/// Whether the settings name the entry `id`.
fn wanted(id: &str) -> bool {
    WANTED.with(|wanted| (wanted.borrow().as_ref()).is_some_and(|wanted| wanted.contains(id)))
}

/// The version unpacked of the entry `id`, where one is.
fn unpacked_version(id: &str) -> Option<String> {
    let directory = place().ok()?.join(inside(id).ok()?);
    std::fs::read_to_string(directory.join(".version")).ok()
}

/// Whether the entry `id`, which the settings name, is yet to be made
/// ready: started as `start`, of `version`, as the index kept says it;
/// neither where the index has no such entry.
fn to_ready(id: &str, start: Option<Start>, version: Option<&str>) -> bool {
    match start {
        Some(Start::Package(_)) => false,
        Some(Start::Binary) => unpacked_version(id).as_deref() != version,
        Some(Start::None) | None => true,
    }
}

fn state_in(status: &Status, id: &str, start: Option<Start>, version: Option<&str>) -> State {
    if let Some(word) = status.doing.get(id) {
        return State::Doing(word);
    }
    if !wanted(id) {
        return match start {
            Some(Start::None) => State::Unavailable,
            _ => State::Available,
        };
    }
    if let Some(why) = status.failed.get(id) {
        return State::Failed(why.clone());
    }
    match to_ready(id, start, version) {
        // (About to be: the files follow the settings.)
        true => State::Doing("Installing…"),
        false => State::Ready,
    }
}

/// The state of the entry `id`, one the index kept does not have.
pub fn state_unlisted(id: &str) -> State {
    state_in(&status(), id, None, None)
}

/// Has the files follow the settings from now on: begun by the first to
/// ask.
pub fn follow() {
    if WANTED.with(|wanted| wanted.borrow().is_some()) {
        return;
    }
    let (now, mut changes) = settings::settings();
    want(&now);
    horizon_ui::guest::spawn_unowned(async move {
        while let Some(now) = changes.next().await {
            want(&now);
        }
    });
}

/// Takes `settings`, JSON, as what names the entries to be there, and has
/// the files come to that.
fn want(settings: &str) {
    let named: BTreeSet<String> = (crate::agents::of(settings).into_iter())
        .filter_map(|agent| agent.registry)
        .collect();
    change(|status| status.failed.retain(|id, _| named.contains(id)));
    WANTED.with(|wanted| *wanted.borrow_mut() = Some(named));
    horizon_ui::guest::spawn_unowned(reconcile());
}

/// Has the files come to what the settings name: each entry named and
/// not ready made so, unless it failed before ([`ready`] tries one again),
/// and what is unpacked of an entry not named taken away.
async fn reconcile() {
    let Some(named) = WANTED.with(|wanted| wanted.borrow().clone()) else {
        return;
    };
    if !named.is_empty() && !kept() && refresh().await.is_err() {
        return;
    }
    let status = status();
    let platform = platform();
    let entries = index().map(|index| index.agents).unwrap_or_default();
    for id in &named {
        if status.doing.contains_key(id) || status.failed.contains_key(id) {
            continue;
        }
        let entry = entries.iter().find(|entry| entry.id == *id);
        let start = entry.map(|entry| entry.start(&platform));
        if to_ready(id, start, entry.map(|entry| entry.version.as_str())) {
            let id = id.clone();
            horizon_ui::guest::spawn_unowned(async move {
                let _ = ready(&id, "Installing…").await;
            });
        }
    }
    let Ok(place) = place() else {
        return;
    };
    for kept in std::fs::read_dir(&place).into_iter().flatten().flatten() {
        let id = kept.file_name().to_string_lossy().into_owned();
        let unpacked = kept.path().join(".version").is_file();
        if unpacked && !named.contains(&id) && !status.doing.contains_key(&id) {
            horizon_ui::guest::spawn_unowned(async move {
                let _ = discard(&id).await;
            });
        }
    }
}

/// The count of the changes of [`status`] and of the files.
pub fn moved() -> Rc<Changes> {
    MOVED.with(Rc::clone)
}

/// Changes the status, and says so.
fn change(how: impl FnOnce(&mut Status)) {
    STATUS.with(|status| how(&mut status.borrow_mut()));
    MOVED.with(|moved| moved.moved());
}

/// Does `work` to the entry `id` in its turn, saying `word` of it
/// meanwhile: how it ends is kept as why it failed, or clears that.
async fn on_entry<T: 'static>(
    id: &str,
    word: &'static str,
    work: impl Future<Output = Result<T, String>> + 'static,
) -> Result<T, String> {
    let id = id.to_string();
    let turns = TURNS.with(Turns::clone);
    turns
        .take(Lane::Entry(id.clone()), move || async move {
            change(|status| _ = status.doing.insert(id.clone(), word));
            let how = work.await;
            change(|status| {
                status.doing.remove(&id);
                match &how {
                    Ok(_) => _ = status.failed.remove(&id),
                    Err(error) => _ = status.failed.insert(id, error.clone()),
                }
            });
            how
        })
        .await
}

/// Does `work` to the index in its turn, saying `word` of it meanwhile.
async fn on_index<T: 'static>(word: &'static str, work: impl Future<Output = T> + 'static) -> T {
    let turns = TURNS.with(Turns::clone);
    turns
        .take(Lane::Index, move || async move {
            change(|status| status.index = Some(word));
            let how = work.await;
            change(|status| status.index = None);
            how
        })
        .await
}

/// What a session of the agent the configuration names `agent` is shown
/// as: its entry's name and icon, once it has been started from the
/// registry; nothing for an agent of a command.
pub fn shown(agent: &str) -> Shown {
    SHOWN.with(|shown| shown.borrow().get(agent).cloned().unwrap_or_default())
}

/// The icon of the entry `id` as it is kept beside the index.
fn kept_icon(id: &str) -> Option<String> {
    let kept = place().ok()?.join("icons").join(format!("{id}.svg"));
    std::fs::read_to_string(kept).ok()
}

/// The icon of `entry`, kept beside the index: fetched where it was not.
/// None where it cannot be had: the session is shown without it.
async fn icon(entry: &Entry) -> Option<String> {
    if let Some(svg) = kept_icon(&entry.id) {
        return Some(svg);
    }
    let kept = place()
        .ok()?
        .join("icons")
        .join(format!("{}.svg", entry.id));
    std::fs::create_dir_all(kept.parent()?).ok()?;
    download(entry.icon.as_deref()?, &kept).await.ok()?;
    std::fs::read_to_string(&kept).ok()
}

/// The machine as the ACP registry names a binary's target
/// (`linux-x86_64`, `darwin-aarch64`, ...), as the shell says it.
fn platform() -> String {
    std::env::var("HORIZON_PLATFORM").unwrap_or_default()
}

/// Where the index and what it gives are kept: lent to the extension to
/// write in (`{data}/agent/registry`).
fn place() -> Result<PathBuf, String> {
    let home = std::env::var("HORIZON_DATA_HOME")
        .map_err(|_| "no data home to keep the registry in".to_string())?;
    Ok(Path::new(&home).join("horizon/agent/registry"))
}

/// What `url` names, written to `file` as it comes: the digest of what was
/// written.
async fn download(url: &str, file: &Path) -> Result<[u8; 32], String> {
    use sha2::Digest;
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", file.display());
    let mut body = horizon_ui::guest::fetch::get(url).await?;
    let mut written = std::fs::File::create(file).map_err(|error| said(&error))?;
    let mut digest = sha2::Sha256::new();
    loop {
        let (_, bytes) = body.read(Vec::with_capacity(PIECE)).await;
        if bytes.is_empty() {
            break;
        }
        digest.update(&bytes);
        written.write_all(&bytes).map_err(|error| said(&error))?;
    }
    Ok(digest.finalize().into())
}

/// Fetches the registry's index again, and keeps it in place of the one
/// kept: what an agent of it is started as from now.
pub async fn refresh() -> Result<String, String> {
    let fetching = FETCHING.with(Doing::clone);
    let fetched = (fetching.once((), || on_index("Fetching…", crate::agent::fetch_index()))).await;
    // (The index says what each entry is to be unpacked as.)
    if fetched.is_ok() {
        horizon_ui::guest::spawn_unowned(reconcile());
    }
    fetched
}

/// [`refresh`], as it is done in the background.
pub async fn fetch_index() -> Result<String, String> {
    let index = fetched_as(KEPT).await?;
    Ok(format!("{} agents listed", index.agents.len()))
}

/// The index's file, as it is kept.
const KEPT: &str = "registry.json";
/// The index fetched to look at beside the one kept ([`look`]), until it
/// is kept in its place ([`take`]).
const LOOKED_AT: &str = "registry.json.next";

/// Fetches the index, and keeps it as the file `named`, once it reads as
/// one.
async fn fetched_as(named: &str) -> Result<Index, String> {
    let place = place()?;
    std::fs::create_dir_all(&place).map_err(|error| error.to_string())?;
    let fetched = place.join(format!("{named}.fetched"));
    download(INDEX, &fetched).await?;
    let read = std::fs::read(&fetched).map_err(|error| error.to_string())?;
    let index: Index =
        serde_json::from_slice(&read).map_err(|error| format!("{INDEX}: {error}"))?;
    std::fs::rename(&fetched, place.join(named)).map_err(|error| error.to_string())?;
    Ok(index)
}

/// The index as it is kept.
fn index() -> Result<Index, String> {
    index_of(KEPT)
}

/// The index in the file `named`.
fn index_of(named: &str) -> Result<Index, String> {
    let kept = place()?.join(named);
    let read = std::fs::read(&kept).map_err(|error| format!("{}: {error}", kept.display()))?;
    serde_json::from_slice(&read).map_err(|error| format!("{}: {error}", kept.display()))
}

/// How an entry is started on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// From its binary, downloaded and unpacked.
    Binary,
    /// As a package the named runner runs (`npx`, `uvx`).
    Package(&'static str),
    /// It has nothing to start here.
    None,
}

impl Entry {
    fn start(&self, platform: &str) -> Start {
        let binary = self.distribution.binary.get(platform);
        if binary.is_some_and(|binary| binary.env.is_empty()) {
            Start::Binary
        } else if self.distribution.npx.is_some() {
            Start::Package("npx")
        } else if self.distribution.uvx.is_some() {
            Start::Package("uvx")
        } else {
            Start::None
        }
    }
}

/// An entry of the index, as a list of them says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// Its icon, an SVG's text, where it is kept.
    pub icon: Option<String>,
    pub start: Start,
    pub state: State,
}

/// Whether an index is kept.
pub fn kept() -> bool {
    place().is_ok_and(|place| place.join(KEPT).is_file())
}

/// The entries of the index kept, in its order.
pub fn listed() -> Result<Vec<Listed>, String> {
    let platform = platform();
    let status = status();
    let entries = index()?.agents.into_iter().map(|entry| Listed {
        start: entry.start(&platform),
        icon: kept_icon(&entry.id),
        state: {
            let start = Some(entry.start(&platform));
            state_in(&status, &entry.id, start, Some(&entry.version))
        },
        id: entry.id,
        name: entry.name,
        version: entry.version,
        description: entry.description,
    });
    Ok(entries.collect())
}

/// The versions the index looked at ([`look`]) names, by entry, where
/// they are not the kept index's.
pub fn newer() -> BTreeMap<String, String> {
    let (Ok(kept), Ok(looked_at)) = (index(), index_of(LOOKED_AT)) else {
        return BTreeMap::new();
    };
    let kept: BTreeMap<&str, &str> = (kept.agents.iter())
        .map(|entry| (entry.id.as_str(), entry.version.as_str()))
        .collect();
    (looked_at.agents.into_iter())
        .filter(|entry| kept.get(entry.id.as_str()) != Some(&entry.version.as_str()))
        .map(|entry| (entry.id, entry.version))
        .collect()
}

/// Fetches the index to look at beside the one kept, which stays what
/// the agents the settings name are started as: where it changes none of
/// them, it is kept in place of the one kept there and then. The answer
/// is how many entries it changed, and how many of those the settings
/// name.
pub async fn look() -> Result<(usize, usize), String> {
    on_index("Fetching…", async {
        crate::agent::look_at_index().await?;
        let newer = newer();
        let ours = newer.keys().filter(|id| wanted(id)).count();
        // (Before the settings are read, which entries are in use is not
        // known.)
        let read = WANTED.with(|wanted| wanted.borrow().is_some());
        if read && ours == 0 && !newer.is_empty() {
            crate::agent::keep_looked_at().await?;
        }
        Ok((newer.len(), ours))
    })
    .await
}

/// [`look`], as it is done in the background.
pub async fn look_at_index() -> Result<(), String> {
    fetched_as(LOOKED_AT).await.map(|_| ())
}

/// Keeps the index looked at in place of the one kept, and makes each of
/// `ids`, the entries in use, ready to start as it says. What could not
/// be made ready is said, the rest done.
pub async fn take(ids: Vec<String>) -> Result<(), String> {
    on_index("Updating…", async move {
        crate::agent::keep_looked_at().await?;
        let mut failed = Vec::new();
        for id in ids {
            let made = crate::agent::make_ready(id.clone());
            if let Err(error) = on_entry(&id, "Updating…", made).await {
                failed.push(error);
            }
        }
        match failed.is_empty() {
            true => Ok(()),
            false => Err(failed.join("; ")),
        }
    })
    .await
}

/// Keeps the index looked at, where there is one, in place of the one
/// kept: as it is done in the background.
pub async fn keep_looked_at() -> Result<(), String> {
    let place = place()?;
    let looked_at = place.join(LOOKED_AT);
    match looked_at.is_file() {
        true => std::fs::rename(&looked_at, place.join(KEPT)).map_err(|error| error.to_string()),
        false => Ok(()),
    }
}

/// Fetches the icon of each entry of the index kept that has none kept.
pub async fn fetch_icons() {
    let turns = TURNS.with(Turns::clone);
    let fetched = turns.take(Lane::Icons, crate::agent::fetch_icons).await;
    if fetched.is_ok() {
        change(|_| ());
    }
}

/// [`fetch_icons`], as it is done in the background.
pub async fn fetch_missing_icons() {
    for entry in index().map(|index| index.agents).unwrap_or_default() {
        icon(&entry).await;
    }
}

/// Takes away what was unpacked of the entry `id`.
pub async fn discard(id: &str) -> Result<(), String> {
    on_entry(id, "Removing…", crate::agent::discard(id.to_string())).await
}

/// [`discard`], as it is done in the background.
pub async fn discard_unpacked(id: String) -> Result<(), String> {
    let directory = place()?.join(inside(&id)?);
    match std::fs::remove_dir_all(&directory) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {error}", directory.display()))
        }
        _ => Ok(()),
    }
}

/// The command the agent the configuration names `agent`, the registry's
/// entry `id`, is started with: its binary for this machine, unpacked,
/// where it has one the shell can start, else its package, run with `npx`
/// or `uvx`. What its sessions are shown as is taken from the entry.
pub async fn command(agent: &str, id: &str) -> Result<Vec<String>, String> {
    follow();
    // (Fetched first where none is kept.)
    if !kept() {
        refresh().await?;
    }
    let Ready {
        name,
        icon,
        command,
    } = ready(id, "Starting…").await?;
    let shown = Shown { name, icon };
    SHOWN.with(|kept| kept.borrow_mut().insert(agent.to_string(), shown));
    Ok(command)
}

/// Makes the registry's entry `id` ready to start, saying `word` of it
/// meanwhile, and gives what it is started as.
pub async fn ready(id: &str, word: &'static str) -> Result<Ready, String> {
    let readying = READYING.with(Doing::clone);
    let made = id.to_string();
    let work = move || async move {
        let making = crate::agent::make_ready(made.clone());
        on_entry(&made, word, making).await
    };
    (readying.once(id.to_string(), work)).await
}

/// The registry's entry `id` made ready to start, as it is done in the
/// background: its icon fetched, and its binary unpacked where it is
/// started from that.
pub async fn make_ready(id: String) -> Result<Ready, String> {
    let entry = (index()?.agents.into_iter())
        .find(|entry| entry.id == id)
        .ok_or_else(|| format!("the ACP registry has no agent `{id}`"))?;
    let shown = Shown {
        name: Some(entry.name.clone()),
        icon: icon(&entry).await,
    };
    let ready = |command| Ready {
        name: shown.name.clone(),
        icon: shown.icon.clone(),
        command,
    };
    let id = &entry.id;
    let platform = platform();
    let binary = entry.distribution.binary.get(&platform);
    // (The shell starts a command with its own environment.)
    if let Some(binary) = binary.filter(|binary| binary.env.is_empty()) {
        let command = unpacked(&entry, binary).await?;
        return Ok(ready(command));
    }
    let run = |runner: &str, package: &Package| {
        (std::iter::once(runner.to_string()))
            .chain(std::iter::once(package.package.clone()))
            .chain(package.args.iter().cloned())
            .collect()
    };
    if let Some(package) = &entry.distribution.npx {
        return Ok(ready(run("npx", package)));
    }
    if let Some(package) = &entry.distribution.uvx {
        return Ok(ready(run("uvx", package)));
    }
    Err(match binary {
        Some(_) => format!("`{id}` is started with an environment of its own, not yet given"),
        None => format!("`{id}` has nothing to start on {platform}"),
    })
}

/// The command of `entry`'s `binary`, unpacked where it was not, or was of
/// another version.
async fn unpacked(entry: &Entry, binary: &Binary) -> Result<Vec<String>, String> {
    let place = place()?;
    let directory = place.join(&entry.id);
    let program = directory.join(program_of(&binary.cmd)?);
    let command = |program: &Path| {
        (std::iter::once(program.to_string_lossy().into_owned()))
            .chain(binary.args.iter().cloned())
            .collect()
    };
    let version = directory.join(".version");
    if std::fs::read_to_string(&version).is_ok_and(|kept| kept == entry.version)
        && program.is_file()
    {
        return Ok(command(&program));
    }
    let archive = place.join(format!("{}.download", entry.id));
    let digest = download(&binary.archive, &archive).await?;
    if let Some(expected) = &binary.sha256 {
        let got: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        if !got.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(&archive);
            return Err(format!(
                "{}: its digest is not the registry's",
                binary.archive
            ));
        }
    }
    let fresh = place.join(format!("{}.new", entry.id));
    let _ = std::fs::remove_dir_all(&fresh);
    std::fs::create_dir_all(&fresh).map_err(|error| error.to_string())?;
    let unpacking = unpack(&binary.archive, &binary.cmd, &archive, &fresh).await;
    let _ = std::fs::remove_file(&archive);
    unpacking.inspect_err(|_| _ = std::fs::remove_dir_all(&fresh))?;
    std::fs::write(fresh.join(".version"), &entry.version).map_err(|error| error.to_string())?;
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::rename(&fresh, &directory).map_err(|error| error.to_string())?;
    Ok(command(&program))
}

/// `path` as a path inside a directory, empty where it names the directory
/// itself (an archive's `./`): refused where it would leave it.
fn inside(path: &str) -> Result<PathBuf, String> {
    let mut made = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => made.push(part),
            Component::CurDir => {}
            _ => return Err(format!("{path}: not inside what is unpacked")),
        }
    }
    Ok(made)
}

/// The program `cmd` names, inside what is unpacked: refused where it
/// names the directory itself.
fn program_of(cmd: &str) -> Result<PathBuf, String> {
    let made = inside(cmd)?;
    match made.as_os_str().is_empty() {
        true => Err(format!("{cmd}: names nothing")),
        false => Ok(made),
    }
}

/// Unpacks `archive`, downloaded from `url`, into `into`: as its name
/// says, a tarball, a zip, or the program itself, `cmd`.
async fn unpack(url: &str, cmd: &str, archive: &Path, into: &Path) -> Result<(), String> {
    let said = |error: &dyn std::fmt::Display| format!("{url}: {error}");
    let named = url.to_ascii_lowercase();
    let file = std::fs::File::open(archive).map_err(|error| said(&error))?;
    let file = std::io::BufReader::with_capacity(PIECE, file);
    if named.ends_with(".tar.gz") || named.ends_with(".tgz") {
        untar(flate2::read::GzDecoder::new(file), into).await
    } else if named.ends_with(".tar.bz2") || named.ends_with(".tbz2") {
        untar(bzip2::read::BzDecoder::new(file), into).await
    } else if named.ends_with(".zip") {
        unzip(file, into).await
    } else {
        let program = into.join(program_of(cmd)?);
        write_out(file, &program, true).await
    }
    .map_err(|error| said(&error))
}

/// Writes what `from` reads to the file `to`, made with its directories,
/// yielding between pieces; one that can be run is made so.
async fn write_out(mut from: impl Read, to: &Path, run: bool) -> Result<(), String> {
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", to.display());
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|error| said(&error))?;
    }
    let mut written = std::fs::File::create(to).map_err(|error| said(&error))?;
    let mut piece = Vec::with_capacity(PIECE);
    loop {
        piece.clear();
        (from.by_ref().take(PIECE as u64))
            .read_to_end(&mut piece)
            .map_err(|error| said(&error))?;
        if piece.is_empty() {
            break;
        }
        written.write_all(&piece).map_err(|error| said(&error))?;
        wit_bindgen::yield_async().await;
    }
    drop(written);
    if run {
        files::set_executable(&to.to_string_lossy())?;
    }
    Ok(())
}

async fn untar(from: impl Read, into: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(from);
    let entries = archive.entries().map_err(|error| error.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path().map_err(|error| error.to_string())?;
        let path = into.join(inside(&path.to_string_lossy())?);
        let header = entry.header();
        match header.entry_type() {
            tar::EntryType::Directory => {
                std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                let run = header.mode().is_ok_and(|mode| mode & 0o111 != 0);
                write_out(entry, &path, run).await?;
            }
            // (Links and the rest are not unpacked: WASI's files make
            // none.)
            _ => {}
        }
    }
    Ok(())
}

async fn unzip(from: impl Read + std::io::Seek, into: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(from).map_err(|error| error.to_string())?;
    for at in 0..archive.len() {
        let file = archive.by_index(at).map_err(|error| error.to_string())?;
        let name = file.name().map_err(|error| error.to_string())?;
        let path = into.join(inside(&name)?);
        if file.is_dir() {
            std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            continue;
        }
        let run = file.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        write_out(file, &path, run).await?;
    }
    Ok(())
}
