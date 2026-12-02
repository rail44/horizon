# Horizon

**A keyboard-first workspace for terminals and AI agents.**

Horizon is a desktop app: one window of tabs and split panes, where each
pane shows a *session* — a terminal, an agent conversation, or a view an
extension provides. You arrange it and drive it with commands, from the
keyboard, a palette, or the `horizon` command line.

It runs on Linux and macOS. It is early, and changes quickly.

## Ideas

**A pane is not its session.** Closing a pane or a tab only detaches the
session it showed; the session goes on, and can be put back in any pane.
Ending one is a separate, explicit command.

**Closing the window loses nothing.** Terminals live in a daemon of their
own, so whatever runs in them keeps running, and agent conversations are
recorded; the next start opens the same panes over the same sessions. A
rebuilt terminal daemon takes the running terminals over instead of ending
them.

**Everything is a command.** Keys, the palette and the CLI are bindings to
one set of commands. A shell script — or an agent working in one of the
panes — can open panes, send an agent a prompt, or answer its approvals the
same way a person does.

**Views are extensions.** Most of what a pane can show is a WebAssembly
component loaded at run time, and one rebuilt while Horizon runs is loaded
again, with no restart.

## What is in it

- **Terminal** — the libghostty-vt engine; PTYs owned by the
  `horizon-terminald` daemon.
- **Agent** — `horizon-agent`, an [ACP](https://agentclientprotocol.com)
  agent whose loop is goose's oi-kit, started as Horizon's child. It reads,
  writes and searches files, runs shell commands inside a
  [Fence](https://github.com/fencesandbox/fence) sandbox, and asks before
  anything that reaches beyond it. Every session also gets the project's
  task board and wiki as tools. Any other ACP agent can take its place
  (`[agent] command` in the configuration).
- **Task board** — the project's tasks, as a ranked list and a thread per
  task; also `horizon board ...` from a shell.
- **Extensions that ship with it** — the agent's view, the list of
  sessions, a Markdown viewer, the project wiki, theme settings, an image
  viewer, and the status bar that shows the keys of whatever has the focus.

## Getting started

### Requirements

- Rust, with the WebAssembly target: `rustup target add wasm32-wasip2`
- [Zig](https://ziglang.org) 0.17, which builds the terminal engine
- [Fence](https://github.com/fencesandbox/fence) for the agent's sandbox
  (on Linux, also `bwrap` and `socat`). Without it Horizon still runs, and
  every shell command the agent runs asks to run unsandboxed.

### Build and run

Horizon is three builds — the app and its daemons, the agent (a Cargo
workspace of its own), and the extensions:

```sh
cargo build --workspace
./scripts/agent.sh build
./scripts/extensions.sh build
./target/debug/horizon
```

or, with [just](https://github.com/casey/just), `just dev` (`just
dev-release` for an optimized build). The agent's pane is an extension too:
without the third build, Horizon starts with no agent and none of the views
listed above as extensions.

### Pick a model

The agent needs a model. In `~/.config/horizon/config.toml`:

```toml
default_model = { provider = "ollama", model = "gpt-oss:20b" }

[[providers]]
name = "ollama"
vendor = "ollama"   # a local Ollama; "openai" for any OpenAI-compatible endpoint
```

A provider is reached on OpenAI's chat-completions API. Its key is read from
an environment variable (the one `api_key_env` names), never from the file.
`config.example.toml` lists every setting.

### First steps

`ctrl+'` enters *workspace mode*, where single keys act on the panes:

| Key | |
|---|---|
| `h` `j` `k` `l` | move between panes |
| `H` `J` `K` `L` | swap a pane with its neighbor |
| `t` / `s` | new tab / split to the right |
| `a` | new agent session |
| `x` | close the pane (its session is detached) |
| `<` `>` `-` `+` `=` | resize the split, or even it out |
| `:` | the command palette |
| `enter` / `esc` | go to the pane / go back |

From the palette, `Manage Sessions` lists every session, detached ones
included. The bar at the bottom of the window shows the keys available
wherever you are.

From a shell inside a pane, `horizon` drives the window it runs in:

```sh
horizon new agent --prompt "Explain this repository" --split
horizon new markdown README.md
horizon sessions
```

## Working on Horizon

[`AGENTS.md`](AGENTS.md) is the guide to this repository, for people and
coding agents alike: setup, conventions, testing, and the quality gate
every change passes before it lands (there is no CI). Design decisions are
recorded under [`docs/`](docs/); [`docs/ux-principles.md`](docs/ux-principles.md)
says what Horizon is meant to be, and [`docs/roadmap.md`](docs/roadmap.md)
what is being worked on.
