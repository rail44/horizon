# Standard interfaces at the extension boundary

Status: proposed, not decided; for the board. Nothing of it is built.

## Why

What the shell gives an extension is `horizon:ui`
(`crates/horizon-ui/wit/plugin.wit`), WASI 0.2 (`wasmtime_wasi::p2`),
and the manifest (`horizon:manifest`) that says what the component's
type does not. Where `horizon:ui` carries something the shell holds no
logic of its own for, or the manifest says again what the component's
type already says, the extension is written against Horizon's shape
where a standard one would do, and the shell keeps code to carry or to
check the copy.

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

- **`network.fetch` → `wasi:http@0.3.0`.** Behind `fetch` the shell
  checks each host against `access` and its person's permits, and
  follows redirects so that it can ask for each host one goes to.
  `wasmtime-wasi-http` 51 implements `wasi:http@0.3.0`; its
  `WasiHttpHooks::send_request` is where each request is sent, and is
  where the host is checked. `wasi:http` does not follow redirects: an
  extension that follows one sends another request, checked there in
  turn, so the shell's loop over redirects goes.
- **`finder.read-file` → a `wasi:filesystem` descriptor of the session's
  directory.** Behind `read-file` the shell finds the directory of a
  session the extension hosts (`listing_root`), refuses a path that
  leaves it or a link that leads out of it (`read_under`), and caps the
  bytes. A `wasi:filesystem` directory descriptor is held under its
  directory by `cap-primitives`, and `wasmtime_wasi::filesystem`'s
  `Descriptor::Dir(Dir::new(..))` is public: `finder` gives the
  descriptor, read-only, for a session the extension hosts, and the
  extension reads with `wasi:filesystem`'s own calls.
- **`agent-program.platform` → an environment variable.** The shell
  computes the machine's name as the ACP registry names targets and
  holds nothing else; WASI's environment (`wasi:cli/environment`)
  carries it, as `HORIZON_DATA_HOME` is carried today
  (`Extension::lent_context`).

## What the manifest says again

Built (`wasm-tools component wit` of `horizon_status_bar_plugin.wasm`
and `horizon_image_plugin.wasm`, 2026-12-15), a component imports only
what its code calls, down to the function: the image viewer imports
`horizon:ui/files` with `file.path` alone and eight functions of
`document`. The world the SDK writes includes all of `imports`; the
component built does not.

- **`uses`** names the interfaces of the host's, and of other
  extensions', that the component imports, an item of one where it is
  one (`finder.list-files`). `Extension::load` checks an imported
  provided interface against it, and `State::may` refuses a call of a
  host interface it does not name. What the component imports says the
  same, to the function.
- **`provides`** names the interfaces of the extension's own package it
  exports; `Extension::load` checks each against the exports
  (`provided::exported`).
- **`background`** names the interface of the extension's own package it
  both imports and exports; `Extension::load` checks it the same way.

What the type does not say stays: `plugin`'s `title`, the commands' and
the views' titles, descriptions and icons, `opens`, and `access`. What
`access` lends to read and write is preopened (`wasi:filesystem`, the
standard's own way to lend a directory); `fetch` and `start` are the
extension's word for what its person is asked.

## What goes

- **WIT**: `network`; `agent-program.platform`; `finder.read-file` and
  `unread` give way to the descriptor.
- **The SDK**: the guest's `network` and `read-file` wrappers and their
  bindings (`crates/horizon-ui-macros/src/plugin.rs`); `uses`,
  `provides` and `background` in the manifest the macro writes. The
  macro's `uses` keeps the interfaces of other extensions (`horizon-ext:`)
  and its `provides` stays: they say which WIT the plugin's world imports
  and exports. Its `uses` of the host's interfaces goes: the world
  includes all of `imports`, and those reach only the manifest.
- **The shell**: `network`'s host and its loop over redirects
  (`hosts.rs`); `ReadFile` and `read_under`'s checks of the path;
  `USED`, `Uses::allows` and `State::may`; the checks of the manifest
  against the component in `Extension::load`, the component's own
  imports and exports read in their place.
- **The extensions**: the host's interfaces in `uses`, and the code that
  calls what goes.

What stays of the shell for them: the permits (`src/permits.rs`), the
request itself (`src/fetch.rs`, behind `send_request`), and
`listing_root`.

No adapter composed into an extension (`wac`) is needed for any of
these: each is implemented by the shell itself.

## Steps

1. What the manifest's `uses`, `provides` and `background` say read
   from the component's imports and exports instead; the macro writes
   them into the manifest no more. Nothing an extension does changes.
2. `wasi:http@0.3.0` given by the shell, the host checked in
   `send_request`; the fixture extension's fetch
   (`plugins/fixture/src/views.rs`) and then the agent's `download`
   (`plugins/agent/src/registry.rs`) move to it; `network` goes.
3. `finder` gives the session's directory as a descriptor; the agent's
   `read-file` caller (`plugins/agent/src/client.rs`) moves to it.
4. `platform` an environment variable.

## Open

- How an extension's code calls `wasi:http@0.3.0` and a
  `wasi:filesystem` descriptor handed to it: bindings the SDK writes, or
  a crate. `std` on `wasm32-wasip2` opens files through the directories
  preopened as the instance starts, and is not known to take a
  descriptor handed over later.
- What `files.file` and `files.working-directory` are. Each is a path,
  and an extension that reads what a pane is made on is lent `read =
  ["/"]` to read it (markdown, board, wiki). A descriptor of the file, or
  of its directory, would lend that alone; a Markdown file's links lead
  to files beside it.
- `own-agent` and `mcp-servers` are configuration the extension reads
  and does not write: `wasi:config/store` carries strings only.
