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
  - AI Agent: `horizon-agent` (`agent/`, a workspace of its own), an ACP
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
on demand, and agent sessions in `horizon-agent` (`agent/`, a workspace
of its own), which Horizon starts as its child. Run `cargo build --workspace`
and `./scripts/agent.sh build` at least once (and again after touching the
runtimes) or panes will fail to find a runtime to spawn. Horizon's views are
extensions, wasm components `./scripts/extensions.sh build` makes (`rustup
target add wasm32-wasip2` once): the Markdown view, the wiki, the theme
settings, the list of sessions, the board, the image viewer, the status bar
and the agent's view. Without one Horizon starts and does not have that view.
`just dev` builds all of it and launches the freshly built binary directly
(bypassing `cargo run`'s environment leakage into Horizon and its runtimes);
pass CLI subcommand arguments after it, e.g. `just dev sessions`.

Horizon reads one optional TOML file, `$XDG_CONFIG_HOME/horizon/config.toml`
(falling back to `~/.config/horizon/config.toml`, and overridable with
`HORIZON_CONFIG`); `config.example.toml` at the repository root is the
reference for every key. Agent provider access is configured there: a
top-level `default_model` names a `[[providers]]` entry and a model, and the
entry's `api_key_env` names the environment variable its key is read from —
the file never holds the key (`docs/provider-configuration.md`). The agent's
`web_search` tool uses Exa: with environment-only `EXA_API_KEY` its search
API, without it Exa's public MCP server, which is rate-limited and asked
about before the session first reaches it; `web_fetch` has no vendor key and
asks before contacting each exact destination host.

After `cargo run`, press `ctrl+'` to enter workspace mode, then `:` to open
the control surface (see `docs/workspace-mode-design.md`) — a Commands-only
palette now that session management has its own modal (see below). With
zero tabs open (e.g. after `terminate active session` closes the last one),
`:` opens the palette directly with no `ctrl+'` first — an empty workspace
is an implicit command surface, since there is no pane input left to
protect; `ctrl+'` is a harmless no-op in that state. It shows the views a
new tab can show: what is typed searches them, and `Enter` (or a click)
opens the chosen one. It supports these
manual smoke checks:

- `new tab`: opens the view chooser (`Enter` on `Terminal` opens another
  terminal tab; `Enter` on `Agent` opens an agent tab) for a tab in the tab
  group the cursor is in.
- `split right`, `split left`, `split down`, `split up`: open the same view
  chooser, but the chosen view goes beside what the cursor is on instead of
  in a new tab. In workspace mode, `k` from a group's top pane puts the
  cursor on the group's tab strip: a split from there goes beside the whole
  group, and stays on screen whatever tab the group shows
  (`docs/workspace-layout-design.md`).
- `close active pane`: closes the active pane and leaves its session detached
  when another pane remains; `close active tab` closes the tab and detaches
  its sessions.
- In workspace mode, `H` `J` `K` `L` (Shift and a direction, or Shift and an
  arrow) swap the pane the cursor is on -- or, on a tab strip, the whole tab
  group -- with its neighbor in that direction. `move to tab` (`m` in the
  mode) moves the pane the cursor is on to a new tab of its tab group, or
  into any other tab, beside its active pane, chosen from a list. With the
  pointer, a view is dragged by its tab's label, or by the tag with its name
  that shows in the pane's top right corner while the pointer is over it:
  dropped on the middle of another view the two swap, on its edge it goes
  beside it, on another tab's label into that tab (a tab's label shows its
  tab as the view comes over it), on the rest of a tab strip it is a new
  tab there.
- In workspace mode, `<` `>` narrow and widen the part of a split the cursor
  is on, `-` `+` make it shorter and taller, and `=` makes the split's parts
  even; a boundary dragged with the pointer does the same.
- `apply layout`: puts the workspace in one of the layouts `config.toml`
  names (`[layouts.<name>]`, see `config.example.toml`): the list of
  sessions kept on the left of everything else, for one. `startup_layout`
  puts the workspace in one when Horizon starts.
- `reset extensions`: lets go of the extensions `horizon extension use
  <extension.wasm>` put in from their files (one still being written, tried
  in place of the one of its name); the configuration's and Horizon's own
  are loaded again.
