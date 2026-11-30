# Sourced by the XKB cache-version eval; no shebang is intentional.
# Marker-only validation: do not mount, mask, exec, or alter boot behavior here.
if [ ! -e /opt/tv-suite/early-disabled ]; then
    _tv_early_dir=/opt/tv-suite/var
    /usr/bin/mkdir -p "$_tv_early_dir"
    {
        /usr/bin/printf 'xkb_marker time=%s uptime=%s pid=%s ppid=%s\n' \
            "$(/usr/bin/date +%s)" "$(/usr/bin/cat /proc/uptime)" "$$" "$PPID"
        /usr/bin/printf 'pid1_exe=%s\n' "$(/usr/bin/readlink /proc/1/exe)"
        # The handoff needs PID 1 to exec a System::Tools-labelled cover and
        # the watchdog to stat /proc/1/exe from this context: record both.
        /usr/bin/printf 'pid1_label=%s hook_label=%s\n' \
            "$(/usr/bin/cat /proc/1/attr/current 2>/dev/null)" "$(/usr/bin/cat /proc/self/attr/current 2>/dev/null)"
        /usr/bin/printf 'pid1_exe_stat=%s systemd_stat=%s\n' \
            "$(/usr/bin/stat -L -c %d:%i /proc/1/exe 2>/dev/null)" \
            "$(/usr/bin/stat -L -c %d:%i /usr/lib/systemd/systemd 2>/dev/null)"
        /usr/bin/printf 'boot_id=%s\n' "$(/usr/bin/cat /proc/sys/kernel/random/boot_id)"
    } >> "$_tv_early_dir/xkb-marker.log"
    /usr/bin/sync
fi
unset _tv_early_dir
# Return successfully and leave the cache comparison untouched.
true
