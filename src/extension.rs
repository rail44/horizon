//! An extension: a view built as a wasm component. The component's file
//! is the whole of it: its manifest is a custom section of the wasm
//! ([`MANIFEST`]).
//!
//! The component declares what is its own: the state a pane keeps of it
//! (the type `mount` takes and `state` gives), its commands (the
//! functions of its `commands` interface), and whether it opens files
//! (`horizon:ui/opener`). Everything every plugin has
//! comes from `horizon-ui`'s SDK. The manifest says what the component's
//! types cannot: the extension's name and title, its commands' titles
//! and descriptions, the media types of the files it opens, and what it
//! may read. The two are matched when the
//! component is loaded, and one whose commands differ is refused. An
//! extension written in Rust has both made from one description
//! (`horizon_ui::plugin`), so they cannot differ.
//!
//! A pane's state is kept as the value's text in WAVE, the WIT values'
//! text format, and given back to `mount` when the pane is made again.

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use wasmtime::Engine;
use wasmtime::component::types::{
    Component as ComponentType, ComponentFunc, ComponentInstance, ComponentItem, ResourceType, Type,
};
use wasmtime::component::{Accessor, ResourceAny, Val};
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

use crate::plugin::Given;
use crate::plugin_host::{
    Asks, Compiled, Failure, Limits, Loaded, Plugin, State, Uses, compile, instantiate, offered,
};
use crate::wake::Wake;

/// The custom section of a component that holds its manifest, as JSON.
pub const MANIFEST: &str = "horizon:manifest";

/// The manifest in the component `bytes`, if it has one.
fn manifest_in(bytes: &[u8]) -> Option<String> {
    (wasmparser::Parser::new(0).parse_all(bytes)).find_map(|part| match part.ok()? {
        wasmparser::Payload::CustomSection(section) if section.name() == MANIFEST => {
            String::from_utf8(section.data().to_vec()).ok()
        }
        _ => None,
    })
}