- `manage sessions`: opens the list of sessions over the workspace (see
  below). It is a command of the sessions extension, and is not there
  when the extension is not built.
- `open board`: opens the board of the project the active session works in,
  in a new tab. It is a command of the board extension (`plugins/board`),
  whose instance is the board's one writer
  (`docs/board-as-extension-design.md`).
- `terminate active session`, `terminate all detached sessions`: terminate
  sessions. Closing a pane or tab only detaches them; termination is the
  explicit, destructive step (`docs/ux-principles.md`).
- `open terminal in session directory`: opens a terminal whose working
  directory is the active session's.
- `reload terminal runtime`: hands every terminal to a rebuilt
  `horizon-terminald`; the terminal sessions, and what runs in them, go
  on. The agent's child, `horizon-agent`, is started again whenever it
  ends, from the binary as it is then.
- `reload config`: re-reads `config.toml` and applies theme and keybindings
  live.

Running the `manage sessions` command opens the list of sessions over
the workspace; `horizon new sessions` (or the view chooser) puts the same
list in a pane, where it stays. It is an extension (`plugins/sessions`,
built by `./scripts/extensions.sh build`). The sessions are under the
project each works in, a session under the one it was derived from; within
a project, what waits on you is first, then what finished and was not
looked at, then what works, then what rests. The keys are in the band
under the rows: `j`/`k` or the arrows move the selection, `n` goes to the
next session that waits, `/` searches, `Enter` goes to the session's pane
(a detached session is put in a split), `t` opens a terminal in the
session's directory, `x` terminates the session and `X` terminates it with
everything derived from it (each asks first, and `y` answers). In a pane
`Esc` takes a search back; over the workspace it closes the list, as going
to a session or opening a terminal does.

The same command model is also reachable from outside the GUI: `horizon
<subcommand>` (no arguments launches the GUI itself) is a thin client over a
Unix-socket control plane, useful for scripting or driving Horizon from an
agent. Panes get `HORIZON_SOCKET`/`HORIZON_SESSION_ID` in their environment,
so a subcommand run from inside a pane targets the enclosing instance and
`--split` (bare) resolves to "here" by default. Subcommands:
`new <plugin> [<argument>...]` (a new pane of a plugin, made from what the
plugin takes: `new terminal`, `new agent [--agent <name>] [--prompt <text>]`,
`new markdown <path>`, `new wiki [<page>]`, `new board.list`,
`new board.thread <task>`, `new theme-settings`, `new sessions`,
`new preview <extension.wasm> [<argument>...]` for an extension still being
written (`docs/preview-pane-design.md`), `new <extension's name> [<argument>...]`),
`<command>` (a command of the shell, of the plugin the cursor's pane shows,
or of an extension, by the name the palette lists it under),
`attach <session-id>`,
`terminate-session <session-id>`, `terminate-all-detached`,
`approve`/`deny <session-id> <occurrence-id>` (`deny` takes `--reason <text>`),
`cancel-turn <session-id>`, `send <session-id> [<text>]` (the text is read
from standard input when it is left out), `set-model <session-id> <provider>
<model>`, `set-effort <session-id> <level>`,
`open-terminal-in-session-directory`, `reload-terminal-runtime`,
`reload-config`, `sessions`, `state`, `extension use <extension.wasm>`,
`extension reset [<name>]`, `extension list` (each takes
`--split`/`--active` where placement/focus applies, and `--socket <path>`,
`--json` and `--yes` are global, the last confirming a destructive
command). See `docs/cli-control-plane-design.md` for the full contract.

Beyond the control plane, `horizon board <command>` reads and writes a
project's task board (`add`, `list`, `show`, `comment`, `set-status`,
`close`, `reopen`, `dependencies`, `parent`, `edit`, `move`, `watch`): reads
fold the project's event log in the process, and writes go to the board
extension's instance in the running Horizon, the file's one writer
(`docs/board-as-extension-design.md`). `horizon mcp board --dir <dir>` and
`horizon mcp wiki --dir <dir>` serve a project's board or wiki to an agent
session as an MCP server over standard input and output.

The views are checked without a window, in tests (`cargo nextest run
--workspace`); see the `gui-verify` skill
(`.agents/skills/gui-verify`).

## Next Integration Points

`docs/roadmap.md` is the source of truth for the current phase plan; this
section does not duplicate it.
