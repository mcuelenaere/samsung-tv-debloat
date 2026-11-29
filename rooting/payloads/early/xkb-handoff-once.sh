# Sourced by the XKB cache-version eval (/bin/sh is bash); no shebang is
# intentional. One-shot handoff test: restores the stock cache value *before*
# its first mount, so the next boot is stock whatever happens below. Never
# `exit` here: this runs inside keymap_update.sh. No masks unless the policy
# file exists.
_tve_handoff() {
    _tve_e=/opt/tv-suite/early
    _tve_v=/var/lib/xkb/cache_version.txt
    _tve_real=/run/tv-suite/systemd.real
    _tve_wd=/run/tv-suite/tv-early-init
    _tve_sd=/usr/lib/systemd/systemd
    [ -e /opt/tv-suite/early-disabled ] && return 0
    /usr/bin/mkdir -p /opt/tv-suite/var /run/tv-suite || return 0
    _tve_log() {
        /usr/bin/printf '%s %s\n' "$(/usr/bin/date +%s)" "$*" >> /opt/tv-suite/var/early-hook.log
    }
    _tve_log "hook pid=$$ label=$(/usr/bin/cat /proc/self/attr/current 2>/dev/null)" \
        "pid1_label=$(/usr/bin/cat /proc/1/attr/current 2>/dev/null)" \
        "boot_id=$(/usr/bin/cat /proc/sys/kernel/random/boot_id)"

    # 1. One-shot disarm, verified, before any mount.
    /usr/bin/cp "$_tve_e/cache_version.orig" "$_tve_v.tv-early" &&
        /usr/bin/mv -f "$_tve_v.tv-early" "$_tve_v" &&
        [ "$(/usr/bin/cat "$_tve_v")" = "$(/usr/bin/cat "$_tve_e/cache_version.orig")" ] &&
        /usr/bin/sync || { _tve_log disarm_failed; return 0; }

    # 2. Real-init alias, verified to be the stock inode.
    { : > "$_tve_real" && /usr/bin/mount --bind "$_tve_sd" "$_tve_real" &&
        [ "$_tve_real" -ef "$_tve_sd" ]; } ||
        { _tve_log alias_failed; /usr/bin/umount -l "$_tve_real" 2>/dev/null; return 0; }

    # 3. Independent watchdog from a UEP-exempt /run alias of the labelled
    #    binary. Proceed only once it reports that it started.
    { : > "$_tve_wd" && /usr/bin/mount --bind "$_tve_e/tv-early-init" "$_tve_wd"; } ||
        { _tve_log watchdog_alias_failed; return 0; }
    "$_tve_wd" watchdog </dev/null >>/opt/tv-suite/var/early-watchdog.out 2>&1 &
    for _tve_i in 1 2 3 4 5 6 7 8 9 10; do
        [ -e /run/tv-suite/early-watchdog ] && break
        /usr/bin/sleep 0.05
    done
    [ -e /run/tv-suite/early-watchdog ] || { _tve_log watchdog_failed; return 0; }

    # 4. Cover. PID 1 now execs the wrapper, which always ends in real systemd
    #    or a reboot; the watchdog covers a hang.
    /usr/bin/mount --bind "$_tve_e/tv-early-init" "$_tve_sd" || { _tve_log cover_failed; return 0; }

    # 5. Late: PID 1 already runs stock systemd. Drop the cover so a later
    #    daemon-reexec does not run the wrapper.
    if [ /proc/1/exe -ef "$_tve_real" ]; then
        /usr/bin/umount -l "$_tve_sd"
        _tve_log late
    else
        _tve_log armed
    fi
}
_tve_handoff
unset -f _tve_handoff _tve_log
unset _tve_e _tve_v _tve_real _tve_wd _tve_sd _tve_i
true