/// What an extension's manifest says.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    plugin: ManifestPlugin,
    /// The extension's own commands, by their names.
    #[serde(default)]
    commands: BTreeMap<String, ManifestCommand>,
    /// Of each view a pane shows, by its name.
    #[serde(default)]
    views: BTreeMap<String, ManifestView>,
    /// The media types of the files it opens (`crate::media_type`).
    #[serde(default)]
    opens: Vec<String>,
    #[serde(default)]
    access: Access,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestView {
    /// What it is called among several.
    #[serde(default)]
    title: Option<String>,
    /// Its icon, an SVG's text.
    #[serde(default)]
    icon: Option<String>,
    /// Whether it is the one of several the extension's name names.
    #[serde(default)]
    main: bool,
    /// How each parameter of `create` is asked for, by the parameter's name.
    #[serde(default)]
    create: BTreeMap<String, ManifestParameter>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestParameter {
    /// For a file: the media types of the files to choose among
    /// (`crate::media_type`); any file when there are none.
    #[serde(default)]
    types: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestPlugin {
    name: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestCommand {
    title: String,
    description: String,
    #[serde(default)]
    destructive: bool,
}

/// What the extension is lent of the files.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    /// Directories, lent to it read-only at the same paths.
    #[serde(default)]
    read: Vec<String>,
    /// Directories it may write in too, made if they are not there. One
    /// may begin with [`DATA`] or [`CONFIG`].
    #[serde(default)]
    write: Vec<String>,
    /// The hosts it fetches from, each of which its person permits
    /// (`crate::permits`).
    #[serde(default)]
    fetch: Vec<String>,
    /// Whether it starts programs, each of which its person permits.
    #[serde(default)]
    start: bool,
    /// Whether it reads the workspace's sessions.
    #[serde(default)]
    workspace: bool,
    /// Whether it acts on any of the workspace's sessions, not only those
    /// it hosts, and reads them.
    #[serde(default)]
    sessions: bool,
    /// Whether it changes the theme.
    #[serde(default)]
    theme: bool,
}

/// Where a lent directory begins when it is in Horizon's own data:
/// `{data}/wiki` is the `horizon/wiki` of the data home, wherever the
/// environment puts that.
const DATA: &str = "{data}";

/// Where a lent directory begins when it is beside Horizon's config
/// file: `{config}/flows` is the `flows` of the directory `config.toml`
/// is in, wherever the environment puts that.
const CONFIG: &str = "{config}";

/// Where a directory the manifest names is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lent {
    /// In Horizon's own data.
    Data,
    /// Beside Horizon's config file.
    Config,
    Elsewhere,
}

/// A directory the manifest names, as it is on this machine, and where
/// that is.
fn lent(named: &str) -> Result<(PathBuf, Lent), String> {
    let under = |rest: &str, directory: PathBuf| directory.join(rest.trim_start_matches('/'));
    if let Some(rest) = named.strip_prefix(DATA) {
        let home = horizon_project::data_home().ok_or("no data home to lend from")?;
        return Ok((under(rest, home.join("horizon")), Lent::Data));
    }
    if let Some(rest) = named.strip_prefix(CONFIG) {
        let beside = horizon_config::resolved_path()
            .and_then(|file| Some(file.parent()?.to_path_buf()))
            .ok_or("no config directory to lend from")?;
        return Ok((under(rest, beside), Lent::Config));
    }
    Ok((PathBuf::from(named), Lent::Elsewhere))
}

/// Where the directories the manifest names are.
fn located(named: &[String]) -> Vec<PathBuf> {
    (named.iter())
        .map(|named| lent(named).map_or_else(|_| PathBuf::from(named), |(directory, _)| directory))
        .collect()
}

/// A command of an extension, as the palette lists it.
pub struct ExtensionCommand {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub destructive: bool,
    /// The types of its parameters: one that takes any is not the
    /// palette's to carry out.
    pub parameters: Vec<Type>,
    /// Whether it answers whoever ran it (`result<string, string>`), or
    /// gives nothing.
    pub answers: bool,
}

/// What hears a command's answer: what it answered, or, dropped before
/// it did (the instance stopped, or was gone), that it was not carried
/// out.
struct Answer {
    name: String,
    told: Option<Told>,
}

/// Told a command's answer.
type Told = Box<dyn FnOnce(Result<String, String>)>;

impl Answer {
    fn give(mut self, answer: Result<String, String>) {
        if let Some(told) = self.told.take() {
            told(answer);
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if let Some(told) = self.told.take() {
            told(Err(format!("`{}` was not carried out", self.name)));
        }
    }
}

/// What a command's results say: its answer, or none.
fn answered(results: &[Val]) -> Result<String, String> {
    let text = |value: &Option<Box<Val>>| match value.as_deref() {
        Some(Val::String(text)) => text.clone(),
        _ => String::new(),
    };
    match results.first() {
        Some(Val::Result(Ok(given))) => Ok(text(given)),
        Some(Val::Result(Err(refused))) => Err(text(refused)),
        _ => Ok(String::new()),
    }
}

/// A package loaded: its component compiled, matched with its manifest.
pub struct Extension {
    pub name: &'static str,
    pub title: String,
    /// The views a pane shows of it (`pane-<view>`), in their order. One
    /// without is its own commands, or what it does elsewhere, only.
    pub views: Vec<View>,
    /// Its own commands, which need no pane (`commands`).
    pub commands: Vec<ExtensionCommand>,
    /// The media types of the files it opens (`horizon:ui/opener`); none
    /// when it opens none.
    pub opens: Vec<String>,
    /// Whether it has a view the bottom of the window shows
    /// (`horizon:ui/status-bar`).
    pub status_bar: bool,
    /// The component's file.
    pub file: PathBuf,
    compiled: Compiled,
    /// The directories lent to it, as the manifest names them: to read,
    /// and to write in too.
    read: Vec<String>,
    write: Vec<String>,
    /// What it says it reaches outside the page: its fetches and starts.
    pub reaches: crate::permits::Declared,
    /// What it says it acts on of the workspace's own: the rest is not
    /// given to it.
    pub governs: Governs,
    /// The interfaces of other extensions' it imports, and of its own its
    /// second instance answers.
    uses: Uses,
    /// The interfaces of other extensions' it imports
    /// (`horizon-ext:<name>/<interface>`).
    pub calls: Vec<String>,
    /// The interfaces it provides to other extensions
    /// (`horizon-ext:<name>/<interface>`), each with the names of its
    /// resources.
    pub provides: HashMap<String, Vec<String>>,
}

/// What an extension's manifest says it acts on of what is the
/// workspace's own, beyond what it hosts and its own pane (`access`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Governs {
    /// The workspace's sessions to read: each one's kind, title,
    /// directory and what it is doing.
    pub workspace: bool,
    /// Any of the workspace's sessions: it reads them, ends each, and
    /// opens a terminal beside each. Without, it acts on those it hosts.
    pub sessions: bool,
    /// The theme: it applies and saves one.
    pub theme: bool,
}

/// A view a pane shows of an extension.
pub struct View {
    /// Its name among the extension's.
    pub name: &'static str,
    /// What the workspace names a pane's plugin by: the extension's own
    /// name for its one view, or its main one, else `<extension>.<view>`.
    pub named: &'static str,
    /// Whether it is the one of several the extension's name names.
    main: bool,
    /// What it is called: its own title, else the extension's.
    pub title: String,
    /// Its icon, an SVG's text, where its manifest says one.
    pub icon: Option<String>,
    /// What a pane keeps of it: the type its `mount` takes an `option`
    /// of. None when its panes keep nothing (its `mount` takes nothing).
    state: Option<Type>,
    /// What a new pane of it is made from, if it says (`create`): what
    /// `create` takes, in order.
    pub creates: Option<Vec<Parameter>>,
}

impl View {
    /// Whether it is the one of several the extension's name names.
    pub fn is_main(&self) -> bool {
        self.main
    }

    /// Whether its panes keep a state.
    pub fn keeps_state(&self) -> bool {
        self.state.is_some()
    }

    /// Whether a new pane of it is made with nothing typed: its `create`
    /// takes no text that may not be left out.
    pub fn made_where_nobody_types(&self) -> bool {
        !(self.creates.iter().flatten()).any(|parameter| {
            matches!(
                parameter,
                Parameter::Text {
                    optional: false,
                    ..
                }
            )
        })
    }

    /// The interface it is exported in.
    fn interface(&self) -> String {
        format!("pane-{}", self.name)
    }
}

/// The extension and the view a pane's plugin name names: `<extension>`
/// for an extension's one view, or its main one, `<extension>.<view>` for
/// another of several.
pub fn view_named(name: &str) -> (&str, Option<&str>) {
    match name.split_once('.') {
        Some((extension, view)) => (extension, Some(view)),
        None => (name, None),
    }
}

/// One thing an extension's `create` takes to make a new pane's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parameter {
    /// A file, chosen among those of one of `types` (any file when
    /// there are none).
    File { name: String, types: Vec<String> },
    /// Words: the next argument of the command line. One that is
    /// `optional` may be left out.
    Text { name: String, optional: bool },
    /// Where the pane was asked for. Nobody is asked for it.
    WorkingDirectory,
}

/// What `create` is called with for one parameter.
enum Handed {
    File(PathBuf),
    Text(String),
    /// A text that may be left out, and whether it was.
    OptionalText(Option<String>),
    WorkingDirectory(PathBuf),
}

