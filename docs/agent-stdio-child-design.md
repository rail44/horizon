# The agent as a stdio ACP child of the shell

Status: stages 1 to 5 implemented, and the tests moved (below). Board
item #114 holds the decisions this design follows.

## Goal

The shell draws ACP agents; it does not host one. Horizon's own agent
becomes an ordinary ACP agent: a binary, `horizon-agent-acp`, that
speaks ACP over stdin and stdout, which the shell starts as its child
the way ACP clients start agents (Zed starts `claude-agent-acp` as its
child, and the shell's own client for external agents,
`docs/acp-agentd-design.md` stage E, is built the same way). The same
binary is what a future TUI, a web front end or another editor would
start.

`horizon-agentd`, the daemon that hosts every agent session behind a
socket today, goes. `horizon-terminald` and `horizon-logd` stay as they
are.

## What changes for the person using Horizon

| | Today (agentd) | The stdio child |
|---|---|---|
| Closing the window | Agent sessions go on; board and wiki sessions keep starting | The child ends with the window; the next start resumes the sessions from their logs, a turn in flight settled as interrupted |
| Two windows | Share one daemon | Each starts a child of its own |
| Agent code changed | `Reload Agent Runtime` drains and respawns the daemon | The child, ended, is started again from the rebuilt binary; panes re-attach |
| A changed `_horizon/*` extension | A full app restart | Still a full app restart: the shell's side changed too |
| Trying the agent without the app | `horizon-agent-probe` starts a daemon of its own | Start the binary and speak ACP to it |
| A crash in native agent code (DuckDB) | Ends agentd | Ends the child, which is started again; the window and terminals go on |

## The shape

```
shell (ACP client: draws, sends prompts and approvals)
  │ stdio, ACP
  ▼
horizon-agent-acp (one per window)
  └─ horizon-agent-host (library): sessions, resume, approvals,
       worktrees, checkpoints, the fold to ACP, the outbox
         ├─ horizon-agent (the agent itself)
         └─ board flow, wiki flow (crates of their own, composed in)
```

### The library is an ACP agent

`horizon-agentd` is a binary crate with no library: everything it does
beyond its socket is unreachable from another crate. That code moves
into a library crate, `horizon-agent-host`:

- the host state (`AgentHostState`, renamed), session spawn and the session
  thread (`spawn.rs`, `run.rs`, `setup.rs`, `environment.rs`, `events.rs`,
  `input.rs`, `model_selection.rs`, `subscription.rs`, `panic.rs`);
- the session's attachment stream and its lease (`session/attachment.rs`);
- resume, approvals and completion folding;
- the exploration host, the board host and the outbox;
- worktrees and checkpoints;
- fork and rewind;
- `providers::agent_config`;
- the ACP side of the hub: the handlers for each ACP method, and the
  fold from a session's own events to ACP updates (`hub/mapping.rs`).

The fold belongs to the agent. A session emits Horizon's own events
(`AgentWireEvent`: a message committed, a tool call requested or
finished, a state change, an approval requested); ACP is what the shell
reads. Turning one into the other is how the agent speaks ACP, so it
lives in the library, and nothing outside the library sees the agent's
own events. The library exposes one ACP agent, through
`agent-client-protocol`'s `ConnectTo<Client>`, that any ACP connection
can be attached to.

What goes with agentd: binding the socket first, the accept loop, the
`initialize` version gate as a gate for a shared daemon, `_horizon/drain`
and its `_exit`, the SIGTERM flush hook.

Each session already runs on an OS thread of its own (its `LiveState`
and tool state are `Rc`-based and thread-local), so nothing in the
session loop changes.

### Board and wiki flow are composed in, not part of the core

Board flow and wiki flow (the wiki's trigger that starts sessions from
its writes, the replies both write back, the roles, skills and tools
they add) move into crates of their own. They already plug in
through seams: the outbox's `TriggerSource` and `ReplySink`, the
`Packages` builder, and the `BoardHost` tool seam. The core keeps the
outbox and the traits; the binary composes the two flows in.

Loading them at run time, as the shell loads its wasm extensions, is a
later step this design leaves room for: the core does not name the
board or the wiki.

### The shell is an ACP client

