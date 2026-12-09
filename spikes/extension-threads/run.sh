#!/bin/sh
# Builds the spike's guest as a wasm component, then runs the host's tests
# against it, their measurements shown.
set -eu
cd "$(dirname "$0")"
cargo build --release -p spike-threads-guest -p spike-declared-guest --target wasm32-wasip2
cargo test --release -p spike-threads-host -p spike-declared-host -- --nocapture --test-threads 1 "$@"