/// `text`, kept for as long as the shell runs: a command's name and texts
/// are named by `&'static str` wherever commands are.
fn kept(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// What a component declares of a view: its name, the type its `mount`
/// takes an `option` of, and what its `create` takes.
type DeclaredView = (String, Option<Type>, Option<Vec<Parameter>>);

/// What a component declares of a command: its name, its parameters'
/// types, and whether it answers.
type DeclaredCommand = (String, Vec<Type>, bool);

/// What a component declares of itself, read from its type.
#[derive(Default)]
struct Shape {
    /// Its views of a pane (`pane-<view>`, each with a `mount`).
    views: Vec<DeclaredView>,
    /// Those of its `commands` interface.
    commands: Vec<DeclaredCommand>,
    /// Whether it exports `horizon:ui/opener` with an `open` in it.
    opener: bool,
    /// Whether it exports `horizon:ui/status-bar` with a `mount` in it.
    status_bar: bool,
}

/// Reads what the component exports, and holds it to what an extension
/// must export.
fn shape_of(compiled: &Compiled, provides: bool) -> Result<Shape, String> {
    let engine = &compiled.engine;
    let exported = compiled.component.component_type();
    let file = host_resource(&exported, engine, "file");
    let working_directory = host_resource(&exported, engine, "working-directory");
    let mut shape = Shape::default();
    let mut events = false;
    for (name, item) in exported.exports(engine) {
        match (name, item.ty) {
            (name, ComponentItem::ComponentInstance(instance)) if name.starts_with("pane-") => {
                shape.views.push(view_shape(
                    name,
                    &instance,
                    engine,
                    file.as_ref(),
                    working_directory.as_ref(),
                )?);
            }
            ("commands", ComponentItem::ComponentInstance(instance)) => {
                shape.commands = interface_commands(&instance, engine)?;
            }
            (OPENER, ComponentItem::ComponentInstance(instance)) => {
                shape.opener = exports_function(&instance, engine, "open");
                if !shape.opener {
                    return Err(format!("the component's `{OPENER}` exports no `open`"));
                }
            }
            (STATUS_BAR, ComponentItem::ComponentInstance(instance)) => {
                shape.status_bar = exports_function(&instance, engine, "mount");
                if !shape.status_bar {
                    return Err(format!("the component's `{STATUS_BAR}` exports no `mount`"));
                }
            }
            (name, ComponentItem::ComponentInstance(_))
                if name.starts_with("horizon:ui/events") =>
            {
                events = true;
            }
            _ => {}
        }
    }
    if shape.views.is_empty()
        && shape.commands.is_empty()
        && !shape.opener
        && !shape.status_bar
        && !provides
    {
        return Err(
            "the component exports no `pane`, no command of its own, no `open`, no status bar \
             and no interface it provides"
                .to_string(),
        );
    }
    if !events {
        return Err("the component does not export `horizon:ui/events`".to_string());
    }
    Ok(shape)
}

/// The host's resource `wanted`, as the component imports it.
fn host_resource(exported: &ComponentType, engine: &Engine, wanted: &str) -> Option<ResourceType> {
    (exported.imports(engine))
        .filter(|(name, _)| name.starts_with("horizon:ui/files"))
        .find_map(|(_, item)| match item.ty {
            ComponentItem::ComponentInstance(instance) => {
                (instance.exports(engine)).find_map(|(name, item)| match item.ty {
                    ComponentItem::Resource(resource) if name == wanted => Some(resource),
                    _ => None,
                })
            }
            _ => None,
        })
}

/// What the `pane-<view>` interface `exported` declares: the view's name,
/// the type its `mount` takes an `option` of, and what its `create` takes.
fn view_shape(
    exported: &str,
    instance: &ComponentInstance,
    engine: &Engine,
    file: Option<&ResourceType>,
    working_directory: Option<&ResourceType>,
) -> Result<DeclaredView, String> {
    let (mut mounted, mut state, mut creates) = (false, None, None);
    for (name, item) in instance.exports(engine) {
        match (name, item.ty) {
            // (Given the state kept, an `option` of it, where its panes
            // keep one.)
            ("mount", ComponentItem::ComponentFunc(function)) => {
                mounted = true;
                state = (function.params().next()).and_then(|(_, ty)| match ty {
                    Type::Option(kept) => Some(kept.ty()),
                    _ => None,
                });
            }
            ("create", ComponentItem::ComponentFunc(function)) => {
                creates = Some(create_parameters(&function, file, working_directory)?);
            }
            _ => {}
        }
    }
    if !mounted {
        return Err(format!("the component's `{exported}` exports no `mount`"));
    }
    Ok((
        exported.trim_start_matches("pane-").to_string(),
        state,
        creates,
    ))
}

/// What `create` takes, as the host asks for each.
fn create_parameters(
    function: &ComponentFunc,
    file: Option<&ResourceType>,
    working_directory: Option<&ResourceType>,
) -> Result<Vec<Parameter>, String> {
    let mut taken = Vec::new();
    for (name, ty) in function.params() {
        let name = name.to_string();
        taken.push(match ty {
            Type::Own(resource) if file == Some(&resource) => Parameter::File {
                name,
                types: Vec::new(),
            },
            Type::Own(resource) if working_directory == Some(&resource) => {
                Parameter::WorkingDirectory
            }
            Type::String => Parameter::Text {
                name,
                optional: false,
            },
            Type::Option(inner) if inner.ty() == Type::String => Parameter::Text {
                name,
                optional: true,
            },
            _ => {
                return Err(format!(
                    "`create` takes `{name}`, which the host has no way to ask for: a \
                     file, a text or where the pane was asked for"
                ));
            }
        });
    }
    let files = (taken.iter())
        .filter(|parameter| matches!(parameter, Parameter::File { .. }))
        .count();
    if files > 1 {
        return Err("`create` takes more than one file".to_string());
    }
    Ok(taken)
}

/// What the interface `instance` exports as commands: each one's name, its
/// parameters' types, and whether it answers.
fn interface_commands(
    instance: &ComponentInstance,
    engine: &Engine,
) -> Result<Vec<DeclaredCommand>, String> {
    let mut commands = Vec::new();
    for (command, item) in instance.exports(engine) {
        let ComponentItem::ComponentFunc(function) = item.ty else {
            continue;
        };
        let taken: Vec<Type> = function.params().map(|(_, ty)| ty).collect();
        let results: Vec<Type> = function.results().collect();
        let answers = match results.as_slice() {
            [] => false,
            [Type::Result(result)]
                if matches!(result.ok(), Some(Type::String))
                    && matches!(result.err(), Some(Type::String)) =>
            {
                true
            }
            _ => {
                return Err(format!(
                    "the command `{command}` answers with other than \
                     `result<string, string>`"
                ));
            }
        };
        commands.push((command.to_string(), taken, answers));
    }
    Ok(commands)
}

/// Whether the interface `instance` exports `name` as a function.
fn exports_function(instance: &ComponentInstance, engine: &Engine, name: &str) -> bool {
    (instance.exports(engine)).any(|(exported, item)| {
        exported == name && matches!(item.ty, ComponentItem::ComponentFunc(_))
    })
}

/// The interface a component that opens files exports.
const OPENER: &str = "horizon:ui/opener";

/// The interface a component that shows the status bar exports.
const STATUS_BAR: &str = "horizon:ui/status-bar";

/// Holds the commands the component exports and the ones the manifest
/// names to each other: each must name the other.
fn match_commands(
    exported: &[String],
    named: &BTreeMap<String, ManifestCommand>,
) -> Result<(), String> {
    for function in exported {
        if !named.contains_key(function) {
            return Err(format!(
                "the manifest says nothing of the command `{function}`"
            ));
        }
    }
    for name in named.keys() {
        if !exported.contains(name) {
            return Err(format!("the component has no command `{name}`"));
        }
    }
    Ok(())
}

/// The views a component declares, each matched with what the manifest
/// says of it: its title, and the media types of `create`'s file. A view
/// the manifest names and the component does not export is said.
fn matched_views(
    views: Vec<DeclaredView>,
    said: &mut BTreeMap<String, ManifestView>,
    plugin: &ManifestPlugin,
) -> Result<Vec<View>, String> {
    let several = views.len() > 1;
    let mut matched = Vec::new();
    for (name, state, mut creates) in views {
        let mut of_view = (said.remove(&name)).unwrap_or_default();
        for parameter in creates.iter_mut().flatten() {
            if let Parameter::File { name, types } = parameter {
                *types = (of_view.create.remove(name.as_str()))
                    .unwrap_or_default()
                    .types;
            }
        }
        if let Some(parameter) = of_view.create.keys().next() {
            return Err(format!(
                "the view `{name}`'s `create` has no file parameter `{parameter}`"
            ));
        }
        let named = match several && !of_view.main {
            true => kept(format!("{}.{name}", plugin.name)),
            false => kept(plugin.name.clone()),
        };
        matched.push(View {
            named,
            main: of_view.main,
            name: kept(name),
            title: of_view.title.unwrap_or_else(|| plugin.title.clone()),
            icon: of_view.icon,
            state,
            creates,
        });
    }
    if let Some(name) = said.keys().next() {
        return Err(format!(
            "the manifest says of a view `{name}` it does not export"
        ));
    }
    Ok(matched)
}

/// The commands the manifest names, each with the parameters the
/// component's `commands` interface takes and whether it answers.
fn listed_commands(
    commands: BTreeMap<String, ManifestCommand>,
    declared: &[DeclaredCommand],
) -> Vec<ExtensionCommand> {
    (commands.into_iter())
        .map(|(name, command)| {
            let (parameters, answers) = (declared.iter())
                .find(|(taking, ..)| *taking == name)
                .map(|(_, parameters, answers)| (parameters.clone(), *answers))
                .unwrap_or_default();
            ExtensionCommand {
                name: kept(name),
                title: kept(command.title),
                description: kept(command.description),
                destructive: command.destructive,
                parameters,
                answers,
            }
        })
        .collect()
}

/// The most bytes one read or write of an extension's file takes. Each
/// waits for a turn of the extension's, as the file is read or written on
/// a thread of its own, so a large file read or written a piece at a time
/// takes as many turns as it has pieces; wasmtime's own is 64 KiB.
const IO_MOST: std::num::NonZeroUsize = std::num::NonZeroUsize::new(1 << 20).unwrap();

impl Extension {
    /// The extension whose component is at `file`.
    pub fn load(file: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
        let manifest = manifest_in(&bytes)
            .ok_or_else(|| format!("the component has no manifest (`{MANIFEST}`)"))?;
        let mut manifest: Manifest =
            serde_json::from_str(&manifest).map_err(|error| format!("the manifest: {error}"))?;
        let compiled = compile(file)?;
        // What it uses of other extensions', provides, and answers in its
        // second instance is what its component imports and exports.
        let crate::provided::Interfaces {
            used,
            provided,
            background,
        } = crate::provided::interfaces(&compiled.component);
        // What it provides to others is of its own package alone: another
        // extension's interface is that extension's to provide.
        let own = format!("{}{}/", crate::provided::PROVIDED, manifest.plugin.name);
        if let Some(other) = (provided.iter()).find(|interface| {
            interface.starts_with(crate::provided::PROVIDED) && !interface.starts_with(&own)
        }) {
            return Err(format!(
                "it exports `{other}`, which is another extension's to provide"
            ));
        }
        // (Before a pane is made of it: an extension built for a host
        // that offered something else is not one a pane can show.)
        offered(&compiled, &background).map_err(|error| {
            format!("it asks of the host what this Horizon does not offer: {error}")
        })?;
        let Shape {
            views,
            commands: commands_taking,
            opener,
            status_bar,
        } = shape_of(&compiled, !provided.is_empty())?;
        let provides = crate::provided::exported(&compiled.component, &provided)?;
        for (interface, _, functions) in crate::provided::imported(&compiled.component, &background)
        {
            if !background.contains(&interface) {
                continue;
            }
            // (The first instance does not wait on its thread for the
            // second's.)
            if let Some((function, _)) = functions.iter().find(|(_, asynchronous)| !asynchronous) {
                return Err(format!(
                    "`{function}` of `{interface}`, which its manifest's `background` names, \
                     is not `async`"
                ));
            }
        }
        match (opener, manifest.opens.is_empty()) {
            (true, true) => return Err("the manifest says no media type `open` opens".to_string()),
            (false, false) => {
                return Err(format!(
                    "the manifest says what it opens, and it exports no `{OPENER}`"
                ));
            }
            _ => {}
        }
        let named: Vec<String> = commands_taking
            .iter()
            .map(|(name, ..)| name.clone())
            .collect();
        match_commands(&named, &manifest.commands)?;
        let matched = matched_views(views, &mut manifest.views, &manifest.plugin)?;
        Ok(Self {
            name: kept(manifest.plugin.name),
            title: manifest.plugin.title,
            views: matched,
            commands: listed_commands(manifest.commands, &commands_taking),
            opens: manifest.opens,
            status_bar,
            file: file.to_path_buf(),
            compiled,
            read: manifest.access.read,
            write: manifest.access.write,
            reaches: crate::permits::Declared {
                fetch: manifest.access.fetch,
                start: manifest.access.start,
            },
            governs: Governs {
                workspace: manifest.access.workspace || manifest.access.sessions,
                sessions: manifest.access.sessions,
                theme: manifest.access.theme,
            },
            calls: used.clone(),
            uses: Uses::new(used, background),
            provides,
        })
    }

    /// The extension in a store of its own, for one pane: given what it may
    /// read and `asks`; `failed` is told what it said if it traps.
    pub fn instantiate(
        self: &Arc<Self>,
        asks: Asks,
        wake: Wake,
        failed: Failure,
    ) -> Result<Running, String> {
        self.instantiate_within(asks, Limits::default(), wake, failed)
    }

    /// The directories lent to it to read, where they are on this machine;
    /// one that cannot be found is as its manifest names it.
    pub fn reads(&self) -> Vec<PathBuf> {
        located(&self.read)
    }

    /// [`Self::reads`], of those it writes in too.
    pub fn writes(&self) -> Vec<PathBuf> {
        located(&self.write)
    }

    /// What its manifest says it reaches outside the page.
    pub fn reaches(&self) -> &crate::permits::Declared {
        &self.reaches
    }

    /// [`Self::instantiate`], ended past `limits` in place of the host's
    /// own.
    pub fn instantiate_within(
        self: &Arc<Self>,
        asks: Asks,
        limits: Limits,
        wake: Wake,
        failed: Failure,
    ) -> Result<Running, String> {
        let mut writable = Vec::new();
        let wasi = self.lent_context(&mut writable)?;
        // (Its second instance is lent the same.)
        let background = match self.uses.backgrounds().is_empty() {
            true => None,
            false => Some(self.lent_context(&mut Vec::new())?),
        };
        let lent = crate::plugin_host::Lent {
            wasi,
            writable,
            background,
        };
        let loaded = instantiate(
            &self.compiled,
            lent,
            self.uses.clone(),
            asks,
            limits,
            wake,
            failed,
        )
        .map_err(|error| format!("{error:#}"))?;
        Ok(Running {
            extension: self.clone(),
            loaded,
        })
    }
}

impl Extension {
    /// The WASI context of an instance of it, with the directories its
    /// manifest names lent; those it writes in are put in `writable`.
    fn lent_context(&self, writable: &mut Vec<PathBuf>) -> Result<wasmtime_wasi::WasiCtx, String> {
        let mut wasi = WasiCtxBuilder::new();
        wasi.max_io_size(IO_MOST);
        let (mut in_data, mut in_config) = (false, false);
        let named = (self.read.iter().map(|named| (named, FsPerms::ReadOnly)))
            .chain(self.write.iter().map(|named| (named, FsPerms::ReadWrite)));
        for (named, perms) in named {
            let (directory, of) = lent(named)?;
            in_data |= of == Lent::Data;
            in_config |= of == Lent::Config;
            let said = |error: &dyn std::fmt::Display| format!("{}: {error}", directory.display());
            if matches!(perms, FsPerms::ReadWrite) {
                std::fs::create_dir_all(&directory).map_err(|error| said(&error))?;
                writable.push(directory.clone());
            }
            // What a person keeps beside the config file is theirs to
            // make: one not there has nothing to read.
            if of == Lent::Config && !directory.is_dir() {
                continue;
            }
            let path = directory.to_string_lossy();
            wasi.preopened_dir(&directory, &*path, perms)
                .map_err(|error| said(&error))?;
        }
        // What is lent of Horizon's data is where the extension would
        // look for it: it reads the data home as Horizon's own code does.
        if let Some(home) = horizon_project::data_home().filter(|_| in_data) {
            wasi.env("HORIZON_DATA_HOME", home.to_string_lossy());
        }
        // And of what is beside the config file: it reads where that is
        // as Horizon does.
        if let Some(file) = horizon_config::resolved_path().filter(|_| in_config) {
            wasi.env("HORIZON_CONFIG", file.to_string_lossy());
        }
        // The machine, which a wasm extension's own build does not say:
        // as the ACP registry names a binary's target.
        wasi.env("HORIZON_PLATFORM", crate::agent_program::platform());
        Ok(wasi.build())
    }

    /// Its view of a pane `named` names (`None`: its one view, or the one
    /// of several that is its main one).
    pub fn view(&self, named: Option<&str>) -> Option<&View> {
        match named {
            Some(named) => (self.views.iter()).find(|view| view.name == named),
            None => match self.views.as_slice() {
                [one] => Some(one),
                several => several.iter().find(|view| view.main),
            },
        }
    }

    /// Its view `view` as the workspace names a pane's plugin
    /// ([`View::named`]).
    pub fn view_name(&self, view: &str) -> &'static str {
        self.view(Some(view)).map_or(self.name, |view| view.named)
    }

    /// Its view `view`, or why there is none.
    fn shown_in_a_pane(&self, view: &str) -> Result<&View, String> {
        self.view(Some(view))
            .ok_or_else(|| format!("`{}` has no view `{view}` a pane shows", self.name))
    }

    /// The media types of the files the view `view`'s `create`'s file is
    /// chosen among, if it takes a file.
    pub fn file_asked_for(&self, view: &str) -> Option<&[String]> {
        let view = self.view(Some(view))?;
        (view.creates.iter().flatten()).find_map(|parameter| match parameter {
            Parameter::File { types, .. } => Some(types.as_slice()),
            _ => None,
        })
    }

    /// The state of a new pane of the view `view`, as text, made from what
    /// was `given` on the command line: a file is a path from where it was
    /// run, a text the next argument. `None` for a view whose panes are
    /// made from nothing.
    pub fn created_from(
        &self,
        view: &str,
        running: &Running,
        given: &mut Given,
    ) -> Result<Option<String>, String> {
        self.created_by(view, running, |parameter| {
            Ok(match parameter {
                Parameter::File { name, .. } => Handed::File(given.file(&format!("`{name}`"))?),
                Parameter::Text {
                    name,
                    optional: false,
                } => {
                    let text = given.argument();
                    Handed::Text(text.ok_or_else(|| format!("`{name}` is needed"))?)
                }
                Parameter::Text { optional: true, .. } => Handed::OptionalText(given.argument()),
                Parameter::WorkingDirectory => Handed::WorkingDirectory(given.directory.clone()),
            })
        })
    }

    /// The state of a new pane of the view `view`, as text, made where
    /// nobody types: on `file`, if `create` takes one, a person having
    /// chosen it, with `directory` as where the pane was asked for. A text
    /// that may be left out is; one that may not cannot be asked for here.
    pub fn created_on(
        &self,
        view: &str,
        running: &Running,
        file: Option<PathBuf>,
        directory: &Path,
    ) -> Result<Option<String>, String> {
        self.created_by(view, running, |parameter| {
            Ok(match parameter {
                Parameter::File { name, .. } => {
                    Handed::File(file.clone().ok_or_else(|| format!("`{name}` is needed"))?)
                }
                Parameter::Text {
                    name,
                    optional: false,
                } => {
                    return Err(format!(
                        "`{name}` is asked for on the command line: `horizon new {} <{name}>`",
                        self.view_name(view)
                    ));
                }
                Parameter::Text { optional: true, .. } => Handed::OptionalText(None),
                Parameter::WorkingDirectory => Handed::WorkingDirectory(directory.to_path_buf()),
            })
        })
    }

    /// The state of a new pane of the view `view`, as text, made from what
    /// `handed` makes of each of the parameters its `create` takes, asked of
    /// its instance `running`. `None` for a view whose panes are made from
    /// nothing.
    fn created_by(
        &self,
        view: &str,
        running: &Running,
        mut handed: impl FnMut(&Parameter) -> Result<Handed, String>,
    ) -> Result<Option<String>, String> {
        let shown = self.shown_in_a_pane(view)?;
        let Some(parameters) = &shown.creates else {
            return Ok(None);
        };
        let mut values = Vec::new();
        for parameter in parameters {
            values.push(handed(parameter)?);
        }
        self.create(shown, running, values).map(Some)
    }

    /// What the view `view`'s `create` makes of what it is `handed`, asked
    /// of its instance `running`.
    fn create(
        &self,
        view: &View,
        running: &Running,
        handed: Vec<Handed>,
    ) -> Result<String, String> {
        let interface = view.interface();
        let state = running.loaded.call(|plugin, accessor| {
            Box::pin(async move {
                let create = function(plugin, accessor, Some(&interface), "create")?;
                let mut values = Vec::new();
                for handed in handed {
                    values.push(match handed {
                        Handed::Text(text) => Val::String(text),
                        Handed::OptionalText(text) => {
                            Val::Option(text.map(|text| Box::new(Val::String(text))))
                        }
                        Handed::File(path) => accessor.with(|mut access| {
                            let file = access.data_mut().file(path)?;
                            ResourceAny::try_from_resource(file, &mut access).map(Val::Resource)
                        })?,
                        Handed::WorkingDirectory(path) => accessor.with(|mut access| {
                            let directory = access.data_mut().working_directory(path)?;
                            ResourceAny::try_from_resource(directory, &mut access)
                                .map(Val::Resource)
                        })?,
                    });
                }
                let mut answer = [Val::Bool(false)];
                create
                    .call_concurrent(accessor, &values, &mut answer)
                    .await?;
                Ok(answer[0].clone())
            })
        });
        // (A `create` that may refuse says why in words.)
        let state = match state {
            Some(Val::Result(Ok(made))) => made.map(|made| *made),
            Some(Val::Result(Err(refused))) => {
                return Err(match refused.as_deref() {
                    Some(Val::String(why)) => why.clone(),
                    _ => "`create` refused".to_string(),
                });
            }
            other => other,
        };
        state
            .and_then(|state| state.to_wave().ok())
            .ok_or_else(|| "`create` gave no state".to_string())
    }
}

