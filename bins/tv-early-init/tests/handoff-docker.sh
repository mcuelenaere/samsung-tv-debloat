#!/usr/bin/env bash
# Linux-only handoff integration test; never runs against a TV or host PID 1.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
IMAGE=rust:1.89.0-slim-bookworm@sha256:d7fc7de78bb8c1469933aeecbf801314d30d7d6e9f0578bba4cfa285bfa37fe6
OUT=$ROOT/target/early-init/host-test

# Build the dependency-free helper for the container's native architecture.
docker run --rm -v "$ROOT:/src" -w /src "$IMAGE" sh -eu -c '
    out=/src/target/early-init/host-test
    mkdir -p "$out"
    common="--edition=2021 -C opt-level=z -C panic=abort -C codegen-units=1"
    rustc $common --crate-name tv_early_init --crate-type=rlib \
        bins/tv-early-init/src/lib.rs -o "$out/libtv_early_init.rlib"
    rustc $common --crate-name tv_early_init_bin bins/tv-early-init/src/main.rs \
        --extern tv_early_init="$out/libtv_early_init.rlib" \
        -o "$out/tv-early-init"
    gcc -static -O2 bins/tv-early-init/tests/real-init.c -o "$out/real-init"
'

# Full handoff: watchdog, two mounts, policy, MNT_DETACH, real PID 1.
docker run --rm --cap-add SYS_ADMIN \
    -v "$ROOT:/src" -w /src "$IMAGE" sh -eu -c '
        work=/src/target/early-init/handoff-test
        rm -rf "$work"
        mkdir -p "$work"
        cp /src/target/early-init/host-test/tv-early-init "$work/wrapper"
        cp /src/target/early-init/host-test/real-init "$work/real"
        cp "$work/real" "$work/cover"
        echo "mask dlogutil.service" > "$work/policy"
        export WORK="$work"
        touch "$work/real-alias"
        mount --bind "$work/real" "$work/real-alias"
        /src/target/early-init/host-test/tv-early-init watchdog \
            --real "$work/real-alias" \
            --boot-marker "$work/booted" --evidence "$work/watchdog.log" \
            --handoff-secs 5 --boot-secs 10 > "$work/watchdog.out" 2>&1 &
        mount --bind "$work/wrapper" "$work/cover"
        sleep 0.2
        exec "$work/cover" handoff \
            --real "$work/real-alias" --cover "$work/cover" \
            --policy "$work/policy" --unit-dir "$work/units" \
            --evidence "$work/early.log" --handoff-marker "$work/handoff"
    '
grep -q 'real pid=1' "$OUT/../handoff-test/real-ran"
test -L "$OUT/../handoff-test/units/dlogutil.service"
test "$(readlink "$OUT/../handoff-test/units/dlogutil.service")" = /dev/null
test -f "$OUT/../handoff-test/handoff"
grep -q booted "$OUT/../handoff-test/watchdog.log"
grep -q handoff "$OUT/../handoff-test/early.log"

# Failure path: no mounted cover and invalid policy must still reach real init.
docker run --rm --cap-add SYS_ADMIN \
    -v "$ROOT:/src" -w /src "$IMAGE" sh -eu -c '
        work=/src/target/early-init/failure-test
        rm -rf "$work"
        mkdir -p "$work"
        cp /src/target/early-init/host-test/tv-early-init "$work/cover"
        cp /src/target/early-init/host-test/real-init "$work/real-alias"
        echo "mask ../bad.service" > "$work/policy"
        export WORK="$work"
        exec "$work/cover" handoff \
            --real "$work/real-alias" --cover "$work/cover" \
            --policy "$work/policy" --unit-dir "$work/units" \
            --evidence "$work/early.log" --handoff-marker "$work/handoff"
    '
grep -q 'real pid=1' "$OUT/../failure-test/real-ran"
test ! -e "$OUT/../failure-test/units/dlogutil.service"
grep -q policy_error "$OUT/../failure-test/early.log"
grep -q detach_error "$OUT/../failure-test/early.log"


# End to end: the one-shot XKB payload at its real paths under a simulated
# init.wrapper. Each case gets a fresh container; evidence lands in $out.
e2e() {
    local name=$1
    shift
    out=$ROOT/target/early-init/e2e-$name
    rm -rf "$out"
    mkdir -p "$out/xkb"
    local start=$SECONDS
    docker run --rm --cap-add SYS_ADMIN "$@" -e CASE="$name" \
        -v "$ROOT:/src:ro" -v "$out:/opt/tv-suite/var" -v "$out/xkb:/var/lib/xkb" "$IMAGE" \
        /src/bins/tv-early-init/tests/e2e-container.sh || true
    elapsed=$((SECONDS - start))
}
# The cache input as the next boot would read it (a volume: it outlives a
# watchdog reboot).
disarmed() { grep -qx 20260224_181045 "$out/xkb/cache_version.txt"; }
armed() { grep -q xkb-handoff-once "$out/xkb/cache_version.txt"; }

