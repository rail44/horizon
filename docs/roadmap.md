# Horizon Roadmap

An index of open work, and of the design documents under `docs/`. Update
it when a decision changes it. What shipped is in the code and in git
history; the owner's decisions are on the board.

## Where things are

The shell is drawn with Blitz, every view written against
`crates/horizon-ui`. Terminals are hosted by `horizon-terminald` and
survive a restart of the shell. The agent is `rad-agent` (`agent/`),
an ACP agent on goose's oi-kit that the agent extension (`plugins/agent`)
starts as the shell's child; agents of other makers are started the same
way. The board, the wiki, the Markdown and image views, the theme
settings, the list of sessions and the status bar are extensions
(`plugins/*`). One command model drives workspace mode, the palette and
the `horizon` command line.

## Open

- **The agent on oi-kit.** Features of the earlier runtime are carried
  over one at a time; the table under "移植" in
  [the runtime design](agent-oikit-runtime-design.md) says which are not
  yet (among them the conversation's fork and checkpoints, recall, the
  knowledge store), and which mechanisms become switchable is undecided.
  Whether the fork, the knowledge store, and what remains of the
  approval and compaction designs are carried over is undecided too;
  until then their records stay:
  [core and extension](agent-core-extension-design.md),
  [knowledge](agent-knowledge-design.md),
  [approval](agent-approval-design.md),
  [compaction](agent-compaction-design.md).
- **Agents from the ACP registry.** An agent named by its registry id,
  read by the agent extension, which fetches and starts by what its
  person permits ([the agent as an extension](agent-as-extension-design.md),
  "Agents from the ACP registry"; [the boundary](extension-boundary-design.md),
  "What an extension reaches outside, and who permits it"). Built.
  Next: an icon for each pane of a tab in the strip and in the
  session list (board #149).
- **Views an agent writes.** An agent shows a form, a table or a choice
  in its conversation or in a pane beside it, as A2UI
  ([design](a2ui-design.md)). Built. Open: a chart component, and drawing
  one while the agent is still writing it.
- **Managing extensions.** A view that lists them, each enabled or
  disabled, with what it may reach and what its person has permitted, to
  take back ([the boundary](extension-boundary-design.md), "The
  extensions, listed"). Built.
- **Extensions off the UI thread.** An extension's tasks run from, and
  are paced by, the UI thread's loop. What is of the UI stays there;
  heavy work is an `async` function marked `#[background]`, run today in
  a second instance of the extension on a thread of its own, first the
  agent's
  fetching and unpacking ([design](extension-threads-design.md)). Built;
  open: telling which extension holds the UI thread, and whether the
  agent's ACP client moves too.
- **Standard interfaces at the extension boundary.** Proposed, not
  decided: where the shell holds no logic of its own for a capability
  beyond authority, an extension imports the standard interface, and the
  manifest no longer says again what the component's imports and
  exports say (`uses`, `provides`, `background`)
  ([design](standard-interfaces-design.md)). Built: `wasi:http` in place
  of `network.fetch`, a `wasi:filesystem` descriptor in place of
  `finder.read-file`, the platform in the environment, and `uses`,
  `provides` and `background` read from the component (which takes away
  board #95's `uses` of the host's interfaces); in its place, what an
  extension reads and acts on of the workspace's own is a session it
  hosts, or what its `access` says (`sessions`, `workspace`, `theme`;
  `start` for Horizon's own agent), and a page it opens is opened only
  as its person presses or types.
  The extensions are built for WASI 0.3, with wasi-sdk's wasi-libc until
  Rust bundles one that keeps thread-locals across export calls.
- **Tests.** Moving from example tests to one place per fact of the
  specification (a Quint model, property tests, shared scenario
  harnesses, cargo-mutants to check a replacement). Open: the
  property-test library, and whether cargo-mutants joins the gate. See
  [the testing approach](testing-approach-design.md).
- **Preview pane.** A paint widget, text fields, the clipboard's text and
  the page's selection do not cross to a previewed extension
  ([design](preview-pane-design.md)).
- **Project wiki.** Comment threads on selected text
  ([design](project-wiki-design.md)).
- **Code database** (`duckdb-ext/`). The quality axes as views over a
  SCIP index ([design](code-database-design.md); its records are under
  `research/code-db-*`). How `scripts/refactor-audit` is improved from it
  has not been consulted on.
- **Terminal: what Horizon claims to be.** XTVERSION, XTGETTCAP and
  DECRQSS queries are dropped silently; answering them is undecided.
- **A web page in a pane.** An extension whose page a program of its own
  draws with Blitz ([design](web-view-design.md)). Built, and not among
  those Horizon comes with; open: what its pages do not have yet, a
  sandbox for the program, and macOS.
- **First-party viewers.** Markdown and image are extensions; a git diff
  view is not started.

Not started, each needing a consultation with the owner first:

- Inter-agent messaging: sessions addressing sessions.
- A session-attention surface (a session waiting in an unfocused tab is
  not seen at the workspace level) and sends that do not interrupt a
  turn, designed together with the notification path.
- A model-routing OpenAI-compatible API, as a crate with no Horizon
  dependency.
- A user-facing agent definition: composing an agent from tools and
  skills.
- An explicit feedback surface (ratings of a turn).
- The command model's payload design.

Not planned; starting one needs the owner's decision: a Todo tool
(implemented once and reverted), public-code search, serving ACP v1.

## Design documents

Direction and principles:
[UX principles](ux-principles.md),
[view kinds and runtimes](view-runtime-principle.md).

Workspace:
[layout](workspace-layout-design.md),
[the N-ary split tree](recursive-layout-design.md),
[workspace mode](workspace-mode-design.md),
[persistence](workspace-persistence-design.md),
[the command line](cli-control-plane-design.md),
[program status](program-status-design.md),
[theme](theme-design.md).

Terminal:
[the stream](terminal-stream-design.md),
[scrollback](terminal-scrollback-design.md),
[row textures](terminal-row-texture-design.md),
[the daemon's split](terminald-split-design.md),
[handover](terminald-handover-design.md),
[the wire](remoc-adoption-design.md).

Agent:
[the runtime](agent-oikit-runtime-design.md),
[the agent as an extension](agent-as-extension-design.md),
[sessions on demand](agent-sessions-on-demand-design.md),
[the pane's input](agent-pane-design.md),
[the views it writes](a2ui-design.md),
[the sandbox](sandbox-runtime-design.md),
[providers](provider-configuration.md).

Extensions:
[the boundary](extension-boundary-design.md),
[threads](extension-threads-design.md),
[host state as streams](host-state-streams-design.md),
[the preview pane](preview-pane-design.md),
[a web page in a pane](web-view-design.md),
[the board](board-as-extension-design.md),
[the wiki](project-wiki-design.md).

Working on the code:
[tests](testing-approach-design.md),
[performance scenarios](performance-scenarios.md),
[refactoring review](refactoring-review.md),
[the code database](code-database-design.md).
