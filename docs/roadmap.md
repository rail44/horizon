# Horizon Roadmap

A living document — update it when decisions change. This file is an
index: open work lives here as short entries pointing at self-contained
design docs under `docs/`; shipped history is one line each. Rewritten
2026-07-18 after the owner-led open-item triage (the previous long-form
narrative, including the shared-foundations chronicle, is in git
history).

## Current position (orientation only — the repo is the truth)

The shell is Blitz-based (signals over a CSS document, painted by
Vello), with every view — terminal, agent, board, Markdown, wiki,
theme settings, the modals — written against `crates/horizon-ui`.
Terminals are hosted by `horizon-terminald` and survive UI restarts;
agent sessions run in `horizon-agent-acp`, the shell's stdio ACP child,
and resume from their logs when it starts again; the workspace (tabs,
weighted splits, focus, attachments) persists and restores.
Terminal input implements Kitty's common disambiguation/event paths with a
code-resident compliance matrix; its known higher-level gaps are explicit.
One command model drives workspace mode, the palette, and the
`horizon` CLI control plane. The theme derives from a small seed
(`docs/theme-design.md`), editable live in a first-party settings
pane. Agent sessions have roles, skills, recall over a DuckDB
projection, and a receipt-based transcript UI.

## Open

The shell moved from GPUI to Blitz (signals over a CSS document, painted
by Vello), and the GPUI shell was deleted on 2026-11-13 (board #75; [the
migration design](ui-foundation-migration-design.md), [the research
record](research/ui-foundation-candidates-2026-11-11.md)). What that left
open: macOS, where the new shell has not been run.

A conversation's reasoning effort is a per-session setting beside its model,
sent through rig-core's own generation options: `[[providers]]` entries name
a rig `vendor`, model facts come from rig's catalog, and the effort is an ACP
config option the model picker and `horizon set-effort` switch. Open: whether
`max` turns need more than the fixed 32,768 output tokens.
See [the effort design](agent-reasoning-effort-design.md).

The built-in agent is split into a core common to agent frameworks
(loop, provider, tools, conversation record, compaction) and modules that
plug into fixed stages of it (approval and judge, continuation, prompt
sections), and a session into a conversation tree and the run attached to
one of its leaves, so a conversation can be branched: stages 1-6
implemented. Open: the UI that branches. See
[the core and extension design](agent-core-extension-design.md) and
[the framework survey](research/agent-frameworks-core-and-extension-2026-11-23.md).
Next, the agent's loop moves onto goose's `oi-kit-agent` (its providers
replacing rig), its stages and tool trait becoming oi-kit's operations, tool
providers and tool approval, with the runtime's settings shown over ACP as
session config options: the first form runs in `agent/`, and the file
tools, `bash` in the sandbox, the containment tiers' approval, and the
context's clearing and compaction are carried over. A session's record is one append-only
JSONL file shaped like pi's session file (entries with `id`/`parentId`, the
core's own entry types, extensions' records as typed variants the runtime
lists). The new runtime replaces the current one rather than growing out of
it, discarding the current records, and `horizon-agent`, `horizon-agent-host`
and `horizon-agent-acp` become one crate and one binary, `horizon-agent`.
It starts as the least that runs under the agent view over ACP (one model,
no tools), and the current features are then carried over one at a time onto
its operations, tools, approval and record types. Open: which mechanisms
become switchable. See
[the oi-kit runtime design](agent-oikit-runtime-design.md).

Subagents are one delegation tool with a read and a write mode: `task`
has `access`, exploration is its read mode, a child has no budget,
reports how it ended, can be sent a follow-up, routes its approvals to the
human through the requester, and a write child works in its own worktree
(owner decisions 2026-11-20): the four stages implemented. See
[the subagent design](agent-subagent-design.md); measurements and prior
art in [the research record](research/agent-subagent-prior-art-2026-11-20.md).

The containment perimeter moves from "spawned isolated" to the sandbox
itself: one session kind, `bash` always sandboxed with the gitdir excluded
from the writable root, host execution only as the no-sandbox fallback,
and a `worktree_enter` tool in place of the spawn-time isolation knob.
Decided on board #65; design and staging in
[the perimeter design](sandbox-perimeter-design.md).

