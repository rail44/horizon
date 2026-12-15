# Horizon

Horizon is a desktop shell for tabbed and split-pane applications, drawn
with Blitz: a keyboard-first command workspace where terminals, AI agent
sessions, and extension views run as sessions attached to panes.

## Shape

- Blitz (an HTML and CSS engine: Stylo, Taffy, Parley, Vello) draws the
  window. The workspace model (`crates/horizon-workspace`) is one tree of
  panes, splits and tab groups (`docs/workspace-layout-design.md`). Every
  operation runs through one command model, surfaced today by workspace mode's
  `:` palette (`docs/workspace-mode-design.md`) and by the `horizon` CLI
  control plane (`docs/cli-control-plane-design.md`).
- Sessions provide what runs in panes:
  - Terminal: PTYs owned by `horizon-terminald` (`crates/horizon-terminald`),
    with emulation and the session loop in `crates/horizon-terminal-core`
    over libghostty-vt, whose encoder also writes the keys
    (`docs/terminald-split-design.md`).
  - AI Agent: `rad-agent` (`agent/`, a workspace of its own), an ACP
    agent over its standard input and output whose loop is goose's oi-kit,
    its sessions recorded as JSONL (`docs/agent-oikit-runtime-design.md`).
    Its pane and ACP client are the agent extension (`plugins/agent`,
    `docs/agent-as-extension-design.md`).
- Views are extensions: WebAssembly components in `plugins/`, written
  against `crates/horizon-ui` and `crates/horizon-components`
  (`docs/extension-boundary-design.md`); the terminal's view and the
  preview pane are the shell's own. An extension still being written is
  shown from its component's file in a preview pane
  (`docs/preview-pane-design.md`); `horizon extension use <extension.wasm>`
  tries it in place of the extension of its name.

## Commands

```sh
cargo check
cargo build --workspace
./scripts/agent.sh build
./scripts/extensions.sh build
cargo test
cargo run
```

`cargo run` alone only rebuilds the root `horizon` binary; terminal sessions
run in `horizon-terminald` (`crates/horizon-terminald`), which Horizon spawns
on demand, and agent sessions in `rad-agent` (`agent/`, a workspace
of its own), which Horizon starts as its child. Run `cargo build --workspace`
and `./scripts/agent.sh build` at least once (and again after touching the
runtimes) or panes will fail to find a runtime to spawn. Horizon's views are
extensions, wasm components `./scripts/extensions.sh build` makes (`rustup
target add wasm32-wasip3` and `scripts/install-wasi-sdk.sh` once): the Markdown view, the wiki, the theme
settings, the list of sessions, the board, the image viewer, the status bar
and the agent's view. Without one Horizon starts and does not have that view.
`just dev` builds all of it and launches the freshly built binary directly
(bypassing `cargo run`'s environment leakage into Horizon and its runtimes);
pass CLI subcommand arguments after it, e.g. `just dev sessions`.

Horizon reads one optional TOML file, `$XDG_CONFIG_HOME/horizon/config.toml`
(falling back to `~/.config/horizon/config.toml`, and overridable with
`HORIZON_CONFIG`); `config.example.toml` at the repository root is the
reference for every key.

Horizon's own agent, `rad-agent`, is a program of its own with a config
file of its own, `$XDG_CONFIG_HOME/rad-agent/config.toml`
(`agent/config.example.toml`): its top-level `default_model` names a
provider and a model. The providers and their keys are set up by running
`rad-agent configure` in a terminal, which keeps each key in the
operating system's keystore (`docs/provider-configuration.md`). The agent's
`web_search` tool uses Exa: with a key stored there its search API, without
one Exa's public MCP server, which is rate-limited and asked
about before the session first reaches it; `web_fetch` has no vendor key and
asks before contacting each exact destination host.

After `cargo run`, press `ctrl+'` to enter workspace mode, then `:` to open
the command palette (`docs/workspace-mode-design.md`); with no tab open, `:`
opens it directly. Every operation is a command there, and the bar at the
bottom of the window says the keys that work where the focus is. Closing a
pane or a tab only detaches its sessions; terminating one is an explicit
command (`docs/ux-principles.md`).

The same commands are reachable from outside the window: `horizon
<subcommand>` is a client over a Unix-socket control plane (with no
arguments, `horizon` opens the window). Panes get `HORIZON_SOCKET` and
`HORIZON_SESSION_ID` in their environment, so a subcommand run inside a
pane reaches the Horizon around it. An argument the client does not take
(`horizon sessions --help`) prints the subcommands and what each takes;
the contract is `docs/cli-control-plane-design.md`.

The views are checked without a window, in tests (`cargo nextest run
--workspace`); see the `gui-verify` skill
(`.agents/skills/gui-verify`).

## Roadmap

`docs/roadmap.md` lists the open work and the design documents.