The shell's ACP client stays: `agent_model` folds ACP updates, the
views draw them, and `AgentCommand`/`AgentUpdate` are what a pane holds.
What changes in `horizon-shell-runtime`'s `agent.rs` is how it reaches
the agent: it starts `horizon-agent-acp` (from beside its own
executable, as it finds the daemons today), or the program and arguments
`config.toml`'s `[agent] command` names (since board #120, any of
`[agents.<name>]`, picked as a session starts:
`docs/agent-as-extension-design.md`, "Agents of other makers"), with
piped stdio, instead of connecting to a socket or spawning a daemon. The
one host tool,
`workspace_snapshot`, asks the shell's control plane itself
(`HORIZON_SOCKET`, the query `workspace`).

The line is standard ACP v2 with no extension of Horizon's: the
`initialize` both ends send carries no `_meta.horizon`, and ACP's own
protocol version is all they compare. The shell speaks v2 alone (board
#116, kept by #120): an agent that answers v1 is not served. v2 is still
behind the schema crate's `unstable_protocol_v2` feature, and the agents
tried on 2026-11-26 spoke v1 (opencode) or v1's shapes under a 2
(goose); on 2026-12-03 Claude's and Codex's ACP servers answered v2,
Antigravity's v1. An agent's session id is any string; one that is not
a UUID gives the shell an id made from it and the agent's name, the
same every run. The shell reads what an agent
offers by the protocol's own marks, not by ids of Horizon's: the model and
the effort are the config options of the `model` and `thought_level`
categories, a model's provider is its entry's group, and an approval or a
denial is the permission option of the kind `allow_once` or `reject_once`
(`allow_always` or `reject_always` when it offers no one-time choice).
The ids the agent gives them are its own
(`horizon-agent-host`'s `options`).

The shell needs nothing of the agent's own code either. A session's
title is the agent's (`session_info_update`'s `title`): Horizon's agent
summarizes the first message with its small model once and records it
(`Event::SessionTitled`); until a title comes, the shell names the
session by its first message. A tool call is drawn from its standard
fields alone: the row is its `title`, which Horizon's agent words whole
("Read src/main.rs", "Run cargo test"); the receipt counts calls by
their `kind` and the files they name; the body is the call's `content`:
a `Diff`'s Git patch, drawn as its changed and context lines (a file only
added as its content), or text (a command's output by its tail), or, for
a call that gives none, its raw input and output. Horizon's `fs_edit` and
`fs_write` make their patch as they write, from the spans an edit
replaced or the content a write replaced, and keep it beside their
output (`ToolCallResult::patch`), out of what the model reads. An edit
recorded before that has no patch, and its row names its files only.

When the child ends after it served, the shell starts it again, with no
command of its own (board #114): the binary as it is then, so a rebuild
is picked up by ending the child. The sessions the panes had open are
attached to again with `session/resume`, `session/list`'s baseline
companion that every agent with sessions has; the panes are not made
again, and their folds start over from the replay. Whether a session
outlives its process is the agent's own matter: one that no longer has
it refuses the resume, and the pane says the session cannot be reached.
A child that ends three times in a row before it serves is given up on,
and its panes fail.

### What the child needs that agentd had

- **Its directory and environment.** Board and wiki flow are rooted at
  agentd's current directory. The child is started in the directory the
  shell names and takes it as an argument. Its environment carries
  `HORIZON_SOCKET`, the shell's control socket, as agentd's does, and no
  `HORIZON_SESSION_ID`.
- **No process exit on a bad log.** agentd exits when the event log
  cannot be opened. The child answers `initialize` and refuses sessions
  with the error, which the panes show.
- **A flush when stdin closes**, as agentd flushes on drain and SIGTERM.
- **Config reload.** The child reads the config file again when it
  changes: `[providers]`, `[sandbox]`, `[grants]` and trusted projects
  (`AgentHostState::reload_provider_config` rebuilds the providers today;
  nothing calls it). `config.example.toml` already says provider
  settings reload live, which this makes true.
- **Startup off the UI thread.** The shell starts the child and
  attaches restored panes off the UI thread; a pane shows `Restoring`
  until its session is back.

## One log file per session

Every session of every process writes one file today,
`agent-events.jsonl` in the data home. That is why the probe needs a
data home of its own, why reading one session's history means
filtering everyone's, why a full projection rebuild reads every session
there ever was (563 MB in October; 749 MB moved aside on 2026-11-24),
and why two processes on one data home would write the same file.

Each session gets a file of its own, `sessions/<session-id>.jsonl` under
the data home. One process hosts a data home's sessions at a time: it
holds a lock on `sessions.lock` beside the directory for as long as it
runs, and a second process is refused at startup (board #114: the outbox
and the sessions no window holds are the host's, so two hosts would both
act on them). One writer thread appends each record to its session's
file, and a record's `sequence` counts within its session. Where records
of different sessions are ordered (the outbox's deliveries, the latest
session of a role), their time orders them, then the session, then the
sequence.

Startup reads each file backwards only as far as its latest state and
its latest context (`session_summary`), and reads the whole file only for
a session it resumes. A fork's history is its branch: its own file, and
the file of the session it was forked from (named in its context) up to
the record it was forked at.

The shared log is split into session files once, at the first start
that finds `agent-events.jsonl`: its lines are copied as they are into a
directory beside `sessions/` that then takes its name, and the log is
moved aside as `agent-events.jsonl.split-<ms>`. A start that finds the log
and a `sessions/` already holding sessions was stopped between the two,
and only moves it aside. A log of another version is moved aside unsplit,
as a format change always was.

### The DuckDB projection

The projection (`agent-state.duckdb` in the data home) is one database
across every session. Today agentd's writer thread holds it open for
writing for the life of the process and projects every append. Its
readers are resume in its incremental mode and reading one session's
records, which per-session files make a read of that file, and the
recall tools, which search and list every session's history.

DuckDB lets a process that holds a database open for writing exclude
every other, readers too (measured 2026-11-25: a read-only open of the
live file failed with "Conflicting lock is held in horizon-agentd").
With no writer, several processes open it read-only at once.

So no process holds it open. It is caught up when recall needs it:

1. The process running recall opens it for writing. If another process
   holds it, it waits until that one closes it.
2. It reads each session file from where the projection last stopped
   (a cursor per file, kept in the database) and appends what is new,
   then closes it.
3. It opens it again read-only, waiting the same way if a writer holds
   it, runs the query and closes it.

The host also catches it up once at startup, after resuming the
sessions, on a thread of its own: a rebuild (the first start after the
split, or a new projection format) took 89 s over the 25,129 records of
2026-11-24 to 2026-11-25, and that must not land on a recall.

Recall is rare (15 of 20,047 tool calls from 2026-08-03 to 2026-11-25,
3 across every session). Measured on a copy of four months' projection
(1 GB, 2026-08-03 to 2026-11-24): opening and closing it read-only
takes about 53 ms, a search across every session 170-370 ms, listing
sessions 15-20 ms.

## Tests

Most of what the agent's tests check is how the agent behaves over ACP,
not the process boundary. Those tests (`crates/horizon-agent-acp/tests/
agent.rs`) compose the agent in the test's own process
(`horizon_agent_acp::Agent`) and connect a client to it over an
in-memory byte stream (`tokio::io::duplex`), through the same
`hub::serve` the binary's standard input and output go through: the same
ACP messages, with no binary to build first and no process to spawn, so
they also run under the `sandboxed` nextest profile. What the agent
keeps or reaches is given to the composition rather than read from the
environment (`Composition`, `Places`): the data home its knowledge,
board and wiki stores are under, the session logs, the projection, the
log daemon's socket, the shell's control socket, and the holds a test
puts on its startup or on a streaming turn.

The tests about the binary itself start it (`tests/e2e.rs`): where it
is found, a restart and what survives it (a turn in flight, a fork, a
worktree, an effort), what a corrupt log says on its standard error.
They and the sessions that write through Git keep the binary's hermetic
environment, Git's configuration among it, which a test's own process
cannot give a library. The agent pane's test (`tests/agentd.rs`) also
still starts the binary: it ends the child to see the shell start it
again, and its provider is a stand-in on a loopback port, which the
sandbox refuses either way.

## ACP and its extensions

The binary speaks ACP v2. The shell relies on `StateUpdate` (running,
idle, waiting for an approval), which v1 has no form of: in v1 a client
learns a turn ended only from its own `session/prompt`'s response, and
Horizon's sessions run turns no client started (board and wiki inputs,
other sessions' inputs, a child's completion). A v1 entry for editors
that speak only v1 can be added when one is wanted, with that state left
out.

The `_horizon/*` extensions are replaced by standard forms, and the UI
follows ACP where they differ (board #114):

| Extension | Standard form |
|---|---|
| `continue_turn` | A turn the token budget halts ends with the stop reason `MaxTurnRequests`; a new message goes on, as it already does |
| `list_providers`, `list_provider_models` | The `Model` config option's values, a group for each provider with a key: the agent lists their models when it starts and when the config file changes, and every attachment gets the new set as a `config_option_update` |
| `session/new`'s `_meta.horizon` | The agent names the session; the model is a `Model` config option given at creation (`config_options`, unstable). No role is given: none is left that a person starts an agent in, and the `Mode` option, `--role` and the shell's list of roles went with it (#114) |
| A denial's reason in the permission response | A standard reject option; the reason is the next message |
| `ensure_board_organizer` | Gone, with the board's automatic deliveries (a task registered, a task closed, the owner's comment to the task's session) and the `board-organizer` role, its skill and the `open-board-organizer` command (#114) |
| `reload_provider_config` | Out of ACP: the child reads the config file again when it changes |
| `task_progress` | `subagent_update`: the child's description is its title, its state is `running`, `requires_action` while it waits for an approval, `idle` when it is done; what it is doing and when it started are not sent |
| `tool_call_progress` | Gone: only the mock provider sent it; rig gives a tool call whole |
| `host_tool` (`workspace_snapshot`) | Out of ACP: the tool asks the control socket (`HORIZON_SOCKET`) itself, with the query `workspace` |
| `session_event` | A turn's errors are its stop reason `error` when it fails and `notice`s (error) otherwise, as is an error outside a turn; a rate limit is a `notice` (warning), left out of a replay; history clearing is a `compaction_update`; resumption is not sent; skipped log lines go to the child's stderr. A session the client closes has ended when `session/close` is answered: the agent answers once the session has sent its last. One that ends on its own (a failure) says so as an error `notice`, after which the shell reads `session/list` and takes a session it no longer lists as ended. The agent no longer drops a client that reads slowly: its queue to the connection has no bound (#114) |
| `drain`, `watch_board`, `rewind_session` | Gone |

The `_meta.horizon` on updates goes too: a tool call is its `toolCallId`
and its name, its verdict is in its `rawOutput` and its outcome in its
`status` (the shell calls a failed call denied when it denied the call's
approval); an approval names its tool call and its kind is in its title;
a subagent's approval is asked with the subagent's session id and shown
where its parent is, from the subagent's `subagent_update`; where an
input came from is not marked; a session's directory is its
`session/list` `cwd`, read again after a `session_info_update`; a child
session's parent is not shown, and `session/new` carries no spawn
source (#114).

The shell holds a session it starts under an id of its own until
`session/new` answers with the agent's, and from then on keeps it, in the
workspace and in its routes, under the agent's; `horizon new agent`
answers with the agent's id, once there is one.

## Stages

Each stage ends with the gate clean.

1. **The library.** `horizon-agent-host` takes agentd's code and its ACP
   side; board flow and wiki flow move into crates of their own.
   agentd becomes its socket over the library. No behaviour changes;
   agentd's unit tests move with their modules.
2. **One log file per session.** The writer, the readers, resume, the
   projection caught up on demand, and the migration.
3. **The stdio child.** `horizon-agent-acp`; the shell starts it in
   place of connecting to agentd, over the extensions it uses now, less
   `drain`, `watch_board` and `rewind_session`. The child is started
   again when it ends (at first by `Reload Agent Runtime`, retired with
   the shell's ids of Horizon's after stage 5). Tests move to `Channel::duplex()`. The probe
   becomes a client of the binary.
4. **agentd goes.** The binary, the agent half of
   `horizon-daemon-testkit`, the socket helpers only agentd used, the
   `sandboxed` profile's agentd entries (with the stale `milestone::git`
   and `isolation_announcement` ones), AGENTS.md's agentd paragraphs,
   and the docs that describe agentd as current.
5. **Standard forms.** The extensions in the table above, one at a time,
   each with the UI it changes; the extension version goes with the
   last.

## What this replaces

`docs/agent-runtime-split-design.md` (2026-07-04) moved the agent into
agentd to change agent code without killing sessions, to make the agent
a reusable asset, to give delegated sessions a home, and to let sessions
survive a UI restart. Sessions survive a restart through their logs;
agent code changes by restarting the child; the asset is the stdio
binary; delegated sessions live in the child; and sessions outliving
the window are not wanted (#114). `docs/acp-agentd-design.md` made ACP
the line between the shell and agentd; ACP stays the line, now to a
child over stdio.
