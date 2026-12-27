#!/usr/bin/env bash
# Install and control the XKB early-boot hook (docs/early-boot-migration-plan.md).
#
#   TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh <command>
#
#   check      firmware build and boot-script hashes, current state; no changes
#   install    stage tv-early-init and the handoff payload; does not arm
#   probe      run the wrapper from the hook's mounts, in a private mount
#              namespace; `dry-run`, `arm` and `persist` do this first
#   dry-run    arm the next boot only, without covering systemd: tests the hook,
#              its timing and the watchdog; the boot itself stays stock
#   arm        arm the next boot only (one-shot)
#   persist    arm every boot: each boot disarms itself before its first mount
#              and the watchdog re-arms only after the boot is proven good
#   disable    stop file + stock cache value + no persistence
#   enable     remove the stop file (does not arm)
#   status     state and the last evidence lines
#   uninstall  disable, then remove /opt/tv-suite/early
#
# Build first: bins/tv-early-init/build-armv7.sh. Nothing here reboots.
set -euo pipefail

TV_HOST=${TV_HOST:?set TV_HOST=root@your-tv (refusing to guess a target)}
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
BINARY=$ROOT/bins/tv-early-init/out/tv-early-init
PAYLOAD=$ROOT/rooting/payloads/early/xkb-handoff-once.sh
command=${1:-}

# Everything the hook relies on, per analysed firmware build
# (research/re/early-boot-hook-analysis.md). Another build must be
# re-analysed, not just re-hashed.
remote_prelude='
set -eu
E=/opt/tv-suite/early
CACHE=/var/lib/xkb/cache_version.txt
STOP=/opt/tv-suite/early-disabled
ARMED_VALUE="0'"'"'; . /opt/tv-suite/early/xkb-handoff-once.sh; _current_keymap_version=\$_current_build_version; #"
die() { echo "deploy: $*" >&2; exit 1; }
check_firmware() {
    build=$(sed -n "s/^BUILD_ID=//p" /etc/tizen-release)
    case "$build" in
    T-PTMDEUC-REL-202602250226) # tv-living, Tizen 6.5
        wrapper=89233df62dddb504e68763ecc35f1c94e1b4b4944779851ec6865efa8c941ce8
        enlightenment=7590da178538741f632759dc3190bbcc1e2791285c3ecbefcfc8ce24531bc4b4
        systemd=9612760e05c77967f53e89c523781280e93b65fa4371818b4f313607633f8eca ;;
    T-RSLMFWWC-0090-REL-202608271949) # tv-bureau, Tizen 9
        wrapper=97e6703e41b12c7845670712c69cfb2229af035c9837d18c7834bad19b500fe2
        enlightenment=a62d921395ae22debaad50798c3d42de48a7a77b76a0db782aa10c4998d2f376
        systemd=d7dc5807d476800d68a9ef8eac5d650627070911f80f2232a828320f3c058147 ;;
    *) die "firmware build not analysed: $build" ;;
    esac
    while read -r sum path; do
        [ "$(sha256sum "$path" | cut -d " " -f 1)" = "$sum" ] || die "changed: $path"
    done <<HASHES
$wrapper /usr/sbin/init.wrapper
c321a14f57bcbd24efce6aad22e71de2225c1f53fb0338b63d635d65f0d0f258 /usr/bin/keymap_update.sh
$enlightenment /usr/bin/run_enlightenment.sh
$systemd /usr/lib/systemd/systemd
HASHES
}
cache_state() {
    if grep -q "/opt/tv-suite/early/" "$CACHE"; then echo armed
    elif [ -f "$E/cache_version.orig" ] && [ "$(cat "$CACHE")" = "$(cat "$E/cache_version.orig")" ]; then echo stock
    else echo unknown; fi
}
# Same order as the hook: copy beside, rename over, verify.
write_cache() {
    cp "$1" "$CACHE.tv-early" && chmod 644 "$CACHE.tv-early" && mv -f "$CACHE.tv-early" "$CACHE" &&
        [ "$(cat "$CACHE")" = "$(cat "$1")" ] && sync || die "cache write failed"
}
installed() {
    for file in tv-early-init xkb-handoff-once.sh cache_version.orig cache_version.armed; do
        [ -s "$E/$file" ] || die "not installed ($E/$file missing); run install"
    done
}
# PID 1 dies if it cannot exec the cover, so run the wrapper from the same two
# mounts first. Outside PID 1 it only prints its usage.
probe() {
    unshare -m --propagation private /bin/sh -c "
        mount -t tmpfs tmpfs /run/tv-suite && : > /run/tv-suite/tv-early-init &&
        mount -o bind,ro $E/tv-early-init /run/tv-suite/tv-early-init &&
        mount --bind /run/tv-suite/tv-early-init /usr/lib/systemd/systemd &&
        /run/tv-suite/tv-early-init 2>&1 | grep -q ^usage:.tv-early-init &&
        /usr/lib/systemd/systemd 2>&1 | grep -q ^usage:.tv-early-init" ||
        die "this TV does not run the wrapper from the hook'"'"'s mounts"
}
'

