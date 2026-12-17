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

- Panes, splits and tab groups, all managed from the keyboard.
- One command model. Every operation is a named command that can be run
  from the command palette, bound to a key, or called with the `horizon`
  command-line client. Scripts and agents can operate the workspace in
  the same way a user does.
- Extensions. Views other than the terminal are WebAssembly components,
  laid out with HTML and CSS but drawn without a web browser or Electron.
  The built-in board, wiki and status bar are extensions as well and have
  no special access. An extension can only use what it has been granted.
- AI agents. An agent runs as a session, just like a terminal. Horizon
  comes with its own agent, `rad-agent`, and can run any other agent that
  speaks the Agent Client Protocol (ACP). Several agents can run at the
  same time.
- Persistent sessions. Closing a pane detaches its session instead of
  ending it, and terminals keep running when Horizon itself is restarted.

## Extensions

Most of what Horizon shows is provided by extensions. These come with
it, in `plugins/`:

| Extension | Description |
| --- | --- |
| agent | The pane for AI agents. Starts `rad-agent` or another ACP agent and talks to it. |
| board | A task list, with a discussion thread for each task. |
| wiki | Pages of a project wiki, with comment threads. |
| flows | Runs a flow: starts the agent sessions it names and takes each through its steps. |
| markdown | A Markdown viewer. |
| image | An image viewer. |
| web | A web page in a pane, drawn by a separate program. Experimental. |
| sessions | A list of the sessions in the workspace. |
| status-bar | The bar at the bottom of the window, listing the keys that work in the focused view. |
| theme-settings | Settings for the colour theme. |
| credentials | Sends HTTP requests for other extensions, adding API keys obtained by a configured command, such as a password manager's. |

## Architecture

Horizon is written in Rust and runs as several processes:

```text
+------------------------ horizon (the shell) ------------------------+
|  window, drawn by Blitz                                             |
|  workspace: one tree of panes, splits and tab groups                |
|  command model: palette, keys, control plane                        |
|  extensions: WebAssembly components run by wasmtime                 |
+---------+-----------------------+-------------------------+---------+
          |                       |                         |
  horizon-terminald      rad-agent or another       horizon <subcommand>
  (owns every PTY)       ACP agent (a child         (a client over a
                         of the shell)              Unix socket)
```

The window is drawn by [Blitz](https://github.com/DioxusLabs/blitz), an
HTML and CSS engine built on Stylo, Taffy, Parley and Vello. Views are
written in Rust against `crates/horizon-ui`, using the shared parts in
`crates/horizon-components`.

Terminals are owned by `horizon-terminald`, a separate daemon, which is
why they survive a restart of the shell. Terminal emulation is done by
[libghostty-vt](https://github.com/ghostty-org/ghostty).

`rad-agent` is an [ACP](https://agentclientprotocol.com) agent built on
goose's oi-kit, and records its sessions as JSONL. The agent's pane and
its ACP client are themselves an extension (`plugins/agent`), which
starts other ACP agents in the same way.

Extensions are WASI 0.3 components run by wasmtime inside the shell.

`horizon <subcommand>` talks to the running shell over a Unix socket.
Each pane gets `HORIZON_SOCKET` in its environment, so a command run
inside a pane reaches the Horizon it is running in.

The repository is laid out as follows:

| Path | Contents |
| --- | --- |
| `src/` | the shell: window, workspace, extension host, control plane |
| `crates/` | libraries of the shell, the terminal daemon, and the UI toolkit for views |
| `agent/` | `rad-agent` (a separate Cargo workspace) |
| `plugins/` | extensions: agent, board, wiki, Markdown, image, sessions, status bar, theme settings, web, and others |
| `tests/` | tests that run the shell together with its extensions and processes |
| `docs/` | design documents, indexed by `docs/roadmap.md` |
| `duckdb-ext/` | DuckDB extensions for the code database (a separate Cargo workspace) |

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
