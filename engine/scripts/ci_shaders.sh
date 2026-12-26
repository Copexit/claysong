#!/bin/bash
# CI's generated shaders: Claysong's own shaders compiled into gen/shaders/ with tools.lock's glslang, installed into the
# checkout's toolchain/ with the mods' shader compiler (shaderc) its builder links, before anything builds the renderer,
# the game's Rust (the system mods' trust hash covers their compiled effects) or a release's pack. Nothing compiled is
# checked in: builder/crates/gen-shaders. Linux x86_64 runners only (the Windows builds run there too). A runner without
# mise.toml's Rust gets it first (scripts/ci_rust.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
want=$(sed -n 's/^rust = { version = "\([0-9.]*\)".*/\1/p' mise.toml)
if ! cargo --version 2> /dev/null | grep -q " $want "; then
    scripts/ci_rust.sh
    export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
fi
cargo run -q --locked -p build-tools -- install . --only glslang shaderc --cache "${RUNNER_TEMP:-/tmp}/build-tools"
if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$PWD/toolchain/glslang/bin" >> "$GITHUB_PATH"
fi
cargo run -q --locked -p gen-shaders -- all --pinned "$@"
