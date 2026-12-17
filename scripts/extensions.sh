#!/usr/bin/env bash
# Runs a cargo command over the extensions in this repository
# (`plugins/*`), for the target they are built for: wasm components,
# which `cargo build --workspace` does not build. Ten Horizon comes
# with (the agent's client among them); the components' gallery is one to
# look at in a preview pane, the web page (`plugins/web`) one to add in the
# configuration, with the program `scripts/web-engine.sh` builds, and the
# fixtures are what tests drive the host with.
#
#   scripts/extensions.sh build              # beside a debug Horizon
#   scripts/extensions.sh build --release    # beside a release one
#   scripts/extensions.sh clippy -- -D warnings
#
# Horizon reads each from beside its executable, or from where this
# leaves it (`src/extension.rs`'s `own`, which names the same files).
#
# Needs the target (rustup target add wasm32-wasip3, Rust 1.100 or later)
# and wasi-sdk (scripts/install-wasi-sdk.sh): its wasi-libc and its
# `wasm-ld` are linked in place of those Rust bundles, whose wasi-libc
# gives each export call thread-locals of its own.
set -euo pipefail

cd "$(dirname "$0")/.."

sdk="${WASI_SDK_DIR:-$HOME/opt/wasi-sdk/current}"
libc="$sdk/share/wasi-sysroot/lib/wasm32-wasip3"
if [[ ! -f "$libc/crt1-reactor.o" ]]; then
  echo "no wasi-sdk at $sdk: run scripts/install-wasi-sdk.sh" >&2
  exit 1
fi
export CARGO_TARGET_WASM32_WASIP3_RUSTFLAGS="-C link-self-contained=no -L native=$libc -C link-arg=$libc/crt1-reactor.o -C link-arg=--wasm-ld-path=$sdk/bin/wasm-ld"

command="$1"
shift
exec cargo "$command" \
  -p horizon-markdown-plugin \
  -p horizon-theme-settings-plugin \
  -p horizon-wiki-plugin \
  -p horizon-board-plugin \
  -p horizon-sessions-plugin \
  -p horizon-image-plugin \
  -p horizon-status-bar-plugin \
  -p horizon-gallery-plugin \
  -p horizon-fixture-plugin \
  -p horizon-fixture-provider-plugin \
  -p horizon-agent-plugin \
  -p horizon-credentials-plugin \
  -p horizon-flows-plugin \
  -p horizon-web-plugin \
  --target wasm32-wasip3 "$@"