Refactoring discovery uses repository-local RCA, jscpd, and scoped ast-grep
checks, followed by responsibility/contract review. History and dependency
graphs are optional supporting evidence, not automatic refactoring decisions.
See [the tool](../scripts/refactor-audit/README.md) and
[review guide](refactoring-review.md). A survey of the 2026 research on
code quality analysis (metric validity, clone detection, history and
architecture signals, LLM assistance, Rust tooling), gathered on
2026-10-24 before improving the tool, is
[the trends record](research/code-quality-analysis-trends-2026-10-24.md);
a companion survey of what existing DuckDB extensions cover, how
extensions are built and kept compatible with DuckDB 2.0, and how CodeQL,
Glean, Kythe, Joern and SCIP model program facts is
[the extension record](research/duckdb-extension-options-2026-10-24.md).
A Python spike of such a code database (syntax trees, units, tags, git
history, per-commit unit changes, clone pairs and SCIP occurrences as
DuckDB tables, queried in SQL) was built on 2026-10-24 without consulting
the owner on its form and removed the same day at the owner's request;
its measurements on this repository remain in
[the spike record](research/code-db-spike-2026-10-24.md), and its code in
history (last at 475599d5). The design that replaced it — facts as
DuckDB table functions, everything derived as views, materialization only
as a cache — is [the code database design](code-database-design.md).
The git layer is a DuckDB extension: `duckdb-ext/` (its own
Cargo workspace, C API v2, pinned to DuckDB 2.0.1) holds `git_history`
with `git_commits`, `git_file_changes` and `git_hunks` computed by
gitoxide; the syntax layer is covered by the community extension
`sitting_duck` ([evaluation](research/sitting-duck-evaluation-2026-10-24.md));
the measurement that chose gitoxide over libgit2 is
[the gix record](research/gix-parity-2026-10-24.md).
The 18 non-board built-in tools now share typed input definitions with their
advertised schemas, validate before approval/effects, and pass typed arguments
to handlers and workers. Restored approvals use the same validation; see
[the input contract](agent-tools-design.md#input-contract-2026-09-26).
Their result bodies and execution evidence are now typed as well. File change
views preserve partial edit success, child notifications share stored report types,
and bash reuse excludes failed captures. See
[the result contract](agent-tools-design.md#result-contract-2026-09-26).
Provider attempts now retain issued tools across stream failures and settle
stopped batches against host results before continuing. Explicit finish reasons
and per-call progress govern response completion and display; see
[response lifecycle and verification](agent-response-lifecycle.md).
Agent input admission, retained tool work, and approval/result publication now
have explicit owners; empty-queue stops survive replay and stale Continue cannot
unpause them. See [execution state and recovery](agent-execution-state-design.md).
The state-contract sweep consolidates eight execution/lifecycle responsibilities
with enums and ownership types; see [its results](research/refactoring-state-contracts-2026-09-25.md).
The first reviewed changes and deliberate exclusions are recorded in
[the initial audit](research/refactoring-first-pass-2026-09-22.md).
The first full sweep completed its seven selected refactors on main
(2026-09-22). Coverage, validation, before/after evidence, and remaining work
are in [the sweep record](research/refactoring-sweep-2026-09-22.md).
The terminal frame-publication state was consolidated in a follow-up (2026-09-23).
The second sweep completed helper discovery, bash execution, and agent
environment setup on main (2026-09-23); see
[its record](research/refactoring-runtime-second-sweep-2026-09-23.md).
The third sweep completed agent job startup, approvals and retries, completion
folding, turn control, and history reconstruction on main (2026-09-23); see
[its results and retained boundaries](research/refactoring-agent-execution-sweep-2026-09-23.md).
The fourth sweep completed session restoration, terminal scrollback policy,
agent projections, filesystem tool stages, and shared shell recognition. The
discovery tooling now carries explicit split/move comparisons, evidence-backed
review records, and syntax-level exclusions; see
[its scope and results](research/refactoring-cross-domain-sweep-2026-09-23.md).
The fifth sweep completed configuration, command parsing, provider response
assembly, persistence transactions, sandbox capability construction, and preview
response lifetimes, with staged main integration and matching analysis; see
[its scope and results](research/refactoring-system-boundaries-sweep-2026-09-23.md).
The sixth sweep completed terminal route ownership, child-session observation,
workspace split targeting, Web response stages, row shaping, and mock response
scenarios. Restart checks now await each terminal's real initial frame; see
[its scope and results](research/refactoring-execution-contracts-sweep-2026-09-23.md).
The seventh sweep reviewed all 320 baseline non-board production files in 37
responsibility groups. It consolidated repeated policy/projection paths and
fixed tools-disabled summaries and TOML theme-save handling, with seven staged
main integrations; see [coverage and results](research/refactoring-changeability-sweep-2026-09-24.md).
The eighth sweep traced six cross-module change paths. It shared tool-occurrence
correlation across display and recovery, corrected recall result joins, and
consolidated model validation while preserving config-generation semantics; see
[its decisions and verification](research/refactoring-change-paths-2026-09-24.md).
Further work in this refactoring effort excludes board UI, board CLI,
horizon-board, and horizon-logd, which are being handled separately (2026-09-22).
The owner prioritizes the newer design over backward compatibility for this
personal project (2026-09-25). A review of previously preserved behavior found
removable compatibility remnants and proposals to unify provider configuration,
model-switch configuration, and tool execution identity. See the
[specification simplification review](research/refactoring-spec-simplification-2026-09-25.md)
for migration needs and remaining feature decisions. This is an investigation
result. Implementation of the approved cleanup, provider/model selection, and
execution identity changes is tracked in the
[unification record](research/refactoring-spec-unification-2026-09-25.md).
The inert DuckDB migration state and old command aliases have been removed.
Explicit model switches now resolve current config once and publish only after
application. Tool execution identity is now required throughout the lifecycle
(agent wire v24, event-log v3), with offline conversion and strict preflight.
Provider configuration uses named entries and a separate auxiliary-provider
selection; see [configuration and conversion](provider-configuration.md).
Integration does not activate old user data automatically.
Tool policy now produces one execution/approval plan. Automatic and approved starts
share persistence acknowledgement, and human approvals name an exact occurrence
through UI, CLI and daemon (agent wire v25). Stale and duplicate decisions cannot
authorize a retry; see [the execution contract](agent-tools-design.md#execution-planning-and-exact-approval-2026-09-25).
Background work now shares registration, exact-occurrence cancellation and
retirement accounting. Call and session-child lifetimes are explicit;
isolated worktrees are retained if workers have not stopped within the cleanup
wait. See [ownership and shutdown](agent-background-work.md).
Conversation events and ephemeral notifications now use distinct variants.
Tool outcomes are explicit throughout execution, replay, projection, and display;
modal owners release their targets, subscriptions and pending replies together.
The follow-up also corrects cancellation accounting, declined-retry closure,
failed memory checkpoints and stale projection reuse; see
[changes and validation](research/refactoring-event-lifetimes-2026-09-25.md)
and the [current history conversion procedure](agent-history-format.md).
Agent publication and tool continuation now wait for JSONL write acknowledgement.
A log failure stops execution; a search-index failure disables recall while log
writes continue. Restart verifies the complete event-identity prefix before
incremental catch-up; see [the persistence contract](agent-persistence-contract.md).


Ordering is being shaped with the owner (2026-07-18): a **refactoring
wave comes first**; the owner's near-term feature interest is worktree
and terminal territory. Shipped in the wave 2026-07-18 (merges up to
`0e91984`): terminal shell-exit-terminates-session + dead-channel
reachability (backlog-35 parity) + empty-workspace reseed; the
reused-call_id approval-wedge fix (UI and daemon halves); crates-wide
stale-doc retargeting with dead-API/dep removal; `theme.rs`/`turns.rs`
responsibility splits; a full public-interface audit (4 sweeps)
followed by owner-validated surface tightening across every crate and
src/ (including the `pub`→`pub(crate)` sweep); the `horizon-ctl` →
`horizon-cli` rename (owner naming decision); and end-to-end removal
of the dead `profile` control-plane vertical (owner decision: delete
over rebuild). Remaining in the wave, unordered:
the command-model payload
design (owner: on hold, to be shaped in a later consult); one
boundary decision still open (output-capability advertising, new
2026-07-18: XTVERSION/XTGETTCAP/DECRQSS queries are
currently dropped silently; answering them is a "what do we claim to
be" decision, see the conformance section of
`docs/research/gpui-terminal-presentation-2026-07-18.md`); and the
session-creation groundwork (deferred to the worktree feature work).
The other boundary decisions closed 2026-07-19 (merges up to
`5d62143`): the spike directories deleted (git history is the
archive), `Hello.capabilities` removed (protocol v6), and the
`created_terminal` seam dissolved by the empty-workspace correction —
zero tabs is a valid, persistable state, auto-reseed removed from
every termination path per the owner's original intent (superseding
`704657b`; `Reload Agent Runtime` deliberately keeps its reseed,
backlog 50). The roles-registry decision moved into the
agent-improvement consultation below. The mechanical remainder — the
`workspace.rs` and `agent/view.rs` splits, the dead-code/doc-rot
sweep — shipped later the same day (merges up to `f32a66a`); the
wave's remaining items are decision-gated only. Also shipped 2026-07-18, later same day
(merges up to `8336992`): issue 002's guard rework (safety-net
constants 100/5, paused receipt row, one-action Continue with CLI
parity); keybindings live reload; the config wave (surface narrowed
to provider model/base_url + terminal font_size + ui font_family +
keybindings + theme seed; agentd consolidated onto horizon-config;
TERM fixed xterm-256color with COLORTERM injection; line_height ratio
18/13; retired/typo warnings unified; example.toml default-locked by
test); and the `turns/` structural relocation into
`horizon_agent::transcript` (shape c — wording and composer
interaction stay UI-side). Feature items, unordered until the wave
lands:

- **Session relationship model — shipped 2026-07-19** (merges
  `e8300d7`, `ca36ea9`, `6167199`; design
  `docs/session-relationship-design.md`): daemon-side lineage tree,
  isolated worktree spawn under `.horizon/worktrees/` (spawn-time
  isolation since replaced by `worktree_enter`, board #65 /
  `docs/sandbox-perimeter-design.md`),
  clean-only worktree cleanup on terminate, the open-directory command
  (palette + CLI + session-manager row action), the session-manager
  derivation-tree view with explicit subtree-terminate, and
  authoritative workspace_root report-back on summaries. The original
  mid-run correction gap was closed by live `WorkspaceRootResolved`
  delivery; 2026-07-21 dogfood hardening now persists the authoritative
  root/isolation/parent context, validates and re-adopts isolated worktrees
  after a daemon restart, and fails closed instead of silently resuming
  without containment.
  Follow-up hardening same day: the worktree tests' GIT_DIR-leak
  hermeticity fix + canary (`771f5a2`, backlog 53), longer global bash
  budgets (300s default / 1800s maximum), verification guidance scoped to
  actual modifications, and an embedded `github-pr` skill for authenticated
  `gh`-based publication.
- **Session wire → remoc migration — LANDED 2026-07-21** (all four
  staged PRs: #22 skew groundwork, #23 the v10 cutover, #25 the v11
  frame path, and the phase-4 cleanup this entry ships with; design
  `docs/remoc-adoption-design.md`, measured spike in
  `docs/research/remoc-spike-2026-07-20.md`, spike code on PR #19, not
  for merge). The JSONL envelope/kind-dispatch/correlation wire is
  replaced by a remoc rtc hub trait with channel-carrying attachments;
  cutover at protocol v10, then range-negotiated tolerant evolution
  (additive-only, `#[serde(other)]`, committed schema artifact with a
  merge-base checker replacing the wire.rs pin tests). Frame delivery
  landed as Option A (owner-ratified 2026-07-20): a full-frame
  `rch::watch` signal at protocol v11, with the diff/baseline machinery
  deleted and row-change detection moved client-side. PR #18's legacy
  JSONL drain prober (quarantined in `horizon_agent::wire::legacy`) was
  the only cross-generation (v10 UI clears a v≤9 daemon) recovery path
  until the owner retired it on 2026-08-01: a still-running pre-remoc
  daemon is stopped by hand now, and the shell's recovery is the
  version-stable rtc `drain` alone.
  Recovery unit tests now use a connect-only connector so replacing an
  in-process fake daemon cannot launch a real daemon with inherited user
  data paths; production recovery and real-daemon e2e coverage keep their
  existing paths ([issue 018](issues/018-runtime-unit-tests-spawn-live-daemons.md)).
- **Inter-agent messaging.** Sessions addressing sessions — the
  coordination substrate for project → domain → task teams. Designed
  on the same derivation tree as the relationship model; a
  project-level consultation comes first (standing agreement).
- **First-party viewers** (image / markdown / git diff). Native Rust
  views on the session-less pane plumbing the theme settings view
  introduced (`PaneKind::View`, `docs/theme-settings-view-design.md`).
  Markdown implemented 2026-11-08 (opened with
  `horizon new markdown <path>`; since 2026-11-16 an extension,
  `plugins/markdown`, `docs/extension-boundary-design.md`): a generic viewer of any Markdown file —
  front matter as a heading plus chips, relative `.md` links followed in
  the pane with a back history, live reload on change, and the file
  persisted on the model's pane (`Pane::document`) so a restart restores
  it. Viewing the project wiki (`docs/project-wiki-design.md`, on its own
  branch) is meant to derive from it; wiki-only features are not built
  yet. Image implemented 2026-11-20 (`plugins/image`,
  `docs/image-viewer-design.md`): a `file://` link to an image clicked in
  a terminal opens it over the workspace, through the extensions' own
  `horizon:ui/opener`. Git diff is not started.
- **The agent as an extension, extensions serving each other —
  implemented 2026-11-28/29** (board #114,
  `docs/agent-as-extension-design.md`): the ACP client, the sessions'
  hosting and the view are the agent extension's (`plugins/agent`),
  extensions provide typed WIT interfaces to each other through the
  shell, and a session kind is any extension's that hosts sessions.
- **Board and wiki as ACP clients, sessions hosted on demand —
  implemented 2026-11-27** (board #117, `docs/agent-sessions-on-demand-design.md`):
  the agent knows nothing of the board or the wiki; the board's thread
  and the wiki extension start and prompt sessions as ACP clients (the
  wiki through the extensions' `agent` and `calls` interfaces), their
  tools come as MCP servers the shell names, and the outbox and the
  input queue are gone. Each session's log is its lock, and the shell
  runs an agent process per build: a rebuilt agent takes the new and
  the resumed sessions, and an older process is let go of once no pane
  shows one of its sessions. External extensions and MCP servers:
  #118.
- **Agents of other makers — implemented 2026-12-03** (board #120,
  `docs/agent-as-extension-design.md`, "Agents of other makers"):
  `config.toml`'s `[agents.<name>] command` names ACP agents besides
  Horizon's own (Claude's and Codex's ACP servers answer v2), and a new
  agent session asks which it is of when there are several, or takes
  `horizon new agent --agent <name>`. ACP v1 (Antigravity's `agy acp`)
  is not served: the owner deferred it.
- **The agent as a stdio ACP child of the shell — implemented
  2026-11-26** (board #114, `docs/agent-stdio-child-design.md`): the
  agent is a library that is an ACP agent, composed from what it is
  given; the shell starts it as a `horizon-agent-acp` child per window
  and starts it again when it ends; each session logs to a file of its
  own; board and wiki flow are crates composed in; agentd and `Reload
  Agent Runtime` are gone. The line is standard ACP v2 with no extension
  of Horizon's, and the shell reads it by ACP's own marks. The shell
  speaks v2 alone (board #116, 2026-11-26): an agent `[agent] command`
  names is served when it speaks v2; the agents tried then spoke v1. The
  entry below is the line before it.
- **ACP as the shell↔agentd line — implemented 2026-09-27, superseded
  by the entry above** (stages A–D
  on the integration branch, main merge pending; stage E, external
  agents, pending a config consultation) (`docs/acp-agentd-design.md`;
  decision on board #63). The
  shell is an ACP client; `horizon-agentd` speaks ACP v2 in place of the
  remoc agent hub (terminald/logd stay remoc), and external ACP agents
  (Claude Code via `claude-agent-acp`, v1) attach to the same client
  directly, with their session management left to the agent. Build on
  the official `agent-client-protocol` crate; Horizon-only traffic
  rides `_horizon/*` extensions and `_meta`.
- **Model-routing OpenAI-compatible API.** Router over synthetic.new,
  co-located as an independent crate — no horizon dependencies
  (extractable later), SSE streaming required (horizon-agent assumes
  it).
- **User-facing agent definition.** Composing an agent from tools and
  skills as a first-class flow.
- **Explicit user-feedback surface** (per-turn ratings etc.). A
  project-session consultation informed by the pre-LLM
  implicit-feedback literature decides this
  (`docs/agent-feedback-design.md` decision 5).
- **Agent approval trust model — design decided 2026-07-19**
  (`docs/agent-approval-design.md`; prior-art record in
  `docs/research/agent-approval-prior-art-2026-07-19.md`). Three
  tiers: contained actions auto-approve by construction (worktree
  isolation + an agentd-side per-command OS sandbox — thin
  Horizon-owned API over bwrap/seccompiler/landlock on Linux and
  sandbox-exec/SBPL on macOS — plus a hudsucker-based domain-allowlist
  proxy), boundary crossings triage through an inline two-stage model
  judge at the policy seam (restricted input, verdict audited on the
  gated call's own record, judge model = second model id on the
  current provider), irreversible actions always ask. Staged:
  relationship-model foundation → sandbox spike (self-composed, no
  ai-jail) → policy tiers → network layer → judge. Folds in the
  roles-registry boundary decision and backlog 47/48; grounded in the
  2026-07-19 event-log analysis (bash ≈ 76% of approvals). Spike
  landed 2026-07-19 (`e4c3ad4`, `crates/horizon-sandbox`) with the
  Landlock/bwrap thread finding recorded in the design doc. Policy
  tiers landed later the same day (`207392c`): per-call trust
  predicate, fs/bash tier-1 auto-approval inside isolated worktrees
  (bash only when the sandbox actually engages — never silent
  degradation), the historical sandbox-denial retry, audit
  markers on output JSON (follow-ups: backlog 55 double-row artifact,
  56 niceness gap). Owner tier-1 dogfooding is the current gate.
  Network layer (leg 4b) LANDED. **Judge (leg 5) LANDED IN ENFORCING MODE
  2026-07-23**: every Standard, Git, filesystem-retry, and domain-grant/retry
  candidate is held behind the asynchronous two-stage classifier.
  Auto-approve enters the existing approved path without a synthetic prompt;
  escalation, error, timeout, rate limiting, and unparseable output fail
  closed to the human flow. Durable `judge_verdict` audit records retain
  compatibility with historical `judge_shadow_verdict` data.
  **Agent #61 filesystem retry correction LANDED 2026-07-24:** authenticated
  denial paths now trigger, but do not pretend to bound, approval. Judge or
  human approval reruns exactly that bash call once with the host process's
  ordinary authority; the next call starts sandboxed. Judge prompts and audit
  outputs explicitly record `host_execution_once` plus decision source.
  Domain and Git approvals remain narrow and sandboxed. The existing
  `FilesystemDenialRetry` serialized name is reused for readable history;
  its former incremental narrow-grant execution path is deleted.
  **Judge moved onto a decision model 2026-10-21**
  (`docs/agent-decision-model-design.md`): one `noul` question on Clef
  through Ollama cloud's System One API replaces the two-stage chat
  cascade; the same connection drives the harness turn-continuation
  check that `docs/agent-tools-design.md`'s 2026-10-20 note left to the
  loop. Thresholds are initial values; `judge_verdict` and
  `continuation_verdict` records are the calibration material.
  **Sandbox runtime replaced 2026-11-25 (board #109,
  `docs/sandbox-runtime-design.md`): `bash` is contained by Fence behind
  a runtime seam, and a blocked call is rerun outside the sandbox after the
  judge and a person approve it; the nono backend, the seccomp supervisor,
  the proxy and the narrow-grant retries are gone.** The entry below is the
  backend it replaced.
  **Sandbox backend decided 2026-07-19: migrate `horizon-sandbox`
  from the self-built bwrap+seccompiler+landlock stack to depend on
  nono (`nono` 0.68, Apache-2.0) -- full adoption, both OSes
  (backlog 60, option C).** An integration spike
  (`experiments/nono-spike/`) de-risked it on this host: apply-to-self
  needs no `pre_exec` (nono slots into the backend's existing
  throwaway-thread spawn shape), fs/network/signal containment and the
  leg-4a UDS-bridge proxy all survive, TMPDIR replaces the private
  tmpfs. Accepted regression: no PID/mount namespace (host process
  list visible, same category as the accepted `/proc` environ read).
  Migration keeps `horizon-sandbox`'s public API
  (`SandboxPolicy`/`spawn`/`is_available`/denial detection) stable so
  `horizon-agent` is untouched. Linux backend LANDED 2026-07-19
  (merge `61b446e`: migration + the scratch-dir/worktree-auto-removal
  interaction fix found in review; gate cross-checked against a
  pre-nono baseline to attribute a recurring backlog-28 e2e flake to
  host load, not the migration). macOS backend LANDED 2026-07-19
  (merge `d002d6e`: Seatbelt via the `horizon-sandbox-helper` exec
  helper, policy->CapabilitySet mapping and TMPDIR parity hoisted
  OS-shared; verified to the same compile-only bar the old SBPL
  backend held — real-mac runtime verification is the open follow-up,
  backlog 61). The network-domain approval (leg 4b, now including the
  proxy relocation into horizon-agent) is re-dispatched
  on the nono foundation -- its policy layer is backend-agnostic (spike-
  confirmed), so only the spawn wiring rebases.
  **Containment-denial correction / redesign shaped and delivered
  2026-07-20/21**
  (`docs/containment-denial-narrow-grants-design.md`): dogfooding showed that
  ordinary HTTP clients never reach the UDS bridge and filesystem denials can
  disappear behind exit 0. Source audit plus real throwaway probes found a
  deeper Linux prerequisite: nono's former `Blocked`/Landlock path was TCP-only and
  `ReadableScope::Full` permits arbitrary pathname UDS. The owner direction is
  to replace unsandboxed denial retry with structured, session-scoped narrow
  grants and sandboxed retry for network and initially FS. The network leg uses the
  session's exact TCP proxy endpoint with nono `ProxyOnly`, ordinary HTTP proxy
  environment, and always-on Linux seccomp mediation (bare Landlock is only
  port-exact and leaves UDP/UDS holes). Owner narrowed the implementation
  boundary on 2026-07-21: copy the minimum nono-cli v0.68.0 supervised-runtime
  machinery into a provenance-pinned local `horizon-sandbox-runtime` crate
  instead of owning a new supervisor design. **The Linux filesystem-open leg
  landed 2026-07-21:** a dedicated single-threaded helper applies Landlock,
  records `openat`/`openat2` denials through seccomp-notify even when the child
  exits 0, authenticates a bounded report, and drives judge-gated human
  exact-file/nearest-existing-parent grants. The 2026-07-24 Agent #61
  correction above supersedes the filesystem retry semantics: the observed
  path is now a mediation trigger and an optional later-call optimization,
  while the approved call runs once with host authority. **The
  Linux network leg also landed 2026-07-21:** the helper now owns one combined
  filesystem/network listener, emulates the one trusted fixed-endpoint connect,
  and records/denies direct TCP, UDP, named/abstract UDS, same-port decoys, and
  `io_uring_setup`. Real curl reaches the proxy without command-specific flags;
  hostname approval remains session-local and retries sandboxed. macOS
  structured filesystem-denial evidence and runtime verification remain
  best-effort/pending real-Mac work. **Issue 57's Git-only slice is also
  delivered:** metadata-writing Git commands ask before execution, validate a
  linked worktree's gitdir/common-dir relationship, and receive those roots
  only for the approved sandboxed command; a real linked-worktree commit test
  proves the grant works and does not persist session-wide.
- **Agent file-tool batching — shipped 2026-07-22**
  (`docs/agent-tools-design.md`): `fs.patch` applies a prevalidated
  multi-hunk/multi-file change set in one approved call, while process-wide
  path locks serialize only overlapping filesystem mutations. OpenAI-compatible
  turns explicitly enable native parallel tool calls; independent calls may
  overlap, same-path writes serialize, and bash retains its per-session FIFO.
  **Superseded 2026-07-28** (owner decision): `fs.patch` is deleted — 5
  failures in 6 lifetime uses — and batching now lives in `fs_edit`, whose
  input is a list of edits and nothing else. Path locks and parallel tool
  calls are unchanged. Evidence:
  `docs/research/agent-editing-phase-analysis-2026-07-28.md`.
- **Agent web search** (backlog 18) **LANDED 2026-07-21.**
  Consultation 2026-07-19/20: **vendor = Exa** (owner decision;
  empirical probe + independent-benchmark evidence in
  `docs/research/agent-web-search-api-2026-07-19.md`, 2026-07-20
  addendum), shape = thin Horizon-owned `web_search`/`web_fetch` tools
  over swappable adapters, own plain-HTTP fetch/extraction (no JS
  rendering initially). Approval design decided 2026-07-20
  (`docs/agent-approval-design.md` "Web tools" section): both tools
  classified `BoundaryCrossing`; search remains policy-auto-approved and
  fetch exact-host-allowlisted (store shared with leg 4b); Exa via
  REST + env-only `EXA_API_KEY`. The two async tools, typed pre-contact
  grant/retry flow, bounded readability fetch, SSRF-safe resolver,
  cancellation, and trusted judge inputs are implemented with
  hermetic tests. macOS network runtime verification remains part of the
  already-recorded real-Mac follow-up.
- **Public-code / symbol search is not planned.** The Sourcegraph-backed
  `public_code_search` added on 2026-07-21 was traced to a comparative tool
  survey rather than an owner request and removed the same day. The survey is
  reference material only; any future public-code SaaS dependency or LSP
  lifecycle work requires a fresh product decision (closed backlog 19 —
  note this closed only the unrequested Sourcegraph tool; LSP itself has
  never been evaluated, so nothing was decided for or against it).
- **Agent history budget + tool-result-aware eviction** (backlog 64).
  Surfaced when a dispatched worker's first turn read ~99k tokens and
  evicted its own task instruction (fixed-60k history budget on a 256k
  model, plus `TokenWindowMemory`'s kind-blind recency cutoff).
  Decided 2026-07-20 (`docs/research/agent-context-memory-separation-
  2026-07-20.md`, Decision section): **axis A** derives the budget from
  the model's served window (`/models` `context_length`/`max_output_length`,
  conservative fallback); **axis B** replaces the recency cutoff with an
  opencode-prune-shaped policy that elides old tool-result content to a
  reference placeholder (keeping the call, pairing intact) before ever
  dropping conversation, so the task instruction survives. Replay cache
  dropped (no prior art; revisit with web tools). LANDED 2026-07-20
  (merge `4816d3c`): `model_catalog` (cached, timeout-bounded `/models`
  query), `derive_history_token_budget`, and `ToolResultPruningMemory`.
  **Reversed and removed by owner decision 2026-07-25.** A lossy history
  transformation is a tradeoff that should not have been introduced while the
  amount of context ordinary work produces was itself unresolved; the ordering
  was wrong, independent of the policy's own merits. First switched off
  (`87dc479`), then deleted: both modules, the budget constants and config
  fields, the `history_for_provider_request`/`windowed_history_for_request`
  seam, and the `rig-memory` dependency. Provider requests now carry
  `rig_history` verbatim with no provider-facing projection of any kind.
  Reinstating one is a single call site if a future decision calls for it.
  Two things follow, both open: the baseline context-consumption problem
  itself (see below), and an unbounded-history gap — nothing checks the
  model's real context window, `context_length_exceeded` is handled nowhere,
  and an overflowed session would fail every subsequent turn with no recovery
  path (latent: max observed single-request input since 2026-07-23 is 32,277
  tokens against a 262,144 window).
  **Compaction Tier 1 LANDED 2026-07-28** (`docs/agent-compaction-design.md`,
  now marked implemented; evidence base
  `docs/research/agent-compaction-prior-art-2026-07-28.md`), reinstating the
  seam this entry left behind — deliberately, and only after the removal's
  stated precondition (fix the baseline first) was discharged by the
  2026-07-26..27 consumption campaign. `providers/rig/clearing.rs` replaces
  the *content* of old tool results with a one-line reference placeholder
  naming the tool, its key argument, the elided size, and the two honest
  recovery routes (`recall_search`/`recall_read`, or re-run); the call and
  its `call_id` are untouched. The cleared set is decided **once per pass and
  frozen** — recorded as `Event::HistoryCleared` so every later request and
  every resume applies the identical set (stable prefix, cache paid once per
  pass); per-request recomputation is a rejected design. Fires only when the
  provider's own reported input reaches 60% of `context_length − 32,768` and
  a pass would recover ≥16k tokens; a 16k-token tail, the round still
  resolving, and every non-tool-result message are structurally out of
  scope. `/models` is queried once per process per `(base_url, model)` and
  **no fallback window is invented**: unknown limits mean clearing never
  fires (crush's `cw == 0` protection) plus one stderr note. The new event
  variant took `SESSION_PROTOCOL_VERSION` 14 → 15 for the same
  `Unknown`-index reason v14 did. **Not yet measured**: the design's
  measurement plan (rerun T-callid) is outstanding, and Tier 2 is gated on
  it.
- **Agent context-consumption baseline — open, being scoped 2026-07-25.**
  Measured from agent #67's persisted event log: a read-only audit over six
  files totaling 85KB used 47 provider requests, 46 tool calls (all strictly
  one call per request), 944,023 input tokens for 9,280 output tokens, and
  moved 281,321 characters of tool output — 3.3x the audited corpus. Same-file
  re-reads dominate (`catalog.rs` 14x, `config.rs` 8x, `read.rs` and `grep.rs`
  5x each with identical windows). Structural contributors identified so far,
  not yet attributed by weight: round-trip count multiplies everything (across
  the last ~1.5 days of log, 872 of 973 tool-bearing requests carried exactly
  one tool call, although `parallel_tool_calls: true` is sent and the `fs_read`
  description invites batching); an early large tool result is re-sent once per
  remaining turn (agent #67's opening repo-wide grep returned 49,678
  characters — the 50k cap — on turn 1); and a ~7,020-token fixed preamble
  (`AGENTS.md` at 16.8KB plus 17 advertised tool schemas, two of which are
  `mock.*` test fixtures). Note that the observed 62% cache-hit rate was
  measured while pruning was still active; no session has run since it was
  removed, so the current baseline is unmeasured.
  **Direction chosen 2026-07-25 (owner consultation):** the mock fixtures
  left the production catalog (`d1bac65`) and `fs_grep` now answers
  where-not-what (`d74a75e`, −28% tool output on the replayed brief), but
  two same-brief sessions still died at the model's context ceiling —
  exploration fragments accumulating in a monotonic history are the
  structural cause. The chosen remedy is **parallel exploration sessions**
  (`agent_explore`, `docs/agent-explore-design.md`): open-ended
  exploration runs in a disposable read-only peer session sharing the
  requester's workspace_root, and only its final report enters the
  requester's history. Semantic-navigation alternatives (LSP tools,
  ast-grep, repo maps, SWE-agent-style viewers) were surveyed and set
  aside for now — current evidence favors plain agent-driven retrieval,
  and the 2024-era ACI findings are too weak a basis (owner assessment).
  **`agent_explore` LANDED 2026-07-26** (merge `280730a`; implemented by a
  worker — the first Opus 5 worker trial, 333k tokens, gate green on the
  first hand-back — and reviewed before integration): `EXPLORE_ROLE`
  (read-only allowlist, turn cap 25, doubles as the restart-cleanup
  identity so the wire is unchanged), the `ExplorationHost` seam on
  `ToolSessionState`, event-tap subscription as the only wait mechanism,
  exploration sessions excluded from the client session list. The
  comparative measurement ran 2026-07-26: the fourth run of the brief was
  the first to complete (98 requests, peak 187,970 of 196,608) and located
  the true mid-turn `WaitingForUser` emitter (agentd's async-tool fold —
  backlog 47, fixed in `25544ad`). Delegation happened once, at the entry
  point, with an accurate report whose question omitted the requester's
  own measured evidence — so the requester re-explored by hand. Follow-up
  turns and fork seeding (the two structural answers, design addendum
  2026-07-26) landed with the next merge.
  **Reverted 2026-07-27 (owner decision):** both removed again — they were
  getting in the way of fixing turn-folding behavior and discussing its
  design, and a T-callid dogfooding campaign separately found the
  fork-seeded arm broke outright under `hf:MiniMaxAI/MiniMax-M3` (a
  provider 400 on the fork-cloned history shape) while both fresh-mode
  explorations that hit the iteration cap returned only a generic error
  with the work discarded. `agent_explore` is back to one-shot,
  fresh-seeded, spawn-and-wait; iteration-cap exhaustion now forces one
  tools-disabled wrap-up completion and returns the partial report as a
  success (`RoleDefinition::summarize_on_cap`, OpenCode/Hermes precedent).
  See `docs/agent-explore-design.md`'s dated addendum for the full record.
  **Renamed to `task` 2026-07-27 (owner decision)**, with the delegation
  routing rebuilt on the direct-API control probes in
  `docs/research/agent-delegation-and-batching-probes-2026-07-27.md`: the
  one intervention that closed adoption for both production models is an
  explicit ban on orienting with bash/read before delegating, at both the
  exploration entry (cell C5) and the implementation entry (C7b). Those two
  clauses ship verbatim as `prompt::DELEGATION_ROUTING_SECTION`, included
  only for sessions that actually advertise `task`; the input gained a
  required short `description` label; the internal role id stays
  `"explore"`. This also revised the 2026-07-07 "no workflow prescriptions"
  prompt decision to "no *unmeasured* workflow prescriptions" — see
  `prompt.rs`'s module doc.
  **Async `task` LANDED 2026-07-28** (`docs/agent-async-task-design.md`,
  now marked implemented): the launch is non-blocking and returns
  `{session_id, description, status: "started"}`; a finished child's report
  is *pushed* — drained before the requester's next provider round as one
  coalesced notification message, or, if the turn already ended, as the
  synthetic input of a turn the completion starts by itself
  (`Event::TurnEnded` stays the only turn boundary). The notification is a
  user-role plain-text message on the provider side (template-safe against
  M3's mapping-only tool-call arguments) but a distinct
  `MessageRole::TaskNotification` in the event log, so it never masquerades
  as a human turn — the one wire change, and the reason
  `SESSION_PROTOCOL_VERSION` went 13 → 14. Children are now session-scoped:
  they survive `cancel-turn` and die with the requesting session; at most 3
  run at once, and a fourth launch is refused with the running ones named.
  `task_output(session_id)` fetches a full report (ownership-checked,
  advertised only alongside `task`). The daemon-side plumbing is now the
  named `session::subscription` seam — "subscribe to another session's
  stop/blocking events" — so approval forwarding for future write-capable
  children is one more event kind on it rather than a new seam. The
  measured routing clause took its second amendment, again only in the
  report-return sentence. **Not yet measured**: the design's measurement
  plan (rerun T-callid, baseline 追補 4's `f89f0780`) is still outstanding.
- **Agent #61 dogfooding observability/prompt slice — shipped 2026-07-23.**
  Rig's OpenAI-compatible streaming final response now records exact usage as
  an additive, frame-neutral `ProviderRequestUsage` event (input, output,
  total, and cached input) beside `ProviderRequestFinished`, queryable through
  the generic JSONL/DuckDB records; the thin tool policy directs temporary
  files to `$TMPDIR`.
- **Agent #61 token-efficiency slice — implemented 2026-07-24.**
  Grounded in `docs/research/agent-tool-output-and-read-routing-2026-07-24.md`:
  read now defaults to 500 lines with explicit 2,000-line and 50k-character
  bounds, continuation/version metadata, and prompt routing through grep/glob;
  grep accepts a single file and bounded context. The provider request view
  removes exact duplicate read windows and batch-prunes worthwhile old tool
  output outside the protected recent region while canonical history and
  persisted records remain intact for recall. That history-pruning portion
  is retained but disabled by the 2026-07-25 owner decision above; the
  read/grep bounds and prompt routing remain active.
- **Agent #64 provider-silence recovery — implemented 2026-07-24.**
  Dogfooding exposed an eighth completion request with a sent marker but no
  first token, finish, error, or turn end after several minutes. Provider
  stream establishment and inter-chunk silence are now independently bounded
  at 120 seconds, cancellation covers both waits, and every sent request is
  closed by a finished marker before timeout errors return the session to
  `WaitingForUser`. Automatic retry is intentionally excluded because
  Horizon cannot establish whether the provider already accepted the request.
- **Agent #65/#66 provider-panic root fix — implemented 2026-07-25.**
  The host-panic capture added after #65 remains valid hardening, but #66
  disproved the original boundary inference: the attached UI session list was
  not agentd's runtime registry. Offline replay of #66's exact persisted
  history found the real panic in tool-result soft pruning:
  `then_some(old_cost - new_cost)` eagerly underflowed when a short result's
  placeholder was larger. Lazy evaluation plus a regression test fixes the
  cause. Panic capture is now shared with the Rig thread, and a provider event
  channel that closes from a live state always persists failed/terminated
  state, so future provider defects cannot leave a pane indefinitely
  `Running` (`docs/agent-runtime-split-design.md`, 2026-07-25 correction).
- **portable-pty fork-safety root fix — closed 2026-11-21** (backlog 28/31;
  board #99).
  Bounded-retry mitigation shipped. Bounded investigation 2026-07-19:
  hypothesis CONFIRMED at source level (heap-allocating
  `close_random_fds` between fork/exec); no upstream fix or release
  exists; the small `close_range(2)` patch is Linux-only so a vendor
  patch isn't "obviously correct". Superseded 2026-07-19: the owner chose to
  pursue an owner-led fork fix in a separate session (unified shape:
  replace fd-closing with async-signal-safe CLOEXEC-marking —
  `close_range(CLOSE_RANGE_CLOEXEC)` on Linux, bounded `fcntl` loop on
  macOS/BSD — which also fixes upstream #7742/#7893; Horizon consumes
  it via `[patch.crates-io]`). Item stays open tracking that work.
  2026-11-21: `horizon-terminald` dropped `portable-pty` for a PTY of
  its own in the same shape (backlog 31's update), the first step
  toward a terminal daemon that hands its sessions to its next build
  (board #99). The fork route is not taken, and the item is closed.
  **terminald split designed 2026-07-30
  (`docs/terminald-split-design.md`)**: terminals move to their own
  rarely-restarted daemon so agent-runtime reloads (67% of daemon
  restarts, measured) stop killing PTYs; the terminal wire slice moves
  to append-only discipline (tmux precedent), with binary_id-keyed
  clean refusal as the below-the-schema insurance. Phased: UI-side
  resume wiring + config-only reload first, then the daemon split.
  Both phases shipped (split at wire v17; config-only `[provider]`
  reload at v18, merged 2026-07-30 with the lockstep-no-gates
  versioning decision). **Follow-up decided 2026-07-31: runtime-boundary
  crate alignment** (`docs/runtime-crate-alignment-design.md`; consult
  record `docs/runtime-granularity-design.md`) — sessions become
  attachment records; `horizon-wire` carve-out (subsumes backlog 70),
  hubs move into their domain crates with per-runtime version pairs and
  split schema artifacts so agentd bumps stop auto-draining terminald,
  "sessiond" vocabulary leaves the tree, vestigial gate constants go.
  Three wire-neutral worker-sized phases; the WASM runtime story stays
  open.



- **Terminal presentation wave** — all five slices merged 2026-07-18
  (up to `bd7f52f`, protocol v5): geometric box/block/sextant/braille
  rendering (termy MIT geometry, attributed, device-pixel-snapped
  strokes), click-count word/line selection through the contract,
  primary-selection wiring (select→primary, middle-click paste;
  linux/freebsd), pixel-accumulator touchpad scrolling (measured: raw
  IPC ~1.5ms median, a 16ms coalescing window dominates bursts), and
  the Horizon-owned color vocabulary (owner decision b). **Owner visual
  dogfooding is the remaining gate** (glyph seams, selection feel,
  middle-click, trackpad). A keystroke-latency investigation (owner
  report: typing lag with Claude Code in a pane) is in flight, prime
  suspect the mode-2026 sync-update failsafe. Grounded in
  `docs/research/gpui-terminal-presentation-2026-07-18.md`.
  **Architecture ratified in the same consult:** the
  daemon-owns-the-emulator split point was re-examined against that
  survey's "nobody else does this split" finding and kept — the split
  follows from Horizon-unique premises (own emulation core as an asset,
  own GUI, crash survival); the consciously-accepted tax is that
  emulator-adjacent interactions (selection semantics, future search,
  scroll context) are designed tiers of the frame/command contract, not
  ad-hoc additions, and ecosystem code ports only at the pure-function
  level.

- **Kitty Associated Text — implemented 2026-07-23**
  (`docs/terminal-kitty-associated-text-design.md`, protocol v13). The shipped
  slice adds version-gated structured key/text commands, carries GPUI
  `key_char` into the daemon-owned encoder, represents keyless IME commits with
  Kitty key code zero under flags 8+16, and preserves raw UTF-8 plus legacy-key
  fallback for v11/v12 peers. It intentionally does not absorb the matrix's
  keypad, physical-layout, extended-modifier, or alacritty stack defects.

- **Terminal scrollback** (redesigned 2026-11-22,
  `docs/terminal-scrollback-design.md`). Scrolling back moves the viewport
  of the view's own terminal; the view keeps only the part of a row it is
  into, and a frame reads only the rows that came into view, by the
  engine's row ids. This replaced the windowed design of 2026-07-22, whose
  windows were sized and prefetched for a daemon round trip that ended when
  the view got a terminal of its own; a 400-column pane fetched one every
  wheel tick (7.8 ms of input handling at 48000 cells, 0.03 ms after).

- **Terminal row textures** (designed 2026-11-22,
  `docs/terminal-row-texture-design.md`). Every redraw that does not change
  a terminal still repaints its whole grid. That cost a core's 60–70 % while
  the session list's turning icon animated beside three terminals. The view
  keeps drawn rows as pixels in its own texture (the custom widget's resource
  path), keyed by row content in the shell. A frame is one image fill per
  row. Rows are a whole number of display pixels tall. Tests paint through
  Vello's GPU offscreen renderer, on a GPU or lavapipe (§6).

### Knowledge layer (v1 shipped 2026-08-05)

The dynamic tier between session logs and repository skills:
`docs/agent-knowledge-design.md` is the self-contained record
(decisions, evidence from both validation arms, deferred items —
embeddings, relational projection, automatic cadence). Operation is
manual distillation on owner request via the reworked `horizon-distill`
skill; the store is user-side and never enters the repository.
Amended 2026-11-07: durable-only entries, situation-first descriptions,
anchors in practice, and a manual verification pass (the doc's
Amendments section).

### Project wiki (pages written 2026-11-08; comments planned 2026-11-09)

A human-facing view of the project's current state: an overview plus one
page per concept, user-side Markdown, linking to docs and the board
rather than restating them. Concepts come from clustering the code
database's namespace graph plus an agent pass, spiked in
`duckdb-ext/cluster-spike/` (now deleted; its concept commands live in
`crates/horizon-wiki`). Comment threads on selected text, answered
by agent sessions and anchored with a subset of W3C Web Annotation, are
planned in four stages (core seams, `horizon-wiki`, agent integration,
the shell's wiki view). `docs/project-wiki-design.md` is the
self-contained record (decisions, spike results, the plan, open points).

### logd — log infrastructure daemon (designed 2026-08-06; stages A and B implemented)

The third daemon: sole appender of the event logs, owner of the DuckDB
projection, named-query servant, and the primary notification (poke)
source — peeled off agentd and the UI. `docs/logd-design.md` is the
self-contained record (decisions, the dissolved requirements, the
DuckDB re-justification with its exit clause, open v1-slicing items);
`docs/research/change-notification.md` and
`docs/research/duckdb-ecosystem.md` carry the surveys. Supersedes the
notification half of the deferred item below when built. Built so far
(`crates/horizon-logd`): stage A, board writes over `ingest`, and stage
B, the subscribe stream; moving the agent event log and the DuckDB
projection into it are later phases.

### Mixture-of-Agents as a selectable model (withdrawn 2026-10-20)

Several models combined behind one entry in model selection. v1 was
implemented 2026-09-20 and removed in full on 2026-10-20 by the owner's
decision; its design record was deleted with it and remains in git history.

### Preview pane for views under development (v1 2026-09-21, on Blitz 2026-11-13)

A view from an unmerged branch shown inside a pane of the running Horizon:
compiled into a `wasm32-wasip2` plugin that has the view's signals and
handlers, shown in the shell's own document, read again when the file
changes, opened with `horizon new preview`. The root package is a library plus
a thin binary so the plugin can link the views.
`docs/preview-pane-design.md` describes the design and what does not cross
to a plugin. The board's list is the one view carried this way
(`board-list`, `board-list-empty`, over a read-only in-memory store);
every other view still needs its outside-world access made replaceable and
its module built for wasm. Open ends: a paint widget, text fields, the
clipboard and the page's selection do not cross.

Tests are moved from example tests to one place per fact of the
specification: a Quint model replayed by quint-connect for state
transitions, property tests for pure functions with an invariant, and
shared harness for the scenario tests of views and processes, with
cargo-mutants checking that a replacement detects what the deleted
tests did. Tried first on `horizon-workspace`; not started. Open: the
property-test library (ephyra or proptest, chosen by writing one target
with both), whether cargo-mutants joins the gate. See
[the testing approach design](testing-approach-design.md).

### Deferred: session-attention surface and non-interrupting sends

Recorded on owner request 2026-08-05; to be designed together with the
Claude-Code-side notification mechanism, not standalone. Not scheduled.

Two UX gaps observed while running parallel dogfood sessions (2026-08-04):
a session waiting on approval or input in an unfocused tab is invisible
at the workspace level (a stuck session went unnoticed until the owner
spotted it by hand), and there is no way to hand a running session a
message without cancelling its in-flight turn — `horizon send` and the
composer both cancel, so guidance waits for the next stop. Both are
about how attention flows between the owner, the integrator session,
and Horizon sessions, which is why they belong in one design with the
external notification path.

## External gates

- **Restored native GPUI path on macOS** — Linux build and isolated terminal
  smoke are green; the owner's next macOS run verifies the restored
  gpui-component titlebar, native menu/activation, IME, and clipboard. The
  backend itself is Zed's maintained `gpui_macos`, which Horizon used before
  the now-retired custom winit layer (`docs/native-gpui-platform-design.md`).

## Shipped (index — details in the named docs and git history)

- **Atomic agent attachment (2026-09-27):** one session-owned handoff joins
  history and live updates. Explicit replay boundaries, revocable attachment
  ownership and bounded queues replace timing-based completion and empty-history
  failure fallbacks. Agent wire v28 requires a full app restart; stored history
  stays v4. See [attachment contract](agent-attachment-design.md).

- **Canonical agent conversation (2026-09-27):** live execution and restoration
  share response batches, provider metadata and exact tool-result identities.
  Explicit interaction boundaries keep notifications inside active memory context.
  Event-log v4 requires offline conversion; agent wire v27 requires a full app
  restart. See [format and migration](agent-history-format.md).

- **Interrupted-turn recovery (2026-09-18):** preserve the original turn ID
  when cancelling interrupted work or terminating orphaned exploration on
  restart; settle pending inputs without re-ending a finished turn. Real
  daemon coverage checks both event-log identity and DuckDB turn records.
  See [runtime recovery](agent-runtime-split-design.md).
- **Board closure (#50, 2026-09-18):** `ddc5a15` is integrated and active.
  Independent `is_closed` covers finished and withdrawn work; skills govern
  closure and status. Finished work folds into the list's finished band.
  Existing archived tasks were migrated with history and
  relationships preserved. See [closure policy](board-redesign-design.md).
- **Board redesign (2026-09-16):** implemented at `8e057dd`; approved live cutover at `eb6c99c` preserved 47 tasks, 185 messages, ordinary session IDs, layout, and the running terminal daemon. Full host gate (1,952 tests), native GUI, isolated flow, migration rehearsal and independent live recovery verification passed. See [design](board-redesign-design.md) and [implementation and validation](board-redesign-implementation-plan.md).
  `Open Board Organizer` now creates or resumes the project's organizer from
  a board cursor and opens its ordinary agent view, reusing an existing pane.
  Opening supplies no work input; conversation begins with the owner's message.
  (The organizer and the board's automatic deliveries were removed
  2026-11-26, #114.)
  Board review requests now retain the originating task so that findings
  delivered to the task session also route its subsequent final report back
  to the board (2026-09-17; see the design's review continuation routing).
  The list distinguishes errors, approval waits, running sessions, and input
  waits; the thread's header band shows the open task's session state.
  The shared session-status query retains a failed turn through idle/replay
  until execution resumes, without changing input acceptance or board data.
  The single list/detail pane this shipped was replaced 2026-09-27 by two
  panes — `ViewKind::BoardList` and `ViewKind::BoardThread` in `src/board/`,
  which became the `board-list` and `board-thread` plugins (`src/plugin.rs`,
  `src/board/plugin.rs`) on 2026-11-14.

- 2026-08-06 Board keeper agent: first board "package" (feature + agent
  definition + skill), external role/skill registration seams,
  `board_read`/`board_comment` tools (`docs/board-keeper-design.md`)

- 2026-07-22 Pane/scroll performance boundary: cached fixed-bounds Terminal
  and ThemeSettings leaves with an uncached composite Agent around its nested
  transcript cache, terminal scroll-window row sharing/shaping cache plus
  directional prefetch and continuous pixel viewport, and variable-height
  Agent transcript virtualization
  (`docs/terminal-scrollback-design.md`)
- 2026-07-22 Native GPUI platform restored on every OS; custom winit platform
  retired so event-loop, IME, renderer presentation, and frame scheduling stay
  under one maintained backend (`docs/native-gpui-platform-design.md`)
- 2026-07-17 Theme settings view: first session-less first-party pane,
  seed editing with live apply (`docs/theme-settings-view-design.md`)
- 2026-07-15..16 Theme seed + derivation in OKLCH, contrast-audit
  wave, config surface narrowed to the seed (`docs/theme-design.md`)
- 2026-07-12..13 Agent transcript revision: turn receipts, burst
  folding, row-centric approval, follow-scroll state machine, Changes
  overview (`docs/agent-output-ui-design.md` + amendment)
- 2026-07-12 winit windowing backend on every OS: native decorations,
  IME, hand-rolled macOS menu (retired 2026-07-22;
  `docs/winit-backend-design.md`)
- 2026-07-12 Session daemon steps 1–2B: `horizon-agentd` hosts
  terminal PTYs and retained frames, correlated discovery/adoption,
  workspace persistence with restore
  (`docs/session-daemon-design.md`,
  `docs/workspace-persistence-design.md`)
- 2026-07-12 DuckDB projection incremental catch-up: boot goes from
  minutes to seconds (`docs/agent-duckdb-state-design.md`)
- 2026-07-11 GPUI migration: Floem shell retired at tag
  `floem-shell-final`; floem-era reactive defenses retired with it
  (`docs/gpui-migration-design.md`)
- 2026-07-09 `horizon-terminal-core` extraction: byte-driven brain,
  logical colors, sister contract (`docs/session-daemon-design.md`
  decisions 8/9)
- 2026-07-07 Recursive layout: N-ary tiling tree, vertical splits,
  geometric `hjkl` navigation (`docs/recursive-layout-design.md`)
- 2026-07-07 Agent quality wave: recall tool
  (`docs/agent-recall-design.md`), skill distillation
  (`docs/agent-feedback-design.md` addendum), placement-first session
  creation, agent output UI stage 2
- 2026-07-06 Roles + configuration agent, skills v2, runtime config
  reload (`docs/agent-roles-and-skills-design.md`)
- 2026-07-06 Session manager modal; workspace mode + Commands-only
  palette (`docs/workspace-mode-design.md`)
- Earlier: CLI control plane (`docs/cli-control-plane-design.md`),
  agent runtime split (`docs/agent-runtime-split-design.md`), kitty
  input compliance (`horizon-terminal-core`'s printable matrix)

## Closed (owner triage 2026-07-18)

The 2026-07-18 open-item triage closed the stale remainder — the Todo
tool (implemented once and reverted as an unintended landing;
re-propose only on explicit owner intent), floem-era backlog entries,
and speculative capabilities — each with evidence and re-open
conditions recorded in `docs/tasks/backlog-resolved.md` and git
(`82e592a`, `5a8fb74`, `3c61588`).
