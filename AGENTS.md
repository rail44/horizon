# Horizon — Agent Guide

Horizon is a desktop shell for tabbed and split-pane applications, drawn
with Blitz: terminals, AI agent sessions and wasm extensions run as
sessions attached to panes. `docs/roadmap.md` is the plan, a living
document: update it when a decision changes it.

## Building

```sh
cargo build --workspace
./scripts/agent.sh build
./scripts/extensions.sh build
cargo run
```

`cargo run`, and `cargo build --workspace`, do not build everything
Horizon runs:

- `rad-agent` is a workspace of its own (`agent/`), built only by
  `./scripts/agent.sh`; no root `cargo` command reaches it.
- `horizon-terminald`, which owns every PTY, is not rebuilt by `cargo run`
  alone.
- The extensions (`plugins/*`) are wasm components built only by
  `./scripts/extensions.sh build` (`--release` for a release Horizon).
- The program that draws the web extension's page (`plugins/web/engine`) is
  a workspace of its own, built only by `./scripts/web-engine.sh build`.

One never built, or stale, leaves its panes without a runtime. A change to
the terminal protocol (`TERMINAL_PROTOCOL_VERSION`) needs Horizon itself
restarted; `Reload Terminal Runtime` is not enough.

A machine missing a tool the build or the tests need (Zig and the
libghostty-vt it builds, Fence, quint, the `wasm32-wasip3` target and wasi-sdk, kache)
is set up with the `machine-setup` skill.

## The gate

There is no CI. Before finishing work, run `scripts/gate.sh` and make it
clean: it runs the steps the change reaches, and inside a Horizon sandbox
it uses the `sandboxed` nextest profile. Whoever lands a branch on `main`
runs it again, with the default profile, outside any sandbox, on the
commits as they will be on `main`.

- Bare `cargo clippy` and `cargo nextest run` skip the member crates:
  pass `--workspace`.
- Running nextest by hand inside a sandbox, pass `--profile sandboxed`,
  and build no exclusion list of your own: a failure outside the
  profile's skip set is a real finding. A new test that cannot pass under
  containment goes into that profile's filter in `.config/nextest.toml`,
  its reason in a TOML `#` comment above the section: the filter string
  takes no comments.
- A changed wire type needs its artifact regenerated:
  `HORIZON_BLESS_WIRE_SCHEMA=1 cargo nextest run -p horizon-terminal-core wire_schema`.
- While working, test with nextest's filters (`-E 'package(<crate>)'`,
  `rdeps(...)`). Some links are outside the dependency graph: the
  extensions and the `rad-agent` and `horizon-terminald` processes are
  tested by the root package's tests (`tests/extension.rs`,
  `tests/wiki.rs`, `tests/terminald.rs`, ...). The agent's own tests are
  `./scripts/agent.sh nextest run`.

## Rules

- Before editing, confirm `git rev-parse --show-toplevel` is your own
  worktree: sessions share this filesystem, and the main checkout is live
  working state. Work on a branch; committing to or pushing `main` needs
  the owner's explicit clearance.
- Never open a window on a desktop a person is using. Views are verified
  without one (the `gui-verify` skill).
- Code and comments are English. Restate task instructions (often
  Japanese) in English rather than quoting them; Japanese as test data is
  fine.
- User-visible operations go through the command model (`CommandId` run by
  `Shell::execute`, a view's `El::commands`, an extension's own commands),
  not through ad-hoc behavior in UI handlers. A view registers its keys
  with `El::keys`, which the status bar shows; a key a `keydown` handler
  hears by itself is not shown.
- Closing a pane or a tab detaches its sessions; only `Terminate Active
  Session` ends one. Keep the two apart.
- A view's CSS is a `horizon_ui::css_module!` beside it, written from the
  theme's variables (`crates/horizon-theme-css/variables.txt`). Reach for
  `crates/horizon-components` first.
- A test's own values reach the code as arguments, not through
  `std::env::set_var`; an environment variable only crosses into a process
  the test spawns.
