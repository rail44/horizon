# Standard interfaces at the extension boundary

Status: proposed, not decided; for the board. Built: the extensions on
WASI 0.3 ([WASI 0.3](#wasi-03)); `wasi:http` in place of `network`;
a `wasi:filesystem` descriptor in place of `finder.read-file`; the
platform an environment variable; what the manifest said again of the
component read from it ([what the manifest says again](#what-the-manifest-says-again)).

## Why

What the shell gives an extension is `horizon:ui`
(`crates/horizon-ui/wit/plugin.wit`), WASI 0.3 (`wasmtime_wasi::p3`),
and WASI 0.2 (`wasmtime_wasi::p2`) for an extension built for
`wasm32-wasip2` (see `src/plugin_host/link.rs`), and the manifest
(`horizon:manifest`) that says what the component's type does not. Where
`horizon:ui` carries something the shell holds no logic of its own for,
or the manifest says again what the component's type already says, the
extension is written against Horizon's shape where a standard one would
do, and the shell keeps code to carry or to check the copy.

Every extension is this repository's today, and where extensions that
are not its own are to live is open
([the boundary](extension-boundary-design.md)). A shape changed now is
changed in this repository alone.

## The rule proposed

- **Where the shell holds no logic of its own for a capability and a
  standard interface carries it, an extension imports the standard
  interface.** The shell's own logic includes its authority: the
  manifest's `access`, its person's permits, which sessions an extension
  hosts. Authority is checked behind the standard interface, as
  `wasi:filesystem` is held to the directories `access` lends today.
- **The manifest says only what the component's type cannot.**

## What the shell does behind each interface

Read in `src/plugin_host/hosts.rs`, `src/plugin_host/document.rs`,
`src/workspace/finder_listing.rs` and `src/extension.rs`.

The shell's own; no standard interface carries it:

- `document`, `events`: the page the shell lays out and paints.
- `pane`, `modal`, `workspace`, `session-control`, `sessions`, `keys`,
  the exports `status-bar`, `opener`, `hosted-sessions`, and `jobs` (the
  shell keeps the instance while a job is held): the workspace's model.
- `theme`: the seed, applied and saved.
- `settings`: the extension's table of `config.toml`, written with the
  rest of the file as it was, and told again when the configuration is
  read again. `wasi:config/store@0.2.0-rc.1` (`wasmtime-wasi-config` 51)
  reads strings and writes nothing.
- `process`: a program its person permits, its standard error appended
  to the agent's log, `superseded`. WASI starts no process.
- `files.changes` (a watch that settles), `files.set-executable`
  (`wasi:filesystem` sets no mode), `files.open` (the shell's openers),
  `desktop.open-url`.
- `finder.list-files`: the shell's walk (`src/finder`: `.gitignore`,
  `.ignore`, git's excludes, links inside the root), within the shell's
  limits on walks under way.
- The `background` interface of an extension's own: a second instance on
  a thread of its own, where WASI has no threads a component can use
  ([threads](extension-threads-design.md)).

Standard interfaces carry it; the shell's own part is authority:

- **`network.fetch` → `wasi:http@0.3.0`** (built). The shell links
  `wasmtime-wasi-http`'s WASI 0.3 client, without its own sender: its
  `WasiHttpHooks::send_request` (`src/plugin_host/requests.rs`) checks
  the host against `access` and its person's permits, then makes the
  request with the shell's fetcher (`src/fetch.rs`), any method and
  headers, redirects not followed. The SDK binds `wasi:http` with its
  own `wit-bindgen` (its WIT in `crates/horizon-ui/wit/deps`, as
  `wasmtime-wasi-http` has it): the `wasip3` crate of WASI 0.3.0 is
  built on another `wit-bindgen`, whose tasks the SDK's do not run.
  `guest::fetch::get` follows redirects in the extension.
- **`finder.read-file` → a `wasi:filesystem` descriptor of the session's
  directory** (built). `finder.directory` finds the directory of a
  session the extension hosts (`listing_root`, as `list-files` does) and
  gives it as a read-only `wasmtime_wasi::filesystem::Descriptor`, which
  holds every path under the directory (`..` and links that lead out
  are refused, `not-permitted`). The extension reads with
  `wasi:filesystem`'s own calls; the SDK's `guest::read_under` opens a
  file there, refuses one larger than it asks for, and reads it. The
  descriptor stays the extension's for as long as its instance is, as a
  directory `access` lends does: the shell does not take it back once
  the session is ended or hosted elsewhere.
- **`agent-program.platform` → an environment variable** (built). The
  shell computes the machine's name as the ACP registry names targets
  and holds nothing else; `HORIZON_PLATFORM` in WASI's environment
  carries it, as `HORIZON_DATA_HOME` is carried
  (`Extension::lent_context`).

## What the manifest says again

Built (`wasm-tools component wit` of `horizon_status_bar_plugin.wasm`
and `horizon_image_plugin.wasm`, 2026-12-15), a component imports only
what its code calls, down to the function: the image viewer imports
`horizon:ui/files` with `file.path` alone and eight functions of
`document`. The world the SDK writes includes all of `imports`; the
component built does not.

The manifest's `uses`, `provides` and `background` said that again;
`Extension::load` now reads each from the component's type
(`crate::provided::interfaces`), built:

- **Used**: the interfaces of other extensions' it imports
  (`horizon-ext:`), linked to their providers. The host's own are linked
  to every plugin, and a call of one is held to what whoever shows the
  extension gives it, and to what of the workspace's own its `access`
  says it acts on (below).
- **Provided**: those of its own package it exports
  (`horizon-ext:<name>/`), and `horizon:ui/hosted-sessions`. A component
  that exports another extension's interface is refused.
- **Background**: an interface it both imports and exports.

What the type does not say stays: `plugin`'s `title`, the commands' and
the views' titles, descriptions and icons, `opens`, and `access`. What
`access` lends to read and write is preopened (`wasi:filesystem`, the
standard's own way to lend a directory); `fetch` and `start` are the
extension's word for what its person is asked.

## What an extension acts on

Built. What an extension reads and acts on, beyond its own pane and its
own settings, is held to what it is the extension's to read or act on;
what it reads would otherwise leave the machine by a page it opens.

- **A session it hosts.** `session-control`'s `terminate`,
  `open-terminal` and `begin` act on a session
  the extension hosts (`Shell::host_keeping`, an unstarted one of its
  kind too); on another, the shell refuses, and says why on its standard
  error. `show` only brings a session into view, and is any extension's. So is
  `open`, which shows a session another extension hosts, by its id, and
  has the workspace keep it.
- **What its `access` says.** `access(sessions = true)` acts on any of
  the workspace's sessions (`plugins/sessions`), and reads the
  workspace; `access(workspace = true)` reads the workspace, its
  sessions, the focus and the cursor (`plugins/board`);
  `access(theme = true)` applies and saves the theme
  (`plugins/theme-settings`). Horizon's own agent and MCP servers
  (`agent-program`) are given to an extension whose `access` starts
  programs (`start = true`). What is not given traps as it is called,
  with so.
- **A page opened as its person does.** `desktop.open-url` opens a page
  while the extension answers its person: a press, a key, a command
  (`src/plugin_host/driving.rs`, `by_person`). One it opens by itself,
  in an effect or a task, is refused, and the shell says so on its
  standard error.

## What went, of the manifest

- **The SDK**: `uses`, `provides` and `background` in the manifest the
  macro writes. The macro's `uses` keeps the interfaces of other
  extensions (`horizon-ext:`) and its `provides` stays: they say which
  WIT the plugin's world imports and exports. Its `uses` of the host's
  interfaces goes: the world includes all of `imports`, and those reach
  only the manifest.
- **The shell**: `USED`, `Uses::allows` and `State::may`; the checks of
  the manifest against the component in `Extension::load`, the
  component's own imports and exports read in their place.
- **The extensions**: the host's interfaces in `uses`.

No adapter composed into an extension (`wac`) is needed for any of
these: each is implemented by the shell itself.

## WASI 0.3

The extensions are built for `wasm32-wasip3` (`scripts/extensions.sh`,
Rust 1.100 or later): `std` imports WASI 0.3.0 alone. The host links
WASI 0.3 (`wasmtime_wasi::p3`) and WASI 0.2, for an extension built for
`wasm32-wasip2` (`src/plugin_host/link.rs`). What holds there, each
found with a minimal component beside the extensions' own tests
(2026-12-15, wasmtime 51.0.1):

- **Thread-local storage.** The wasi-libc Rust 1.100 bundles
  (wasi-sdk-34's, `src/ci/docker/host-x86_64/dist-various-2/Dockerfile`)
  gives each component-model task a TLS block of its own, so a
  `thread_local!` set in one export call is gone in the next; the SDK,
  `reactive_graph` and `any_spawner` keep an instance's state in
  `thread_local!`. wasi-libc #884, in wasi-sdk-35, has every task share
  one. `scripts/extensions.sh` links wasi-sdk-35's wasi-libc and its
  `wasm-ld` (`scripts/install-wasi-sdk.sh`) until Rust bundles one with
  #884. That libc uses component context slot 1, which wasmtime takes
  only with `Config::wasm_component_model_threading`, a feature its
  documentation calls very incomplete; the host turns it on
  (`src/plugin_host/driving.rs`).
- **An export that is not `async` may not wait.** A function whose type
  is not `async` traps if it blocks before returning; the runtime first
  runs the instance's other ready threads
  ([Concurrency.md](https://github.com/WebAssembly/component-model/blob/main/design/mvp/Concurrency.md#blocking)),
  so a read in a task traps too when it runs while such a call waits.
  `std::fs::read` on WASI 0.3 waits on the future that ends a
  `read-via-stream`; `allow_blocking_current_thread` makes the open
  complete in place and not that wait. `events`' exports but `tasks`, a
  view's mount, `status-bar.mount` and `opener.open` stay as they are:
  what a view's code does as it is built, in an effect, a memo or a
  handler reads no file, and a read is a task's (`Accessor::load`,
  `horizon_ui::guest::spawn`) whose answer a signal carries. A `create`
  or a command that reads a file before it answers is `async` (the
  board's and the wiki's `create`, the board's commands). What is read
  after a view is built comes after its first paint: the board's
  thread says a task is missing only once it is read.
- **A tokio runtime.** `wasmtime-wasi`'s WASI 0.3 file write stream calls
  `tokio::task::spawn_blocking` itself, where its WASI 0.2 code enters
  a runtime of its own. The host polls an instance in
  `wasmtime_wasi::runtime::with_ambient_tokio_runtime`, on the views'
  thread and on a background instance's
  (`src/plugin_host/background.rs`).

## Open

- Whether an extension calls `wasi:http` and a `wasi:filesystem`
  descriptor handed to it through a crate in place of the SDK's
  bindings: a crate built on another `wit-bindgen` runs its tasks
  apart from the SDK's, and `std` opens files only through the
  directories preopened as the instance starts.
- What `files.file` and `files.working-directory` are. Each is a path,
  and an extension that reads what a pane is made on is lent `read =
  ["/"]` to read it (markdown, board, wiki). A descriptor of the file, or
  of its directory, would lend that alone; a Markdown file's links lead
  to files beside it.
- `own-agent` and `mcp-servers` are configuration the extension reads
  and does not write: `wasi:config/store` carries strings only.
