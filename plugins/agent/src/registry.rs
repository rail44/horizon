//! Agents of the ACP registry (`docs/agent-as-extension-design.md`,
//! "Agents from the ACP registry"): the configuration names one by its
//! entry's id, and the entry says how it is started. The registry's index
//! is kept in Horizon's data and fetched again only when asked
//! (`refresh`), so a start never takes a release unseen; an agent the
//! entry gives as a binary is downloaded, checked against its digest
//! where the entry has one, and unpacked beside the index, where it is
//! kept until the index names another version.
//!
//! The fetching and the unpacking are done in the extension's second
//! instance (`background`, `wit/registry.wit`), off the thread its views
//! are on: [`command`] and [`refresh`] ask it, and wait. The work there
//! is done in pieces, each yielding, so that what else is asked of that
//! instance goes on beside it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use horizon_ui::guest::bindings::horizon::ui::{agent_program, files, network};
use serde::Deserialize;

use crate::agent::exports::horizon_ext::agent::registry as answered;
use crate::agent::horizon_ext::agent::registry as background;
use crate::wait::Doing;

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
    /// In the second instance, the index being fetched: one fetch at a
    /// time, as it is written to one place.
    static FETCHING: Doing<(), Result<String, String>> = Doing::default();
    /// In the second instance, the entries being made ready to start, by
    /// their ids: one at a time each, as what an entry gives is written
    /// to places of its id.
    static READYING: Doing<String, Result<Ready, String>> = Doing::default();
}

/// What a session of the agent the configuration names `agent` is shown
/// as: its entry's name and icon, once it has been started from the
/// registry; nothing for an agent of a command.
pub fn shown(agent: &str) -> Shown {
    SHOWN.with(|shown| shown.borrow().get(agent).cloned().unwrap_or_default())
}

/// The icon of `entry`, kept beside the index: fetched where it was not.
/// None where it cannot be had: the session is shown without it.
async fn icon(entry: &Entry) -> Option<String> {
    let kept = place()
        .ok()?
        .join("icons")
        .join(format!("{}.svg", entry.id));
    if let Ok(svg) = std::fs::read_to_string(&kept) {
        return Some(svg);
    }
    std::fs::create_dir_all(kept.parent()?).ok()?;
    download(entry.icon.as_deref()?, &kept).await.ok()?;
    std::fs::read_to_string(&kept).ok()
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
    let mut body = network::fetch(url.to_string()).await?;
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
    background::refresh().await
}

/// [`refresh`], as the second instance does it.
pub async fn fetch_again() -> Result<String, String> {
    let fetching = FETCHING.with(Doing::clone);
    fetching.once((), fetch_index).await
}

async fn fetch_index() -> Result<String, String> {
    let place = place()?;
    let fetched = place.join("registry.json.fetched");
    download(INDEX, &fetched).await?;
    let read = std::fs::read(&fetched).map_err(|error| error.to_string())?;
    let index: Index =
        serde_json::from_slice(&read).map_err(|error| format!("{INDEX}: {error}"))?;
    std::fs::rename(&fetched, place.join("registry.json")).map_err(|error| error.to_string())?;
    Ok(format!("{} agents listed", index.agents.len()))
}

/// The index as it is kept; fetched first where none is.
async fn index() -> Result<Index, String> {
    let kept = place()?.join("registry.json");
    if !kept.is_file() {
        fetch_again().await?;
    }
    let read = std::fs::read(&kept).map_err(|error| format!("{}: {error}", kept.display()))?;
    serde_json::from_slice(&read).map_err(|error| format!("{}: {error}", kept.display()))
}

/// The command the agent the configuration names `agent`, the registry's
/// entry `id`, is started with: its binary for this machine, unpacked,
/// where it has one the shell can start, else its package, run with `npx`
/// or `uvx`. What its sessions are shown as is taken from the entry.
pub async fn command(agent: &str, id: &str) -> Result<Vec<String>, String> {
    let background::Ready {
        name,
        icon,
        command,
    } = background::make_ready(id.to_string()).await?;
    let shown = Shown { name, icon };
    SHOWN.with(|kept| kept.borrow_mut().insert(agent.to_string(), shown));
    Ok(command)
}

/// The registry's entry `id` made ready to start, as the second instance
/// does it.
pub async fn make_ready(id: String) -> Result<answered::Ready, String> {
    let index = index().await?;
    let entry = (index.agents.into_iter())
        .find(|entry| entry.id == id)
        .ok_or_else(|| format!("the ACP registry has no agent `{id}`"))?;
    let readying = READYING.with(Doing::clone);
    let Ready { shown, command } = readying.once(id, move || ready(entry)).await?;
    Ok(answered::Ready {
        name: shown.name,
        icon: shown.icon,
        command,
    })
}

/// An entry ready to start.
#[derive(Clone)]
struct Ready {
    shown: Shown,
    command: Vec<String>,
}

/// `entry` made ready to start: its icon fetched, and its binary unpacked
/// where it is started from that.
async fn ready(entry: Entry) -> Result<Ready, String> {
    let shown = Shown {
        name: Some(entry.name.clone()),
        icon: icon(&entry).await,
    };
    let id = &entry.id;
    let platform = agent_program::platform();
    let binary = entry.distribution.binary.get(&platform);
    // (The shell starts a command with its own environment.)
    if let Some(binary) = binary.filter(|binary| binary.env.is_empty()) {
        let command = unpacked(&entry, binary).await?;
        return Ok(Ready { shown, command });
    }
    let run = |runner: &str, package: &Package| {
        (std::iter::once(runner.to_string()))
            .chain(std::iter::once(package.package.clone()))
            .chain(package.args.iter().cloned())
            .collect()
    };
    if let Some(package) = &entry.distribution.npx {
        let command = run("npx", package);
        return Ok(Ready { shown, command });
    }
    if let Some(package) = &entry.distribution.uvx {
        let command = run("uvx", package);
        return Ok(Ready { shown, command });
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
    let program = directory.join(inside(&binary.cmd)?);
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

/// `path` as a path inside a directory: refused where it would leave it.
fn inside(path: &str) -> Result<PathBuf, String> {
    let mut made = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => made.push(part),
            Component::CurDir => {}
            _ => return Err(format!("{path}: not inside what is unpacked")),
        }
    }
    match made.as_os_str().is_empty() {
        true => Err(format!("{path}: names nothing")),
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
        let program = into.join(inside(cmd)?);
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
        let path = into.join(inside(file.name())?);
        if file.is_dir() {
            std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            continue;
        }
        let run = file.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        write_out(file, &path, run).await?;
    }
    Ok(())
}
