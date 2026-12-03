---
name: horizon-dogfood
description: Drive and observe Horizon's built-in agent sessions from a Claude Code instance running inside a Horizon terminal pane - spawn agents over the CLI control plane and have them enter worktrees, watch their event stream live, exercise and verify tier-1 auto-approval and sandbox behavior, approve boundary crossings, and file dogfooding findings. Trigger words - dogfood horizon, drive a horizon agent, test approval tiers, horizon CLI, spawn an agent session.
---

# Dogfooding Horizon's agent from inside a Horizon pane

> Written for the agent runtime before oi-kit, which was removed
> (`docs/agent-oikit-runtime-design.md`). The agent now has the file
> tools, `bash` in the sandbox, the containment tiers' approvals, the
> board and wiki MCP tools, `worktree_enter`, the approval judge, the
> turn-continuation check, `task` children, the web tools, skills,
> repository instructions and titles; what is not carried over yet comes
> one part at a time. What follows of the CLI control plane still holds;
> what it says of the parts not carried over does not.

You are (probably) running inside a Horizon terminal pane. Confirm:
`HORIZON_SOCKET` and `HORIZON_SESSION_ID` are set in your environment —
Horizon injects both into every pane, and the `horizon` CLI reads
`HORIZON_SOCKET` automatically (no `--socket` needed). The binary is
the repo's own build: `./target/debug/horizon` (or `horizon` if on
PATH). If the vars are absent you are NOT in a Horizon pane; stop and
say so rather than guessing at sockets.

The goal of a dogfooding pass: use Horizon's *own* agent (the built-in
agent panes, not yourself) as a real user would, observe what actually
happens, and report friction/bugs with evidence.

For the agent alone -- a build's tools, sandbox and approvals -- without
the running Horizon, or while it is on a build that predates the change,
use `./target/debug/horizon-agent-probe` instead (AGENTS.md, "GUI
Verification"): it needs no pane, no restart and no reload.

## The loop

**Spawn.** `horizon new agent --agent horizon --prompt "<prompt>"`
creates a session of Horizon's own agent and sends the prompt (without
`--agent`, a Horizon with other agents in `[agents.<name>]` asks the
owner which, and the command waits on that). The session starts in the issuing
terminal's directory — its shell's cwd as `horizon-terminald` last
published it, so a `cd` inside a program running in that shell (e.g. a
Bash tool call) does not move it — not in a worktree; tier-1 auto-approval applies there (`bash`
contained by Fence, in-root `fs_write`/`fs_edit`), with `.git/hooks` and
`.git/config` read-only to the sandbox (`docs/sandbox-runtime-design.md`). When a worktree is wanted, have
the session call the automatic `worktree_enter` tool (e.g. say so in the
prompt): the worktree (`.horizon/worktrees/<slug>`, branch
`horizon/<slug>`) branches from the session root's `HEAD`, and the
session's root moves there at the next turn boundary (the pane's
directory follows live). `--split [<session-id>]`
to place it in a split (bare `--split` splits off the pane you're
running in; pass a session-id to split off a different pane) /
`--active` to activate the new pane. Destructive verbs need `--yes`.

**Identify.** Since `6b0c57a` (2026-07-25), `new agent` echoes the created
session id — `OK <session-id>` in human mode, `payload.session_id` under
`--json`. Use that; do not diff `horizon sessions --json` before/after
(racy when spawns interleave — the old workaround this replaced). Caveat:
the id comes from the control-plane host, which is the running GUI
process — a GUI started before `6b0c57a` still replies with a bare `OK`,
and then the sessions diff is the only fallback. `horizon sessions --json`
lists sessions (id, role, attach state); `horizon state` dumps the
workspace snapshot.

**Observe live.** Each session's event stream persists to its own log,
`~/.local/share/horizon/sessions/<session id>.jsonl`. Tail it:

```sh
tail -f ~/.local/share/horizon/sessions/"$SID".jsonl \
  | jq -c '{seq: .sequence, kind: .event_kind, ev: .event}'
```

Key kinds: `state_changed` (`WaitingForApproval` means it's blocked on
you), `message_committed`, `tool_call_requested` (the `input` is the
raw args — read them), `approval_requested` (carries the `call_id` you
need), `tool_call_finished` (the `output` JSON carries the audit
markers). Schema subtleties and data-quality caveats (top-level
`is_error` unreliability, `call_id` reuse, `turn_id` nulling) live in
the `agent-inspect` skill — read it before aggregate analysis.

**Act.** `horizon approve <session_id> <occurrence_id>` / `deny <session_id>
<occurrence_id>` resolve a pending approval; `horizon send
<session_id> <text>` goes on after a guard-paused turn; `cancel-turn <session_id>`
aborts. **Read the pending call's
`input` before approving — an approval runs a real command on this
machine.** Never approve an outside-worktree write or a network-shaped
command unless the owner asked for exactly that test.

**Verify tier 1** (with or without an entered worktree): `fs_write`/`fs_edit`
inside the workspace root and in-root `bash` must produce **no**
`approval_requested` at all, and their `tool_call_finished.output` must
carry `auto_approved: true`, `policy_tier: "contained"` (bash also
`sandboxed: true`). A session's commits on its own worktree branch stay
in the sandbox. What still asks: a `bash` call with `outside_sandbox: true`
(one host execution, judged first), a `bash` call naming `domains` the
session lacks (opened for that call only), an `fs_write`/`fs_edit` into
`.git/`, an `fs` read outside the root, and a `web_fetch` domain. A
contained call the sandbox blocked does not ask by itself: its output says
"Read-only file system" or shows the proxy's `403` (and `refused_hosts`),
and the model decides whether to ask again outside the sandbox. On a host
without a working sandbox (no Fence, or Linux without `bwrap`/`socat`),
every `bash` call asks and an approved one runs once on the host.

**Inspect the work.** `horizon open-terminal-in-session-directory`
opens a terminal in the *active* session's directory; or `cd` to the
worktree yourself and use `git diff`/`git log` — every tier-1 write is
an ordinary commit-able change on the session's branch.

**Clean up.** Terminate only sessions you created:
`horizon terminate-session <id> --yes`. A clean worktree is removed on
terminate; a dirty one is kept (the branch always survives). Leave
the owner's sessions alone.

## Reporting findings

You are acting as the dogfooding issue channel. File real findings as
`docs/issues/NNN-short-slug.md` per `docs/issues/README.md` (repro +
observed vs expected, no fix, no triage — filing is not a request to
fix now), and mention them to whoever you report to. Small in-code
observations go to `docs/tasks/backlog.md`. Evidence beats adjectives:
quote event-log lines (seq numbers) and CLI output.

## Cautions

- The event log and DuckDB projection are the owner's real data — read
  freely, never write, never delete.
- Do not end the agent's process (`horizon-agent-acp`), or run
  `reload-terminal-runtime` or `reload-config`, casually: they affect the
  owner's whole live instance.
  `reload-terminal-runtime` hands every PTY the owner has open to a new
  daemon image; never run it unasked.
- Approving/denying affects real sessions; when in doubt, deny and
  report instead.