impl Extension {
    /// Its own command `name`, or why there is none.
    fn command(&self, name: &str) -> Result<&ExtensionCommand, String> {
        (self.commands.iter())
            .find(|command| command.name == name)
            .ok_or_else(|| format!("`{}` has no command `{name}`", self.name))
    }

    /// Whether `args`, WAVE text, are what its own command `name` takes.
    pub fn check_command(&self, name: &str, args: &[String]) -> Result<(), String> {
        given(name, &self.command(name)?.parameters, args).map(drop)
    }

    /// Carries out the extension's own command `name` in its instance
    /// `running`, given each parameter as WAVE text, beside the instance's
    /// other work: `answered` hears what it answers, or why it was not
    /// carried out.
    pub fn run_command(
        &self,
        running: &Running,
        name: &str,
        args: &[String],
        answered: impl FnOnce(Result<String, String>) + 'static,
    ) {
        let command = match self.command(name) {
            Ok(command) => command,
            Err(error) => return answered(Err(error)),
        };
        let given = match given(name, &command.parameters, args) {
            Ok(given) => given,
            Err(error) => return answered(Err(error)),
        };
        let answers = command.answers;
        let answer = Answer {
            name: name.to_string(),
            told: Some(Box::new(answered)),
        };
        let named = name.to_string();
        running.loaded.queue(move |plugin, accessor| {
            Box::pin(async move {
                let command = function(plugin, accessor, Some("commands"), &named)?;
                let mut results = match answers {
                    true => vec![Val::Bool(false)],
                    false => Vec::new(),
                };
                command
                    .call_concurrent(accessor, &given, &mut results)
                    .await?;
                answer.give(self::answered(&results));
                Ok(())
            })
        });
    }
}

