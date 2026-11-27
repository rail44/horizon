# The agent as an extension, and extensions that serve each other

Status: decided 2026-11-28 (board #114); steps 1 and 2 done; the agent
interface's contents to be consulted on before step 3.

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
   agent's program, serving `agent`; the wiki moves to it.
4. **The agent view as an extension**; the shell's `src/agent/` and
   `horizon-shell-runtime`'s ACP client go.

## Open

- What the shell's pipe to the agent's program is: which program and
  arguments (today `[agent]` in the configuration, and the MCP servers
  `src/main.rs` names), and whether the process per build (#117) moves
  into the agent extension with it.
- How the workspace learns what an agent session is doing (its row in
  the session list, the board's activity) once the fold is the
  extension's.
