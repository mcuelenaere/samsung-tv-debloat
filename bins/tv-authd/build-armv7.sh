#!/usr/bin/env bash
# Cross-compile a static ARMv7 musl tv-authd; only the final --help smoke test
# runs under QEMU.
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd -- "$SCRIPT_DIR/../.." && pwd)
# Release builds compile all musl packages together, then reuse the artifacts.
if [[ "${1:-}" != "--skip-build" ]]; then
    "$ROOT/toolchain/cross-build.sh" musl build --locked --release -p tv-authd
fi

mkdir -p "$SCRIPT_DIR/out"
install -m 0755 "$ROOT/target/cross-musl/armv7-unknown-linux-musleabihf/release/tv-authd" \
    "$SCRIPT_DIR/out/tv-authd"
file "$SCRIPT_DIR/out/tv-authd"
printf 'Size: %s bytes\n' "$(wc -c < "$SCRIPT_DIR/out/tv-authd" | tr -d ' ')"
shasum -a 256 "$SCRIPT_DIR/out/tv-authd"
# renovate: datasource=docker depName=alpine
ALPINE_IMAGE="alpine:3.25.0@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc"
docker run --rm --platform linux/arm/v7 \
    -v "$SCRIPT_DIR/out:/out:ro" "$ALPINE_IMAGE" /out/tv-authd --help >/dev/null
printf 'ARMv7 emulated --help: OK\n'
