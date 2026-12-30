# Sourced by the XKB cache-version eval (/bin/sh is bash); no shebang is
# intentional. Every boot restores the stock cache value *before* its first
# mount, so the next boot is stock whatever happens below. With
# /opt/tv-suite/early/persistent, the watchdog arms the next boot again, but
# only once this one is proven good. Never `exit` here: this runs inside
# keymap_update.sh. No masks unless the policy file exists.
_tve_handoff() {
    _tve_e=/opt/tv-suite/early
    _tve_v=/var/lib/xkb/cache_version.txt
    _tve_real=/run/tv-suite/systemd.real
    _tve_wd=/run/tv-suite/tv-early-init
    _tve_sd=/usr/lib/systemd/systemd
    [ -e /opt/tv-suite/early-disabled ] && return 0
    /usr/bin/mkdir -p /opt/tv-suite/var /run/tv-suite || return 0
    # Persistent mode appends every boot: keep one 64 KiB generation.
    for _tve_i in early-hook.log early-init.log early-watchdog.log early-watchdog.out; do
        [ "$(/usr/bin/stat -c %s "/opt/tv-suite/var/$_tve_i" 2>/dev/null || echo 0)" -gt 65536 ] &&
            /usr/bin/mv -f "/opt/tv-suite/var/$_tve_i" "/opt/tv-suite/var/$_tve_i.1"
    done
    # Uptime, not date: the wall clock is still unset this early.
    _tve_log() {
        read -r _tve_up _ < /proc/uptime
        /usr/bin/printf '%s %s\n' "$_tve_up" "$*" >> /opt/tv-suite/var/early-hook.log
    }
    _tve_log "hook pid=$$ label=$(/usr/bin/cat /proc/self/attr/current 2>/dev/null)" \
        "pid1_label=$(/usr/bin/cat /proc/1/attr/current 2>/dev/null)" \
        "boot_id=$(/usr/bin/cat /proc/sys/kernel/random/boot_id)"

    # 1. One-shot disarm, verified, before any mount.
    /usr/bin/cp "$_tve_e/cache_version.orig" "$_tve_v.tv-early" &&
        /usr/bin/chmod 644 "$_tve_v.tv-early" &&
        /usr/bin/mv -f "$_tve_v.tv-early" "$_tve_v" &&
        [ "$(/usr/bin/cat "$_tve_v")" = "$(/usr/bin/cat "$_tve_e/cache_version.orig")" ] &&
        /usr/bin/sync || { _tve_log disarm_failed; return 0; }

    # 2. Real-init alias, verified to be the stock inode. Private: / is shared,
    #    so the cover mounted over its source below would propagate onto it.
    { : > "$_tve_real" && /usr/bin/mount --bind "$_tve_sd" "$_tve_real" &&
        /usr/bin/mount --make-private "$_tve_real" &&
        [ "$_tve_real" -ef "$_tve_sd" ]; } ||
        { _tve_log alias_failed; /usr/bin/umount -l "$_tve_real" 2>/dev/null; return 0; }

    # 3. Independent watchdog from a UEP-exempt /run alias of the labelled
    #    binary. Read-only: Tizen 9 runs no unsigned ELF from a writable mount.
    #    Proceed only once it reports that it started.
    { : > "$_tve_wd" && /usr/bin/mount -o bind,ro "$_tve_e/tv-early-init" "$_tve_wd"; } ||
        { _tve_log watchdog_alias_failed; return 0; }
    if [ -e "$_tve_e/persistent" ]; then
        "$_tve_wd" watchdog --rearm "$_tve_e/cache_version.armed" "$_tve_v" \
            </dev/null >>/opt/tv-suite/var/early-watchdog.out 2>&1 &
    else
        "$_tve_wd" watchdog </dev/null >>/opt/tv-suite/var/early-watchdog.out 2>&1 &
    fi
    for _tve_i in 1 2 3 4 5 6 7 8 9 10; do
        [ -e /run/tv-suite/early-watchdog ] && break
        /usr/bin/sleep 0.05
    done
    [ -e /run/tv-suite/early-watchdog ] || { _tve_log watchdog_failed; return 0; }

    # A dry run stops here: everything but the cover, so PID 1 stays stock.
    [ -e "$_tve_e/dry-run" ] && { _tve_log dry_run; return 0; }

    # 4. Cover. PID 1 now execs the wrapper, which always ends in real systemd
    #    or a reboot; the watchdog covers a hang. Bound from the alias, so it is
    #    read-only from the start: PID 1 can exec it at any moment. Should that
    #    exec fail, init.wrapper exits and the kernel panics: reboot (into the
    #    stock boot armed above) instead of hanging, the TVs' default.
    { echo 5 > /proc/sys/kernel/panic; } 2>/dev/null
    /usr/bin/mount --bind "$_tve_wd" "$_tve_sd" || { _tve_log cover_failed; return 0; }

    # 5. Late: PID 1 already runs stock systemd. Drop the cover so a later
    #    daemon-reexec does not run the wrapper.
    if [ /proc/1/exe -ef "$_tve_real" ]; then
        /usr/bin/umount -l "$_tve_sd"
        _tve_log late
    else
        _tve_log armed "pid1_exe=$(/usr/bin/readlink /proc/1/exe 2>&1)" \
            "pid1_id=$(/usr/bin/stat -L -c %d:%i /proc/1/exe 2>&1)" \
            "real_id=$(/usr/bin/stat -L -c %d:%i "$_tve_real" 2>&1)"
    fi
}
_tve_handoff
unset -f _tve_handoff _tve_log
unset _tve_e _tve_v _tve_real _tve_wd _tve_sd _tve_i _tve_up
true
