# The agent as an extension, and extensions that serve each other

Status: decided 2026-11-28 (board #114); built. Agents of
other makers: decided 2026-12-03 (board #120), below.

## Why

The shell is a plain ACP client's carrier: it knows nothing of the board
or the wiki, and asks of its agent nothing but ACP. The agent's view is an
extension that is an ACP client view, and extensions publish their own
functions through WIT for other extensions, so that starting a session
and the like are an extension's, and the shell's public surface, concerns
and code shrink (board #114, #117).

## Decided (#114, 2026-11-28)

- **The ACP client is the agent extension's.** The shell keeps only
  what starts the agent's program and carries its JSON-RPC messages; the
  agent extension speaks ACP over them (`initialize`, `session/new`,
  routing the updates by session) and serves the `agent` interface to
  other extensions and to its own view.
- **Extensions serve each other through typed WIT.** A provider exports
  an interface of its own package (e.g. `horizon-ext:agent/sessions`); a
  consumer imports it; the shell links the two, carrying each call
  across asynchronously (each extension runs in a store of its own).
  What a provider hands out to be held -- a session -- is a resource;
  the shell gives the consumer a resource of its own that stands for
  the provider's, and tells the provider when it is dropped.
- **A provider runs while a call into it has not returned, or while a
  resource it handed out is held.** Nothing else keeps it: not whether a
  consumer is running, nor a word of its own. An interface of functions
  alone runs per call. The workspace holds a resource for each agent
  session it keeps, shown in a pane or not, and lets it go when the
  session is terminated; so the agent extension runs while the
  workspace has sessions, and a turn goes on after its pane is closed,
  as it does today. (The owner's questions that settled it: "拡張が公開
  しているインターフェースって継続稼働が前提とは限らない", "ペインを
  閉じた後も、セッションとして保持していることには変わりはないので
  は？".)

## Steps

1. **The fold and the view model** are a crate that builds for wasm,
   `crates/horizon-session-model`.

2. **Extensions serving extensions**: the manifest says what a plugin
   provides and which providers it uses; the shell links them, carries
   calls and resources across, and keeps a provider running by the rule
   above. Done (#114, the owner's choices of 2026-11-28: the WIT written
   by hand in the provider's `wit` directory; linked by the components'
   import and export names, a consumer given only what its `uses` names;
   one shared instance per provider; checked with fixture extensions):
   - `horizon_ui::plugin(provides = ["counter"])` exports
     `horizon-ext:<name>/counter` from the crate's `wit`;
     `uses = ["horizon-ext:<name>/counter"]` imports it, its WIT read
     from `../<name>/wit`.
   - `src/provided.rs`: the values carried between stores, the provider's
     resources held under numbers, and the rule. `src/plugin_host/link.rs`
     links a consumer's imports: an `async` function is answered as the
     provider's instance is driven, beside the consumer's other work; one
     that is not is answered while the consumer waits, the provider
     called there and then (a component model rule: a function that is
     not `async` cannot be given a concurrent host function), as a
     resource let go of is dropped. `src/workspace/extension_calls.rs`
     makes a provider's instance for a call and lets go of it once
     idle.
   - The calls into one instance now go on side by side, and whether a
     plugin is being polled is its own (a provider's answer wakes the
     plugin that waits).
   - A provider read again (built again, `horizon extension use`, a
     reset or the configuration read again) is let go of with its views'
     instance: the next call makes one of it as it is now, the one its
     panes are made in, and the sessions it hosted are resumed there.
     What ran in the instance let go of ends with it: an agent's process
     it started, and the turn under way there, end; a session its agent
     has no record of is not resumed. Before, the workspace kept calling
     the old instance while the panes were made in a new one, and a
     session started after `horizon extension use` was not found by its
     pane ("no agent has the session"). The owner's choice of
     2026-12-04, over keeping the old instance until its panes close.
     A resource held of the instance let go of is refused when given
     back, and the provider goes on: the numbers resources are held
     under are one count for every instance, so one handed out by the
     instance let go of is no other's.
   - Not yet: a consumer's own resources handed to a provider; a future
     or a stream carried; a provider that traps fails the calls under
     way and leaves what was held of it dangling.
3. **The agent extension**: the ACP client over the shell's pipe to the
   agent's program, serving `agent`; the wiki moves to it. Done (#114,
   the owner's choices of 2026-11-28):
   - `horizon:ui/agent-program`: the configuration's agents and the MCP
     servers each session is named; `horizon:ui/process`: the shell
     starts the program the configuration names, else Horizon's own
     (since #120, any of the configured agents by its name, "Agents of
     other makers" below), as its child, and carries its standard input
     and output as streams of bytes (`read`, `write`, in the forms of
     WASI 0.3's `read-via-stream`/`write-via-stream`; board #121) --
     cutting them into JSON-RPC lines is the extension's; it says whether
     the program's file has changed since a process started. Which sessions go to which
     process is the extension's: a new one once the file has changed, an
     older one let go of once nothing holds a session on it.
   - `horizon:ui/hosted-sessions`: the shell's own interface, which an
     extension that hosts sessions exports. The workspace holds a
     `session` for each agent session it keeps (the extension of the
     kind's name, `agent`, hosts them), follows its summary (a title, a
     directory, what it is doing in the workspace's words for an agent;
     a state, `docs/host-state-streams-design.md`),
     starts one (with what it is first told), resumes one at restore and
     terminates one. `start` and its `prompt` were added to what the
     owner saw: the workspace's new sessions need them.
   - `horizon-ext:agent/sessions` (`plugins/agent/wit`): the wiki's. A
     session's log carries, beside ACP's messages,
     `horizon/permission-resolved` and `horizon/ended`; `messages` gives
     it as far as it is, then each message after
     (`docs/host-state-streams-design.md`). The extension's own view
     reads the session itself.
   - The CLI's agent verbs (`approve`, `deny`, `cancel-turn`, `send`,
     `set-model`, `set-effort`) are `plugin-command`s of the agent
     extension, their arguments WAVE text; each command starts the job
     that carries it out (`horizon_ui::guest::job`).
4. **The agent view is an extension**: the view and the model picker are
   the extension's pane and a view over the workspace; the pane's commands
   keep their names (`approve-tool-call`, `cancel-agent-turn`, ...).

5. **Session kinds of any extension's** (#114, the owner's choices of
   2026-11-29). Done:
   - `SessionKind` is `Terminal` or `Hosted(name)`, the name the
     extension's that exports `horizon:ui/hosted-sessions`; a kind's label
     is kept as before (`terminal`, `agent`).
   - What a hosted session is doing is `Doing::Hosted`: its kind's own
     word, what it waits on its owner for, whether it is at work, whether
     it is there, whether it finished something not looked at. The
     extension reads its own statuses into these (`hosted-sessions`'
     summary); the workspace knows no agent status. An activity kept in
     a shape this build does not know is read as none.
   - `new <name>` starts a session of any extension that hosts them (with
     `--prompt`), the view chooser lists those extensions by title, and
     workspace mode's `a` is a row of the default keys naming the kind
     `agent`. Sessions are hosted where their kind's extension is loaded,
     whether or not an agent's program is given.
   - Kept as they are: `horizon:ui/agent-program`, the CLI's agent verbs
     (the CLI names the agent extension), and the board's reading of an
     agent's words (the board is to go).

## Agents of other makers

Status: decided 2026-12-03 (board #120); done for the agents that speak
ACP v2.

The owner's request: the agent view for agents other than Horizon's own,
named Claude, Codex and Antigravity. Their ACP servers as found on
2026-12-03: `@agentclientprotocol/claude-agent-acp` 0.114.0 and
`@agentclientprotocol/codex-acp` 2.13.0 answer v2 to a client that asks
for it (their protocol router's `auto`); the older
`@zed-industries/codex-acp` 0.15.0 and Antigravity's `agy acp` 1.5.23
answer v1.

Decided (the owner, #120):

- **Several agents in the configuration, picked as a session starts**
  ("設定で複数のコマンドを置けるようにした上で、エージェントビューの起動時に
  選択できるようにしましょう"). `config.toml`'s `[agents.<name>] command`
  names each, in the file's order; `[agent] command` is gone. Horizon's
  own, `horizon`, is always the first and the default (an entry of that
  name starts it from its command), and the board's and the wiki's
  sessions are of it.
- **Picked over the workspace**: a new agent session, from the view
  chooser, workspace mode's `a` or `horizon new agent`, asks which agent
  it is of when there is more than one (`plugins/agent/src/chooser.rs`);
  `horizon new agent --agent <name>` names it. Escape picks none: the
  session does not start, and the workspace ends it with its pane (as it
  does any session whose start is refused, `Shell::start_refused`).
- **No ACP v1** ("v1対応は見送り"): an agent that answers v1, as
  Antigravity's does, is not served (#116 stands). Reading v1 into v2's
  shapes in the extension was estimated at 700 to 1000 lines.
- **A package's version written in its command**: the owner starts the
  packages with `pnpm dlx`; unpinned, each start resolves the package
  again and takes a new release unseen, and the program whose file is
  watched for a new build is the runner, not the package.

How it is carried:

- `horizon:ui/agent-program` lists the agents (`agents`, the default
  first), and `horizon:ui/process` starts one by its name
  (`start(name)`); each agent's
  standard error goes to `agent-<name>.log` beside the default's
  `agent.log`. A program named without a directory is looked for on
  `PATH` for the file whose change says a new build is there.
- `horizon:ui/hosted-sessions`' `session-start` has `variant`, which of
  its kind's own a session is of (for an agent session, the agent's
  name); none, the extension asks or takes its only one. The CLI's
  `--agent` is carried to it as `new`'s named `agent`.
- The extension keeps each agent's processes apart, one per build as
  before. The workspace knows a session by its agent's id when that is a
  UUID, else by a UUID v5 of the agent's name and its id, the same every
  run; a session resumed by that id is looked for in each agent's
  `session/list` in turn, Horizon's own first, so a workspace kept with
  another agent's sessions starts that agent's process when restored.
  What the extension logs of a session names it by the workspace's id.

## A session not started

A pane a person opens for an agent session starts none (2026-12-08): the
session is started by the first prompt, or the pane becomes one of a
session of before.

- The workspace has the pane's session under an id of its own, marked
  `unstarted` (`horizon-workspace`), with the directory the shell gave it.
  It is a session only while its pane shows it: the session list and the
  CLI's `sessions` leave it out, nothing resumes it, and its pane closed,
  it is gone. The mark is kept across a restart, and the pane restores as
  one of a session not started.
- The shell gives the extension's pane that id, the `directory`, and the
  `project` the directory is in, its repository's root or else the
  directory (`pane-state`'s `directory` and `project`, none for a session
  started; `fresh` where the pane is made for the first time, when the
  extension asks which agent it is of). The view (`plugins/agent/src/unstarted.rs`) is the session's
  own, empty: its model and its other options are the ones the agent says
  a session there would start with (ACP's `session/options`), and what is
  chosen among them is given to the session as it starts (`session/new`'s
  `configOptions`). An agent without `session.options` shows none until
  the session has started.
- `session-control.begin(was, id)` tells the workspace which session the
  pane's is from then on: the one the first prompt started, or one of
  those the agent lists at the project's root (`session/list` with `cwd`),
  picked over the workspace ("Open a Past Session…", the view's command
  and the button in its empty column). The workspace keeps `id` in
  `was`'s place and makes the pane again as that session's; where it has
  `id` already, that session is shown.
- A session the CLI starts (`horizon new agent`), or another extension
  (`horizon-ext:agent/sessions`), is started at once, as before: whoever
  asked reaches it by its id.

## Tests and scenarios

The view's tests are `tests/agent_view.rs` and its scenarios
`benches/scenarios/agent.rs`, both over the agent extension in the whole
shell with `crates/horizon-scripted-agent` as its agent. The wiki's
answering through `horizon-ext:agent/sessions` is in `tests/wiki.rs`.
