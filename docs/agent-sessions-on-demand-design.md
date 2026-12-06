# Board and wiki as ACP clients, and sessions hosted on demand

Status: built (board #117). Written against the agent runtime before
oi-kit: what it says of a session's lock, of `Event`s and of the agent's
internals is of that runtime, and `docs/agent-oikit-runtime-design.md`
says how the agent is made now. What holds as written: the board and the
wiki as ACP clients, their tools as MCP servers (`horizon mcp board`,
`horizon mcp wiki`), a process per build of the agent, and how a client
knows a turn's final answer.

## Goal

The agent knows nothing of the board or the wiki. The board and wiki
views are ordinary ACP clients: they start a session (`session/new`),
send it a prompt (`session/prompt`), and write the answer back where it
belongs themselves. Their tools reach a session as MCP servers the client
names at `session/new`, the standard ACP form. A role's prompt and
skills come in the client's first prompt.

With that knowledge gone, what one session needs of another is little,
and a session is hosted only while something needs it: a pane showing
it, or a client prompting it. Whatever process first takes the session's
own lock hosts it, and a process runs one session.

## The shape

### The agent

- No board or wiki crate, tool, role, skill, reply address or trigger.
  The outbox goes, and with it `SessionInput` and its queue and events
  (a plain `session/prompt` is `Command::UserMessage`, which never went
  through the queue), the extension's `trigger_sources` and `reply_sinks`,
  and `ExternalTool`, which MCP's tools replace. A log written before
  keeps those events; a build that no longer knows an event skips its
  line (`persistence/event_log`). What a stop held back -- the turn a
  finished background task would start -- is held in memory now, since
  the task does not outlive the process. `suspend_session` and
  `Command::Suspend` went after stage 6, which lets an older process go
  whole; the state `Suspended` stays for the logs that hold it (#119).
- **An MCP client** (`horizon-agent-host/src/mcp.rs`, on `rmcp`). At
  `session/new`, and at `session/resume` of a session not running, the
  agent starts the stdio servers the client names, for the session's
  life, and offers their tools to that session alone
  (`horizon_agent::tools::SessionTool`, carried in the session's
  packages). It advertises `session.mcp.stdio` in `initialize`.
  - A tool is named `mcp__<server>__<tool>`, the form other agents use.
  - A tool its server marks `readOnlyHint` runs without asking; any
    other call is asked first, as a call past the containment is, so a
    person or the judge decides.
  - A server is the client's program and runs as the agent's child,
    outside the sandbox; it stops when the session ends.
  - A session already running when a `session/resume` names servers
    keeps the ones it started with; with sessions hosted on demand
    (stage 6), a resumed session is not running already.
- What the roles' `unattended` did, refusing instead of asking when no
  one can approve, is the client's: a client with no person behind it
  answers `session/request_permission` itself. The flag went in stage 5
  (#117).

### The board

- **Tools as an MCP server.** `horizon mcp board --dir <dir>`, a
  subcommand of the `horizon` CLI (which already reads and writes the
  board through logd), serves `board_read`, `board_comment`,
  `board_update` over stdio, on the logic in `horizon-board`'s `tools`;
  the agent starts it for a session that names it in `session/new`'s
  `mcpServers` (#117), and the model sees them as
  `mcp__board__board_read` and so on.
  - The shell names it for every session it starts or resumes, with the
    session's directory as `--dir` (the project is server configuration,
    #117; MCP's roots, which would carry it, are deprecated by SEP-2577).
    For a resume, the directory is read from `session/list` first.
  - A comment's author is the session in `HORIZON_SESSION_ID`, which the
    agent sets for every MCP server it starts, as a Horizon pane's
    programs have it.
- **Sessions the board starts** (`src/workspace/board_consult.rs`). The
  board's code in the shell is a client of the agent runtime: the
  thread's "Send Board Message" writes the owner's comment and sends it
  to the task's session, which is started for a task that has none, with
  the board-task instructions as its `systemPrompt`, and bound to the
  task by the name the agent gives it. Once the session's turn ends, the
  last agent message of it is posted to the task's thread, as the
  session. The board refuses the session's approvals: nobody answers
  them.
- **Not rebuilt:** `board_session` (`consult`, `implement`, `review`,
  `send`), the `board-task` and `board-reviewer` roles and their skills,
  the reviewer's worktree and session, and the board's reply sink. They
  leave the agent; what the remade board needs in their place is
  decided then, on the base above. Where it needs a reviewer's detached
  worktree, the board makes it with git and names it as `cwd`
  (#117).

### The wiki

- **Tools as an MCP server**, `horizon mcp wiki` over stdio: `wiki_list`,
  `wiki_read` (read-only), `wiki_write`, `wiki_edit` over the project's
  wiki store, each with its result's schema as `outputSchema`. The shell
  names it for every session, beside the board's, and vouches for its
  descriptions (`_meta.horizon.trustedDescriptions`), which the approval
  judge is then given (#117; other servers', #118).
- **The extension is the threads' client** (`plugins/wiki/src/answer.rs`),
  through two host interfaces in `plugin.wit` (#117):
  - `agent`: `start` (directory, instructions, read-only tools) or
    `resume` a session, which is then one of the workspace's agent
    sessions; `prompt` it; read what the agent sent for it as ACP JSON
    (`messages`, `changed`); answer its permission requests. The host
    provides it now; an extension is to provide the same interface later
    (#114).
  - `jobs`: an extension runs what goes on apart from its views as a job
    it starts itself (`horizon_ui::guest::job`), which keeps the
    extension's instance while it runs. (It was a function of its own
    `calls` export, `#[call] async fn`, run in an instance of its own;
    `docs/extension-boundary-design.md`, "An extension's shape".)
- The view, once it has written a comment, runs `answer-thread`: the
  thread's session (the one the store records for the thread, resumed,
  or a new one started with the thread role and the `project-wiki` skill
  as instructions and only the built-in tools that change nothing) is
  prompted with each unanswered comment in turn, and each answer is
  written to the thread as the session's reply. A page shown with
  comments nobody is answering runs `settle-threads` for them: what was
  left when Horizon stopped. Approvals the judge does not take wait in
  the workspace's sessions, as any session's do.
- A thread's session is found again by the name the agent gave it, which
  the store keeps (`threads/sessions.json`); the project a store is of,
  where the session works, by what the pane or the MCP server last wrote
  (`project`).

### Roles

A role's prompt section and its skill pointers come in the client's
`systemPrompt` at `session/new` (ACP v2), appended to the agent's own
instructions (#117). The agent advertises `session.systemPrompt` (append
only), makes the text the last section of the session's system prompt,
and records it (`Event::InstructionsGiven`), since `session/resume`
carries none. What else a role set has no standard carrier, and becomes
a session config option the agent advertises, ACP's form for per-session
settings (#117):

- which of the agent's own tools a session has (the wiki thread is
  given only the wiki's MCP server, and the agent's builtin tools are
  narrowed by this option): `tools`, `all` or `read-only`, chosen at
  `session/new`;
- writing nothing until the session is in its own worktree (what
  `RoleWrites::InOwnWorktree` did for the board's task sessions). It
  went in stage 5 with no role setting it; the board, when it is made
  again, asks for it as such an option if it needs it (#117).

### Sessions on demand (after the move)

- Each session's log has a lock of its own, and the data home's lock
  goes. (Starting every live session at startup already went, before
  stage 2: the startup only settles the logs, `session/list` lists the
  sessions resting, and a `session/resume` runs one, #117.) A process
  hosts a session when it takes that session's lock: when a pane opens
  it, or a client prompts it. The startup settles only the logs whose
  lock it can take; a `session/resume` of a session another process
  holds is refused.
- **A process per build of the agent** (#117, the owner's choice of
  2026-11-27 over a process per session): the shell starts a new
  `horizon-agent-acp` when the binary has changed since its current one
  started, checked at a `session/new` and a `session/resume`; new
  sessions and resumed ones go to the new process. An older process is
  let go of -- its input closed, as when the runtime stops -- once no
  pane shows any of its sessions; a turn still under way in one stops
  there, and the session resumes on the newest. A session shown on an
  older process keeps that build until its pane is closed; opened again,
  it is resumed on the newest. Nothing here is particular to Horizon's
  agent: the shell runs any ACP agent's binary so, and asks of it only
  ACP (#114, the owner's direction of 2026-11-26; #117, the owner's
  choice of 2026-11-27 to drop an earlier `_horizon/retire`). (Zed starts
  a new agent process for new threads when a new version is out and
  leaves the old threads on the old one, zed-industries/zed#60814 and
  #66971.)
- A session is open in the window whose process hosts it; another
  window says so instead of opening it.
- Before this step: the start time and memory of one session's process,
  measured; and whether two processes writing the knowledge store at
  once is safe. Measured 2026-11-27 at `08bea454`, the dev profile
  (optimized, with debug info), a provider whose key is unset (the
  session answers with its fallback, no network), a data home of its
  own:
  - `initialize` answers 10-14 ms after the process starts, at 35-38 MB
    resident.
  - With no session logs, `session/new` takes 8-11 ms and a turn 2-15
    ms. The first session brings the process to 72-75 MB resident;
    each further session in the same process adds 3-8 MB (ten
    sessions: 120 MB).
  - Of those 76 MB after the first session, 50 MB are file pages read
    and never written (`Shared_Clean`: 36 MB of `libduckdb.so`, 14 MB
    of the binary's code), which every process of the same files shares
    from the page cache; 26 MB are the process's own (`Private_*`),
    22 MB of them anonymous: the allocator's arenas and thread stacks,
    not yet broken down further. The process has 31 threads after
    `initialize` and 153 during the first session, 62 after ten.
  - Over a copy of the owner's logs (63 sessions, 65 MB), the first
    `session/new` takes 155-177 ms: it waits for the startup pass that
    reads and settles every log. A process for one session need read
    only that session's.
  - `session/resume` of a 1.7 MB session alone in a new process: 54-55
    ms, at 101-108 MB.
  - Not measured: a real provider's model catalog, which each process
    would fetch at its start.
  - The knowledge store is a file per entry, written with
    `std::fs::write` after reading the entry (`knowledge::execute_write`):
    entries of different ids never meet; two writes of one id keep the
    later, and a read during a write can see the file half written. Two
    sessions of one process already write the same way at once, so a
    process per session adds no case; writing through a temporary file
    and a rename would close the half-written read.

## How a client knows a turn's final answer

v2's `session/prompt` is answered once the prompt is in the
conversation, not when the turn ends ("Processing and completion are
reported through `state_update` session updates"), as the agent does.
A client takes the last agent message once the session's state goes
idle (#117).
