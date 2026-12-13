#!/usr/bin/env bash
# Cross-compile workspace members for the TV in pinned Rust containers.
#
#   toolchain/cross-build.sh musl    build --locked --release -p tv-authd
#   toolchain/cross-build.sh gnueabi build --locked --release -p tv-auth-ui
#
# musl:    static armv7-unknown-linux-musleabihf, linked with rust-lld
#          (.cargo/config.toml). Headless daemons and CLIs.
# gnueabi: dynamic soft-float armv7-unknown-linux-gnueabi against the TV
#          libraries in toolchain/sysroot/tv-6.5
#          (toolchain/sysroot/fetch-tv-sysroot.sh), or stubs built from
#          toolchain/sysroot/stubs/$TV_STUBS without one. EFL UIs and anything
#          using tv-tizen.
#
# Output lands in target/cross-<flavor>/<triple>/.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
# The containers build as root under CARGO_TARGET_DIR=target/cross-<flavor>.
# Pre-create target/ as the host user so that root owns only the cross-<flavor>
# subdir, not target/ itself; a later non-root `cargo build` in this checkout
# can then still create target/debug and target/release beside it. (Docker
# Desktop maps mount ownership to the host, so this only matters on Linux.)
mkdir -p "$ROOT/target"
# Tizen version whose library interfaces the stubs reproduce.
TV_STUBS=tizen-6.5

# renovate: datasource=docker depName=rust
MUSL_IMAGE="rust:1.100.1-slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc"
# Debian 11 (bullseye) is EOL and 1.98.0 is its final official Rust image.
# Intentionally not Renovate-tracked: moving to bookworm risks importing
# GLIBC_2.32+ symbols unsupported on Tizen 6.5 (glibc 2.30).
GNUEABI_IMAGE="rust:1.98.0-slim-bullseye@sha256:1e4acf0228e68cd94b5ab7a5e0b1ab48963ed55117d0f3b785fc117ee32adef8"

flavor=${1:?usage: cross-build.sh musl|gnueabi <cargo args...>}
shift

case "$flavor" in
musl)
    exec docker run --rm \
        -v "$ROOT:/src" -w /src \
        -e CARGO_TARGET_DIR=/src/target/cross-musl \
        "$MUSL_IMAGE" \
        sh -eu -c '
            rustup target add armv7-unknown-linux-musleabihf >/dev/null
            rustc --version
            cargo "$@" --target armv7-unknown-linux-musleabihf
        ' sh "$@"
    ;;
gnueabi)
    sysroot=$ROOT/toolchain/sysroot/tv-6.5
    if [[ ! -d "$sysroot/usr/lib" ]]; then
        echo "no toolchain/sysroot/tv-6.5; linking against stub libraries" >&2
        sysroot=$ROOT/toolchain/sysroot/stubs/$TV_STUBS
    fi
    exec docker run --rm --platform linux/amd64 \
        -v "$ROOT:/src" -w /src \
        -v "$sysroot:/tv-sysroot:ro" \
        -e CARGO_TARGET_DIR=/src/target/cross-gnueabi \
        "$GNUEABI_IMAGE" \
        sh -eu -c '
            apt-get update >/dev/null
            apt-get install -y --no-install-recommends \
                gcc-arm-linux-gnueabi libc6-dev-armel-cross binutils-arm-linux-gnueabi >/dev/null
            rustup target add armv7-unknown-linux-gnueabi >/dev/null
            rustc --version
            export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_LINKER=arm-linux-gnueabi-gcc
            # The TV provides transitive dependencies at runtime; link only
            # against the direct libraries and keep their SONAMEs.
            lib=/tv-sysroot/usr/lib
            [ -d "$lib" ] || { lib=/tmp/stubs; toolchain/sysroot/stubs/build.sh /tv-sysroot "$lib"; }
            export RUSTFLAGS="-L native=$lib -C link-arg=-Wl,--allow-shlib-undefined"
            cargo "$@" --target armv7-unknown-linux-gnueabi
            # Strip so artifacts match the TV-deployed sizes.
            find "$CARGO_TARGET_DIR/armv7-unknown-linux-gnueabi/release" -maxdepth 2 -type f -perm -u+x \
                ! -name "*.so" ! -name "*.d" -exec arm-linux-gnueabi-strip {} + 2>/dev/null || true
        ' sh "$@"
    ;;
*)
    echo "unknown flavor $flavor (musl|gnueabi)" >&2
    exit 2
    ;;
esac
