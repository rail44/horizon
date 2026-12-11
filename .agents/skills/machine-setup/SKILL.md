---
name: machine-setup
description: Set up a machine for building and testing Horizon - the machine-level installs the build and the tests need (Zig, Fence, quint, the wasm32-wasip2 target, kache, DuckDB) and what their absence looks like. Use when a build or a test fails for a missing tool, or a fresh machine is being prepared. Trigger words: zig not found, Failed to execute Quint command, fence not found, wasm32-wasip2 target not installed, kache, DuckDB library, phantom build errors, set up the machine.
---

# Setting up a machine for Horizon

Each of these is installed once per machine, outside the repository.

## Zig 0.17 (the terminal engine)

`crates/horizon-terminal-core` builds libghostty-vt from source with Zig
0.17 (the `libghostty-vt-sys` build script calls `zig build`):

```sh
proto install zig 0.17.1 --pin global
```

The repo's `.cargo/config.toml` builds the engine optimized in every
profile (`LIBGHOSTTY_VT_SYS_OPTIMIZE`); its comment says why.

## Fence (the agent's sandbox)

The agent's `bash` calls run contained by Fence
(https://github.com/fencesandbox/fence, `docs/sandbox-runtime-design.md`).
macOS: `brew tap fencesandbox/tap && brew install fencesandbox/tap/fence`.
Linux: the release binary or `go install
github.com/fencesandbox/fence/cmd/fence@latest`, plus `bwrap` and `socat`.

Without it Horizon runs and every `bash` call asks to run outside a
sandbox, and `crates/horizon-sandbox/tests/fence.rs` fails with a message
saying so. The agent's `config.toml`'s `[sandbox] fence` names the binary when it is
not on the agent's `PATH`.

## The wasm32-wasip2 target (the extensions)

```sh
rustup target add wasm32-wasip2
```

No WASI C toolchain is needed.

## quint (the workspace model test)

`crates/horizon-workspace/src/tests/model.rs` runs the `quint` CLI:

```sh
npm install -g @informalsystems/quint
quint run crates/horizon-workspace/src/tests/workspace.qnt
```

Run that first `quint run` outside a sandbox: it downloads quint's
evaluator into `~/.quint`. Without quint the test fails with `Failed to
execute Quint command`. Its seed is random; a failure prints it, and
`QUINT_SEED=<seed>` and `QUINT_VERBOSE=1` (read when the test is built,
not when it runs) replay it with the states' diff.

## kache (fast fresh worktrees)

Every worktree builds into its own `target/`. kache is a `rustc-wrapper`
that caches compiler invocations by their inputs and restores their
outputs into each worktree's `target/`:

```sh
cargo install kache --locked
kache init
```

Without it Cargo builds each worktree from scratch. The repo's
`.cargo/config.toml` sets `KACHE_BUILD_SCRIPT_HERMETIC`, so a target built
with kache needs `cargo clean` before a build without it. On phantom
errors (E0432 on symbols that exist, a sibling worktree's binaries
running as yours), build with `KACHE_DISABLED=1` to tell kache's restores
from the code. The sharing schemes before kache, and why each was
retired, are in `.cargo/config.toml`'s comment.

## DuckDB (only `duckdb-ext/`)

Nothing in the root workspace or the agent links DuckDB; the DuckDB
extensions in `duckdb-ext/` do. Install it with
`scripts/install-duckdb-prefix.sh`, whose header says what to put in
`~/.cargo/config.toml`; `duckdb-ext/AGENTS.md` says what to check.
