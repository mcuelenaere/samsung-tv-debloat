# Early boot-hook analysis — S95B/PontusM

*Offline analysis of `T-PTMDEUC-REL-202602250226`, 2026-11-29.*

## Scope and acquisition

The live root filesystem is `/dev/mmcblk0p19`, 1,782,579,200 bytes, mounted as
VDFS read-only. It was copied directly over root SSH without changing the TV.
The local copy and an independently computed device-side hash are both:

```
1e36a8a9b63504209402c4ee6c389b36a8dcf031c1353137a714061c16e9c349
```

The image identifies itself as `VDFS2007`, volume tools `1.56-211108`, created
2026-02-25. A file-level `--one-file-system` archive supplied an immediate
56,178-file view. SMACK denied four paths in that convenience view; a ported
`HinTak/vdfs-tools` unpacker then extracted the raw partition into a
Linux-native volume: **56,352 regular files and 2,591 symlinks**. All five
critical evidence files, including `init.wrapper`, both eval-bearing scripts,
and the system-update generator, have identical hashes in the raw-VDFS and tar
views. The host untar refused only special device nodes and some restrictive
metadata; the Linux-native extraction is the authoritative complete view. The
raw image and extracted files are analysis artifacts, not repository content.

This audit addresses the backlog item “boot before Samsung's services.” The
previous persistence inventory compared direct `ExecStart` paths. It did not
follow pre-systemd helper scripts or writable values interpreted by `eval`.

Key evidence-file SHA-256 values from the readable view are:

```
89233df62dddb504e68763ecc35f1c94e1b4b4944779851ec6865efa8c941ce8  usr/sbin/init.wrapper
c321a14f57bcbd24efce6aad22e71de2225c1f53fb0338b63d635d65f0d0f258  usr/bin/keymap_update.sh
7590da178538741f632759dc3190bbcc1e2791285c3ecbefcfc8ce24531bc4b4  usr/bin/run_enlightenment.sh
5008f8fa5379c11f48752af0829033e151ed5340ce560d76c49cf831008c5685  etc/profile.d/fontcache.sh
```

## Result

Two persistent writable inputs reach root shell `eval` before PID 1 executes
systemd. The **XKB cache-version path is the shortest and most useful**. These
are real code-execution primitives, not data-only configuration knobs. Their
callers run in background children, however, so a cold-boot ordering test is
still required before calling them a race-free replacement for AT-HUB.

## 1. XKB cache version: preferred candidate

### Exact call and data flow

Normal boot executes:

```
/usr/sbin/init.wrapper:79
  /usr/bin/run_enlightenment.sh &
    :41  echo System > /proc/self/attr/current
    :44  /usr/bin/keymap_update.sh
```

`keymap_update.sh` then does:

```sh
KEYMAP_CACHE_FILE_PATH="/var/lib/xkb/"
KEYMAP_CACHE_VERSION_FILE="${KEYMAP_CACHE_FILE_PATH}cache_version.txt"
...
_tizen_keymap_version=`cat ${KEYMAP_CACHE_VERSION_FILE}`
...
eval "$1='${_tizen_keymap_version}'"    # line 26
```

`/var` is a rootfs symlink to `/opt/var`, so
`/var/lib/xkb/cache_version.txt` is persistent writable input. `/run` has
already been mounted (`init.wrapper:44`) and SMACK initialized (`:55`). The
helper runs before `exec /usr/lib/systemd/systemd` (`:87-89`).

After the SMACK label change, the process still has `rwxat` on both
`System::Run` and `System::Shared` (`default-ac-domains:5-6`). UID 0 plus these
rules is sufficient to create `/run/systemd/system` masks and read a root-owned
script from `/opt`.

### Injection and persistence

A value of this form runs an early script and leaves the cache-version comparison
equal, preventing the stock maintenance branch from replacing the input:

```sh
0'; . /opt/tv-suite/early-boot.sh; _current_keymap_version=$_current_build_version; #
```

The sourced script must be idempotent and return rather than `exit`. This is a
shell-evaluation path, not execution of an unsigned script as Bash's positional
argument, so the previously reverse-engineered Bash script-argument UEP check is
not the relevant gate.

An offline shell proof reproducing the exact `eval` quoting executed a harmless
`touch` payload and retained the expected version assignment. No ARM binary or
TV code was run for that proof.

## 2. Fontconfig cache version: independent second path

`init.wrapper:78` starts the fastboot script before systemd. Its
`launchpad-process-pool.sh` and `launch_splash.sh` children source
`/etc/profile`, which sources `/etc/profile.d/fontcache.sh`. That file reads:

