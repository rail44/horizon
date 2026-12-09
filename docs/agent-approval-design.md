# Agent Approval Trust Model

> The "Sandbox architecture" section and the denial-retry flows below are superseded 2026-11-25 by `docs/sandbox-runtime-design.md`; the three tiers and the judge stand.

Decided with the owner 2026-07-19. Replaces per-action approval with
auto-approval by construction, in three tiers: contained actions run
without asking, boundary-crossing actions are triaged by a lightweight
model judge, and irreversible actions always ask a human. Prior-art
grounding (with sources) is condensed in
`docs/research/agent-approval-prior-art-2026-07-19.md`; the codebase
seams cited here were verified in-session against the tree as of
`0ed363e`.

## Problem and evidence

Per-action approval collapses in practice — the outcome
`docs/agent-tools-design.md`'s "Deferred, With Reasons" predicted, now
confirmed on Horizon's own event log (analysis of the owner's real
~19-day log, 2026-07-19):

- 248 approvals total; **bash is ~76% of them** (187), fs_edit 49,
  fs_write 8. Recent sessions: median 8, p90 ~18, max 23 approvals per
  session.
- Median wait-to-click is ~2.7s — the pain is prompt *count*, not
  reaction time.
- The worst single case: 22 consecutive `fs_edit` approvals for one
  continuous refactor of one file.
- Refuted by the same data: the "edit fails → model falls back to
  whole-file writes" hypothesis (1 genuine edit failure in 51 calls,
  recovered by an edit retry; zero write fallbacks).

Design premise (owner): Horizon owns the agent implementation, the
process-spawning daemon, and the shell — so safety can come from
construction (isolation, containment, visibility) instead of prior
consent. The industry converged on the same shape in 2026 H1 (Claude
Code auto mode, Cursor Auto-review, Codex auto_review — see the
research doc).

## The three tiers

