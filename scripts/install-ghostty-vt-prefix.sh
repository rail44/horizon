#!/usr/bin/env bash
set -euo pipefail

# Builds libghostty-vt, the terminal engine, once per machine into
# `~/opt/ghostty-vt/<version>` (no root needed), so every build links that
# library instead of building it in its own target directory.
#
# This is a machine-level install, deliberately outside the repository: every
# worktree of it picks the library up from the user-level cargo config below.
#
# Wire it up once, in `~/.cargo/config.toml` (replace <you>):
#
#   [env]
#   GHOSTTY_DIR = "/home/<you>/opt/ghostty-vt/current"
#
# `libghostty-vt-sys` reads `GHOSTTY_DIR` and links `lib/libghostty-vt.a`
# statically, so a built binary carries the engine and needs no rpath.
#
# It needs Zig 0.17 (the `machine-setup` skill) and the network: the release's
# source archive, and the packages Zig fetches for it.
#
# The engine is built `ReleaseFast` whatever profile links it. Zig's `Debug`
# mode takes in a program's output about a thousand times slower (926 ms
# against 0.7-1 ms for 117 KB, measured 2026-11-19), and the view runs the
# engine on the UI thread (docs/terminal-stream-design.md). The cost: no
# stepping into the engine in a debugger.
#
#   scripts/install-ghostty-vt-prefix.sh [--force]

usage() {
  echo "usage: $0 [--force]" >&2
  exit 2
}

force=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --force) force=1 ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
  shift
done

# The release the `libghostty-vt` crate's bindings are generated from: its
# `VT_VERSION`, and `GHOSTTY_VERSION` with `GHOSTTY_TARBALL_SHA256` in
# `libghostty-vt-sys`'s build script. Bump these together with that crate's
# rev in `crates/horizon-terminal-core/Cargo.toml`; that crate's
# `the_linked_engine_is_the_one_the_bindings_describe` test fails on a prefix
# left behind.
ghostty_version="1.0.2"
sha256="1dcafa8a3357f3a6bbf4f2696e61de611400c5469518716793dfffd35f008b3e"

prefix="${GHOSTTY_VT_PREFIX:-$HOME/opt/ghostty-vt}"
dest="$prefix/$ghostty_version"
zig="${ZIG:-zig}"

if [[ $force -eq 0 && -f "$dest/lib/libghostty-vt.a" && -f "$dest/include/ghostty/vt.h" ]]; then
  echo "install-ghostty-vt: $ghostty_version is already installed in $dest"
else
  if ! command -v "$zig" > /dev/null 2>&1; then
    echo "install-ghostty-vt: zig not found (the machine-setup skill installs it)" >&2
    exit 1
  fi

  name="libghostty-vt-$ghostty_version.tar.gz"
  work="$(mktemp -d "${TMPDIR:-/tmp}/install-ghostty-vt.XXXXXX")"
  trap 'rm -rf "$work"' EXIT

  # The release's source distribution, not GitHub's generated tag archive:
  # only the former holds the packaged library sources.
  echo "install-ghostty-vt: downloading $name"
  url="https://release.files.ghostty.org/libghostty-vt/$ghostty_version/$name"
  if command -v curl > /dev/null 2>&1; then
    curl --fail --location --silent --show-error --output "$work/$name" "$url"
  elif command -v wget > /dev/null 2>&1; then
    wget --quiet --output-document="$work/$name" "$url"
  else
    echo "install-ghostty-vt: neither curl nor wget is available" >&2
    exit 1
  fi

  if command -v sha256sum > /dev/null 2>&1; then
    actual="$(sha256sum "$work/$name" | cut -d' ' -f1)"
  else
    actual="$(shasum -a 256 "$work/$name" | cut -d' ' -f1)"
  fi
  if [[ "$actual" != "$sha256" ]]; then
    echo "install-ghostty-vt: checksum mismatch for $name" >&2
    echo "  expected $sha256" >&2
    echo "  got      $actual" >&2
    exit 1
  fi

  tar xzf "$work/$name" -C "$work"

  # The arguments `libghostty-vt-sys`'s own build script passes for a host
  # build. `baseline` keeps the library free of this machine's CPU extensions,
  # as that script does.
  echo "install-ghostty-vt: building with $("$zig" version)"
  (
    cd "$work/libghostty-vt-$ghostty_version"
    "$zig" build \
      -Demit-lib-vt=true \
      -Doptimize=ReleaseFast \
      -Dcpu=baseline \
      -Demit-xcframework=false \
      -Dapp-runtime=none \
      --prefix "$work/install" \
      --cache-dir "$work/zig-cache"
  )

  if [[ ! -f "$work/install/lib/libghostty-vt.a" || ! -f "$work/install/include/ghostty/vt.h" ]]; then
    echo "install-ghostty-vt: the build did not produce the static library and its header" >&2
    exit 1
  fi

  mkdir -p "$prefix"
  rm -rf "$dest"
  mv "$work/install" "$dest"
  rm -rf "$work"
  trap - EXIT
fi

ln -sfn "$dest" "$prefix/current"
echo "install-ghostty-vt: $ghostty_version installed in $dest"
echo "install-ghostty-vt: point GHOSTTY_DIR at $prefix/current (see the header of this script)"
