#!/usr/bin/env bash
# The local quality gate (AGENTS.md, "The gate"): its steps, in order,
# stopping at the first that fails. Nothing runs this by itself.
#
#   scripts/gate.sh          the steps for what changed since main
#   scripts/gate.sh --all    every step
#
# What changed is the working tree, untracked files included, against its
# merge-base with `main`. A change only to files no step reads (an
# AGENTS.md at any level, README.md, docs/, the skills under .agents/ and
# their links under .claude/) runs nothing; one only under `agent/` runs
# the agent's steps; any other runs every step, as does a tree with no
# change from `main` or no `main` to compare with.
#
# One gate runs at a time on a machine: before its first step it takes an
# exclusive kernel lock (`flock`) on the repository's git common directory,
# which every checkout and worktree shares, and holds it until it exits.
# A gate that finds the lock held says so in one line and waits for it. The
# directory is opened read-only, since a sandboxed session cannot write
# there, and the kernel releases the lock however the holder dies. A
# machine without the `flock` command (macOS) runs without the lock and
# says so once. A run with no step to take (scope `none`) exits before
# taking the lock.
#
# It checks the formatting and changes no file: run `cargo fmt` when the
# first step fails.
set -euo pipefail
cd "$(dirname "$0")/.."
step() {
  echo "gate: $*"
  # The lock descriptor belongs to this shell alone: no step, and nothing
  # a step leaves running, outlives the gate holding the lock.
  "$@" 9<&-
}

# The files that differ from the merge-base with `main`, one per line.
changed() {
  local base
  base=$(git merge-base HEAD main 2>/dev/null) || return 1
  git diff --name-only "$base"
  git ls-files --others --exclude-standard
}

# What the change reaches: `none`, `agent` or `all`.
scope() {
  local files read
  files=$(changed) || {
    echo all
    return
  }
  read=$(grep -vE '(^|/)AGENTS\.md$|^README\.md$|^docs/|^\.agents/skills/|^\.claude/skills/' <<<"$files" || true)
  if [[ -z $files ]]; then
    echo all
  elif [[ -z $read ]]; then
    echo none
  elif ! grep -qvE '^agent/' <<<"$read"; then
    echo agent
  else
    echo all
  fi
}

case "${1:-}" in
  --all) scope=all ;;
  "") scope=$(scope) ;;
  *)
    echo "usage: scripts/gate.sh [--all]" >&2
    exit 2
    ;;
esac
echo "gate: scope $scope"
if [[ $scope == none ]]; then
  echo "gate: clean"
  exit 0
fi

# One gate at a time, across every checkout of the repository (above).
if command -v flock >/dev/null 2>&1; then
  exec 9<"$(git rev-parse --git-common-dir)"
  if ! flock -n 9; then
    echo "gate: waiting for another gate"
    flock 9
  fi
else
  echo "gate: no flock on this machine; running without the gate lock"
fi

# Inside a Horizon sandboxed agent session the default nextest profile
# cannot pass (AGENTS.md): the tests that probe the host boundary are
# skipped only by the `sandboxed` profile. A contained call is told the
# runtime that contains it in `HORIZON_SANDBOX`
# (`agent/horizon-sandbox/src/runtime.rs`), so its being set says this run
# is contained.
profile=()
if [[ -n ${HORIZON_SANDBOX:-} ]]; then
  profile=(--profile sandboxed)
fi

# The agent runtime is a workspace of its own (`agent/`,
# `scripts/agent.sh`), reached from the root's only as a program over ACP:
# a change only there runs its steps alone.
if [[ $scope == agent ]]; then
  step ./scripts/agent.sh fmt --all -- --check
  export CARGO_BUILD_WARNINGS=deny
  step ./scripts/agent.sh clippy --workspace --all-targets --locked -- -D warnings
  unset CARGO_BUILD_WARNINGS
  step ./scripts/agent.sh build --locked
  step ./scripts/agent.sh nextest run "${profile[@]}" --workspace --locked
  echo "gate: clean"
  exit 0
fi

step cargo fmt --all -- --check
step ./scripts/agent.sh fmt --all -- --check
step ./scripts/web-engine.sh fmt -- --check
# `-D warnings` is for what rustc and clippy say of the code. What Cargo
# says of a manifest (a dependency declared and not used) is a warning of
# its own, which `build.warnings` has fail the step.
export CARGO_BUILD_WARNINGS=deny
step cargo clippy --workspace --all-targets --locked -- -D warnings
step ./scripts/agent.sh clippy --workspace --all-targets --locked -- -D warnings
# The extensions (`plugins/*`) are built for a guest only: the clippy above sees empty crates, so they are linted for their
# own target, and the tests that show them load their components from
# where this builds them.
step ./scripts/extensions.sh clippy --locked -- -D warnings
# The program that draws the web extension's page is a workspace of its
# own, run by `tests/drawing.rs`.
step ./scripts/web-engine.sh clippy --all-targets --locked -- -D warnings
unset CARGO_BUILD_WARNINGS
step ./scripts/extensions.sh build --locked
step ./scripts/web-engine.sh build --locked
# The agent session's fold and view model are for an extension too
# (`docs/agent-as-extension-design.md`): they build for its target.
step cargo check -p horizon-session-model --target wasm32-wasip3 --locked
# The agents the shell's tests run as programs: no test of their own
# packages builds them.
step cargo build -p horizon-scripted-agent --locked
step ./scripts/agent.sh build --locked
step cargo nextest run "${profile[@]}" --workspace --locked
step ./scripts/agent.sh nextest run "${profile[@]}" --workspace --locked
step ./scripts/check-wire-schema.sh
echo "gate: clean"