1. **Auto by construction.** In every session, `bash` runs without
   approval inside the OS sandbox below, and `fs_write`/`fs_edit` run
   without approval within `workspace_root` (their confinement is the
   tools' own path check in `tools/state.rs`). The sandbox's writable
   range is the workspace root minus its `.git` entry: a plain checkout's
   gitdir stays read-only, and a linked worktree's gitdir is already
   outside the root. Containment + visibility (the receipt transcript)
   replace consent. Whether the session runs in a worktree it owns
   does not enter the classification; see
   `docs/sandbox-perimeter-design.md`.
2. **Judge at the boundary.** Actions that cross the containment
   boundary — a writable **area** a session asks for
   (`SandboxAreaGrant`, which is also what a refused command's retry
   offers), `fs` reads outside the root, `fs` writes inside its `.git`,
   network egress beyond the allowlist, future MCP/external tools — go to
   a two-stage model classifier that either auto-approves or escalates to
   the human. The judge narrows what reaches the human; it never widens
   what the rules and sandbox would deny (the field-consensus asymmetry).
   Since 2026-11-15 a session asks for an area before running, rather than
   having its command's shell syntax guessed at; `GitOperation` was
   removed with that change (`docs/sandbox-area-grants-design.md`).
3. **Always human.** Irreversible/destructive operations and anything
   the judge flags. (The originally-planned denial-counting backstop —
   3 consecutive / 20 total escalations per turn — is dropped as of the
   2026-07-19 consultation; see the Judge design section for why the
   judge subsumes it and what replaces the concerns it bundled.)

On a host where `horizon_sandbox::is_available()` is false, `bash` is
`AlwaysAsk` and an approved call runs once with the host process's
authority (`approval_scope: host_execution_once`); this is the only path
to host execution.

## Sandbox architecture

Survey conclusion: no maintained unified-API crate exists (birdcage
archived 2026-07-06; gaol fossilized; hakoniwa Linux-only; Codex's
crates unpublished and coupled to `codex-protocol`; Anthropic's `srt`
has no daemon mode, so per-command wrapping pays proxy bring-up each
call — the wrong cost profile for Horizon's fresh-process-per-command
model). The industry pattern is per-OS composition behind a thin
product-owned API. Decisions:

- **Horizon owns a thin unified API** (shape informed by Codex's
  `SandboxManager`/`SandboxExecRequest`/`SandboxType` dispatch),
  applied per command at the `horizon-agentd` spawn site.
- **Linux** (updated 2026-07-19, backlog-60 option C, merge `61b446e`):
  nono's Landlock backend — `Sandbox::apply_auto` applied on a
  throwaway thread that then spawns the child from that same thread
  (thread-scoped, inherited by descendants, no `pre_exec`; the same
  thread shape the bwrap-era backend already used for its seccomp
  filter). Filesystem and network containment via Landlock (ABI
  negotiated by nono; V6 on the dev machine), plus signal scoping
  (`SignalMode::AllowSameSandbox` -> `LANDLOCK_SCOPE_SIGNAL`) — a
  containment win the old stack lacked. bwrap's private tmpfs `/tmp`
  is replaced by policy-layer TMPDIR provisioning
  (`SCRATCH_DIR_NAME` under the first writable root). Accepted
  regression: no mount/PID namespace (host process list visible; same
  category as the accepted `/proc` environ read — backlog 60).
  The original self-built design (bubblewrap + `seccompiler` +
  `landlock`-as-diagnostic) is retired; its spike finding — **Landlock
  and bwrap cannot share a thread** (a Landlock-restricted thread is
  permanently denied `mount(2)`) — stays on record as why that stack
  could not make Landlock a live backstop, and is moot now that the
  backend is Landlock-first with no mount step.
- **macOS** (updated 2026-07-19, `docs/roadmap.md`'s backlog-60 entry):
  nono's Seatbelt backend, applied via a tiny exec helper
  (`horizon-sandbox-helper`) rather than the originally-planned
  `sandbox-exec`+SBPL invocation — nono's macOS `Sandbox::apply_auto`
  self-applies Seatbelt to the whole calling process (no thread scoping
  the way Linux's Landlock has), so a separate process has to carry the
  policy across the boundary instead of a vendored `.sbpl` profile file.
  Superseded the original plan of vendoring Codex's three `.sbpl`
  template files (deleted along with `sandbox-exec` itself).
- **Windows**: out of scope (no native industry answer;
  container/WSL2 later, matching the winit external gate posture).
- **Network is its own layer** (universal industry pattern): the OS
  sandbox blocks all direct egress except loopback to a local proxy;
  the proxy enforces a domain allowlist (CONNECT/SNI inspection, no
  MITM by default). Base library: `hudsucker` (MIT/Apache-2.0 dual,
  maintained, purpose-built MITM/CONNECT toolkit); the allowlist
  policy layer is ours. A request to a domain outside the allowlist
  surfaces as a boundary crossing (tier 2/3), one-time-approvable.
  **Historical implementation record (superseded):** the following
  leg-by-leg account through “Correction discovered 2026-07-20” preserves
  how the UDS bridge design evolved; it does not describe the current code.
  The current mechanism starts at “Network correction delivered 2026-07-21.”
  **Spike landed 2026-07-19 (`crates/horizon-sandbox-proxy`), reachability
  proven, not the documented-fallback shape**: a sibling crate to
  `horizon-sandbox` (kept separate because it's inherently async/
  tokio+hyper-based — `hudsucker`'s `Proxy` — versus `horizon-sandbox`'s
  deliberately synchronous, dependency-light per-OS containment layer).
  `AllowlistProxy` wraps `hudsucker` bound to loopback TCP
  (`127.0.0.1:0`), refusing a CONNECT (or absolute-form plain-HTTP
  request) whose target host isn't on the allowlist by returning `403`
  with a distinctive `x-horizon-sandbox-proxy-denial` header *before*
  hudsucker's own CONNECT handling ever runs — `should_intercept_connect`/
  `should_intercept_tls` are hardcoded `false`, so an allowed CONNECT
  becomes a byte-for-byte tunnel (hudsucker rewinds its own
  protocol-sniffing peek before falling through to plain
  `TcpStream::connect` + `copy_bidirectional`), never a TLS-terminating
  one. Reachability is the real UNIX-socket bridge, not the doc's
  documented fallback: `NetworkPolicy` grew a third variant,
  `Proxied { bridge_socket: PathBuf }`, alongside `Enabled`/`Disabled`
  (`Disabled`'s behavior is untouched — the tier-1 bash path keeps
  passing it unchanged); both backends give `Proxied` the exact same
  network-syscall cut as `Disabled` (Linux: seccomp still denies
  AF_INET/AF_INET6/AF_PACKET at `socket(2)`; macOS: no
  `seatbelt_network_policy.sbpl` fragment), plus one additional
  bind/rule for `bridge_socket` alone (Linux: `--ro-bind <path> <path>`,
  reusing the existing bind helper; macOS: `(allow network-outbound
  (literal "<path>"))`, string-tested only, matching that backend's
  existing runtime-unverified posture). `horizon_sandbox_proxy::UdsBridge`
  is the other half: a `UnixListener` at `bridge_socket` that relays raw
  bytes into a fresh loopback TCP connection to the proxy — hudsucker
  itself can only ever be bound to a `TcpListener`, so this is a thin
  relay in front of it rather than a native UDS listener. Tests
  (`crates/horizon-sandbox-proxy/tests/containment.rs`) spawn a *real*
  bwrap-sandboxed process (via `horizon_sandbox::spawn`) whose only
  network path is a bind-mounted bridge socket, and prove: it reaches a
  real loopback origin when that origin's host is allowlisted; it is
  refused (`403`, never even dialed) when attempting a *different*,
  also-really-listening loopback origin through the very same bridge
  (the containment invariant — proves the second host is unreachable,
  not merely unrouted); an empty allowlist denies both; and a direct,
  unbridged `/dev/tcp` connect attempt stays exactly as blocked under
  `Proxied` as it is under `Disabled` today.
  **Leg 4a (wiring) landed 2026-07-19**: `horizon-agentd` now owns one
  `AllowlistProxy`+`UdsBridge` pair for the whole process
  (`crates/horizon-agentd/src/network.rs`), built on its own dedicated
  tokio runtime — constructing and driving it inline in `main`'s own
  `#[tokio::main]` body panics ("cannot start/drop a runtime from within a
  runtime"), so it's built on a plain `std::thread::spawn` (mirroring
  `horizon-agent`'s own per-call nested-runtime pattern in
  `tools::bash::exec::run_inner`) and torn down via `Runtime::
  shutdown_background` (not the default blocking `Drop`) on the graceful
  SIGTERM path. The bridge socket path is derived from `horizon-agentd`'s
  own `--socket`/`$HORIZON_AGENTD_SOCKET`-resolved path (sibling file,
  same directory), so it's already scoped per-daemon-instance without a new
  config key. `tools::execution::execute_tier1_bash` now threads
  `ToolSessionState::bridge_socket()` (`Option<PathBuf>`, injected the same
  way `config_path`/`is_isolated_worktree` already are) into
  `bash::spawn_sandboxed` → `exec::run_sandboxed`, which builds
  `NetworkPolicy::Proxied { bridge_socket }` when `Some`, falling back to
  the pre-4a `Disabled` when `None` (proxy failed to start). Allowlist is
  still empty (leg 4b), so a network-using command is refused exactly as
  before, just one layer further out — and since no standard tool
  (`curl`/`reqwest` included) speaks the CONNECT-over-UNIX-socket protocol
  `UdsBridge` expects (the same limitation the spike's own test fixture
  worked around with a hand-rolled probe, `crates/horizon-agent/src/bin/
  bridge_probe.rs`), a real `curl` inside a tier-1 sandboxed session today
  just fails at the OS/DNS layer (`curl: (6) Could not resolve host` for a
  hostname — no network namespace to resolve through; `curl: (7) ... Could
  not connect to server` for a literal IP), indistinguishable from the
  pre-4a `Disabled` experience. Containment re-proven end-to-end through
  the actual bash-tool call path (`crates/horizon-agent/tests/
  tier1_network_containment.rs` — an integration test, not a lib unit
  test: `env!("CARGO_BIN_EXE_bridge_probe")` is only baked in and
  guaranteed built for that compilation kind, not a crate's own unit
  tests), not just the raw sandbox layer: an empty allowlist still
  refuses a real listening decoy host, and direct egress (bypassing the
  bridge) still hits the unconditional seccomp cut.
  **Leg 4b (per-session domain approval) landed, resumed on the nono
  foundation**: two decisions bundled with it. *Proxy relocation* (owner
  decision) — ownership moved from `horizon-agentd` to `horizon-agent`
  (`crate::network::NetworkProxy` deleted; `horizon-agent`'s `tools::
  network::SessionNetworkProxy` is the new home), since the agent
  implementation already owns every other piece of per-session tool state
  (`tools::state::ToolSessionState`) and the daemon has no other reason to
  touch network policy directly. *Per-session unit* (owner-pinned "YOUR
  call" resolved as per-session, not per-process): each isolated,
  sandbox-eligible session gets its *own* `AllowlistProxy`+`UdsBridge`
  pair — nono's per-session bridge socket path (no bind-mount constraint,
  unlike the old bwrap backend) makes a dedicated instance per session free,
  and it's the cleanest possible attribution/no-leak mechanism: mutating
  one session's allowlist touches only that instance's own `Allowlist`,
  with no shared mutable state across sessions to accidentally leak
  through. Every session's proxy/bridge pair still runs on one *shared*,
  lazily-started, process-lifetime tokio runtime (`tools::network`'s own
  runtime, never the per-session `rig` runtime) rather than a thread per
  session. `horizon_sandbox_proxy::Allowlist` grew interior mutability
  (`RwLock<HashSet<String>>`) plus `allow`/`AllowlistProxy::allow` so a
  session's set can grow at runtime, and a new `DenialLog` (`Arc`-shared
  with the handler) records every refused host so `AllowlistProxy::
  drain_denied_hosts` can attribute a denial to the exact bash call that
  triggered it — proxy-side, independent of the sandboxed process's own
  exit code (backlog 59: `curl ... | head` exits `0` even though `curl`
  itself never reached the network). `bash::exec::run_sandboxed` drains
  this right after the child exits and, if non-empty, returns a new
  `BashCompletion::DomainDenied { domains, result }` instead of a plain
  `Finished` — `result` is a genuine, already-computed outcome (the call
  ran; it just couldn't reach some host), annotated with `denied_domains`
  and a forced `is_error: true` regardless of the wrapped shell's own exit
  code. `horizon-agentd`'s `fold_domain_denied` reissues a fresh
  `ToolCallRequested` + a differently-**kinded** `ApprovalRequested`
  (`contract::ApprovalKind::DomainDenialRetry { domains, prior_result }`,
  alongside the default `Standard` for ordinary approvals) — the kind lets
  `tools::approval::resolve_bash` route Approve/Deny correctly: a domain
  approve calls `SessionNetworkProxy::allow_domain` for this session only,
  then reruns the SAME call still sandboxed (`bash::spawn_sandboxed`); a deny
  simply forwards `prior_result` as-is (the real attempt already
  happened). Because the reissue mints a fresh `OccurrenceId`, the two
  attempts are two transcript rows, and each decision closes the abandoned
  one differently: a deny gives it `prior_result` itself, while an approve
  discards that and closes it with a non-error `superseded_by_retry`
  marker (`tools::approval::superseded_by_retry_result`) so it can't
  render started-but-never-finished forever (backlog 55, owner decision
  2026-07-28). That close forced the async-completion fold predicate to
  become occurrence-scoped — `should_fold_completion` reads
  `AgentFrame::has_live_occurrence_finished`, not the call_id-keyed
  `has_tool_call_finished`, which would otherwise mistake the abandoned
  attempt's close for the live retry's and discard the retry's real
  result. The duplicate-approve/deny guard (`try_execute`) deliberately
  keeps the call_id-keyed reading. Audit: `policy::annotate_domain_approval` marks
  `domain_approved`/`approved_domains` on the eventual retry's result,
  kept distinct from `auto_approved` since this is a human decision, not
  an auto-approval. Proxy-agnostic seam: the allowlist-mutation/denial-log
  API lives entirely on `horizon_sandbox_proxy::AllowlistProxy` (`allow`/
  `drain_denied_hosts`), so a future proxy swap (nono-proxy remains a
  candidate) only needs to keep that same shape; the one place that
  *isn't* decoupled is `bash::exec::run_sandboxed`'s direct dependency on
  `SessionNetworkProxy`'s concrete type. Containment re-proven for the new
  shape in `tier1_network_containment.rs`: a domain denial is detected and
  named in the tool result even though `bridge_probe` (the test fixture)
  always exits `0`; approving a domain for one session lets that session
  reach it while a second, separate session's own proxy still refuses the
  same host (no leak); approving one domain doesn't unlock a different
  one; direct egress stays dead under `Proxied`. Remaining for the judge
  leg: a `[network]`/persistent-allowlist config surface (explicitly out of
  scope for this leg — the per-session allowlist lives only for the
  session's lifetime) and the judge's own boundary-crossing classification.
  **Mechanism reconciliation (2026-07-19, post-nono migration):** the
  leg-4a/4b paragraphs above describe the containment mechanism as it
  stood when each leg landed (bwrap `--ro-bind`, a `seccomp` `socket(2)`
  cut, `horizon-agentd/src/network.rs`). The sandbox backend has since
  migrated to nono (backlog 60, option C) and the proxy has moved into
  `horizon-agent`, so the *current* mechanism reads: direct egress is cut
  by nono's `NetworkMode::Blocked` (Landlock, not a bespoke seccomp
  filter); `Proxied` grants the bridge socket via a plain filesystem Read
  capability (`crate::caps`), not a bwrap bind-mount; and there is no
  per-daemon `network.rs` — each isolated session owns its proxy/bridge in
  `horizon-agent`'s `tools::network`. The leg-by-leg text is kept as a
  dated record rather than rewritten; this note is the single source of
  truth for the mechanism as it actually runs today.
- **Correction discovered 2026-07-20:** the preceding current-mechanism
  summary is not a complete enforcement statement. Standard clients are not
  configured to use the UDS bridge; on Linux, nono's Landlock-backed
  `NetworkMode::Blocked` cuts TCP but does not cut UDP, and
  `ReadableScope::Full` permits arbitrary pathname-UDS connections. Both
  latter routes were reproduced through the real Horizon sandbox path. The
  owner-directed replacement is structured containment denials plus
  session-scoped narrow grants and sandboxed retry; exact findings, proposed
  TCP `ProxyOnly` + seccomp mediation, filesystem API limits, and pending
  owner decisions are in `docs/containment-denial-narrow-grants-design.md`.
  Until that work lands, leg 4b is a hand-rolled-probe mechanism, not working
  network approval for ordinary `cargo`/`curl`/`git` clients, and the phrase
  "direct egress is cut" above should be read as its historical TCP-tested
  claim rather than an all-protocol invariant.
- **Network correction delivered 2026-07-21:** the UDS bridge has been removed
  from the active egress path. Each session now exposes its allowlist proxy's
  exact IPv4 loopback TCP endpoint through `NetworkPolicy::Proxied`, which
  maps to nono `ProxyOnly`; tier-1 bash injects the standard HTTP/HTTPS and
  Cargo proxy environment. On Linux, the extracted helper installs one
  combined seccomp user-notification filter for `openat`/`openat2` and network
  syscalls. It emulates an allowed `connect` on a duplicated child socket
  against the trusted fixed endpoint, and records/denies same-port alternate
  addresses, direct TCP, UDP, named/abstract UDS, and `io_uring_setup` without
  relying on exit status. Proxy-side hostname refusal still produces
  `DomainDenialRetry`; approval mutates one session allowlist and retries the
  same call sandboxed. Kernel-side bypass records are diagnostic,
  non-grantable containment failures: they never become direct-IP grants.
  Real-process tests cover the exact endpoint, same-port decoy, UDP, UDS, a
  combined FS/network report, ordinary curl denial despite shell exit 0, and
  real session-scoped domain approval. macOS keeps nono's exact Seatbelt
  `ProxyOnly` profile and still requires standing real-Mac runtime verification.
- **Domain-store ownership reconciled 2026-07-21:** every agent session now
  owns an always-present `SessionDomainPolicy`, including sessions that do
  not start an OS-sandbox proxy. Its `Arc<Allowlist>` is shared with the
  optional per-session `SessionNetworkProxy` when tier-1 bash containment is
  available, and is also consulted by host-side `web_fetch`. Grants match one
  normalized host exactly: approving `example.com` does not approve
  `api.example.com`. Thus bash proxy denials and host fetch prompts mutate one
  session-scoped policy without making the proxy the policy owner.
- **Filesystem-denial UX** (corrected 2026-07-24 after Agent #61
  dogfooding): Linux `openat`/`openat2` crossings still come from the
  authenticated supervisor report, not exit status or stderr, and become
  `FilesystemDenialRetry` requests carrying the observed attempted path and
  suggested grant. Those observations cannot describe all paths, subprocess
  behavior, network access, or process operations a dynamic shell call may
  need. Approve therefore reruns only that same call with the host process's
  ordinary authority; later calls start sandboxed again. The observed grants
  may be revalidated and retained session-locally as an optimization for later
  sandboxed calls, but do not bound the approved execution. Deny forwards the
  prior result. The judge prompt and result/audit records explicitly name the
  `host_execution_once` scope and whether the source was the judge or a human.
  Domain and Git scopes remain narrow and sandboxed because Horizon can derive
  those complete capabilities. `FilesystemDenialRetry` keeps its serialized
  name so existing event-log records remain readable; the old narrow-retry
  execution path is not retained.
- **Git metadata preflight** (2026-07-21): an isolated worktree's writable
  content root does not include the linked worktree gitdir or shared common
  gitdir, so `git add`/`git commit` cannot wait for generic post-hoc denial
  discovery. Direct metadata-writing or unknown Git subcommands now produce a
  `GitOperation` approval before execution. Horizon derives and displays the
  roots from the session workspace, validates the `.git` pointer, backlink,
  `commondir`, and `common/worktrees/*` relationship, then revalidates before
  the queued spawn. Approve grants those roots only to that sandboxed command
  and its chained retry; deny runs nothing. Read-only Git remains tier 1, and
  complex spellings the classifier misses receive no proactive grant. Details
  and the accepted common-gitdir breadth are in
  `docs/containment-denial-narrow-grants-design.md`.
- **Git prefilter is per-segment** (owner decision 2026-08-03): the
  deterministic prefilter in front of the LLM judge no longer rejects every
  compound command outright. It splits on the sequential separators (`&&`,
  `||`, `;`, newline) and classifies each segment independently: read-only
  git, metadata-writing git with no dangerous construct, or anything else
  (non-git, or git carrying a dangerous construct). The safety invariant is
  that no non-git segment may ride the widened `.git` grant a GitOperation
  approval re-runs the whole command under — so a single `Other` segment routes
  to the human. A compound of plain git operations (read-only or
  metadata-writing) passes to the judge, which sees the full command text.
  Pipe (`|`), background (`&`), subshell parens, redirects, and command
  substitution still route to the human immediately (data crossing / code
  structuring, not sequential execution). A leading `cd <path>` on the first
  segment is allowed as a no-op (the grant stays pinned to the session's
  repository). The judge prompt notes that a sequence of plain git operations
  joined by `&&` or `;` is equally routine. The recognizer that decides whether
  a command is a GitOperation at all was already per-segment and is unchanged.
- **Grant-shape exclusion replaces prefilter blocking** (owner approval
  2026-08-17, board #38, based on evidence in
  `docs/research/shell-approval-evidence-2026-08-17.md`): the per-segment
  prefilter's `HumanDirect` blocking of redirects, pipes, non-git segments,
  dangerous options, dangerous subcommands, and URL schemes is retired —
  every GitOperation-classified command now passes to the judge in full, so
  approval routing no longer varies with command syntax. The deterministic
  defense against host-escalation vectors (writes to `.git/hooks/` and
  `.git/config`, which execute on the host outside the sandbox) moved to the
  sandbox grant shape: the GitOperation extended grant carries
  `excluded_subpaths` (`hooks`, `config`) that the Linux seccomp supervisor
  denies for writes even when the parent `.git` tree is ReadWrite. The
  exclusion is based on the resolved gitdir (worktree pointer → gitdir + common
  dir, already resolved by `metadata_writable_roots`), not a literal `.git`
  path name — the Cursor CVE (fix v3.0.0) showed literal matching is broken by
  renamed git dirs and bare repos. `FilesystemGrant` grew an
  `excluded_subpaths: Vec<PathBuf>` field (additive, `#[serde(default)]`) for
  this; the Linux seccomp supervisor's `match_initial_capability` checks
  excluded paths before sufficiency (reads are not denied — git reads
  config/hooks). macOS has no seccomp supervisor, so the field is advisory
  there (consistent with the existing Linux/macOS backend asymmetry). The
  prefilter function was first kept as a seam that returned `PassToJudge` for
  every input; it was removed on 2026-11-07 as dead code, so no deterministic
  step sits between a GitOperation approval and the judge any more. The judge prompt now explicitly names
  config/hook/filter-branch/filter-repo/credential, dangerous global options
  (-c/--config-env/--git-dir/--exec-path/--upload-pack/--receive-pack), URL
  schemes, pipes/redirects/command substitution, and non-git segments as
  escalate cases — previously these were blocked before the judge saw them.
  Evidence: Claude Code and OpenAI Codex both run the same two-layer design
  (LLM reads the full command, sandbox denies hooks/config writes) in
  production; deterministic shell parsing as a boundary is a CVE source
  (Gemini CLI, Cursor); LLM judges alone are also insufficient (prompt
  injection ~90% success). The proposal this implements was accepted by the
  owner; the design judgment (grant-shape exclusion as the mechanism, resolved
  gitdir as the basis, prefilter reduction rather than removal) was the
  integrator's, distinguished per the #38 thread's lesson on labeling accepted
  proposals vs. owner design decisions.
- **Judge asks about effect, not shape** (2026-10-22): the judge prompt's copied
  escalate cases for non-git segments, pipes, redirects, and command
  substitution are withdrawn. The judge is told what the grant permits (incl.
  the `hooks`/`config` exclusion, now in its input) and judges whether anything
  on the line writes the granted metadata outside the routine operations; what
  the grant cannot bound (`git config`, `-c`, direct URLs, ...) still escalates.
- **Spike** (owner decision): build the thin API + per-OS composition
  directly from the start — no ai-jail stopgap (writing the thin layer
  is the spike). Deliverable: prototype + tests
  (per the spike discipline; no flaky headless metrics as gates).

## Judge design

- **Inline call, not a session** (owner decision, grounded by the
  2026-07-19 session-surface investigation): Horizon has no
  hidden-session concept — every session enters `SessionList`, the
  session-manager, the UI-startup adoption sweeps (which would turn a
  live judge session into a permanent phantom detached session),
  `recall scope:"all"`, and every agent-inspect listing; filtering
  would take 5–7 scattered call sites across three crates. A judge
  session's audit value is also inferior: verdicts would need id/time
  correlation back to the calls they gated, whereas inline the verdict
  rides the gated call's own record.
- **Seam**: every candidate that would otherwise emit
  `ApprovalRequested`. Policy-generated Standard/Git candidates and
  `horizon-agent-host`-generated domain retry candidates enter the same
  gate only after their typed `ApprovalKind` is fully derived.
  Auto-approve follows the existing approved execute/retry path without
  persisting a fake prompt; escalate preserves today's human flow.
  Completion arrives through the generalized async `ToolCompletion`
  channel selected alongside provider, inbound (including `Cancel`), and
  replay traffic.
  For bash `Standard` and filesystem-denial candidates, trusted mediation
  explicitly tells the judge that approval grants one host execution outside
  Horizon's filesystem, network, and process sandbox. Displayed denial paths
  are triggers, not bounds. Other candidates remain bounded by their typed
  grant.
- **Input restriction (the injection defense)**: the judge sees only
  prior user messages plus the raw tool-call arguments — no tool
  results, no assistant prose. Both are already available pre-fold at
  the seam via `LiveState::frame()`; one additive plumbing change.
  This is structural blindness (the Claude Code auto-mode mechanism),
  not injection detection.
- **Two-stage cascade**: stage 1 a single-token yes/no with
  err-toward-block instruction and tiny `max_tokens`; stage 2
  chain-of-thought re-evaluation only on flagged calls.
- **rig fit** (verified against pinned rig-core 0.39.0): the
  non-streaming `CompletionRequestBuilder::send()` path plus per-call
  `.model()` override on the existing OpenAI-completions client covers
  the whole need — squarely within the recorded "thin adapter, agent
  loop bypassed" stance (`docs/trust-boundaries.md`).
- **Judge model**: the config file's top-level `small_model` pair
  (`{ provider, model }`), shared with title generation (board #64). Its
  provider's vendor must speak OpenAI's wire. There is no
  built-in judge model: without a valid `small_model` no judge is built and
  every candidate goes to the human. On synthetic.new, the judge-prompt
  research's provider-probe appendix found `syn:small:text` (a
  provider-maintained small-model alias, backed by GLM-4.7-Flash at the
  time) the cleanest cheap single-token responder. The caution from
  `docs/agent-feedback-design.md`'s non-goals applies to whatever model the
  pair names: prefer a different model family from the acting agent, and
  calibrate against a human-labeled set before trusting the FNR.
- **Audit**: every verdict and fail-closed skip is a standalone durable
  JSONL/DuckDB record using the already fold-neutral
  `ProviderRequestFinished` carrier and event kind `judge_verdict`.
  Existing `judge_shadow_verdict` records remain readable; the payload's
  `mode: "enforcing"` distinguishes new records. Additive
  `fallback_reason` values (`client_error`, `unparseable`, `timeout`, or
  `rate_limited`) distinguish fail-closed human escalation from an explicit
  model verdict. No synthetic approval event is persisted for auto-approved
  calls.
- **Prerequisite**: a per-*call* trust predicate. Today's
  `ToolPermission` is per-tool-id ("bash always asks"); the tier model
  needs "this bash call is contained / this one crosses the boundary".
  This predicate is shared infrastructure with the sandbox layer
  (which defines what "contained" means).
- **Classification is a structural predicate, not a tool allowlist**
  (2026-07-19 consultation): `classify_input` returns Contained only when
  the call runs *inside* the containment perimeter (sandboxed `bash` that
  writes no Git metadata, an `fs_write`/`fs_edit` inside the workspace
  root and outside its `.git`), independent of session isolation
  (`docs/sandbox-perimeter-design.md`). Every tool that
  runs in the host agent/daemon process outside that perimeter — MCP
  tools and any future non-sandboxed tool — is a boundary crossing *by
  construction* and is the judge's canonical case, not an afterthought;
  bash-out-of-sandbox / outside-worktree writes / network are the
  specific instances. Network additionally carries leg-4b's specialized
  domain-approval affordance; MCP/opaque tools have no such affordance
  and get the plain judge verdict (auto-approve or escalate). Open
  question for an opaque MCP tool judged from name+args alone: whether to
  also feed the judge the tool's own declared description/schema
  (registration metadata, not agent prose) — deferred to the judge-prompt
  research (`docs/research/agent-approval-judge-prompt-2026-07-19.md`).
- **Judge-unreachable is fail-safe** (2026-07-19): a judge call that
  times out (60-second whole-cascade deadline), errors, is rate-limited,
  or returns an unparseable response escalates to the human (never
  auto-approves). Sixty seconds accommodates the observed roughly
  49.4-second slow stage-2 response while still putting a deterministic
  upper bound on hidden waiting; the
  unreachable rate is recorded in the audit so a judge that is silently
  failing-open-to-human is visible rather than invisibly degrading the
  approval-reduction the judge exists to provide.
- **Why the denial-counting backstop is dropped** (2026-07-19): the
  3-consecutive / 20-total backstop was a blunt proxy for the per-call
  judgment the judge now performs directly, so its job over boundary
  crossings is subsumed — and it counted *denials*, so it never guarded
  the judge's real failure mode (false-negatives that auto-approve) in
  the first place. The two concerns it bundled move to the right tools:
  cost/DoS (an LLM call per crossing) → a rate limit on judge calls
  (nono's 10 req/s, burst 5, deny-on-exceed is the reference); silent
  drift → calibration + observability (log every verdict, measure
  FNR/FPR against a human-labeled set), not a runtime counter.

**2026-10-21: the judge runs on a decision model.** It now asks one
`noul` question (`ask_human`) of the `decision_model` pair through the
System One API and auto-approves at or below a probability threshold;
there is no second stage. See `docs/agent-decision-model-design.md`. The
"Two-stage cascade", "rig fit", and "Judge model" bullets above, and the
stage-2 sub-bullets under Staging item 5, describe the previous
implementation. That two-stage cascade remains the fallback backend when no
decision model is available, so the bullets above still describe a live
path.

## Web tools: the first real boundary crossers (landed 2026-07-21)

Owner-decided design for the `web_search`/`web_fetch` tools (backlog
18; vendor decision and evidence in
`docs/research/agent-web-search-api-2026-07-19.md`, 2026-07-20
addendum). These are the first production tools classified
**BoundaryCrossing** — they end the judge's dormancy: they send data
outward (query text / URLs are exfiltration channels), pull untrusted
content inward, and mutate nothing.

- **`web_search` (Exa REST adapter): policy-auto-approved.** Per-call human
  approval for search exists in no surveyed product (crush and
  opencode run search unapproved — crush gates only its outer
  `agentic_fetch` delegation; Claude Code auto-approves `WebSearch`
  and gates only fetch; Codex/Gemini run provider-side search with no
  per-call prompt): the exfiltration channel is "query string to one
  fixed vendor," the narrow end of the risk. Because enforcing mode judges
  approval candidates rather than maintaining a side-channel classifier,
  this policy-auto path does not invoke the judge. The API key
  is in the operating system's keystore (`horizon-agent configure`), per the
  config rule that secrets never come from the file; without it the tool reports
  unconfigured rather than failing cryptically.
- **`web_fetch` (own implementation): exact-host session allowlist,
  sharing leg 4b's store.** First fetch of a host asks a human before
  contact; approval adds that host (not its subdomains) to the same
  per-session allowlist the
  sandbox network proxy consults, so the owner sees one model —
  "which domains may this session talk to" — regardless of whether
  bash-curl or `web_fetch` initiated contact. Arbitrary URLs are the
  wide end of the exfiltration risk, and this mirrors the one
  surveyed product that gates anything here (Claude Code's per-domain
  fetch prompt). These human decisions are the judge's calibration
  pairs.
- **Enforcing mode (landed 2026-07-23)** judges every human candidate,
  including new-domain fetch decisions. `web_search` remains intentionally
  auto-approved by its fixed-endpoint policy and therefore creates no
  approval candidate.
- **Approval and retry shape.** `BoundaryCrossing` has independent
  `Auto`/`Human` disposition; only Human creates a judge candidate.
  Pre-contact fetch approval is the additive
  `ApprovalKind::DomainGrant`, distinct from bash's post-attempt
  `DomainDenialRetry`. An unseen redirect host produces a structured async
  `DomainGrantRequired`; agentd reissues the original call, approval adds
  only that host, and execution restarts from the original URL. Bash and web
  tasks share the generalized per-session `ToolCompletion` channel.
- **Implementation shape** (landed 2026-07-21):
  thin Horizon-owned tool schemas over swappable vendor adapters.
  Search: Exa REST (`numResults`/`maxCharacters`-style caller-side
  token budget). Fetch: reqwest + `dom_smoothie` (maintained Rust
  port of Mozilla readability with built-in markdown output), plus a
  mandatory **SSRF guard** (custom connection-path resolver rejects mixed
  public/private answers, private/link-local/localhost, cloud metadata, and
  IPv6 transition targets; redirects are manual and rechecked before each
  contact), standard-port-only requests, size/time caps, and content-type
  branching (HTML → readability; text/JSON → capped pass-through;
  binary → reject).
- **Deferred, recorded**: a crush-`agentic_fetch`-style throwaway
  delegated subagent (one outer approval, inner chain, context
  hygiene) — attractive but heavier infrastructure, and it would
  starve the judge of exactly the per-call calibration signal this
  first customer finally provides; revisit after calibration.
  Also v2 candidates: Claude-Code-style small-model digestion of
  fetched pages before they enter the main context, and
  `yusukebe/ax`-style structure discovery / token-budget flags.

## The agent-kinds note

The judge is the "second, differently-shaped role" that
`roles.rs`'s module doc explicitly waits for before generalizing the
role mechanism. The generalization axes it exposes — call-scoped model
selection, a sessionless subset of `RoleDefinition` (prompt + no
tools), call-scoped trust predicates, and a resolved-by audit marker —
are recorded here deliberately *without* building the abstraction
ahead of a third kind. The roles-registry boundary decision from the
refactoring wave folds into this item.

## Staging

1. **Foundation**: session relationship model implementation (worktree
   isolation at spawn) — the already-designed roadmap item; tier 1's
   fs half depends on it. *Core landed 2026-07-19 (merges `e8300d7`,
   `ca36ea9`): lineage + isolated worktree spawn + open-directory;
   the session-manager lineage view is the in-flight remainder.*
2. **Sandbox spike**: thin unified API + Linux (bwrap/seccompiler/
   landlock) + macOS (sandbox-exec/SBPL) per-command composition in
   agentd, with denial detection. Prototype + tests. *Landed
   2026-07-19 (`e4c3ad4`, `crates/horizon-sandbox`): Linux containment
   proven by real-process tests; macOS runtime-gated on the owner's
   next build; Landlock-as-diagnostic per the spike finding above.*
3. **Policy tiers**: per-call trust predicate; fs auto-approval inside
   isolated worktrees; sandboxed-bash auto-approval; denial-retry UX.
4. **Network layer**: hudsucker-based allowlist proxy + OS-layer
   egress lockdown; new-domain one-time approval. *Spike landed
   2026-07-19 (`crates/horizon-sandbox-proxy`): the proxy, the
   UNIX-socket bridge, and `NetworkPolicy::Proxied` all real (not the
   documented fallback) — see the "Network is its own layer" bullet
   above for the shape and what's left for agentd-wiring/config/judge.*
   *Leg 4a (agentd wiring) landed 2026-07-19: one long-lived proxy per
   `horizon-agentd` process, tier-1 sandboxed `bash` picks `Proxied`
   over `Disabled` when the bridge is up — see the "Network is its own
   layer" bullet's "Leg 4a" note for the shape, the nested-runtime
   pitfall it worked around, and the honest (still-refused, empty
   allowlist) behavior this leaves for a network-using command.*
   *Leg 4b (per-session domain approval) landed: ownership moved to
   `horizon-agent` (one `SessionNetworkProxy` per isolated,
   sandbox-eligible session, no longer one per `horizon-agentd`
   process), a session's allowlist can now grow at runtime
   (`Allowlist::allow`), a denial is attributed to its domain
   independent of the sandboxed process's own exit code
   (`AllowlistProxy::drain_denied_hosts`, backlog 59), and a new
   `ApprovalKind::DomainDenialRetry` offers "allow domain X for this
   session and retry" — approving mutates only that session's own
   allowlist and reruns the same call sandboxed; denying forwards the
   already-computed result. See the "Network is its own layer" bullet's
   "Leg 4b" note for the full shape. A persistent, config-file allowlist
   remains out of scope (this leg's allowlist lives only for the
   session's lifetime).*
   *Filesystem containment-denial correction landed 2026-07-21, then its
   approval semantics were corrected 2026-07-24 after Agent #61 dogfooding:
   the reduced nono-derived Linux helper records `openat`/`openat2` denials
   regardless of command exit status. Those trusted records trigger judge or
   human review, but are not treated as a complete capability prediction.
   Approve runs that call once with host authority; the next call is
   sandboxed again.*
   *Network containment correction landed 2026-07-21: active egress now uses
   the session's exact TCP allowlist-proxy endpoint, ordinary HTTP clients get
   standard proxy environment, and Linux runs combined filesystem/network
   seccomp supervision that closes the port-only, UDP, named-UDS, and
   child-pointer-race gaps. `DomainDenialRetry` remains the narrow hostname
   grant and always retries sandboxed; direct-route denials are structured but
   deliberately non-grantable. Persistent allowlists and real-Mac runtime
   verification remain out of scope.*
5. **Judge**: the inline classifier at the policy seam, judge-model
   config key, audit field. Folds in backlog 47 (turn_id-null tracker
   flaw — fix so approval analytics can measure the judge's effect)
   and backlog 48 (identical-edit resubmission feedback).
   **Enforcing mode landed 2026-07-23** (`crates/horizon-agent/src/judge/`,
   `crates/horizon-agentd/src/session.rs`): all typed approval candidates
   are held behind the asynchronous judge. `AutoApprove` enters the existing
   approved execute/retry path; explicit escalation, model error, timeout,
   rate limiting, and unparseable output expose the unchanged human prompt.
   Stale completions are dropped after cancellation/resolution. Audit records
   remain standalone and fold-neutral, renamed from the historical
   `judge_shadow_verdict` to `judge_verdict` with an enforcing-mode marker.
   - **Production approval traffic includes web tools.** `web_fetch` exact-host
     misses enter the gate. `web_search` auto-runs against one fixed vendor
     and creates no candidate. `mock_boundary_crossing` remains a
     transport-free fixture; non-isolated fs/bash calls are `AlwaysAsk` but
     now enter the same enforcing gate.
   - **Judge model config**: the `small_model` pair. The session captures
     that pair's model id plus its entry's base URL and key-variable name
     (`auxiliary::AuxiliaryConfig`), shared with title generation and
     independent of the conversation provider. An absent or invalid pair, or
     an unset key variable, leaves `JudgeHandle::new` returning `None`, so
     the human approval path stays active. Reload affects new sessions;
     existing judges retain their captured connection. See
     [provider configuration](provider-configuration.md).
   - **Stage 2 also stays Plan B.** The judge-prompt research doc's own
     "native structured output vs. loose JSON mode" fork wasn't resolved
     in this provider's favor either way (the appendix's probe never
     exercised stage 2), so this implementation doesn't wire
     `output_schema`/`response_format` at all -- stage 2 asks for a
     `VERDICT: ...` line or a JSON object in plain text and parses
     defensively (JSON first, then a `VERDICT:` regex, else escalate),
     the same portable posture stage 1 already commits to.
   - **Stage 2 sends `reasoning_effort: "none"` too** (2026-07-28 defect
     fix). It originally left provider-side reasoning on, reading the
     research doc's "stage 2 may want reasoning back on" as the
     chain-of-thought step. Measured against the chosen judge model that
     was wrong in the worst direction: an event-log investigation of one
     live session found stage 2 escalating 8/8 with
     `fallback_reason: "unparseable"` -- the model spent the whole
     300-token budget inside a think block and never emitted the
     `VERDICT:` line, so every stage-2 call became a human prompt. The
     chain of thought stage 2 depends on is the one its system prompt
     asks for in the *visible* reply ("2-4 sentences, then
     `VERDICT: ...`"), which arrives with reasoning off. Belt and
     braces alongside it: `STAGE2_MAX_TOKENS` is 2,000 (stage 2 runs
     only on the flagged minority, so a budget that survives an
     unasked-for think block is cheap), and the stage-2 parser skips
     everything through a reply's last think-block closing tag --
     including an orphan one -- before scanning for the verdict. A
     verdict that appears *only* inside the think block is deliberately
     not honoured; unparseable still escalates.
   - **A stage-1 reply with no answer goes to stage 2** (2026-10-20
     defect fix). The owner's log showed the judge auto-approving
     nothing once `small_model` named a model that reasons before it
     answers and does not honour `reasoning_effort: "none"`: every
     stage-1 call came back with no visible text inside the four-token
     budget (`fallback_reason: "unparseable"`, 14 of 14 on
     `glm-5.3-flash`, against 419 stage-1 auto-approvals on the
     previous small model), and each one escalated straight to the
     human. Such a reply is not a verdict either way, so the cascade now
     treats it as a call the quick pass could not clear and runs stage
     2, whose budget survives a think block; stage 1 also skips a think
     block in front of its `Y`/`N`. Stage 2's own unparseable reply still
     escalates, so nothing auto-approves that did not before. Whether
     stage 2 parses on that model is not yet confirmed against the live
     endpoint; the stage-2 reply shape is the thing to check first if the
     escalation count does not drop.
   - **Rate limit**: a simple in-process token bucket (10 req/s, burst 5
     -- nono's reference figures), checked synchronously before ever
     spawning the async call; an exceeded budget skips that call's
     judging and logs the skip, never blocking the approval.

Legs 2–4 deliver most of the measured pain relief (bash ≈ 76% of
approvals) before the judge exists at all; the judge closes the
remaining boundary-crossing tail.

## Friction fixes from the 2026-10-19..11-03 log (2026-11-03)

A review of the event log after the sandbox became the perimeter for every
session (`cef5fc2e`) found 80 approval requests, all approved, mostly
repeats of the same few causes. The owner approved fixing all of the code
side. What changed, and why:

- **fs reads follow the session's filesystem grants.** `fs_read`/`fs_grep`/
  `fs_glob` asked before reading under a `[[grants.project]]` tree the
  sandbox already let `bash` write (16 asks in one session reading
  `~/.cargo/registry`), and before reading the `bash` spill file the tool
  result itself points at. The read tools' readable roots now include the
  effective grants and `horizon-bash-*.log` directly under the temp dir.
- **Domains approved for a session survive environment activation.**
  `worktree_enter` rebuilt the tool state with a fresh domain store seeded
  from config only, so `index.crates.io` and friends were asked again after
  every activation. The replacement now copies the previous store's
  domains (`ToolSessionState::retain_domains_from`). They are still
  in-memory only: an agentd restart drops them.
- **A loopback denial explains what approving it does.** The observed case
  — tests binding their own mock server — was approved as a domain retry
  and still failed at the refused bind. A denial naming a loopback host now
  carries `loopback_guidance`: approval opens every local service on that
  address through the proxy, a fixed endpoint can be granted narrowly as
  `127.0.0.1:<port>`, and neither makes a bind possible. Loopback stays a
  retry candidate: excluding it was tried and rejected, since it removes the
  only per-session way to reach a local server and the containment tests
  use loopback origins as stand-in domains. Denied hosts are also
  deduplicated before they reach the approval kind and the judge.
- **A refused network route carries `network_guidance`.** SSH (including
  an https remote a user's `url.<base>.insteadOf` rewrites to SSH) fails
  inside the sandbox as a name-resolution error, which agents read as "the
  network is closed". The guidance states that only proxy-using HTTP(S)
  clients reach the network.
- **Listing forms of dual-use Git subcommands are read-only.** `branch`
  and `tag` in list mode, `worktree list`, `stash list|show`, `remote` /
  `remote -v` / `remote get-url`, and `config` reads no longer route to a
  Git metadata approval; any argument outside the known listing forms
  still does.

## Rejected alternatives (recorded)

- **birdcage / gaol / hakoniwa / srt / vendoring Codex's crates** as
  the sandbox layer — see the research doc for the per-candidate
  reasons (dead, fossilized, Linux-only, wrong cost profile, coupled).
- **ai-jail as spike scaffolding** — viable as an external GPL-3.0
  binary, but the owner chose building the thin layer directly since
  that *is* the spike's deliverable.
- **Judge as (lightweight or persistent) session** — session-surface
  pollution and audit-correlation costs, as above.
- **LLM judge as the sole/primary barrier** — against field consensus;
  the judge is a triage layer inside the sandbox+rules perimeter,
  never a security boundary (Cursor's own framing; Anthropic's
  published 17% FNR).
