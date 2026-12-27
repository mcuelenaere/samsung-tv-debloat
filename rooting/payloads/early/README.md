# Early-boot validation payloads

See `docs/early-boot-migration-plan.md` and
`research/re/early-boot-hook-analysis.md` first. These assets are not installed
by setup and are not part of the production persistence path.

## XKB marker-only hook

`xkb-marker-hook.sh` is sourced by the XKB cache-version `eval`. It only appends
the current PID, parent PID, PID-1 executable, and boot ID to
`/opt/tv-suite/var/xkb-marker.log`. It does not mount anything, cover systemd,
install masks, or invoke `tv-early-init`.

The cache value used for the later coordinated test is:

```sh
0'; . /opt/tv-suite/early/xkb-marker-hook.sh; _current_keymap_version=$_current_build_version; #
```

Installation must preserve the original cache contents and metadata, install
this script as a root-owned non-app-writable file, and leave a rollback path.
The first test also requires an explicit coordinated reboot. Nothing in this
directory authorizes an unattended install or reboot.

After boot, inspect `xkb-marker.log`. `pid1_exe` not yet being systemd is the
expected pre-handoff evidence. Marker success alone does not validate exec
handoff, watchdog behavior, or pre-transaction masks.

The marker also records PID 1's and the hook's SMACK labels and whether
`/proc/1/exe` can be stat'ed from the hook. The handoff depends on both; resolve
them before any handoff test.

## One-shot handoff payload

`xkb-handoff-once.sh` is the separate, reviewed handoff payload (Phase 1 step
4). In order it:

1. does nothing if `/opt/tv-suite/early-disabled` exists;
2. restores `/opt/tv-suite/early/cache_version.orig` over the cache input with
   `cp` + `mv` and verifies the content, aborting before any mount on failure,
   so the next boot is stock whatever happens;
3. bind-mounts stock systemd to `/run/tv-suite/systemd.real` and verifies the
   inode;
4. starts `tv-early-init watchdog` from a read-only `/run/tv-suite` bind alias
   and waits for its `/run/tv-suite/early-watchdog` start file. With
   `/opt/tv-suite/early/dry-run` it stops here;
5. sets `kernel.panic` to 5 s, so that a PID 1 that cannot exec the wrapper
   reboots the TV instead of hanging it, and bind-mounts that alias over
   `/usr/lib/systemd/systemd`;
6. if PID 1 already runs stock systemd (late arrival), lazily unmounts the
   cover again so `daemon-reexec` cannot hit the wrapper.

Install layout it expects (root-owned, not app-writable):

```
/opt/tv-suite/early/xkb-handoff-once.sh   0644
/opt/tv-suite/early/tv-early-init         0755, chsmack -a System::Tools
/opt/tv-suite/early/cache_version.orig    exact copy of the stock cache input
/opt/tv-suite/etc/early-policy            absent for Phase 1 (no masks)
```

The cover is a bind of the `/opt` inode, not a tmpfs copy. A copy would take
`/run`'s transmuted `System::Run` label. Stock systemd is `System::Tools`, so
the copy would risk PID 1 failing to exec it, and `init.wrapper` exits PID 1
when that exec fails. The exec path is `/usr/lib/systemd/systemd`, which is
outside UEP's checked prefixes. Tizen 9 checks every path, but runs an unsigned
ELF from a read-only mount of vdfs. A bind of the read-only alias is read-only
from the start; a bind and a later remount would leave a moment in which PID 1
could not exec it.

`bins/tv-early-init/tests/handoff-docker.sh` runs this payload at its real paths
under a simulated `init.wrapper`. It covers handoff, late arrival, disarm
failure, the stop file, and a hung wrapper rebooted by the watchdog.

Do not turn the marker payload into a handoff by editing it in place.

## Installing and persistent mode

`deploy.sh` installs and controls everything over SSH. It never reboots.

```sh
bins/tv-early-init/build-armv7.sh
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh check
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh install
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh dry-run   # next boot: all but the cover
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh persist   # or `arm` for one boot
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh status
TV_HOST=root@tv-living.home rooting/payloads/early/deploy.sh disable   # back to stock boots
```

On a TV that has not done this before, go `dry-run`, then `arm`, then `persist`,
with a reboot and a look at `status` after each. `deploy.sh` only knows the two
firmware builds that were analysed: tv-living (Tizen 6.5) and tv-bureau
(Tizen 9). Before it arms anything it runs the wrapper from the same mounts in a
private namespace, and refuses if the TV does not execute it.

In persistent mode each boot still disarms itself before its first mount. The
watchdog re-arms the next boot only after the AT-HUB marker shows this one
succeeded. After any failed, hung or interrupted boot, the TV therefore boots
stock and stays stock until `persist` is run again. The
`/opt/tv-suite/early-disabled` stop file makes the hook do nothing at all.
