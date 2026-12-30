#!/usr/bin/env bash
# Container PID 1 for handoff-docker.sh: installs the one-shot XKB payload at
# its real TV paths, then mirrors init.wrapper (background keymap eval, short
# delay, exec systemd). Never run on a host or TV.
set -eu
# The TV's propagation: / is shared and /run is its own tmpfs, so a bind
# alias under /run is a slave of / and receives mounts made over its source.
mount --make-rshared /
mount -t tmpfs tmpfs /run
bin=/src/target/early-init/host-test
mkdir -p /opt/tv-suite/early /opt/tv-suite/etc /usr/lib/systemd /var/lib/xkb
cp "$bin/tv-early-init" /src/rooting/payloads/early/xkb-handoff-once.sh /opt/tv-suite/early/
cp "$bin/real-init" /usr/lib/systemd/systemd
echo 20260224_181045 > /opt/tv-suite/early/cache_version.orig
echo "0'; . /opt/tv-suite/early/xkb-handoff-once.sh; _current_keymap_version=\$_current_build_version; #" \
    > /opt/tv-suite/early/cache_version.armed
cp /opt/tv-suite/early/cache_version.armed /var/lib/xkb/cache_version.txt
ln -s /run/booted /run/at-hub-boot.log

hook_delay=0 no_exec=
case $CASE in
    handoff)
        printf 'mask dlogutil.service\nhosts\n' > /opt/tv-suite/etc/early-policy
        printf '# managed by tv-blockd\n127.0.0.1 localhost\n0.0.0.0 early.example\n' \
            > /opt/tv-suite/var/hosts-early
        ;;
    late) hook_delay=1.5 ;;
    disarm-fail) rm /opt/tv-suite/early/cache_version.orig ;;
    stop) touch /opt/tv-suite/early-disabled ;;
    # The wrapper itself blocks as PID 1 (reading a policy that never ends).
    hang) mkfifo /opt/tv-suite/etc/early-policy ;;
    persistent) touch /opt/tv-suite/early/persistent ;;
    persistent-hang) touch /opt/tv-suite/early/persistent; mkfifo /opt/tv-suite/etc/early-policy ;;
    # Stock init that never passes through the cover, on a boot that completes:
    # not a hang, so no reboot, and a good boot re-arms.
    bypass) touch /opt/tv-suite/early/persistent /run/booted; no_exec=1 ;;
    dry-run) touch /opt/tv-suite/early/dry-run ;;
    missing-binary) rm /opt/tv-suite/early/tv-early-init ;;
    bad-policy) echo 'mask ../escape.service' > /opt/tv-suite/etc/early-policy ;;
esac

export WORK=/run
export COLLECT='
    v=/opt/tv-suite/var
    cp /run/real-ran /var/lib/xkb/cache_version.txt $v/
    grep -E " /usr/lib/systemd/systemd | /run/tv-suite/" /proc/self/mountinfo > $v/mounts
    readlink /run/systemd/system/dlogutil.service > $v/mask
    test -e /run/tv-suite/early-handoff && touch $v/handoff-marker
    cp /etc/hosts $v/etc-hosts-early
    cp /run/tv-suite/early-init.trace $v/ 2>/dev/null
    # tv-blockd rewrites its file in place; the early bind must follow.
    printf "# managed by tv-blockd\n0.0.0.0 late.example\n" > /run/tv-suite/hosts 2>/dev/null &&
        cp /etc/hosts $v/etc-hosts-late
    true'

# keymap_update.sh, reduced to the eval that consumes the cache value.
(
    set +eu
    sleep "$hook_delay"
    _tizen_keymap_version=$(cat /var/lib/xkb/cache_version.txt)
    _current_build_version=20260224_181045
    eval "_current_keymap_version='${_tizen_keymap_version}'"
    echo "keymap=$_current_keymap_version" >> /opt/tv-suite/var/keymap.out
) &
sleep 0.5
# The mount PID 1 is about to exec.
grep ' /usr/lib/systemd/systemd ' /proc/self/mountinfo > /opt/tv-suite/var/cover || true
[ -n "$no_exec" ] && exec sleep 20
# init.wrapper passes no args; daemon-reexec does. Prove they are forwarded.
exec /usr/lib/systemd/systemd --system --deserialize 7
