# The board as an extension

Status: decided 2026-12-02 (board #95); stages 1 to 4 built. Stage 5
-- the command line and the MCP tools writing through Horizon, and logd
gone -- is still to be: until then they write through logd, beside the
extension's instance.

The board's two views -- the task list and a task's thread -- leave the
shell for an extension of their own, `board` (`plugins/board`), written
to the shape every extension has (`docs/extension-boundary-design.md`,
"An extension's shape"). The shell keeps nothing of the board.

## Where the board is kept

**One writer: the board extension's instance.** The board stays the file
it is, `{data}/board/<main root, each / a ->/events.jsonl` (`{data}` the
`horizon` of the data home), in the format `horizon-board` reads, so its
history stays and nothing is converted. The instance appends to it and
computes what a write needs -- a new task's number, a rank between two
others, the checks on parents and dependencies -- with the code
`horizon-logd` runs for that now (`crates/horizon-logd/src/writer`),
moved back into `horizon-board`. It takes no lock: it is the only
process that writes, and it runs on one thread, so one write is
appended before the next is read.

**A writer elsewhere asks the instance.** The command line's board verbs
that write (`horizon board add`, `comment`, `edit`, `set-status`,
`close`, `reopen`, `dependencies`, `parent`, `move`) and the `update`
tool of `horizon mcp board` send the running Horizon the extension's
command of that name over the control socket (`plugin-command` with
the extension named),
with what they were given. With no Horizon running, the write is refused
and says so. An agent's session is started by Horizon, and its MCP
servers have Horizon's socket (`HORIZON_SOCKET`, `src/agent_program.rs`).

**A reader reads the file.** The command line's `list` and `show`, and the
`read` tool, fold the file as they do now, without Horizon: an append is
one line, and a line not yet whole at the end is left out
(`read_text`'s `torn_trailing`). `horizon board watch` watches the file.

**`horizon-logd` goes**, with `horizon-board`'s logd client and wire
types, the spawning of logd in `horizon-wire`, and their tests.
`docs/logd-design.md` says it is superseded by this document.

Two Horizon processes on one data home would be two writers. A second
Horizon is started with a data home of its own (`HORIZON_DATA_HOME`).

## What an extension's command answers

A command of an extension's own answers whoever ran it: it returns
`result<string, string>` (the SDK's `#[command]` function returns
`Result<String, String>`, or nothing, which is an empty answer), and the
control plane answers the command line once it has, as it answers a new
agent session once the agent has named it (`Shell::control_answering`).
The board's `add` answers the new task's number, `comment` nothing; the
command line prints what it is answered. The palette shows an error it
is answered, as now.

## Which board a view shows

The board of a project: a pane's state names the project's main root.
`create` takes the directory the pane was asked for in (the host's
`working-directory`) and finds the root from the repository's files, as
the wiki does (`horizon_wiki::store::project_root_from_files`, moved to
a crate both use); a list pane keeps that board across restarts. Its
reads and writes are under `{data}/board`, which the manifest asks for
(`access(write = ["{data}/board"], read = ["/"])`).

## Several views of a pane in one extension

What "An extension's shape" leaves for the board:

- **The views.** `#[view(pane)] mod list` and `#[view(pane)] mod thread`,
  each with its `State`, its component and its `create`. A view is named
  by the extension and its module: `horizon new board.list`, `horizon new
  board.thread 95`; the view chooser lists each.
- **Showing another view of the extension** is `guest::show(state,
  Place)`: a task's thread opened from the list is `Place::Beside` (the
  tab's thread pane made again on the task, else a split), and going
  back to the list is `Place::Beside` of the list's state (the tab's list
  pane takes the focus).
- **A task's session** is shown with `horizon:ui/session-control`'s
  `show`, and what the sessions bound to tasks are doing is read from
  `horizon:ui/sessions` (`activity`).
- **Which view is at the bottom of the window**, from the configuration,
  waits for an extension with two of them: the board has none.

## What the shell loses

`src/board/`; `MountedPlugin`, and with it the commands listed apart from
a view's document (`plugins::commands`, `Shown`'s `run` and `enabled`
for them); `board_source`, `open_thread`, `back_to_board_list` and
`board_activity`; the bound sessions a board view says (`Bound`), which
nothing reads; and the store a test hands the shell (`kept.board`). A
pane saved as `board-list` or `board-thread` is not made again; one is
opened anew.

## Tests

A test writes an `events.jsonl` into a data home of its own beforehand
and opens the extension over it; a write from the command line is sent
to the test's control socket. What `tests/board.rs`,
`tests/board_thread.rs` and `tests/board_logd.rs` check moves to such
tests, or to `horizon-board`'s own where it is the store's.

## Stages

1. `horizon-board` builds for a guest: what reaches a process, a socket
   or git is native only, and the write path is in it.
2. An extension's command answers, and the control plane answers with it.
3. Several views of a pane in one extension, their names, and
   `guest::show`.
4. The board extension: the views moved from `src/board/`, the shell's
   board gone.
5. The command line and the MCP tools write through Horizon; logd gone.