remote() {
    ssh -o BatchMode=yes -o ConnectTimeout=10 "$TV_HOST" "bash -s" <<<"$remote_prelude
$1"
}

upload() {
    ssh -o BatchMode=yes -o ConnectTimeout=10 "$TV_HOST" \
        "set -e; cat > '$2.new'; chmod $3 '$2.new'; [ \"\$(sha256sum '$2.new' | cut -d ' ' -f 1)\" = $(shasum -a 256 "$1" | cut -d ' ' -f 1) ]" <"$1"
}

case "$command" in
check)
    remote '
check_firmware; echo "firmware: ok"
echo "cache: $(cache_state 2>/dev/null || echo unknown)"
for file in tv-early-init xkb-handoff-once.sh cache_version.orig cache_version.armed persistent dry-run; do
    if [ -e "$E/$file" ]; then echo "present: $file"; fi
done
if [ -e "$STOP" ]; then echo "stop file: present"; fi'
    ;;
install)
    [ -s "$BINARY" ] || { echo "deploy: build $BINARY first" >&2; exit 1; }
    remote 'check_firmware; mkdir -p "$E"; chown root:root "$E"; chmod 0700 "$E"'
    upload "$BINARY" /opt/tv-suite/early/tv-early-init 0700
    upload "$PAYLOAD" /opt/tv-suite/early/xkb-handoff-once.sh 0600
    remote '
# Renames are last: an interrupted install leaves the previous files whole.
chsmack -a System::Tools "$E/tv-early-init.new"
mv -f "$E/tv-early-init.new" "$E/tv-early-init"
mv -f "$E/xkb-handoff-once.sh.new" "$E/xkb-handoff-once.sh"
if [ ! -s "$E/cache_version.orig" ]; then
    grep -q "/opt/tv-suite/" "$CACHE" && die "cache is armed but no saved stock value exists"
    cp -p "$CACHE" "$E/cache_version.orig.new" && mv -f "$E/cache_version.orig.new" "$E/cache_version.orig"
fi
printf "%s\n" "$ARMED_VALUE" > "$E/cache_version.armed.new" && mv -f "$E/cache_version.armed.new" "$E/cache_version.armed"
chown root:root "$E"/*; chmod 0600 "$E"/*; chmod 0700 "$E/tv-early-init"
sync; echo "installed; cache: $(cache_state)"'
    ;;
probe)
    remote 'check_firmware; installed; probe; echo "probe: ok"'
    ;;
dry-run | arm | persist)
    remote "mode=$command"'
check_firmware; installed; probe
[ -e "$STOP" ] && die "stop file present; run enable first"
rm -f "$E/persistent" "$E/dry-run"
case "$mode" in
persist) : > "$E/persistent"; chmod 0600 "$E/persistent" ;;
dry-run) : > "$E/dry-run"; chmod 0600 "$E/dry-run" ;;
esac
write_cache "$E/cache_version.armed"
echo "armed ($mode); reboot to apply"'
    ;;
disable)
    remote '
: > "$STOP"; chmod 0600 "$STOP"; rm -f "$E/persistent" "$E/dry-run"
[ -s "$E/cache_version.orig" ] && write_cache "$E/cache_version.orig"
echo "disabled; cache: $(cache_state)"'
    ;;
enable)
    remote 'rm -f "$STOP"; echo "stop file removed; cache: $(cache_state)"'
    ;;
status)
    remote '
echo "cache: $(cache_state)  persistent: $([ -e "$E/persistent" ] && echo yes || echo no)  stop file: $([ -e "$STOP" ] && echo yes || echo no)"
echo "boot: $(cat /proc/sys/kernel/random/boot_id)"
for log in early-hook.log early-init.log early-watchdog.log; do
    echo "== $log"; tail -n 4 "/opt/tv-suite/var/$log" 2>/dev/null || true
done'
    ;;
uninstall)
    remote '
[ -s "$E/cache_version.orig" ] && write_cache "$E/cache_version.orig"
[ "$(cache_state)" = armed ] && die "cache still armed; not removing files"
rm -rf "$E" "$STOP"; echo "uninstalled (evidence logs in /opt/tv-suite/var kept)"'
    ;;
*)
    sed -n '2,20p' "$0" >&2
    exit 2
    ;;
esac
