#!/usr/bin/env bash
set -euo pipefail

# Installs wasi-sdk once per machine into `~/opt/wasi-sdk/<version>` (no
# root needed), with `~/opt/wasi-sdk/current` pointing at it. The
# extensions (`scripts/extensions.sh`) link its wasi-libc and its `wasm-ld`
# for `wasm32-wasip3`: the wasi-libc Rust bundles gives each
# component-model task a thread-local block of its own, and the
# extensions keep an instance's state in thread-locals
# (`docs/standard-interfaces-design.md`, WASI 0.3). Once Rust bundles a
# wasi-libc with that fixed (WebAssembly/wasi-libc#884, wasi-sdk 35), the
# extensions need this no more.
#
#   scripts/install-wasi-sdk.sh [--force]
#
# `scripts/extensions.sh` reads `WASI_SDK_DIR`, else
# `~/opt/wasi-sdk/current`.

version=35.0
force=false
case "${1:-}" in
  --force) force=true ;;
  "") ;;
  *) echo "usage: $0 [--force]" >&2; exit 2 ;;
esac

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) platform=x86_64-linux ;;
  Linux-aarch64 | Linux-arm64) platform=arm64-linux ;;
  Darwin-x86_64) platform=x86_64-macos ;;
  Darwin-arm64) platform=arm64-macos ;;
  *) echo "no wasi-sdk release for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

root="$HOME/opt/wasi-sdk"
prefix="$root/$version"
if [[ -d "$prefix" && "$force" == false ]]; then
  echo "wasi-sdk $version is at $prefix"
else
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  name="wasi-sdk-$version-$platform"
  curl -fsSL --retry 3 -o "$work/sdk.tar.gz" \
    "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-${version%%.*}/$name.tar.gz"
  tar -xzf "$work/sdk.tar.gz" -C "$work"
  rm -rf "$prefix"
  mkdir -p "$root"
  mv "$work/$name" "$prefix"
fi
ln -sfn "$prefix" "$root/current"
echo "wasi-sdk: $root/current -> $prefix"
