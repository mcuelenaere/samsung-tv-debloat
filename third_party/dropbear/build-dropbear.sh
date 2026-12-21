#!/bin/bash
# Build a statically linked ARMv7 dropbear multi-binary using Docker/QEMU.
# Output: ./out/dropbear (next to this script)
set -euo pipefail

# renovate: datasource=github-tags depName=mkj/dropbear
DROPBEAR_COMMIT=c83774d6d8271172def0d430af521b4605133e0d # DROPBEAR_2026.95
# renovate: datasource=docker depName=alpine
ALPINE_IMAGE="alpine:3.25.1@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e"
SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
OUT_DIR=$SCRIPT_DIR/out
WORK_DIR=$(mktemp -d "${TMPDIR:-/tmp}/dropbear-armv7.XXXXXX")
trap 'rm -rf "$WORK_DIR"' EXIT

# - Alpine arm/v7 supplies an armv7-musl toolchain; Docker Desktop's QEMU
#   support runs it on Apple Silicon and other non-ARM hosts.
# - Checkout is pinned by full commit SHA (upstream's release tarballs are
#   plain `git archive HEAD` of the tagged commit, including `./configure`).
# - LDFLAGS=-static overrides dropbear's default -Wl,-pie, which fails when
#   combined with Alpine armv7's static CRT objects.
# - Build all programs into one multi-call binary. The TV launcher selects
#   dropbear/dropbearkey through argv[0] symlinks.
docker run --rm --platform linux/arm/v7 \
    -v "$WORK_DIR:/src" -w /src \
    -e DROPBEAR_COMMIT="$DROPBEAR_COMMIT" \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" "$ALPINE_IMAGE" \
    sh -eu -c '
        apk add --no-cache gcc git make musl-dev
        git init -q /src/dropbear
        git -C /src/dropbear fetch -q --depth 1 https://github.com/mkj/dropbear.git "$DROPBEAR_COMMIT"
        git -C /src/dropbear checkout -q --detach FETCH_HEAD
        cd /src/dropbear
        ./configure --disable-zlib
        make -j"$(nproc)" \
            PROGRAMS="dropbear dropbearkey dbclient scp" \
            MULTI=1 STATIC=1 STRIP="" LDFLAGS="-static"
        strip dropbearmulti
        # The container runs as root; hand the build tree back to the host user
        # so its EXIT-trap rm -rf can clean it up (on a Linux CI runner the
        # files would otherwise be undeletable root-owned).
        chown -R "$HOST_UID:$HOST_GID" /src
    '

mkdir -p "$OUT_DIR"
cp "$WORK_DIR/dropbear/dropbearmulti" "$OUT_DIR/dropbear"
chmod 755 "$OUT_DIR/dropbear"

file "$OUT_DIR/dropbear"
shasum -a 256 "$OUT_DIR/dropbear"
echo "Built $OUT_DIR/dropbear"
