# Horizon

Horizon is a desktop shell for development tools. Terminals, AI agents
and other tools run in the tabs and split panes of one window, and
everything is operated from the keyboard through a single set of
commands.

![Horizon with the list of sessions on the left, an AI agent at work and a terminal](docs/screenshot.png)

Horizon is in early development and changes quickly. There are no
releases yet, so it has to be built from source. Supported platforms
are macOS and Linux.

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

- WebAssembly components (the Component Model, WASI 0.3), run by
  wasmtime
- Extension code is not trusted: a component has its own memory, calls
  only what the shell hands it, runs unchanged on Linux and macOS, and
  can be reloaded safely
- Views are built through operations on a document, named and behaving
  as the DOM, CSS and event standards say, so an extension can express
  anything a built-in view can
- Standard WASI interfaces where they fit, such as `wasi:http` and
  `wasi:filesystem`; Horizon's own interfaces only for what is the
  workspace's, such as panes, sessions and the theme
- The shell keeps the authority behind those interfaces: network access
  and starting programs are declared by the extension and permitted by
  the user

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

Written in Rust.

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
  - WebAssembly components, run by wasmtime (see [Extensions](#extensions))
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

Requires Rust with the `wasm32-wasip3` target, just, Zig and wasi-sdk.
`scripts/install-ghostty-vt-prefix.sh` and `scripts/install-wasi-sdk.sh`
set up the native parts; their headers say how.

```sh
just dev
```

## Usage

Press `ctrl+'`, then `:` to open the command palette. The bar at the
bottom of the window shows the keys available.

## Configuration

- Horizon: `~/.config/horizon/config.toml` (see `config.example.toml`)
- `rad-agent`: run `rad-agent configure` to set up AI providers

## Development

See `AGENTS.md`. Run `scripts/gate.sh` before landing a change.

## License

MIT
