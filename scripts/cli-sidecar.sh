#!/bin/sh
# Builds the `glint` command for both Mac architectures and puts it where `tauri build` looks for
# the sidecar named in tauri.cli.json: one copy per target triple, plus the universal one.
# Release builds only; tauri.conf.json leaves the sidecar out so dev builds and tests never need it.
set -eu
cd "$(dirname "$0")/.."
out=app/src-tauri/binaries
mkdir -p "$out"
for t in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release -p glint-core --bin glint --target "$t"
  cp "target/$t/release/glint" "$out/glint-$t"
done
lipo -create -output "$out/glint-universal-apple-darwin" "$out/glint-aarch64-apple-darwin" "$out/glint-x86_64-apple-darwin"
