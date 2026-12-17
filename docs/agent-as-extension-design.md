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
   import and export names, a consumer given only the providers it imports;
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
     extension, their arguments WAVE text. Each answers what it did, or
     an error naming what it could not find (the session, the approval,
     the model or the effort); it acts only on a session the extension
     holds and that has not ended, and never resumes one (one being
     resumed is waited for). `send` answers once the session is found
     and the prompt sent, not waiting for the agent to take it.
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
  選択できるようにしましょう"). The agent extension's settings,
  `config.toml`'s `[extension.agent.agents.<name>] command`
  (`docs/extension-boundary-design.md`, "An extension's own settings"),
  name each, in the file's order, read as each agent is asked for;
  `[agent] command` is gone. Horizon's
  own, `rad-agent`, is always the first and the default (an entry of that
  name starts it from its command), and the board's and the wiki's
  sessions are of it.
- **Picked over the workspace**: a new agent session asks which agent
  it is of (`plugins/agent/src/chooser.rs`): a pane made for one, from
  the view chooser or workspace mode's `a`, whether there is one agent or
  several; `horizon new agent`, when there is more than one, and
  `horizon new agent <name>` names it. Escape picks none: the
  session does not start, and the workspace ends it with its pane (as it
  does any session whose start is refused, `Shell::start_refused`). The
  last row is the agents' settings, which picks none and shows the list
  below in a new tab (board #152).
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
  name); none, the extension asks or takes its only one. It is `new`'s
  argument (`horizon new agent <name>`). The rest `new` is given by name
  but `--prompt` is carried as `named`, for the extension to take or
  refuse (the agent's takes none; a flow takes `--definition`).
  `horizon-ext:agent/sessions`' `session-start` has `agent`, the same
  name, for another extension that starts a session; none is the
  default agent, with nobody asked. Its `session` has `terminate`
  (2026-12-15), for an extension that ends the sessions it started (a
  flow's, `plugins/flows`).
- The extension keeps each agent's processes apart, one per build as
  before. The workspace knows a session by its agent's id when that is a
  UUID, else by a UUID v5 of the agent's name and its id, the same every
  run; a session resumed by that id is looked for in each agent's
  `session/list` in turn, Horizon's own first, so a workspace kept with
  another agent's sessions starts that agent's process when restored.
  What the extension logs of a session names it by the workspace's id.

## Agents from the ACP registry

Status: decided 2026-12-08 (board #149); built
(`plugins/agent/src/registry.rs`).

The ACP registry (<https://github.com/agentclientprotocol/registry>) is
one index of agents,
`https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`:
47 on 2026-12-08, each with an `id`, a `name`, a `version`, an `icon` (a
16x16 SVG in `currentColor`) and a `distribution`, which is an npm
package (`npx`), a PyPI package (`uvx`), an archive for each platform
with its `sha256` (`binary`), or more than one of them. The registry's
own job rewrites an entry's version each hour as its agent is released.
An entry does not say which version of ACP its agent speaks.

- **An agent named by its id.** `[extension.agent.agents.<name>]` has
  `registry = "<id>"`
  in place of `command`; the entry's distribution says how it is started,
  and its name and icon are what the session shows. An agent the registry
  does not have keeps `command`. The chooser lists the agents the
  configuration names and no others.
- **The agent extension reads the registry.** The shell knows nothing of
  it: the extension fetches the index and the icons, keeps them, downloads
  and unpacks an archive, checks its digest, and starts the command, each
  by what the boundary permits it
  (`docs/extension-boundary-design.md`, "What an extension reaches
  outside, and who permits it").
- **The index is kept, and fetched again only when asked.** It is kept
  in Horizon's data, `{data}/agent/registry/registry.json`, lent to the
  extension to write in, and fetched when there is none. A start reads
  the index as it was kept, so no start takes a release unseen (the
  reason a package's version is written in its command, above). The
  extension's command `Refresh the Agent Registry` fetches it again; an
  agent whose version rose is then started at the new one, and asking for
  the index again is its person's consent to that.
- **A list of the agents, in a pane** (`Agent Settings` in the view
  chooser, which lists each view of a pane an extension that hosts
  sessions has beside its session's; `horizon new agent.agents`;
  `plugins/agent/src/manage.rs`; board #152): those the settings name,
  Horizon's own first, then the rest of the index kept, searched by what
  is typed. An agent with a `command` is listed, and changed in the
  configuration. Checking for updates fetches the index
  to look at beside the one kept (`registry.json.next`), which stays
  what agents are started as, and each installed agent whose version
  differs says both; updating keeps that index in place of the one kept
  and makes each installed agent ready as it says, all of them at once.
  An index that changes none of the installed is kept as it is looked
  at, and no update is offered.
- **The settings say which agents of the registry are there, and the
  files follow them** (`registry.rs`'s `follow`; board #152). An agent
  the settings name (`[extension.agent.agents.<name>]`, `registry =
  "<id>"`) whose archive is not unpacked as the index kept says is made
  ready, the index fetched where none is kept, and what is unpacked of
  an agent they do not name is taken away: as the extension first reads
  the settings (its first view or session), and as they change, whether
  the list or a person's edit of the file changed them. The list
  installs an agent by naming it in the settings and removes one by
  taking its entries out. What an agent of the registry is has one
  state, the registry module's to say: not named (to install, or with
  nothing to start on this machine), being made ready or removed, failed
  with why, or ready. Every list draws that state on the agent's row,
  wherever the work was asked; one that failed stays named, and is
  tried again or removed from its row. What writes one agent's files,
  or the index, is done one at a time.
- **All three distributions**, each started as the registry says: an
  `npx` package with `npx`, a `uvx` package with `uvx`. An entry with
  both an archive and a package for this machine (`agent-program.platform`,
  the registry's name for it) is started from the archive.
- **An archive is downloaded, checked and unpacked** into
  `{data}/agent/registry/<id>/`, a path with no version in it, so what its
  person permitted to start is the same program when the version rises.
  It is checked against its `sha256` where the entry has one (the
  registry's format makes it optional), unpacked by the extension
  (a tarball, gzip's or bzip2's, a zip, or the program itself), and a
  file the archive says can be run is made one by the shell
  (`files.set-executable`): WASI's files have no way to. The version
  unpacked is kept beside it, and another is downloaded only when the
  index names another. The work is done in pieces of a megabyte, yielding
  to the shell between them, as a poll of the extension may go on for
  only so long; each read or write of a file, and each read of what is
  downloaded, waits for a turn of the extension's, so a piece is read or
  written at once (the shell takes as much in one) and is a turn, not
  the sixteen of wasmtime's 64 KiB.
  The agent started runs as the shell's child, outside any sandbox, as an
  agent the configuration names by its command does.
- **An agent is being started, running, or neither.** A start waits on
  its person and on what is downloaded; whoever asks for the agent
  meanwhile (a workspace restoring its sessions asks for each at once) is
  given how that start ends, its process or why there is none, and a
  failed start is not tried again for them. The next to ask once it has
  ended, a process gone or a start failed, starts it again. The index is
  fetched, and an entry downloaded and unpacked, by one task at a time
  the same way: each is written to places of its own.
- **Not yet:** an entry whose binary is started with an environment of
  its own (`env`) is started from its package where it has one, else
  not; links in an archive are not unpacked.
- **An agent that answers ACP v1** is found out at its handshake, and the
  session does not start: its `initialize` is refused with "the agent
  speaks ACP 1, not 2" (`plugins/agent/src/client.rs`), as it is for an
  agent the configuration names.
- **The name and the icon reach the shell in the session's summary.**
  A session of an agent of the registry has its entry's name as `app`
  and its icon, kept beside the index (`icons/<id>.svg`), as `icon`, an
  SVG's text: `hosted-sessions`' `summary`, for a session of any
  extension. The workspace keeps the icon with the session's activity
  (not across a restart: its host gives it again) and gives it to the
  session list, which draws a session at rest by it
  (`horizon_components::GivenIcon`): the SVG's shapes made again on the
  page, in the color of the text where they say `currentColor`, and
  nothing that runs, links or loads. Text in an SVG is not drawn (Blitz
  draws none), so of the registry's 47 icons on 2026-12-08 two lose a
  part. Horizon's own agent, in no registry, keeps its kind's icon, and a
  terminal's program is not matched to the registry.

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