```sh
FONT_CACHE_VERSION_FILE="/opt/var/cache/fontconfig/font.versionstamp"
...
_cache_version=`cat ${FONT_CACHE_VERSION_FILE}`"-"
...
eval "$1='${_cache_version}'"           # line 26
```

A payload can similarly invoke an idempotent early script and assign
`_current_cache_version=$_current_font_version` afterward to avoid the cache
cleanup branch. The launchpad path also runs `mount --make-rshared /` before
sourcing the profile, useful for later mount propagation but not required for
injection.

The XKB path reaches its `eval` through fewer commands and is therefore the
better first validation candidate.

## Using the primitive before systemd's initial transaction

Two approaches are possible:

1. **Direct staging:** the sourced script creates
   `/run/systemd/system/<unit> -> /dev/null` symlinks and any wanted suite units
   before the parent execs systemd.
2. **Exec handoff (preferred):** the early child only bind-mounts the real
   systemd into `/run` and a small fail-open ARM wrapper over
   `/usr/lib/systemd/systemd`. The wrapper runs as PID 1, stages all masks,
   lazily unmounts the covered path, and execs the real systemd. This removes
   the policy work from the early child's critical section.

The exec handoff was tested in an isolated Linux PID namespace. The wrapper
ran, used `umount2(..., MNT_DETACH)`, and the real init executed as PID 1.
Ordinary `umount` failed while the wrapper was executing and must not be used.

Neither approach requires `systemctl` before PID 1. Runtime masks are ordinary
symlinks in `/run/systemd/system`, which is already in this firmware's unit
search path.

## Ordering boundary

`init.wrapper` starts both fastboot and `run_enlightenment.sh` with `&`. PID 1
then starts `psa_mount.sh` in the background, runs
`gstreamer-registry-copy.sh`, sleeps 0.5 seconds, and execs systemd. The XKB
child has a practical opportunity to perform the two handoff mounts before that
exec, and exec handoff means no further early-child work is time-critical.
Static analysis does **not** prove a scheduler-independent happens-before edge
for those two mounts.

A proposed `kill -STOP 1` synchronization mechanism was explicitly rejected.
A disposable Linux PID-namespace test showed PID 1 continuing despite a
successful `kill -STOP 1`; PID-1 signal semantics cannot provide the guarantee.

The next validation should therefore use a harmless marker wrapper and one
coordinated cold boot. Success means the wrapper ran as PID 1, the real systemd
continued as PID 1, and selected Samsung units never entered an active state.
Do not deploy this as a boot-critical persistence change based only on the
offline result.

## Paths investigated and rejected

- **JBM (`/opt/data/BM/JBM/sys/init/jbm_init.sh`):** `bm_init.sh` can execute it
  synchronously before systemd, but only after `/proc/tztv-bootmode/bm_ew` and
  an EarlyWarning mode node pass. The module exposes proc show/open operations,
  not a writable userspace control for those gates. Creating the two `/opt`
  files alone does not select this path on a normal boot.
- **PID-1 generators:** only `systemd-dbus1-generator`,
  `systemd-hal-firmware-generator`, and `systemd-system-update-generator` are
  installed. Their fixed inputs and the rootfs symlink census did not reveal a
  persistent writable generator input. The D-Bus generator reads rootfs service
  directories; the system-update generator checks `/system-update`.
- **`/tmp/special_boot.env`:** sourced by fastboot/Enlightenment, but tmpfs is
  fresh and the only writer found is the standalone-update path. It is not a
  persistent normal-boot source.
- **`/opt/tizen-mobile-ui-sh`:** used as an `EnvironmentFile`, not sourced by
  pre-PID-1 `run_enlightenment.sh`. It is not an equivalent shell-code hook.
- **`tizen-system-env.service`:** sources `/etc/profile`, but it is already a
  service in systemd's initial transaction, not a pre-transaction generator.
- **Direct mount/SMACK/GStreamer scripts:** writable files are read, copied, or
  queried, but no additional persistent-input execution sink was found in their
  normal-boot paths.

## Standalone updates remain separate

Both candidates run after `init.wrapper` has selected `otn2.0`/`otm` and after
the update-mode entry points. They do not close the documented standalone
update hole. `/mnt/systemrw/org.tizen.tv.swu/data/tv/STANDALONE` and staged
update state need persistent prevention/cleanup independent of the normal-boot
hook.

## Consequences for tv-blockd

If cold-boot validation succeeds, the XKB hook can replace the current late
boot-policy installation with pre-transaction masks. `tv-blockd` would remain
useful for UI toggles, undo, configuration changes, dynamic mount namespaces,
and drift detection, but stop/kill/reopen work would become fallback behavior
instead of the primary boot mechanism. UEP `/run` aliases, TizenTube patching,
and post-boot namespace discovery are independent problems and do not disappear
by moving earlier.
