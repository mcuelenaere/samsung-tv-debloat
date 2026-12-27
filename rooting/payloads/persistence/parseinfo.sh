#!/usr/bin/gawk -f
# ─────────────────────────────────────────────────────────────────────────────
# Root boot hook for /opt/etc/parseinfo.sh (run by AT-HUB.service)
#
#   AT-HUB.service:
#     ExecStart=/opt/etc/parseinfo.sh &      # no User=  -> root
#     WantedBy=starter.target                # runs every boot
#
# WHAT IT DOES
#   1. Reproduces the stock behaviour exactly (writes __<BUILD>__<MODEL> to
#      /proc/target_version) so nothing downstream notices the swap.
#   2. If the root-only stop file exists, logs that optional services are
#      disabled and exits without touching systemd.
#   3. Mounts the suite's program directories read-only under /run/opt (see
#      mounts below). `tv setup` runs only this step, as `parseinfo.sh mounts`.
#   4. Copies every *.service file from the root-only /opt/tv-units directory
#      into the runtime systemd unit path (/run/systemd/system) and starts each
#      one independently. systemd resolves newly written units on demand over
#      D-Bus (StartUnit/LoadUnit), so NO full daemon-reload is needed.
#
# WHY GAWK (not bash, not a binary)
#   * systemd execs this file directly; the kernel #! handler runs the
#     interpreter named on line 1.
#   * A #!/bin/bash script on writable /opt is UEP-checked by *bash's* userspace
#     uep_verify() -> "[uep][bash] the file is NOT signed!!" + exit.
#     /usr/bin/gawk has no such check (it does not link libkUEPUser.so).
#   * A native ELF here would be an unsigned binary on VDFS (writable /opt) and
#     would face the kernel UEP gate. Avoid.
#
# /opt/tv-units MUST be root-owned, mode 0700, and not app-writable. It is a
# privileged extension point: a unit placed there runs as root at boot.
# ─────────────────────────────────────────────────────────────────────────────

# UEP refuses unsigned ELFs below /opt, not below /run. One mount per directory
# serves everything that runs from there: units, the TV suite app, `tv package`.
#
# Tizen 9 also needs the mount to be read-only, and `mount --bind` followed by
# a read-only remount is not enough: a process with a mount namespace of its
# own (each app, and the ones Samsung keeps ready for the next launch) gets the
# writable first state and never the remount. So the read-only mount is made
# where nothing follows it, and bound to its real place from there.
function mounts() {
    return system("umask 022; stage=/run/tv-mounts; rc=0; " \
        "mkdir -p $stage && mount --bind $stage $stage && mount --make-private $stage && " \
        "mkdir -p $stage/dir || exit 1; " \
        "for dir in tv-suite/bin tv-auth; do " \
        "  [ -d /opt/$dir ] || continue; " \
        "  grep -q \" /run/opt/$dir ro[, ]\" /proc/self/mountinfo && continue; " \
        "  mkdir -p /run/opt/$dir && mount --bind /opt/$dir $stage/dir && " \
        "    mount -o remount,bind,ro $stage/dir && mount --bind $stage/dir /run/opt/$dir || rc=1; " \
        "  umount $stage/dir 2>/dev/null; " \
        "done; " \
        "umount -l $stage; rmdir $stage/dir $stage; exit $rc")
}

BEGIN {
    if (ARGV[1] == "mounts") exit mounts()

    LOG = "/run/at-hub-boot.log"
    UNIT_DIR = "/opt/tv-units"
    STOP = "/opt/tv-units/disabled"
    ts = strftime("%Y-%m-%dT%H:%M:%S%z")

    system("mkdir -p /run/systemd/system")

    # ── (1) PRESERVE THE STOCK BEHAVIOUR EXACTLY ─────────────────────────────
    repo = ""; model = ""
    while ((getline line < "/etc/prd_info.ini") > 0) {
        sub(/\r$/, "", line)
        if (line ~ /^Build=/) {
            sub(/^Build=/, "", line); sub(/;.*/, "", line); repo = line
        } else if (line ~ /^Model=/) {
            sub(/^Model=/, "", line); sub(/;.*/, "", line); model = line
        }
    }
    close("/etc/prd_info.ini")

    printf "__%s__%s\n", repo, model > "/proc/target_version"
    close("/proc/target_version")
    printf "%s parseinfo: target_version=__%s__%s\n", ts, repo, model >> LOG
    close(LOG)

    # ── (2) OBEY THE ROOT-ONLY OPTIONAL-SERVICE STOP FILE ────────────────────
    # Stock target_version behaviour above always runs. The stop file can only
    # be created inside the root-owned 0700 /opt/tv-units directory.
    if (system("test -e " STOP) == 0) {
        printf "%s parseinfo: optional services disabled by %s\n", ts, STOP >> LOG
        close(LOG)
        exit 0
    }

    # ── (3) MAKE THE SUITE'S PROGRAMS RUNNABLE ───────────────────────────────
    # Before the units, which start slowly on a busy boot: Samsung's Home can
    # already launch the TV suite app by then.
    rc = mounts()
    printf "%s parseinfo: mounts rc=%d\n", ts, rc >> LOG
    close(LOG)

    # ── (4) STAGE AND START ALL ROOT-OWNED EXTRA UNITS ───────────────────────
    cmd = "rc=0; " \
          "for unit in " UNIT_DIR "/*.service; do " \
          "  [ -f \"$unit\" ] && [ ! -L \"$unit\" ] || continue; " \
          "  name=${unit##*/}; " \
          "  case \"$name\" in *.service) ;; *) echo '" ts " invalid unit name: $name' >> " LOG "; rc=1; continue ;; esac; " \
          "  if ! cp -f \"$unit\" \"/run/systemd/system/$name\" || ! chmod 0644 \"/run/systemd/system/$name\"; then " \
          "    echo '" ts " stage failed: $name' >> " LOG "; rc=1; continue; " \
          "  fi; " \
          "  if ! /usr/bin/systemctl start \"$name\"; then " \
          "    /usr/bin/systemctl daemon-reload; " \
          "    if ! /usr/bin/systemctl start \"$name\"; then " \
          "      echo '" ts " start failed: $name' >> " LOG "; rc=1; " \
          "    fi; " \
          "  fi; " \
          "done; " \
          "exit $rc"

    rc = system(cmd)
    printf "%s parseinfo: start units rc=%d\n", ts, rc >> LOG
    close(LOG)
}