impl Extension {
    /// Whether it opens `path`: a file of a media type it says it opens.
    pub fn opens(&self, path: &Path) -> bool {
        crate::media_type::is_of(path, &self.opens)
    }

    /// Opens the file at `path` in its instance `running`.
    pub fn open(&self, running: &Running, path: &Path) -> Result<(), String> {
        if self.opens.is_empty() {
            return Err(format!("`{}` opens no file", self.name));
        }
        let path = path.to_path_buf();
        let opened = running.loaded.call(|plugin, accessor| {
            Box::pin(async move {
                let open = function(plugin, accessor, Some(OPENER), "open")?;
                let file = accessor.with(|mut access| {
                    let file = access.data_mut().file(path)?;
                    ResourceAny::try_from_resource(file, &mut access).map(Val::Resource)
                })?;
                open.call_concurrent(accessor, &[file], &mut []).await
            })
        });
        opened.ok_or_else(|| format!("`{}` did not open the file", self.name))
    }
}

impl Extension {
    /// Shows the status bar in its instance `running`: the bar's view,
    /// its root node.
    pub fn show_status_bar(&self, running: &Running) -> Result<u64, String> {
        if !self.status_bar {
            return Err(format!("`{}` shows no status bar", self.name));
        }
        root_of(&running.loaded, STATUS_BAR, Vec::new())
            .ok_or_else(|| "the status bar was not built".to_string())
    }
}

