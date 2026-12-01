#!/usr/bin/env bash
# Runs a cargo command over the agent runtime (`agent/`), a workspace of its
# own that `cargo build --workspace` does not build
# (docs/agent-oikit-runtime-design.md). It builds into the repository's
# `target/`, so its binary, `horizon-agent`, lands beside Horizon's.
#
#   scripts/agent.sh build              # beside a debug Horizon
#   scripts/agent.sh build --release    # beside a release one
#   scripts/agent.sh clippy --all-targets -- -D warnings
#   scripts/agent.sh nextest run
set -euo pipefail

cd "$(dirname "$0")/../agent"

command="$1"
shift
exec cargo "$command" "$@"
