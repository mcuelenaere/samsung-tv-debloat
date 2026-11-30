#!/usr/bin/env bash
# Cross-compile the dependency-free static ARMv7 early handoff/recovery helper.
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd -- "$SCRIPT_DIR/../.." && pwd)
if [[ "${1:-}" != "--skip-build" ]]; then
    docker run --rm \
        -v "$ROOT:/src" -w /src \
        rust:1.89.0-slim-bookworm@sha256:d7fc7de78bb8c1469933aeecbf801314d30d7d6e9f0578bba4cfa285bfa37fe6 \
        sh -eu -c '
            rustup target add armv7-unknown-linux-musleabihf >/dev/null
            rustc --version
            out=/src/target/early-init/armv7-unknown-linux-musleabihf
            mkdir -p "$out"
            common="--edition=2021 --target armv7-unknown-linux-musleabihf -C opt-level=z -C panic=abort -C codegen-units=1 -C lto=fat -C strip=symbols -C linker=rust-lld"
            rustc $common --crate-name tv_early_init --crate-type=rlib \
                bins/tv-early-init/src/lib.rs -o "$out/libtv_early_init.rlib"
            rustc $common --crate-name tv_early_init_bin \
                bins/tv-early-init/src/main.rs \
                --extern tv_early_init="$out/libtv_early_init.rlib" \
                -o "$out/tv-early-init"
        '
fi

mkdir -p "$SCRIPT_DIR/out"
install -m 0755 "$ROOT/target/early-init/armv7-unknown-linux-musleabihf/tv-early-init" \
    "$SCRIPT_DIR/out/tv-early-init"
file "$SCRIPT_DIR/out/tv-early-init"
printf 'Size: %s bytes\n' "$(wc -c < "$SCRIPT_DIR/out/tv-early-init" | tr -d ' ')"
shasum -a 256 "$SCRIPT_DIR/out/tv-early-init"
