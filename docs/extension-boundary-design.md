# Extension boundary

Status: the layer of the boundary is decided and built ("Decided", board
#76). What an extension is made of -- its instance, its views, its jobs --
is decided again in "An extension's shape" (board #95, 2026-12-02), and
built: the extensions, the board among them
(`docs/board-as-extension-design.md`), the terminal and the preview. The
comparison of three models the layer was decided from is in this file's
history.

A view is a function that builds elements once and follows signals
afterwards (`crates/horizon-ui`: `El`, `Page`). An extension is such a view
in a WebAssembly component, shown in a pane beside the built-in ones. This
document sets out how a view in a guest can run and what can cross between
it and Horizon, to choose one.

What is wanted of the boundary (board #75's follow-up, 2026-11-13):

- Horizon's own views, such as the Markdown view, can move out of the
  binary into extensions.
- Other kinds of view can be added the same way.
- A guest builds any view. What a view can express, and how its code is
  written, do not depend on its being in a plugin.

## Why wasm

An extension's code is not trusted: an agent that writes one writes bugs,
and one that was injected writes malice. A wasm component has memory of
its own and calls only what the host hands it, one file runs on Linux and
macOS, and making and dropping an instance is a safe reload. A native
library loaded into the process was not taken: Rust has no stable ABI,
unloading one is unsound in practice, and its crash is the host's.

## An extension's shape

Decided 2026-12-02 on board #95; built (the stages at the end), several
views of a pane in one extension with their names and `guest::show`
included. Still to be: which view of the status bar is shown, when an
extension has two.

**One instance for each extension.** An extension's panes, its view at the
bottom of the window, its jobs and what it provides to other extensions
are in one instance of its component, which runs while any of them is
used: a view shown, a job running, a call into it that has not returned
or a resource it handed out held. It is let go of once none is. A trap
ends all of it, and reading the extension again makes all of it again.
Within the instance its views, jobs and provided interfaces are plain
Rust to each other: the agent's view uses the agent's sessions without
crossing to the shell and back. A preview pane runs its own instance, of
the component being written.

**A view is a component, declared by where it is shown.** Each is a
module of the plugin's, marked with its place, and in it a `struct` that
is a `horizon_ui::Component`:

```rust
#[horizon_ui::plugin(name = "board", title = "Board")]
mod board {
    #[view(pane, title = "Thread")]
    pub mod thread {
        #[derive(Clone)]
        pub struct State { pub task: u64 }

        pub struct Thread {
            /// What the workspace keeps of the pane.
            pub state: Accessor<State>,
            /// Told the state to keep.
            pub on_state: Callback<State>,
        }

        impl Component for Thread {
            fn view(self) -> El { .. }
        }

        #[create]
        pub fn create(task: u64) -> State { .. }
    }

    #[view(status_bar)]
    pub mod bar { .. }   // a component with no props
}
```

The place says what the component is given. In a pane, the state the
workspace keeps (`state`), which the workspace holds and saves, and the
way to have it keep another (`on_state`), as a component is given what
it shows and tells what it would change (`crates/horizon-ui/src/component.rs`).
At the bottom of the window, nothing. Another place is another value of
the attribute. A view is named by the extension and its module
(`board.thread`); an extension with one view of a place is named by
itself (`horizon new markdown`), as is the one of several an extension
marks `main` (`horizon new agent`, beside `agent.agents`; board #152). Which view is at the bottom of the
window is the configuration's (`<extension>.<view>`), else the one
Horizon comes with.

**A view's title and its commands are in its document**, as its keys
are: an element says them, and the shell reads them from the document.
The root of a pane's view says the pane's title (`El::title`, a value or
a closure, as `El::text`); an element declares commands as it declares
keys (`El::commands`, `Command::new(name, title, handler)`), and the
palette, the key bindings and the command line find the commands the
elements the focus is in declare, as the bar finds their keys. Such a
command takes nothing; one that takes arguments is a job.

**A job is a function called with typed arguments.** What the shell
calls apart from a view -- an extension's own command, opening a file
of a media type, making a new pane's state -- is a function of the
plugin's, `async` or not, marked by who calls it (`#[command(..)]`,
`#[open(types = [..])]`, `#[create]`), whose parameters the host reads
from its type and asks for by it. The instance runs while a job does.
An extension's own command answers whoever ran it: it returns
`Result<String, String>`, or nothing, and the command line is answered
with that once it has (`docs/board-as-extension-design.md`).
What an extension runs apart from its views is a job it starts itself;
it does not call itself through the shell.

**What a view asks of the workspace is the host's to lend**, as opening
a URL is: `guest::show(state, Place::Beside | Aside | Here | NewTab)` shows a
view of the extension's on `state` (the view `state` is of) -- beside,
in the pane the tab has of that view or else a split, in place of the
asking pane's view, or in a new tab. It takes the keys, but aside:
beside, too, and only where the asking pane is shown now. A view over the workspace stays
what a view opens with the values it has (`guest::modal`): it is not
declared, as nothing would make it again.

## Decided

The decisions and who made them are on board #76. What they come to:

- **The layer.** The boundary carries operations on the document (model
  1): the guest has the signals and the handlers, and the document is the
  host's. What crosses is named and means what the DOM, CSS and event
  standards say, and types are written in WIT the way `webidl2wit` writes
  WebIDL's. No existing protocol is taken whole: `browser.wit` (the DOM
  converted mechanically) has nothing written against it yet, wasm-bindgen's
  convention is JavaScript glue, and remote-dom is JavaScript's and has no
  way to read the layout.
- **One operation, one call.** A read between writes is then answered from
  what was written. Making many of the same thing from a template made
  once and cloned (the DOM's `<template>` and `cloneNode`), and handing
  changes over together, are taken up when a case is measured to need
  them (board #80).
- **Nodes are numbers.** A node crosses as a `u64`, and the host keeps
  which a plugin owns. Naming them by WIT resources, so the runtime knows
  whose a node is and when it is let go, is taken up when it is needed
  (board #80).
- **The host delivers events.** It decides where an event goes and calls
  the guest's handler, which can stop the default or the propagation
  there and then. `browser.wit` has the guest subscribe and wait; this
  departs from it on purpose.
- **The document is synchronous; the world outside may not be.**
  Operations on the document and questions about the layout are plain
  calls. Waiting on the world outside is a component-model `async`
  function, and a guest's tasks are run from the UI thread's loop ("Who
  drives"): a plugin is one future that goes on for as long as it does,
  which makes this shell's calls into it and lets its tasks go on; a
  wake wakes the page, whose effects poll it (`src/plugin_host/driving.rs`). The
  guest's tasks
  are started by `events.tasks`, which the SDK implements; a view starts
  one with `horizon_ui::guest::spawn`.
- **What the host offers beside the document is grouped by what it is
  about**, one interface each in `horizon:ui`: `desktop` (`open-url`),
  `pane` (`set-state`, `show`), `files` (the `file` and `working-directory`
  resources, and `changes`), `theme` (the seed the shell's theme is
  derived from: `theme`, a state, `apply`, which draws the theme of a
  seed and writes nothing, `save`, which writes one and is `async`, and
  `path`). A file's changes are watched by the host: `wasi:filesystem`
  0.3 has no way to wait for one, and the host already watches files for
  its own views (`src/watch.rs`). They are a state (`files.changes`,
  `docs/host-state-streams-design.md`): how many times the file has
  changed and sat still, the file watched for as long as the stream is
  held, so a change that comes while the plugin reads the file is not
  lost. A view watches one with `horizon_ui::guest::watch`, which calls
  what it is given at each change.
- **A view reads what is selected of its own text.** The selection is the
  page's, as the DOM's is the document's: `document.selection`, a state
  (`docs/host-state-streams-design.md`), gives, for each element of the
  plugin's whose own lines of text it covers part of, that text and the
  bytes it covers; `document.attribute` reads an element's attribute and
  `document.contains` whether one is inside another, as the DOM's
  `getAttribute` and `contains` do. What is selected in another view's
  elements is not said. Setting the selection
  does not cross.
- **wasmtime 50.** Done.
- **The first extension is the Markdown view**, which has taken the
  built-in one's place: `markdown` is the extension, and the shell has no
  plugin of its own for it. The view's code is the extension's too
  (`plugins/markdown`): it is built for a guest only, over `horizon-ui`,
  `horizon-components` (what views are made of: the chips, the controls,
  Markdown as elements) and `horizon-markdown` (the front matter, the
  links), and nothing of the shell's. It is tested through a pane
  (`tests/extension.rs`), in the gate. It reads files through WASI, with
  `/` lent read-only.
- **The extensions are read once the shell is drawn.** At startup as at
  `Reload Config`: off the UI thread, and the panes that show one are
  made again when they have been read. Until then a pane of one kept
  from the last run says it is being read, and one asked for by name
  (`horizon new <extension>`) is refused with that said.
- **Where an extension's component is.** The ones Horizon comes with are
  beside its executable, as its daemons are, or where cargo builds them
  for the executable's profile (`target/wasm32-wasip3/<profile>`);
  `cargo build --workspace` does not build them, and one that is not
  there is said at startup and left out. The others are named in
  `config.toml`, and one of those with the name of one Horizon comes with
  takes its place. Both are read at startup and by `Reload Config`; an extension whose
  component is built again is read again by itself, and the panes that
  show an extension read again are made again on the state they keep
  (`src/workspace/extensions.rs`). One being written on a branch is
  looked at in a preview pane, from its component's file, beside the
  one in use (`docs/preview-pane-design.md`).
- **A view that paints itself comes later**, through a subset of Canvas
  2D if at all.
- **The boundary has no version: an extension is held to it by type,
  when it is loaded.** What a component imports is held to what the
  host offers (`plugin_host::offered`, from `Extension::load`), and what
  it exports to what an extension must (`shape_of`), at startup and at
  `Reload Config`; one that does not fit is said on stderr with what did
  not, and left out, before any pane is made of it. A component asks
  only for what it uses, so the host offering more -- a function, an
  interface -- breaks nothing; a function taken away or given another
  type is what is refused (`instance export `open-url` has the wrong
  type: .. expected `string` found `u32``). A change of what a function
  means with its type kept is not seen. A version on the WIT package
  (`horizon:ui@0.1.0`) is the component model's own way to say that, and
  to offer two versions side by side; it is left until there is an
  extension that is not rebuilt with the shell.
- **A plugin's CSS is kept to its own elements by how it is written.**
  A sheet goes into the host's document as it is (`adopt-sheet`), beside
  the shell's own views', which are written the same way: with
  `css_module!`, which gives every class a name no other sheet has and
  refuses a rule whose selector names none of them (`div { .. }`), so a
  rule is over the elements its view put the class on. It refuses
  `@layer` too. The host does not look into a sheet, so this holds for a
  guest written with the SDK and not for one that calls `adopt-sheet`
  with CSS of its own. What the engine has for keeping such a sheet in
  (Blitz at the pinned revision, Stylo 0.22, measured 2026-11-16): a
  rule inside `@scope` is not applied at all; a sheet nested under a
  class (`.pane { <the sheet> }`) is kept to that class's subtree, with
  `@media` inside it working and `:root` inside it matching nothing, but
  a sheet wrapped as text gets out by closing the block, so the host
  would have to parse it; an `@layer` beside unlayered sheets fails a
  debug assertion in Stylo's rule tree. A sheet cannot reach the
  network: the shell resolves only `data:` URLs.

- **What an extension uses of the host's is what its component
  imports** (`docs/standard-interfaces-design.md`). Every plugin's world
  includes all of the host's interfaces, and the component built
  imports what its code calls, down to the function; the host holds the
  imports to what it offers (`offered`) and reads from them, not from
  the manifest, the interfaces of other extensions' it uses, provides,
  and answers in its second instance (`crate::provided::interfaces`).
  What is lent still depends on who shows it: a preview pane lends no
  sessions, no view over the workspace and no theme, and a call to one
  traps with what is not given. The directories lent are said in the
  manifest's `access` (`access(read = ["/"])`), what it reaches
  outside, as below, and what of the workspace's own it acts on beyond
  the sessions it hosts or reads of the workspace
  (`access(sessions = true)`, `access(workspace = true)`,
  `access(theme = true)`, `docs/standard-interfaces-design.md`, "What
  an extension acts on"). A page it opens (`open-url`) is opened as its
  person presses or types, and not by the extension itself. (Board #95 held the host's interfaces to a `uses` in the
  manifest besides; the proposal above takes it away.)
- **The theme settings are the second extension** (`plugins/theme-settings`),
  and the first whose panes keep nothing: a view without a `struct
  State` is given no state. It
  derives the colors it shows from the seed itself (`horizon-theme`, which
  builds for a guest), the same derivation the shell draws from. Its
  `access(theme = true)` says it changes the theme: no other extension is
  given it.
- **The wiki is the third extension** (`plugins/wiki`), and the first
  that writes: `access(write = ["{data}/wiki"])` lends it the wiki's
  directory of Horizon's own data, `{data}` being wherever the
  environment puts that, with `HORIZON_DATA_HOME` in its environment so
  that `horizon-wiki` finds the directory as it does in the shell's own
  processes. The host has nothing of the wiki's: the extension reads the
  pages and the comment logs, appends a comment to a log, and finds the
  project a page is of from the repository's files (a guest cannot run
  git). WASI has no file lock (one was taken out of `wasi:filesystem`
  before 0.2 and is in neither 0.2 nor 0.3), so its line is appended
  without the lock the daemon's writers take: a log is only appended to,
  a line at a time. `create` may refuse, in words (`result<state,
  string>`), which is what the command line answers with.
- **A directory beside the config file is lent as `{config}`**
  (2026-12-15): `access(read = ["{config}/flows"])` lends the flows
  extension the `flows` of the directory `config.toml` is in, with
  `HORIZON_CONFIG`, the file's path, in its environment. What a person
  keeps there is theirs to make: a directory that is not there is not
  lent, and not made.
- **The list of sessions is the fourth extension** (`plugins/sessions`),
  and the first that reads and acts on the workspace. Two interfaces of
  `horizon:ui` are for that, apart so that reading the sessions is not
  asking to change them: `workspace` (`workspace`, a state: its sessions
  -- each one's kind, title, directory, the project the directory is in,
  and what it is doing, the types of `sessions` -- with the focus and
  the cursor, `docs/host-state-streams-design.md`) and `session-control`
  (`show`, `terminate`, `open-terminal`, each on a session's id; and
  `open`, which shows a session of another extension's that the workspace
  may not have yet -- one started through `horizon-ext:agent/sessions` --
  and has the workspace keep it from there). The
  shell says what its sessions are whenever its model changes
  (`src/workspace/session_feed.rs`) and does what is asked with the
  functions its own commands use; it knows nothing of the list. The keys
  in the list (a step, the next that waits, a search, the question before
  a session is ended) are the view's own and are not commands of the
  shell. A project is the repository a directory is in, a linked
  worktree's being the repository it is a worktree of
  (`horizon_project::project_root_from_files`). A preview pane is given
  neither interface. Its `access(sessions = true)` says it acts on any
  of the workspace's sessions; another extension ends only those it
  hosts. `Manage Sessions` is the extension's own command,
  which puts the list over the workspace (`modal`, below): the same
  rows, in a component of its own that Escape and going to a session
  leave.
- **The status bar is an extension** (`plugins/status-bar`, board #84),
  and the first that a pane does not show: its view is a module marked
  `#[view(status_bar)]`, exported as `horizon:ui/status-bar`, and the
  shell shows the
  view of the extension named `status-bar` in its place at the bottom of
  the window, made again when that extension is read again or another of
  its name is used in its place. What it says is read through
  `horizon:ui/keys`: what the elements the focus is in keep of their keys
  (`focused`, each one's `data-keys` and whether it takes every key) and
  whether the focus is in a text field (`typing`), asked after a layout
  as `has-focus-within` is. The shell keeps its own keys the same way, on
  its root (workspace mode's, or the chords the configuration binds) and
  on a sheet over the workspace (which takes every key), so the bar knows
  nothing of the mode or of sheets; what it says of them all is
  `horizon_ui::keys::said`, in the extension.
- **A preview pane shows extensions only.** The preview plugins it also
  showed (views of the shell's own, built into wasm over sample data)
  went on 2026-11-16, and with them the root library's build for a guest
  and the world they exported (`docs/preview-pane-design.md`). The
  components' gallery is an extension the shell does not come with
  (`plugins/gallery`), and what the host does for a guest is tested with
  a fixture extension (`plugins/fixture`).
- **A pane's state is the extension's type.** The extension declares it
  in WIT; the view is given it as a prop and has the workspace keep
  another (`pane.set-state`, said of the view's root). The workspace
  saves it under the extension's name and gives it to the view when the
  pane is made again ("An extension's shape").
- **An extension's own command is a function it exports** (`commands`),
  which needs no pane; the commands of a pane are declared on its view's
  elements and read from its document ("An extension's shape"). Each view
  of a pane is an interface of its own, `pane-<view>` (`mount`,
  `create`); an extension has views of a pane, commands of its own, or
  both, and one without a view of a pane is not among the views to
  choose from. The shell lists its own commands, the
  cursor's pane's and
  every extension's own as one (`Shell::commands`), which is what the
  palette, the key bindings and the command line read; a binding keeps a
  command's name and the command is looked for when the chord is pressed.
- **An extension's own command is carried out in its instance**, which
  the command holds while it runs, and what it puts over the workspace
  after ("An extension's shape"). What it said if it stopped is said on
  stderr.
- **An extension puts a view over the workspace by holding a resource**
  (`modal.modal`): the view is in the sheet the shell's own lists are in
  (`src/workspace/over.rs`), with the keys, for as long as the resource
  is held, and its `shown`, a state, says once it is there no longer --
  the resource dropped, a press outside the sheet, Escape the view did
  not stop, or something else put over the workspace (one thing is there
  at a time). The view stays the extension's: the shell makes the sheet
  around it and removes the sheet from around it, and it holds the
  extension's instance while it is there. One a view opens goes if that
  view does. `horizon_ui::guest::modal` is the SDK's way to it.
- **A command's parameters are read from its type.** The host reads the
  exported function's parameter types at run time and asks for each in
  the palette by its type (a choice for an `enum`, a field for a
  string or a number). A file is a resource the host defines in its own
  WIT, since a type's name does not survive to run time; the palette asks
  for one with a file chooser, and the CLI takes a path, made absolute
  where the CLI runs. The CLI asks the running Horizon for the commands
  and their types over the control socket.
- **A new pane's state is made by a function the extension exports**
  (`create`), whose parameters the host asks for the same way. Making a
  pane is the host's one command, the plugin its argument: the view
  chooser inside Horizon, `horizon new <plugin> <arguments>` on the
  command line (`docs/cli-control-plane-design.md`). An extension's own
  commands are only what is its own, and reach the command line by
  their names. What `create` can take, each read from its type: a
  `file` (at most one), asked for with the file finder or taken as a
  path; a text (`string`, or `option<string>` for one that may be left
  out), the next argument of the command line; and a
  `working-directory`, a resource of the host's as `file` is, which
  nobody is asked for: where the pane was asked for (the directory the
  command line was run in, or the one the session under the cursor
  works in). Where nobody types -- the view chooser -- a text that may
  be left out is, and an extension with one that may not is made from
  the command line only. `create` is called in the extension's instance
  with what it takes, and the state it gives is what the new pane is
  mounted on
  (`Extension::create`). The manifest's `create.<parameter>` says how a
  parameter is asked for: for a file, the `extensions` to choose among.
  An extension without `create` gets a pane with no state. The export
  cannot be named `open`: a Rust guest's standard library defines that
  symbol.
- **A file is found by typing** (`src/finder/`): the files under a
  directory, listed off the UI thread with `.gitignore` and `.ignore`
  kept to (`.git` left out, dot files listed), and handed as they are
  found to `nucleo`, which matches them on threads of its own against
  what is typed, the way fzf's path scheme does, and wakes the page when
  it has something new. Every word has to be found, case matters once a
  capital is typed, and among equals the shorter path comes first; with
  nothing typed the files are in the order they were listed, each
  directory's by name. The best hundred are shown, each as its path with
  the directories muted and the typed characters marked; a path too long
  loses its start. The directory is the one the cursor's pane's session
  works in, or the one the shell was started in. A file outside it is
  named on the command line.
- **The built-in views are written to the same shape** (`src/plugin.rs`'s
  `Plugin`: a name, a state type, `create`; the view a component that
  declares its commands and title in its document, which the shell reads
  as it reads an extension's). The terminal is built in and runs in the shell's process,
  while its sessions stay in `horizon-terminald`. A pane is a plugin and,
  for the terminal, the session it shows; the session is the host's and
  is given to the plugin apart from its state. What the host needs of a kind of session -- the
  sessions its runtime runs, and how one ends -- the plugin provides
  (`SessionPlugin`), so listing, ending and the startup reconciliation
  with the runtimes do not depend on the kind.
- **A view that runs in its own process, and a backend a package brings,
  wait.** Neither core feature needs them now. What was found on the way
  (wRPC between a wasm view and a native backend, and why it blocks) is
  in `docs/research/plugin-backend-packaging-2026-11-14.md`.

- **An extension is one file**: a wasm component with its manifest in
  it, as a custom section (`horizon:manifest`, JSON: nobody writes it,
  the SDK's macro does). The component's
  world includes `horizon-ui`'s `imports` world and declares only what
  is its own: an interface `pane-<view>` for each view of a pane (its
  state's type, `mount` over it, `create`) and `commands`. What every
  plugin exports
  (`horizon:ui/events`) the SDK implements and exports. The manifest gives the name, the title,
  the commands' titles and descriptions (WIT has no values, and doc
  comments do not reach a component), how `create`'s parameters are
  asked for, and the directories the extension may read; it is matched
  with the component's commands when the component is loaded
  (`src/extension.rs`). A pane keeps the state as WAVE text. The
  component's file is what is named wherever an extension is: the
  configuration's `extensions`, and `horizon new preview`. One file is also
  what the Wasm registries carry (OCI, `wkg`), should extensions be
  handed out that way.
- **An extension written in Rust says its shape once**
  (`horizon_ui::plugin`, `crates/horizon-ui-macros`): a module with a
  module for each view, marked with where it is shown (`#[view(pane)]`:
  `struct State`, its component, a function marked `#[create(..)]`) and,
  beside them, functions marked `#[command(..)]` for the extension's
  own. The macro
  writes the WIT world those amount to, hands it to `wit-bindgen`,
  exports the functions through the bindings beside what every plugin
  exports, and puts the manifest in the wasm. A world, a manifest and
  the Rust behind them, written apart, had to be held to each other
  when the extension was loaded; made from one description they cannot
  differ. What crosses to the host is unchanged (the component's type
  and the manifest's section), so an extension in another language is
  one whose WIT and section are written by hand. The Markdown view is
  the first (`plugins/markdown`).
- **The boundary is said whole in its WIT** (`crates/horizon-ui/wit/plugin.wit`):
  what a plugin exports and its manifest's fields at its head, and in
  the interfaces what the SDK keeps to beyond their functions -- the
  attributes a view says its title, commands and keys in (`data-title`,
  `data-commands`, `data-keys`) and their text, and what a state given
  with a stream of it is. A plugin written without the SDK finds there
  all it has to keep to.
- **The host's state reaches a plugin as a value and a stream of it**
  (`docs/host-state-streams-design.md`): what a plugin learns from the
  host is state, an event, input and output, or a question of the page,
  each in a form of its own, and the SDK makes every state one signal
  the same way.

Open: a sheet from a guest not written with the SDK (above); where extensions that are not this repository's
live; a command's parameters beyond the one file a pane is made on.

## What an extension reaches outside, and who permits it

Status: decided 2026-12-08 (board #149); built
(`src/permits.rs`, `src/fetch.rs`, `src/workspace/permit.rs`).

An extension reaches two things outside the page and the directories it
is lent: the network, to send a request to a host, and the machine's
programs, to start one as the shell's child. Each takes two steps, the
extension's own word and its person's.

- **Said in the manifest.** `access` names the hosts the extension
  fetches from (`access(fetch = ["cdn.agentclientprotocol.com"])`, or
  `"*"` for any, where the hosts are not known as the extension is
  written: a registry's agent is downloaded from wherever its maker keeps
  it) and says that it starts programs (`start = true`), beside the
  directories it is lent. What it has not said is refused, unasked.
- **Permitted by the person.** What the manifest says is not yet
  permitted. The first time the extension fetches from a host, or starts
  a program, the shell asks its person over the workspace, one question
  at a time, showing the URL or the command whole, and for a start the
  file the program's name resolves to. A fetch is permitted by its
  host's name, each host a redirect goes to as well; a start by its
  program's name as the command writes it. The person permits or
  refuses; a refusal is not kept, and the extension is told why its call
  failed (a request it sends is refused with `wasi:http`'s
  `HTTP-request-denied`, and the shell says why on its standard error).
  What the extension reaches for again before the answer (the
  same host or program) is not asked again: the answer, a refusal too, is
  given to each call that waits for it, and a refused one is asked again
  only once the extension reaches for it after that.
- **Kept in the configuration.** What is permitted is in `config.toml`
  under the extension's name, beside a project's grants, so it can be
  written there beforehand, and what a person permits when asked Horizon
  writes there, the rest of the file as it was:

  ```toml
  [grants.extension.agent]
  fetch = ["cdn.agentclientprotocol.com"]
  start = ["npx"]
  ```
- **Every extension, every program.** None is permitted by being
  Horizon's own, and Horizon's own agent (`rad-agent`) is a program
  its person permits as any other.

At the boundary (`crates/horizon-ui/wit/plugin.wit`):

- `process.start(name, command, controls)` starts the command the extension gives,
  its program and then its arguments; `name` is the agent its standard
  error is logged as; `controls` is whether it is told where Horizon is
  commanded (`HORIZON_SOCKET`), which an agent is, for its tools; a
  leading `~/` in its program is the person's home. `agent-program.own-agent` gives Horizon's own agent with its
  command; the others are the agent extension's own settings (below).
- `files.set-executable(path)` makes a file in a directory the extension
  is lent to write in one that can be run, as WASI's files cannot; it is
  refused anywhere else.
- A request is `wasi:http/client@0.3.0`'s `send`, which the shell
  makes (`src/plugin_host/requests.rs`, `src/fetch.rs`), the network
  itself not opened to the component: https only, its host checked first.
  A redirect is answered as it came, and the request where it goes is
  the extension's to send, its host asked for in turn; the SDK's
  `guest::fetch::get` does a GET so, following at most ten. The body
  comes as a stream of bytes, and ends where the connection does if it
  ends first.

## The extensions, listed

Status: built (`src/workspace/manage_extensions.rs`).

`Manage Extensions` (also `horizon new extensions`, and in the view
chooser) shows every extension loaded in a view of the shell's own, which
is there whatever is disabled.

- **Enabled or not.** A switch on each. `disabled_extensions`, at the top
  level of `config.toml`, names those that are not; the view writes it,
  the rest of the file as it was, and `Reload Config` takes it in. A
  disabled extension is read, for its manifest, and not run: its views,
  its commands, the interfaces it provides and its place in the status bar
  are not there. As it is disabled its instance ends with its jobs, what
  it has asked its person is refused, and a view of it over the workspace
  is taken away. Its panes stay, and say it is disabled.
- **Its sessions.** Those it hosts are kept in the workspace, out of
  reach, and are resumed when it is enabled again. None is ended.
- **What it may reach.** From its manifest: the directories it is lent,
  the hosts it fetches from, whether it starts programs, what it reads or
  acts on of the workspace's sessions, the interfaces of other
  extensions it calls, and the theme. Beside the hosts and
  programs is each one its person has permitted (`[grants.extension]`),
  with a button that takes it back: the extension's person is asked when
  it reaches for it next. What it has begun by then goes on. The view
  permits nothing itself.

Where the configuration cannot be written, what was changed holds until
Horizon ends, and the view says so.

## An extension's own settings

Status: built (board #152).

An extension's settings are its table of `config.toml`,
`[extension.<name>]`: the extension reads it and writes it with no one's
leave, as it is its own, and its person writes it by hand in the same
place. No other extension is given it.

At the boundary (`horizon:ui/settings`):

- `settings()` gives the table as JSON, a state: an object, its keys in
  the file's order, and a stream that gives it again when the extension
  changes it and when the configuration is read again (`Reload Config`).
  JSON because WIT has no type for a value of any shape, and extensions
  read JSON already.
- `set(key, value)` puts a value, JSON, at a path of keys from the table
  down, in place of what is there; `remove(key)` takes what is there
  away. Each writes the configuration's file, edited in place
  (`src/extension_settings.rs`, `toml_edit`): every other table, key and
  comment stays as it is written. A table put at a key is written as a
  table of its own (`[extension.agent.agents.claude]`).

The shell keeps one feed of each extension's settings
(`Shell::settings_asks`), so every instance of the extension is told what
one of them put. An extension shown where the shell lends nothing beyond
the document (a preview pane), and an extension's second instance, are
not given their settings.

The first use is the agent extension's agents
(`[extension.agent.agents.<name>]`, `plugins/agent/src/agents.rs`), which
the shell read from `[agents.<name>]` and handed over before.
