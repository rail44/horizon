# The agent as an extension, and extensions that serve each other

Status: decided 2026-11-28 (board #114); steps 1 to 5 done.

## Why

The shell is to be a plain ACP client (#114, #117): it knows nothing of
the board or the wiki, and asks of its agent nothing but ACP. What is
left of the agent in the shell is the ACP client itself
(`horizon-shell-runtime`'s `agent.rs`, `routing.rs`, `attachment.rs`,
the process per build of #117), the fold of what the agent sends
(`agent_model`), the view of a session (`agent_view`, `agent_display`,
`src/agent/`), and the `agent` interface the extensions use
(`plugin.wit`, #117). The owner's direction (#114, 2026-11-25 and
2026-11-27): the agent view becomes an extension that is an ACP client
view, and extensions publish their own functions through WIT for other
extensions, so that starting a session and the like are an extension's,
and the shell's public surface, concerns and code shrink.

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

1. **The fold and the view model, a crate that builds for wasm.**
   `agent_model`, `agent_view` and `agent_display` leave
   `horizon-shell-runtime` for a crate that depends on ACP's schema
   crate (serde only) instead of the SDK, and on nothing that needs
   tokio, so both the shell and an extension build it. Done:
   `horizon-session-model` (with the session title's shape, from
   `horizon-workspace`), checked for `wasm32-wasip2` by the gate.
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
     resources held under numbers, and the rule. `src/plugin_host.rs`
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
   - Not yet: a consumer's own resources handed to a provider; a future
     or a stream carried; a provider that traps fails the calls under
     way and leaves what was held of it dangling.
3. **The agent extension**: the ACP client over the shell's pipe to the
   agent's program, serving `agent`; the wiki moves to it. Done (#114,
   the owner's choices of 2026-11-28):
   - `horizon:ui/agent-program`: the shell starts the program the
     configuration names, else Horizon's own, and carries JSON-RPC lines;
     it says whether the program's file has changed since a process
     started, and names the MCP servers. Which sessions go to which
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
4. **The agent view as an extension**; the shell's `src/agent/` and
   `horizon-shell-runtime`'s ACP client go. Done: the view and the model
   picker are the extension's pane and a view over the workspace (the SDK
   gives a guest the windowed column); the pane's commands keep their
   names (`approve-tool-call`, `cancel-agent-turn`, ...). Gone with the
   shell's agent: `src/agent/`, `src/agent_acp.rs`, the model picker in
   `src/workspace/models.rs`, `horizon:ui/agent`, the board's own agent
   sessions (`board_consult`, `board_sessions`: the board no longer sends a
   task's session what was written, nor takes in a bound session it does
   not have; its rows still say what a bound session is doing, from the
   summaries), `horizon-shell-runtime`'s ACP client, and the shell's
   tests and benchmarks of the native view (`tests/agent/`,
   `tests/agent_acp.rs`, `tests/agent_builds.rs`,
   `benches/scenarios/agent.rs`). `horizon-agent-probe` has a blocking ACP
   client of its own.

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

## Tests and scenarios

The view's tests are `tests/agent_view.rs` and its scenarios
`benches/scenarios/agent.rs`, both over the agent extension in the whole
shell with `crates/horizon-scripted-agent` as its agent. The wiki's
answering through `horizon-ext:agent/sessions` is in `tests/wiki.rs`.
