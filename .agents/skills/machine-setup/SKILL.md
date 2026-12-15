---
name: machine-setup
description: Set up a machine for building and testing Horizon - the machine-level installs the build and the tests need (Zig and libghostty-vt, Fence, quint, the wasm32-wasip3 target and wasi-sdk, kache, DuckDB) and what their absence looks like. Use when a build or a test fails for a missing tool, or a fresh machine is being prepared. Trigger words: zig not found, could not find an installed libghostty-vt, Failed to execute Quint command, fence not found, wasm32-wasip3 target not installed, no wasi-sdk, kache, DuckDB library, phantom build errors, set up the machine.
---

# Setting up a machine for Horizon

Each of these is installed once per machine, outside the repository.

## Zig 0.17 and libghostty-vt (the terminal engine)

`crates/horizon-terminal-core` links libghostty-vt, built once per machine
with Zig 0.17 into `~/opt/ghostty-vt`:

```sh
proto install zig 0.17.1 --pin global
scripts/install-ghostty-vt-prefix.sh
```

The script's header says what to put in `~/.cargo/config.toml`
(`GHOSTTY_DIR`) and why the engine is built optimized. Without it the
build of `libghostty-vt-sys` stops with "could not find an installed
libghostty-vt". After a change of the binding's rev that moves the
engine's version, bump the script's version and run it again:
`the_linked_engine_is_the_one_the_bindings_describe` in
`horizon-terminal-core` fails until then.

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

## The wasm32-wasip3 target and wasi-sdk (the extensions)

```sh
rustup target add wasm32-wasip3     # Rust 1.100 or later
scripts/install-wasi-sdk.sh         # into ~/opt/wasi-sdk/current
```

`scripts/extensions.sh` links wasi-sdk's wasi-libc and its `wasm-ld`
for the extensions in place of those Rust bundles (it reads
`WASI_SDK_DIR`, else `~/opt/wasi-sdk/current`); without it, it stops
saying so. The wasi-libc Rust 1.100 bundles gives each export call
thread-locals of its own (`docs/standard-interfaces-design.md`, WASI 0.3).
An older Rust has no `wasm32-wasip3` target to add.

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

Without it Cargo builds each worktree from scratch. A target last built
before 2026-12-15 holds links kache's hermetic build-script runs left
(`KACHE_BUILD_SCRIPT_HERMETIC`, no longer set): `cargo clean -p
libghostty-vt-sys` in it once. On phantom
errors (E0432 on symbols that exist, a sibling worktree's binaries
running as yours), build with `KACHE_DISABLED=1` to tell kache's restores
from the code. The sharing schemes before kache, and why each was
retired, are in `.cargo/config.toml`'s comment.

## DuckDB (only `duckdb-ext/`)

Nothing in the root workspace or the agent links DuckDB; the DuckDB
extensions in `duckdb-ext/` do. Install it with
`scripts/install-duckdb-prefix.sh`, whose header says what to put in
`~/.cargo/config.toml`; `duckdb-ext/AGENTS.md` says what to check.
