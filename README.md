# Horizon

A modern tiling development environment: terminals, AI agents and the
tools you build sit side by side as equal panes, driven from the
keyboard through one command model.

## Why Horizon

Development tools are each built around a core — an editor, a terminal
emulator, an agent's front end — with everything else added onto it.
Views and sessions end up managed on that core's terms: the terminal is
a panel of the editor, the agent is a chat in a side bar, and whatever
does not fit is another app in another window.

Horizon has no such core. It is a hybrid of a tiling window manager and
an integrated development environment: every application a developer
works with is an equal, first-class view in one tree of panes, splits
and tabs.

- **No centre.** Horizon is not an editor, a terminal emulator, an agent
  front end, or a tiling window manager. Terminals, agents, a board, a
  wiki and views of your own sit side by side on the same terms.
- **More than tiling.** Unlike apps tiled by a window manager or tmux,
  Horizon's views share one workspace: they see the same sessions, answer
  to the same commands, and the same workspace runs on macOS and Linux.
- **Keyboard first, one command model.** Every operation is a named
  command, reachable from the palette, from keys, and from the `horizon`
  command line, so scripts and agents drive the workspace the same way a
  person does.
- **Extensible by anyone, on equal terms.** Views other than the
  terminal are WebAssembly components, drawn as HTML and CSS without a
  browser or Electron. The
  board, the wiki and the status bar are extensions too, with no more
  reach than one you write; what an extension may touch is granted, not
  assumed.
- **Agents built in, not bolted on, and not tied to one vendor.** Agents
  run as sessions beside terminals. Horizon's own agent, `rad-agent`, is
  one choice; any agent that speaks ACP runs the same way, and several
  can work in parallel while you watch over them.
- **Work outlives the window.** Closing a pane detaches its session
  instead of ending it, and terminals survive a restart of Horizon itself.

Horizon is built first for its author's daily work, and aims to serve
developers who work alongside AI agents and anyone who wants to shape
their own tools.

## Architecture

Horizon is written in Rust and runs as a few processes:

```text
┌──────────────────── horizon: the shell ────────────────────┐
│ window, drawn by Blitz                                      │
│ workspace: one tree of panes, splits and tab groups         │
│ command model: palette, keys, control plane                 │
│ extensions: WebAssembly components on wasmtime              │
└───────┬────────────────────┬────────────────────┬──────────┘
        │                    │                    │
  horizon-terminald     rad-agent, or any    horizon <subcommand>
  owns every PTY        ACP agent, as the    over a Unix socket
                        shell's child
```

- **Drawing.** [Blitz](https://github.com/DioxusLabs/blitz), an HTML and
  CSS engine (Stylo, Taffy, Parley, Vello), draws the window. Views are
  written in Rust against `crates/horizon-ui`, with
  `crates/horizon-components` as their shared parts.
- **Terminals.** `horizon-terminald` is a daemon of its own that owns
  every PTY, so terminals survive the shell. Emulation is
  [libghostty-vt](https://github.com/ghostty-org/ghostty).
- **Agents.** `rad-agent` is an [ACP](https://agentclientprotocol.com)
  agent whose loop is goose's oi-kit; it records its sessions as JSONL.
  The agent's pane and its ACP client are an extension (`plugins/agent`),
  which starts other ACP agents the same way.
- **Extensions.** WASI 0.3 components run by wasmtime inside the shell,
  reaching only what they are granted.
- **Control plane.** `horizon <subcommand>` is a client over a Unix
  socket. Panes get `HORIZON_SOCKET` in their environment, so a command
  run inside a pane reaches the Horizon around it.

| Path | What it holds |
| --- | --- |
| `src/` | the shell: window, workspace, extension host, control plane |
| `crates/` | the shell's libraries, the terminal daemon and its core, the UI toolkit for views |
| `agent/` | `rad-agent`, a Cargo workspace of its own |
| `plugins/` | the extensions: agent, board, wiki, Markdown, image, sessions, status bar, theme settings, web, ... |
| `tests/` | tests of the shell, its extensions and its processes together |
| `docs/` | design documents, indexed by `docs/roadmap.md` |
| `duckdb-ext/` | DuckDB extensions for the code database, a workspace of its own |

## Status

Horizon is early and changes quickly. There are no releases or prebuilt
binaries: build it from source. It is used daily on macOS and Linux.

## Getting started

You need:

- Rust 1.100 or later, with the `wasm32-wasip3` target
- [just](https://github.com/casey/just)
- Zig 0.17, to build libghostty-vt
- wasi-sdk, to build the extensions

Once per machine, install the target, wasi-sdk and libghostty-vt:

```sh
rustup target add wasm32-wasip3
scripts/install-wasi-sdk.sh            # into ~/opt/wasi-sdk/current
scripts/install-ghostty-vt-prefix.sh   # into ~/opt/ghostty-vt
```

and point the build at libghostty-vt in `~/.cargo/config.toml`, with
your home directory written out:

```toml
[env]
GHOSTTY_DIR = "/home/<you>/opt/ghostty-vt/current"
```

Then build everything and launch it:

```sh
just dev            # or `just dev-release` for an optimized build
```

`just dev` builds the shell, `horizon-terminald`, `rad-agent` and the
extensions. `cargo run` alone rebuilds only the shell, leaving the panes
of the others without a runtime. The web extension's page engine is
built separately, with `./scripts/web-engine.sh build`.

[Fence](https://github.com/fencesandbox/fence) is optional: with it, the
agent's shell commands run in a sandbox; without it, each one asks before
running outside one.

## First steps

- Press `ctrl+'` to enter workspace mode, then `:` to open the command
  palette. With no tab open, `:` opens it directly. Every operation is a
  command there.
- The bar at the bottom of the window shows the keys that work where the
  focus is.
- Closing a pane or a tab detaches its sessions; `Terminate Active
  Session` ends one.
- From a terminal pane, `horizon <subcommand>` runs the same commands.
  An argument the client does not take (`horizon sessions --help`)
  prints the subcommands and what each takes.

## Configuration

- **Horizon** reads one optional file,
  `$XDG_CONFIG_HOME/horizon/config.toml` (or
  `~/.config/horizon/config.toml`, or the path in `HORIZON_CONFIG`).
  `config.example.toml` describes every key.
- **rad-agent** has a file of its own,
  `$XDG_CONFIG_HOME/rad-agent/config.toml` (`agent/config.example.toml`),
  whose `default_model` names a provider and a model. Run
  `rad-agent configure` in a terminal to set up providers; it keeps each
  key in the operating system's keystore
  ([provider configuration](docs/provider-configuration.md)).

## Working on Horizon

- `AGENTS.md` holds the project's rules, for people and coding agents
  alike.
- There is no CI. `scripts/gate.sh` runs the checks a change reaches;
  make it clean before landing on `main`.
- Tests run with `cargo nextest run --workspace`; the agent's, with
  `./scripts/agent.sh nextest run`. Some need tools beyond the build's:
  quint for the workspace model test, Fence for the sandbox tests.
- Views are verified without a window, painted to pixels in tests.
- To write an extension, start from
  [the extension boundary](docs/extension-boundary-design.md). While it
  is being written, a [preview pane](docs/preview-pane-design.md) shows it
  from its component's file, and `horizon extension use <extension.wasm>`
  tries it in place of the extension of its name.

## Documentation

[`docs/roadmap.md`](docs/roadmap.md) lists the open work and indexes the
design documents. [`docs/ux-principles.md`](docs/ux-principles.md) holds
the product's direction.

## License

MIT