/// An extension running: for a pane, or for a command of its own.
pub struct Running {
    extension: Arc<Extension>,
    loaded: Rc<Loaded>,
}

impl Running {
    /// Builds its view `view` on `state`, the text a pane kept (none for
    /// a new pane): its root node.
    pub fn mount(&self, view: &str, state: Option<&str>) -> Result<u64, String> {
        let view = (self.extension.view(Some(view)))
            .ok_or_else(|| format!("`{}` has no view `{view}`", self.extension.name))?;
        let interface = view.interface();
        let given = match (&view.state, state) {
            // (Its panes keep nothing: `mount` takes nothing.)
            (None, _) => Vec::new(),
            (Some(kept), Some(text)) => {
                let value = Val::from_wave(kept, text)
                    .map_err(|error| format!("the state kept, {text:?}: {error}"))?;
                vec![Val::Option(Some(Box::new(value)))]
            }
            (Some(_), None) => vec![Val::Option(None)],
        };
        root_of(&self.loaded, &interface, given).ok_or_else(|| "the view was not built".to_string())
    }

    /// Lets go of its view whose root is `root`.
    pub fn unmount(&self, root: u64) {
        self.loaded.unmount(root);
    }

    /// Carries out the command `name` the view's element `element`
    /// declares in its document; `false` where it declares none of that
    /// name.
    pub fn command(&self, element: horizon_ui::El, name: &str) -> bool {
        self.loaded.command(element.0, name)
    }

