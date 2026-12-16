#!/usr/bin/env bash
# Runs a cargo command over the program that draws the web extension's
# page (`plugins/web/engine`), a workspace of its own that no root `cargo`
# command reaches. It is built into `plugins/web/engine/target`.
#
#   scripts/web-engine.sh build
set -euo pipefail

cd "$(dirname "$0")/.."

command="$1"
shift
exec cargo "$command" --manifest-path plugins/web/engine/Cargo.toml "$@"