e2e handoff
grep -q 'real pid=1' "$out/real-ran"
grep -q 'argv=/usr/lib/systemd/systemd --system --deserialize 7' "$out/real-ran"
grep -q armed "$out/early-hook.log"
grep -q ' /usr/lib/systemd/systemd ro[, ]' "$out/cover"   # Tizen 9 runs no other
grep -q 'policy masks=1' "$out/early-init.log"
grep -q 'hosts mounted' "$out/early-init.log"
grep -qx '0.0.0.0 early.example' "$out/etc-hosts-early"   # PID 1 sees the early hosts
grep -qx '0.0.0.0 late.example' "$out/etc-hosts-late"     # in-place rewrite followed
for step in start real_ok policy_loaded masks_applied evidence_written hosts_done detach_done exec; do
    grep -q " $step\$" "$out/early-init.trace"
done
test "$(cat "$out/mask")" = /dev/null
test -e "$out/handoff-marker"
! grep -q ' /usr/lib/systemd/systemd ' "$out/mounts"    # cover detached
grep -q booted "$out/early-watchdog.log"
grep -qx keymap=20260224_181045 "$out/keymap.out"
disarmed

e2e late
grep -q late "$out/early-hook.log"
grep -q 'real pid=1' "$out/real-ran"
! grep -q ' /usr/lib/systemd/systemd ' "$out/mounts"    # late cover removed
test ! -e "$out/handoff-marker" && test ! -e "$out/early-init.log"
grep -q booted "$out/early-watchdog.log"
disarmed

e2e disarm-fail
grep -q disarm_failed "$out/early-hook.log"
test ! -s "$out/mounts" && test ! -e "$out/early-watchdog.log"
grep -q 'real pid=1' "$out/real-ran"

e2e stop
test ! -e "$out/early-hook.log" && test ! -s "$out/mounts"
armed                                                     # untouched

# Wrapper hangs as PID 1: the watchdog must reboot via the kernel.
# reboot(2) in a non-initial PID namespace only kills that namespace's init.
e2e hang --cap-add SYS_BOOT
grep -q RebootHandoffTimeout "$out/early-watchdog.log"
grep -q 'diag wchan ' "$out/early-watchdog.log"                # where PID 1 sat
grep -q 'diag State:' "$out/early-watchdog.log"
grep -q 'diag trace ' "$out/early-watchdog.log"
! grep -q reboot_syscall_failed "$out/early-watchdog.log"
test "$elapsed" -lt 40
grep -q armed "$out/early-hook.log"
test ! -e "$out/real-ran"

# Phase 5: persistent mode re-arms only after a boot proven good.
e2e persistent
grep -q armed "$out/early-hook.log"
grep -q booted "$out/early-watchdog.log"
grep -q rearmed "$out/early-watchdog.log"
armed

e2e persistent-hang --cap-add SYS_BOOT
grep -q RebootHandoffTimeout "$out/early-watchdog.log"
! grep -q rearmed "$out/early-watchdog.log"
disarmed                                                  # next boot is stock

# PID 1 never becomes the wrapper (the cold-boot false alarm): no reboot.
e2e bypass --cap-add SYS_BOOT
grep -q 'handoff_bypassed cover_detached' "$out/early-watchdog.log"
grep -q 'pid1 exe=' "$out/early-watchdog.log"
! grep -q Reboot "$out/early-watchdog.log"
grep -q rearmed "$out/early-watchdog.log"
armed

# A dry run does all but the cover: stock PID 1, still disarmed.
e2e dry-run
grep -q dry_run "$out/early-hook.log"
test ! -s "$out/cover" && test ! -e "$out/early-init.log"
grep -q 'real pid=1' "$out/real-ran"
grep -q booted "$out/early-watchdog.log"
disarmed

# A missing binary never covers systemd: stock boot, still disarmed.
e2e missing-binary
grep -q watchdog_alias_failed "$out/early-hook.log"
grep -q 'real pid=1' "$out/real-ran"
! grep -q ' /usr/lib/systemd/systemd ' "$out/mounts"
disarmed

# A corrupt policy fails open into real init with no masks.
e2e bad-policy
grep -q policy_error "$out/early-init.log"
grep -q 'real pid=1' "$out/real-ran"
test ! -s "$out/mask"
disarmed

printf 'handoff, fail-open, one-shot and persistent payload integration tests passed\n'