    /// Has the extension follow the page: its work after each layout, its
    /// effects when the page's run.
    pub fn follow(&self) {
        self.loaded.follow();
    }

    /// Has it make `call`, and waits here until it has (`Loaded::call`).
    pub fn make(
        &self,
        call: impl for<'a> FnOnce(
            &'a Plugin,
            &'a Accessor<State>,
        ) -> crate::plugin_host::Calling<'a, ()>
        + 'static,
    ) {
        let _ = self.loaded.call(call);
    }

    /// Has it make `call` beside its other work (`Loaded::queue`).
    pub fn queue(
        &self,
        call: impl for<'a> FnOnce(
            &'a Plugin,
            &'a Accessor<State>,
        ) -> crate::plugin_host::Calling<'a, ()>
        + 'static,
    ) {
        self.loaded.queue(call);
    }

    /// Whether it has stopped: trapped, or ended.
    pub fn stopped(&self) -> bool {
        self.loaded.gone()
    }
}

/// `args`, WAVE text, as the values of `name`'s `parameters`.
fn given(name: &str, parameters: &[Type], args: &[String]) -> Result<Vec<Val>, String> {
    if parameters.len() != args.len() {
        return Err(format!(
            "`{name}` takes {} arguments, given {}",
            parameters.len(),
            args.len()
        ));
    }
    (parameters.iter().zip(args))
        .map(|(ty, text)| {
            Val::from_wave(ty, text).map_err(|error| format!("`{name}`'s {text:?}: {error}"))
        })
        .collect()
}

