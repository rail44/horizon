# Horizon

Horizon is a keyboard-first command workspace for the desktop: one window of
tabs and split panes in which terminals, AI agent sessions and extension
views run side by side as sessions attached to panes. Every operation is a
command, reachable from the keyboard, the palette, or the `horizon` CLI.

Horizon is not a terminal emulator, an AI chat app or an IDE; it is the
workspace those run in (`docs/ux-principles.md`).

> **Status:** early and moving fast. Developed and run on Linux; the current
> shell has not yet been run on macOS. `docs/roadmap.md` holds the open work.

## What it does

- **Workspace.** One tree of panes, splits and tab groups, driven from
  *workspace mode* (`ctrl+'`) with vim-like keys or with the pointer. The
  workspace — tabs, weighted splits, focus, which session each pane shows —
  is restored on the next start.
- **Sessions outlive panes.** Closing a pane or tab *detaches* its session;
  only `Terminate Active Session` ends one. Detached sessions can be
  attached again anywhere.
- **Terminals** are owned by a daemon, `horizon-terminald`, so they survive
  the window closing, and a rebuilt daemon takes them over without ending
  them (`Reload Terminal Runtime`). The engine is libghostty-vt, with Kitty
  keyboard protocol support.
- **Agent sessions** run in `horizon-agent`, an [ACP](https://agentclientprotocol.com)
  agent built on goose's oi-kit, started as Horizon's child. Its shell
  commands run contained by [Fence](https://github.com/fencesandbox/fence);
  what crosses the boundary asks for approval. Sessions are recorded as
  JSONL and resume when the agent restarts.
- **Extensions** are WebAssembly components (`wasm32-wasip2`) that put a
  view in a pane: the agent's view, the list of sessions, a Markdown view,
  the project wiki, the theme settings, an image viewer and the status bar
  all ship this way (`plugins/`). A component rebuilt while Horizon runs is
  loaded again with no restart.
- **A task board** of the project's work, as a list and a thread view, also
  reachable from the CLI (`horizon board ...`).
- **A CLI control plane.** `horizon <subcommand>` drives a running Horizon
  over a Unix socket, so scripts — and agents inside its panes — can open
  panes, send prompts, approve tool calls and read the workspace's state.

The window is drawn with [Blitz](https://github.com/DioxusLabs/blitz)
(Stylo, Taffy, Parley, Vello): each view builds a CSS document once and
follows signals afterwards (`docs/ui-foundation-migration-design.md`).

## Architecture at a glance

```
horizon (the window: workspace, views, command model)
 ├── horizon-terminald   daemon owning every PTY; spawned on demand,
 │                       outlives the window          (crates/horizon-terminald)
 ├── horizon-logd        daemon writing the task board's event log
 │                                                    (crates/horizon-logd)
 ├── horizon-agent       ACP agent over stdio; Horizon's child,
 │                       restarted when it ends       (agent/, its own workspace)
 └── extensions          wasm components loaded into panes  (plugins/*)
```

Domain logic lives in crates with no UI in them (`crates/horizon-workspace`,
`crates/horizon-terminal-core`, `crates/horizon-board`, ...); `src/` holds
the views and their wiring. `AGENTS.md` has the module map.

## Requirements

- Rust (stable) with the `wasm32-wasip2` target:
  `rustup target add wasm32-wasip2`.
- [Zig](https://ziglang.org) 0.17, which builds the terminal engine from
  source (e.g. `proto install zig 0.17.1 --pin global`).
- [Fence](https://github.com/fencesandbox/fence) for the agent's sandbox
  (on Linux it also needs `bwrap` and `socat`). Optional: without it,
  every shell command the agent runs asks to run unsandboxed.
- Optional, for development: [`just`](https://github.com/casey/just),
  [`cargo-nextest`](https://nexte.st), the
  [`quint`](https://github.com/informalsystems/quint) CLI for the model
  test, and [kache](https://crates.io/crates/kache) to share build outputs
  across worktrees. `AGENTS.md` ("Build setup") has the details.

## Build and run

Horizon is four builds: the workspace, the agent (a workspace of its own)
and the extensions (built for wasm).

```sh
cargo build --workspace            # horizon, horizon-terminald, horizon-logd, ...
./scripts/agent.sh build           # horizon-agent, into the same target/
./scripts/extensions.sh build      # the extensions, into target/wasm32-wasip2/
./target/debug/horizon
```

`just dev` does all four (and `just dev-release` the same in release).
Prefer it to `cargo run`, which rebuilds only the `horizon` binary: a
runtime that was never built, or is stale, makes its panes fail to start,
and a missing extension means that view is simply not there.

After a change:

- **Agent** (`agent/`): rebuild it; new or reopened agent sessions start on
  the new binary, no restart needed.
- **Terminal runtime**: rebuild, then run `Reload Terminal Runtime`; running
  terminals carry over. A terminal *protocol version* bump needs a full
  Horizon restart instead.
- **Extensions**: rebuild; the running Horizon loads them again by itself.

## Configuration

Horizon reads one optional file, `$XDG_CONFIG_HOME/horizon/config.toml`
(falling back to `~/.config/horizon/config.toml`; `HORIZON_CONFIG`
overrides the path). `config.example.toml` is the reference for every key,
what `Reload Config` applies live, and what needs a restart.

The agent needs a model to run on. Name a provider and a model:

```toml
default_model = { provider = "synthetic", model = "hf:deepseek-ai/DeepSeek-V4.1-Flash" }

[[providers]]
name = "synthetic"
base_url = "https://api.synthetic.new/openai/v1"
api_key_env = "SYNTHETIC_API_KEY"
```

Providers are reached on OpenAI's chat-completions wire (`vendor =
"openai"`, the default, or `"ollama"`). Keys are read from the environment
variable `api_key_env` names — never from the file. Without
`default_model`, an agent turn fails at once and says why.

## Using it

Press `ctrl+'` to enter **workspace mode**, and `:` there to open the
command palette. An empty workspace is a command surface of its own: `:`
works there directly and opens the view chooser.

| Key (workspace mode)   | Does |
|------------------------|------|
| `h` `j` `k` `l` / arrows | move the cursor between panes (`k` from a group's top pane reaches its tab strip) |
| `H` `J` `K` `L` / Shift+arrows | swap the pane (or, on a tab strip, the tab group) with its neighbor |
| `t` / `s`              | new tab / split, through the view chooser |
| `a`                    | new agent session |
| `x`                    | close (the session is detached, not ended) |
| `m`                    | move the pane to another tab, or a new one |
| `tab` / `shift+tab`    | next / previous tab |
| `<` `>` `-` `+` `=`    | narrow, widen, shorten, heighten, even out the split |
| `:`                    | command palette |
| `enter` / `esc`        | go to the pane under the cursor / leave the mode |

With the pointer, a view is dragged by its tab's label (or the name tag in
its pane's corner): onto another view to swap, onto its edge to go beside
it, onto a tab strip to become a tab. Split boundaries drag too.

The bar at the bottom of the window always shows the keys of what has the
focus.

### Commands

The palette lists every command; the ones worth a first try:

- `New Tab…`, `Split Right…` / `Left…` / `Down…` / `Up…` — open a view
  (Terminal, Agent, an extension's view) from the view chooser.
- `Close Active Pane`, `Close Active Tab` — detach, don't end.
- `Terminate Active Session`, `Terminate All Detached Sessions` — end.
- `Manage Sessions` — the list of sessions over the workspace: grouped by
  project, what waits on you first. `Enter` goes to a session (a detached
  one is put in a split), `n` jumps to the next one waiting, `/` searches,
  `t` opens a terminal in its directory, `x` / `X` terminate it (and what
  was derived from it). `horizon new sessions` puts the same list in a pane.
- `Move to Tab…`, `Apply Layout…` (layouts named in `config.toml`'s
  `[layouts.<name>]`; `startup_layout` applies one at start).
- `Open Board`, `Open Terminal in Session Directory`.
- `Reload Config`, `Reload Terminal Runtime`, `Reset Extensions`.
- `Increase Font Size`, `Decrease Font Size`, `Reset Font Size`.

### The CLI

`horizon` with no arguments launches the window; with a subcommand it is a
client of a running Horizon. Inside a pane, `HORIZON_SOCKET` and
`HORIZON_SESSION_ID` are set, so commands target the enclosing Horizon and
a bare `--split` means "next to this pane".

```sh
horizon new terminal --split               # a terminal beside this pane
horizon new agent --prompt "Explain src/"  # an agent session with a first prompt
horizon new markdown README.md
horizon sessions                           # the sessions, with their ids
horizon send <session-id> "and now the tests"
horizon approve <session-id> <occurrence-id>
horizon state --json                       # the workspace, as data
horizon board list                         # the task board
```

A mistyped command prints the usage with every subcommand;
`docs/cli-control-plane-design.md` is the full contract.

## Development

`AGENTS.md` is the guide for working in this repository, by people and
agents alike: build setup, conventions, and the **quality gate** that must
be clean before work is finished (`scripts/gate.sh` runs it). There is no
CI.

Views are tested without a window: tests build a view or the whole shell
into a document, feed it input events, assert on the document, and paint
it to pixels on the CPU when what is drawn matters (`tests/`). Other
tests run the shell over the real `horizon-terminald`, `horizon-logd` and
`horizon-agent`.

```sh
cargo nextest run --workspace       # the root workspace's tests
./scripts/agent.sh nextest run      # the agent's
```

An extension being written can be shown in the running Horizon from its
component file: `horizon new preview <extension.wasm>` reloads it on every
build (`docs/preview-pane-design.md`).

## Documentation

- `docs/ux-principles.md` — what Horizon is for, and what it is not.
- `docs/roadmap.md` — the current position and the open work.
- `docs/*-design.md` — one design record per decision, e.g.
  `workspace-mode-design.md`, `terminald-split-design.md`,
  `agent-oikit-runtime-design.md`, `extension-boundary-design.md`,
  `theme-design.md`.
- `config.example.toml` — every configuration key.
