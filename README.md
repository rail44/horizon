# Horizon

Horizon is a desktop shell for development tools. Terminals, AI agents
and other tools run in the tabs and split panes of one window, and
everything is operated from the keyboard through a single set of
commands.

Horizon is in early development and changes quickly. There are no
releases yet; it is built from source and used daily on macOS and Linux.

## Motivation

Most development tools share the same structure:

- They are built around one core program: an editor, a terminal
  emulator, or the chat interface of an AI agent.
- Other tools are added to that core later and managed on its terms,
  such as a terminal as a panel of the editor, or an agent as a chat in
  its sidebar.
- Anything that does not fit opens as a separate application.

Horizon has no such core:

- It sits between a tiling window manager and an IDE.
- Every tool is a view that can be placed in any pane.
- All views share one workspace, one list of sessions and one set of
  commands. Applications tiled by a window manager or tmux know nothing
  of each other.
- It works the same on macOS and Linux.

Horizon is developed mainly for its author's own use, but it is meant to
be useful to other developers too, especially those who work with AI
agents or like to build their own tools.

## Features

- Tabs and split panes, fully keyboard-driven
- Command palette
  - Every operation is a named command
  - Commands can be bound to keys or run from the `horizon` CLI
- Extensions, on equal footing with the built-in views
  - WebAssembly components
  - Can start external programs when needed
  - Network access and program launches must be declared and approved
    by the user
- Persistent sessions
  - Terminals and extension sessions (e.g. AI agents) keep running when
    their pane is closed
  - Terminals also survive a restart of Horizon

## Extensions

Bundled extensions, in `plugins/`:

| Extension | Description |
| --- | --- |
| agent | AI agent pane; runs `rad-agent` or any ACP agent |
| board | Task list with a discussion thread per task |
| wiki | Project wiki pages with comment threads |
| flows | Runs agent sessions through the steps of a flow |
| markdown | Markdown viewer |
| image | Image viewer |
| web | Web page viewer, drawn by a separate program (experimental) |
| sessions | List of the sessions in the workspace |
| status-bar | Key hints for the focused view |
| theme-settings | Theme settings |
| credentials | API keys for other extensions' HTTP requests |

## Architecture

Written in Rust. Runs as several processes:

```text
  horizon <subcommand>   (CLI, run from any terminal)
          |
          | Unix socket: commands
          v
+----------------------- horizon (the shell) -----------------------+
|  window, drawn by Blitz                                           |
|  workspace, command palette, key bindings                         |
|  terminal views (libghostty-vt)                                   |
|  extensions: WebAssembly components on wasmtime                   |
+-----------------+-------------------------------+-----------------+
                  |                               |
                  | Unix socket: terminal I/O     | stdin/stdout: ACP
                  v                               v
          horizon-terminald               rad-agent, or another
          owns every PTY,                 ACP agent, started by
          outlives the shell              the agent extension
```

Components:

- Shell
  - Drawn by [Blitz](https://github.com/DioxusLabs/blitz), an HTML/CSS
    engine written in Rust, rendering on the GPU
  - HTML and CSS are the most standardized way to describe a UI; Blitz
    gives their benefits without embedding a full browser
- Terminal
  - `horizon-terminald` owns every PTY in a process of its own, so
    terminals survive a restart of the shell
  - Emulation by [libghostty-vt](https://github.com/ghostty-org/ghostty),
    which brings a modern terminal emulator's core with little effort
- Extensions
  - WebAssembly components, run by wasmtime
  - Extension code is not trusted: a component has its own memory, calls
    only what the shell hands it, runs unchanged on Linux and macOS, and
    can be reloaded safely
- Agent
  - `rad-agent`, a headless agent harness that speaks
    [ACP](https://agentclientprotocol.com), built on goose's oi-kit
  - Aims at a minimal core with room for extension, in the spirit of pi,
    on the stack of the Agentic AI Foundation (AAIF) under the Linux
    Foundation
  - Other ACP agents run in the same way
- Command line
  - `horizon <subcommand>` talks to the shell over a Unix socket and runs
    the same commands as the palette, so scripts and agents can drive the
    workspace

## Building

Requirements:

- Rust 1.100 or later, with the `wasm32-wasip3` target
- [just](https://github.com/casey/just)
- Zig 0.17, to build libghostty-vt
- wasi-sdk, to build the extensions

Install the target, wasi-sdk and libghostty-vt once per machine:

```sh
rustup target add wasm32-wasip3
scripts/install-wasi-sdk.sh            # installs into ~/opt/wasi-sdk/current
scripts/install-ghostty-vt-prefix.sh   # installs into ~/opt/ghostty-vt
```

Then tell Cargo where libghostty-vt is, in `~/.cargo/config.toml`. Use
the full path to your home directory:

```toml
[env]
GHOSTTY_DIR = "/home/<you>/opt/ghostty-vt/current"
```

Build and run:

```sh
just dev            # debug build
just dev-release    # optimized build
```

`just dev` builds the shell, `horizon-terminald`, `rad-agent` and the
extensions, then starts Horizon. Note that `cargo run` only rebuilds the
shell itself; terminals and agents will not start if their programs have
not been built. The page engine of the web extension is built
separately with `./scripts/web-engine.sh build`.

[Fence](https://github.com/fencesandbox/fence) is optional. If it is
installed, the agent's shell commands run inside a sandbox. Otherwise
the agent asks for permission before running each command without one.

## Usage

Press `ctrl+'` to enter workspace mode, then `:` to open the command
palette. When no tab is open, `:` opens the palette directly. Every
operation is available as a command in the palette, and the bar at the
bottom of the window lists the keys that work in the focused view.

Closing a pane or a tab only detaches its sessions. Use the `Terminate
Active Session` command to end a session.

The same commands can be run from a terminal pane with
`horizon <subcommand>`. Running a subcommand with an argument it does not
accept, such as `horizon sessions --help`, prints the list of
subcommands and their arguments.

## Configuration

Horizon reads an optional configuration file from
`$XDG_CONFIG_HOME/horizon/config.toml`, falling back to
`~/.config/horizon/config.toml`. The `HORIZON_CONFIG` environment
variable overrides the path. See `config.example.toml` for every
available key.

`rad-agent` has its own configuration file at
`$XDG_CONFIG_HOME/rad-agent/config.toml` (see
`agent/config.example.toml`). Its `default_model` names a provider and a
model. To set up providers, run `rad-agent configure` in a terminal; API
keys are stored in the operating system's keystore. See
[docs/provider-configuration.md](docs/provider-configuration.md) for
details.

## Development

The rules of the project, for both people and coding agents, are in
`AGENTS.md`.

There is no CI. Run `scripts/gate.sh` before landing a change on `main`;
it runs the checks that the change affects.

Run the tests with `cargo nextest run --workspace`, and the agent's tests
with `./scripts/agent.sh nextest run`. Some tests need extra tools: quint
for the workspace model test and Fence for the sandbox tests. Views are
tested without opening a window, by painting them to pixels.

To write an extension, start with
[docs/extension-boundary-design.md](docs/extension-boundary-design.md).
While an extension is being written, it can be shown from its component
file in a preview pane
([docs/preview-pane-design.md](docs/preview-pane-design.md)), or tried in
place of the installed extension of the same name with
`horizon extension use <extension.wasm>`.

## Documentation

[docs/roadmap.md](docs/roadmap.md) lists open work and links to the
design documents. [docs/ux-principles.md](docs/ux-principles.md)
describes the direction of the product.

## License

MIT