/// The function `name` the plugin exports, inside the interface `within`
/// if one is given.
fn function(
    plugin: &Plugin,
    accessor: &Accessor<State>,
    within: Option<&str>,
    name: &str,
) -> wasmtime::Result<wasmtime::component::Func> {
    let instance = &plugin.instance;
    let none = |name: &str| wasmtime::Error::msg(format!("no `{name}`"));
    accessor.with(|mut access| {
        let within = match within {
            Some(within) => Some(
                (instance.get_export_index(&mut access, None, within))
                    .ok_or_else(|| none(within))?,
            ),
            None => None,
        };
        let index = (instance.get_export_index(&mut access, within.as_ref(), name))
            .ok_or_else(|| none(name))?;
        instance
            .get_func(&mut access, index)
            .ok_or_else(|| wasmtime::Error::msg(format!("`{name}` is not a function")))
    })
}

/// The root node the interface `within` mounts with `given`.
fn root_of(loaded: &Rc<Loaded>, within: &str, given: Vec<Val>) -> Option<u64> {
    let within = within.to_string();
    let root = loaded.call(move |plugin, accessor| {
        Box::pin(async move {
            let mount = function(plugin, accessor, Some(&within), "mount")?;
            let mut answer = [Val::U64(0)];
            (mount.call_concurrent(accessor, &given, &mut answer)).await?;
            Ok(answer[0].clone())
        })
    });
    match root {
        Some(Val::U64(root)) => Some(root),
        _ => None,
    }
}

/// The components of the extensions that come with the shell, by their
/// files' names and the packages they are built from.
pub const OWN: [(&str, &str); 10] = [
    ("horizon_markdown_plugin.wasm", "horizon-markdown-plugin"),
    (
        "horizon_theme_settings_plugin.wasm",
        "horizon-theme-settings-plugin",
    ),
    ("horizon_wiki_plugin.wasm", "horizon-wiki-plugin"),
    // The board's task list and threads (`docs/board-as-extension-design.md`).
    ("horizon_board_plugin.wasm", "horizon-board-plugin"),
    ("horizon_sessions_plugin.wasm", "horizon-sessions-plugin"),
    ("horizon_image_plugin.wasm", "horizon-image-plugin"),
    (
        "horizon_status_bar_plugin.wasm",
        "horizon-status-bar-plugin",
    ),
    // The agent's client and its view (`docs/agent-as-extension-design.md`).
    ("horizon_agent_plugin.wasm", "horizon-agent-plugin"),
    // Requests sent for other extensions with a key put on them
    // (`docs/task-workflow-design.md`).
    (
        "horizon_credentials_plugin.wasm",
        "horizon-credentials-plugin",
    ),
    // Flows carried out (`docs/task-workflow-design.md`).
    ("horizon_flows_plugin.wasm", "horizon-flows-plugin"),
];

/// The files of the extensions that come with the shell: each beside the
/// executable, or where cargo builds it for the executable's profile
/// (`target/wasm32-wasip3/<profile>` beside `target/<profile>`). One that
/// is in neither place is said on stderr, with how it is built, and left
/// out: the views it has are then not there.
pub fn own() -> Vec<PathBuf> {
    let Some(beside) = (std::env::current_exe().ok())
        .and_then(|executable| executable.parent().map(Path::to_path_buf))
    else {
        return Vec::new();
    };
    own_in(&beside)
}

/// [`own`], for an executable in `beside`.
pub fn own_in(beside: &Path) -> Vec<PathBuf> {
    let built = (beside.parent().zip(beside.file_name()))
        .map(|(target, profile)| target.join("wasm32-wasip3").join(profile));
    (OWN.iter())
        .filter_map(|(file, package)| {
            let found = [Some(beside.to_path_buf()), built.clone()]
                .into_iter()
                .flatten()
                .map(|directory| directory.join(file))
                .find(|file| file.is_file());
            if found.is_none() {
                eprintln!(
                    "horizon: no {file} ({package}) beside the executable; \
                     build the extensions with `scripts/extensions.sh build`"
                );
            }
            found
        })
        .collect()
}

/// The extensions whose components are at `files` (the configuration's)
/// and at `own` (the shell's), those that load; what kept one from
/// loading is said on stderr. One the configuration names takes the
/// place of the shell's own of the same name.
pub fn load_all(files: &[String], own: &[PathBuf]) -> Vec<Arc<Extension>> {
    let configured = files.iter().map(|file| horizon_config::expand_home(file));
    let mut loaded: Vec<Arc<Extension>> = Vec::new();
    for file in configured.chain(own.iter().cloned()) {
        match Extension::load(&file) {
            Ok(extension) => {
                if loaded.iter().all(|other| other.name != extension.name) {
                    loaded.push(Arc::new(extension));
                }
            }
            Err(error) => eprintln!("horizon extension {}: {error}", file.display()),
        }
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(commands: &[&str]) -> BTreeMap<String, ManifestCommand> {
        (commands.iter())
            .map(|name| {
                (
                    name.to_string(),
                    ManifestCommand {
                        title: String::new(),
                        description: String::new(),
                        destructive: false,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn matching_command_lists_agree() {
        let exported = vec!["back".to_string()];
        assert!(match_commands(&exported, &named(&["back"])).is_ok());
    }

    #[test]
    fn an_exported_command_the_manifest_omits_is_refused() {
        let exported = vec!["back".to_string(), "forward".to_string()];
        let error = match_commands(&exported, &named(&["back"])).unwrap_err();
        assert!(error.contains("forward"), "{error}");
    }

    #[test]
    fn a_named_command_the_component_lacks_is_refused() {
        let exported = vec!["back".to_string()];
        let error = match_commands(&exported, &named(&["back", "forward"])).unwrap_err();
        assert!(error.contains("forward"), "{error}");
    }

    #[test]
    fn a_component_without_commands_matches_an_empty_manifest() {
        assert!(match_commands(&[], &BTreeMap::new()).is_ok());
    }
}
