# Early boot migration and recovery plan

*Targets: S95B/PontusM, `T-PTMDEUC-REL-202602250226` (tv-living), and LS32FM702,
`T-RSLMFWWC-0090-REL-202608271949` (tv-bureau, see "Tizen 9" below).*

Research: [`research/re/early-boot-hook-analysis.md`](../research/re/early-boot-hook-analysis.md).
Status: **Phases 1–5 done on the TV (2026-11-29). tv-living runs
persistent mode through `rooting/payloads/early/deploy.sh`. Every boot
disarms itself before its first mount, and the watchdog re-arms only after
the AT-HUB marker. Two cold boots (power cycles) tripped a watchdog false
alarm: the real-systemd alias picked up the cover through mount
propagation, so a late hook and the watchdog misread stock systemd (see
"Cold boot false alarm" below). Fixed; a warm boot and a power cycle then
both handed off with the full policy.
`deploy.sh disable` or the `/opt/tv-suite/early-disabled` stop file returns
the TV to stock boots.**

## Goal and boundaries

Use the XKB cache-version hook to install policy before systemd's initial
transaction, so blocked Samsung components never start. Keep AT-HUB and the
existing daemons as supervision and fallback. Do not move application patching,
network access, package management, or UI behavior into early boot.

The XKB path is primary. The fontconfig path is a research fallback, not a
second simultaneously enabled hook. Standalone `otn2.0`/`otm` update boots are
outside this mechanism and require separate persistent marker protection.

## Recovery contract

A boot-critical test must not rely on SSH, AT-HUB, systemd, networking, or a
working desktop for recovery.

### 1. Start without a boot-critical wrapper

The first on-TV check is marker-only. The XKB payload writes execution evidence
and returns. It does not bind-mount anything, cover systemd, install masks, or
run `tv-early-init`. This establishes the primitive without changing boot
behavior.

### 2. One-shot disarm before every handoff test

Before the early shell performs its first mount, it atomically restores the
original cache input and verifies that restoration. If disarming or verification
fails, it aborts without mounting. Therefore the next reboot uses the stock XKB
path even when the current handoff test fails. Persistent re-arming is allowed
only after repeated successful tests.

The original cache bytes, installer inputs, wrapper, policy, and a rollback
script are retained both on the TV and off-device. A separate root-only
`early-disabled` stop file prevents the early shell from doing any work when
present.

### 3. Independent watchdog for handoff tests

Before covering systemd, the early shell starts a separate static watchdog from
a UEP-exempt `/run` alias. The watchdog:

- shares no process, systemd, D-Bus, network, SSH, or UI dependency with the
  wrapper;
- waits for a short wrapper-handoff deadline and a longer known-good boot
  deadline. The short deadline reboots only when PID 1 is provably the
  wrapper (same inode as the watchdog binary); any other PID 1 gets the boot
  deadline;
- records timeout evidence on persistent storage where possible;
- invokes the kernel reboot syscall directly on timeout;
- is cancelled only after an existing stock boot marker proves that the normal
  system reached the expected state.

The exact deadlines come from measured stock boots with margin, not guesses.
The watchdog itself is host-tested for timeout, cancellation, missing markers,
and syscall failure. If the watchdog cannot be validated, no handoff test runs.

#### Measured stock boot timing

One read-only sample, cold boot of 2026-11-29 21:45 (boot ID `d782d8a4…`,
no suspend: `CLOCK_MONOTONIC` matched `/proc/uptime`):

| Event | Monotonic | Source |
|---|---|---|
| systemd starts as PID 1 | 1.20 s | `UserspaceTimestampMonotonic` |
| `AT-HUB.service` starts (`parseinfo.sh`) | 5.89 s | `ExecMainStartTimestampMonotonic` |
| `/run/at-hub-boot.log` last written | ≈12.05 s | mtime minus boot epoch |
| `parseinfo.sh` exits | 12.06 s | `ExecMainExitTimestampMonotonic` |
| systemd startup finished | 128.98 s | `FinishTimestampMonotonic` |

The XKB hook runs inside the window before the 1.20 s exec, which includes
`init.wrapper`'s 0.5 s sleep. The watchdog starts from the hook, so the
expected waits are under 1 s to real PID 1 and about 5–12 s to the AT-HUB
marker. The watchdog only checks that the marker exists, and the log's first
line is stamped about 5 s after boot. The current defaults keep more than 10×
margin: **15 s handoff, 180 s boot**. A too-short deadline turns a slow
but healthy boot into a reboot. One-shot disarm makes that harmless, but it
voids the test. Tighten only after more samples. The marker hook now logs
`/proc/uptime`, so each test boot adds one. `systemd-analyze` is not
installed and the journal is volatile, so earlier boots cannot be measured.

A second sample, from the step 3 marker boot (boot ID `b69a0272…`, triggered
with `reboot` over SSH), agrees: hook at 0.72 s, systemd at 1.24 s, AT-HUB
4.53–11.40 s, marker written at ≈11.35 s.

#### Step 3 marker result (2026-11-29)

Setup:
- The original cache value `20260224_181045\n` (mode 644, label `System`,
  mtime epoch 0.8) is kept at `/opt/tv-suite/early/cache_version.orig` and
  off-device.
- The hook was installed at `/opt/tv-suite/early/xkb-marker-hook.sh`.
- Before arming, the TV's own `keymap_update.sh` was run in a container with
  the injected value. It took the normal-boot branch and left the cache file
  and keymap files untouched.
- The hook was also sourced once on the TV from a `System`-labelled shell.

Boot evidence:

```
xkb_marker time=0 uptime=0.72 1.35 pid=185 ppid=182
pid1_exe=/usr/bin/bash
pid1_label=_ hook_label=System
pid1_exe_stat=45843:61904 systemd_stat=45843:4704
```

- The hook runs while PID 1 is still `init.wrapper` (bash), about 0.5 s before
  the systemd exec.
- PID 1's pre-systemd SMACK label is `_`. Every stock boot already has that
  label exec the `System::Tools`-labelled `/usr/lib/systemd/systemd`, so a
  cover labelled `System::Tools` matches what already works.
- The hook context can stat `/proc/1/exe`, so the late-arrival check works.
  Stat also works from `System` after systemd starts (checked separately), so
  the watchdog check works.
- Wall-clock time is still 0 at the hook, so evidence must use uptime and the
  boot ID.
- Home (Enlightenment) came up and SSH returned 20 s after `reboot`.
- After the run, the cache input was rewritten in place from the backup, with
  the same inode, mode, label and mtime.

#### Step 4 rehearsal without reboot (2026-11-29)

Setup:
- The ARMv7 `tv-early-init` (sha256 `6b119f16…`) is installed at
  `/opt/tv-suite/early/tv-early-init` with label `System::Tools`, the same as
  stock systemd.
- Every run used `capsh --drop=cap_sys_boot`, so no run could reboot the TV,
  and the boot ID did not change.
- Evidence is kept in `/opt/tv-suite/var/rehearsal/`.

Watchdog, run under label `System` from a `/run` bind alias:

| Run | Result |
|---|---|
| Cancel (real systemd + AT-HUB marker present) | `booted`, exit 0, immediately |
| Handoff timeout (`--real` missing, 2 s) | `RebootHandoffTimeout`, `reboot_syscall_failed EPERM`, exit 1 |
| Boot timeout (marker missing, 2 s) | `real_pid_detected`, then `RebootBootTimeout`, `EPERM`, exit 1 |

Wrapper handoff test mode under label `_`, matching pre-systemd PID 1:
- It ran from a bind cover of the labelled binary.
- It created a dummy `/dev/null` mask in the real `/run/systemd/system`. The
  mask got `System::Run` through transmute and was deleted straight after.
- It lazily detached the cover it was running from, with no `detach_error`.
- It exec'd `--real /usr/bin/true` (exit 0).
- **This answers the step 3 question: a `_`-labelled root process can create
  masks there.**

Not covered without a reboot:
- the payload's live bind over `/usr/lib/systemd/systemd`;
- running as real PID 1.

The handoff boot covers both.

#### Watchdog reboot acceptance (2026-11-29)

Setup:
- The cache was verified stock first.
- `tv-early-init watchdog` ran with full capabilities, under label `System`,
  from a `/run` bind alias.
- `--real` pointed at a missing path, with a 2 s handoff deadline.
- Evidence went to `/opt/tv-suite/var/rehearsal/wd-reboot.log`.

Result:

```
watchdog_start
handoff_last_exe Some("/usr/lib/systemd/systemd")
RebootHandoffTimeout
```

- There is no `reboot_syscall_failed` line. The TV rebooted through
  `reboot(2)` and SSH returned 21 s after launch with a new boot ID
  (`8cfe9303…`).
- The marker log did not grow, which confirms the stock boot.
- Third timing sample: systemd at 1.23 s, AT-HUB 5.60–11.75 s.
- **The watchdog is accepted for the handoff test.**

#### Step 4 one-shot handoff boot, no masks (2026-11-29)

Setup:
- `xkb-handoff-once.sh` (sha256 `628717b5…`) was installed.
- There was no `early-policy` file and no stop file.
- The cache was armed and the TV rebooted with `reboot` over SSH.
- The boot ID changed `8cfe9303…` → `35ce9f03…`, and SSH returned in about
  16 s.

Evidence (the wall clock is still 0–1 before systemd):

```
early-hook.log      0 hook pid=188 label=System pid1_label=_ ...
                    1 armed
early-init.log      1 policy masks=0 pid=1
                    1 handoff
early-watchdog.log  0 watchdog_start
                    1 real_pid_detected
                    1795990046 booted
```

State after boot:
- PID 1 runs the stock systemd inode (`45843:4704`) with label
  `System::Privileged`, and its cmdline is `/usr/lib/systemd/systemd`
  unchanged.
- `/proc/1/exe` reads `/run/tv-suite/systemd.real`, because the alias was
  the exec path. Anything that identifies PID 1 by exe path sees the alias.
- `/usr/lib/systemd/systemd` is no longer covered. Only the two
  `/run/tv-suite` aliases stay mounted until the next boot.
- The cache input is back to `20260224_181045`, still mode 644 and label
  `System`. It is a new inode, because the payload replaces it with `mv`.
- systemd started at 1.207 s (stock is 1.20–1.24 s); AT-HUB 5.50–10.87 s.
- Enlightenment came up, `tv-blockd`, `tv-patchd` and `tv-authd` are
  active, and the watchdog exited after `booted`.

**Phase 1 acceptance is met.** The primitive runs early, real systemd
continues as PID 1, and the watchdog and one-shot disarm were both shown
working on the TV before any policy was installed.

Failed units at 198 s match the stock boot's except for
`appbinary-manager.service`:
- On this boot it was bus-activated at 4.96 s. tv-blockd's update lock
  masked it and stopped it at 55 s after boot
  (`otn_lock: stopped ... appbinary-manager.service`).
- The stop then hit systemd's 90 s timeout and was killed with SIGKILL at
  104.5 s (`Result=timeout`).
- On the stock boot it was not running when tv-blockd masked it.

So this comes from the late-boot policy race that Phases 2–3 are meant to
close, not from the handoff. It is still a single sample, so it is not
proven unrelated.

Not yet exercised: `systemctl daemon-reexec` after a handoff (a Phase 2
check).

Open:
- Failed units on the stock boot (`8cfe9303…`, at 188 s uptime) match the
  marker boot's list taken at 1078 s, except `media-analytics-service`.
  That unit was not failed at 48 s on the marker boot either, so it fails
  late, not because of the hook. `aov-service`, `knox-browser`,
  `rct-service`, `vdca-update` and `systemd-udev-trigger` all fail on stock
  boots. The voice units and `adagent` come from tv-blockd's changes.

### 4. Fail-open wrapper

`tv-early-init` is a small static binary whose only jobs are policy setup and
exec. It never intentionally returns from PID 1. On every error it attempts to
lazy-unmount its cover with `MNT_DETACH` and exec the real systemd through a
prepared `/run` alias. A normal `umount` is insufficient while the wrapper is
executing. Late detection removes the cover so a later `daemon-reexec` cannot
accidentally invoke the wrapper.

### 5. Manual fallback

A hard power cycle remains the manual fallback; one-shot disarm makes the next
boot stock. Samsung USB/factory recovery is a destructive last resort, not the
primary recovery mechanism. No handoff test proceeds unless its watchdog has
been validated and the operator accepts that a hard power cycle may be needed.

## Phase 1 — harmless validation

1. Implement a small static ARMv7 `tv-early-init` and watchdog with host-side
   unit/integration tests.
2. Reproduce the exec handoff in an isolated Linux PID namespace, including
   `MNT_DETACH`, real init remaining PID 1, late arrival, failed policy, failed
   unmount, and watchdog timeout/cancellation.
3. On TV, use only the marker-only XKB payload. Record the hook's timestamp,
   `/proc/1/exe`, mount state, and boot ID, then return without changing the
   boot sequence.
4. Only after marker success and watchdog acceptance, run a one-shot handoff
   that records evidence but installs no masks. AT-HUB and every existing
   service remain unchanged.

Acceptance: the primitive runs early, real systemd continues as PID 1, and the
watchdog/disarm behavior is demonstrated before any policy is installed.

## Phase 2 — one mask

Use `dlogutil.service` as the pilot. The wrapper creates only
`/run/systemd/system/dlogutil.service -> /dev/null`. Verify `LoadState=masked`,
an empty process start timestamp, and that the process never existed during the
boot. Check Home, networking, SSH, the suite, option toggles, and
`daemon-reexec`. A failed or interrupted test must still boot normally.

### Phase 2 result (2026-11-29)

Setup:
- The policy is `/opt/tv-suite/etc/early-policy` (root, 0600, label
  `System::Privileged`) containing `mask dlogutil.service`.
- Before arming, the wrapper's test mode was run as label `_`. It read this
  file and wrote the mask into a scratch unit directory.
- The cache was then armed with `xkb-handoff-once.sh` and the TV rebooted
  (boot ID `689e6711…`).

Evidence: hook `armed`; wrapper `policy masks=1 pid=1` then `handoff`;
watchdog `real_pid_detected` then `booted`.
`/run/systemd/system/dlogutil.service -> /dev/null` was created before the
clock was set (mtime epoch 0) and got label `System::Run`. The cover was gone
and the cache disarmed itself.

On this firmware `/opt/etc/disable_dlogutil` exists, so the stock unit never
runs a process either. Its `ConditionPathExists` fails when `dlogutil.timer`
(`OnBootSec=30sec`) or `dlogutil.path` triggers it.

| Check | Stock boot | Early mask |
|---|---|---|
| `LoadState` | `loaded` | `masked` |
| Start attempted (`ConditionTimestampMonotonic`) | 30.005 s | 0 (never) |
| `ExecMainStartTimestampMonotonic` | 0 | 0 |
| `dlogutil.timer` / `dlogutil.path` | `active`, `success` | `inactive (dead)`, `Result=success` |

So the mask prevents even the start attempt. The trigger units go inactive
rather than failed. Phase 3 should expect that for every masked unit that has
a `.path` or `.timer`.

The PID-1 inode check cannot tell "never existed" from "condition-skipped"
for this unit. Units that do run on stock boots will make that check
meaningful in Phase 3.

Other checks:
- `systemctl daemon-reexec` exited 0. PID 1 re-exec'd the stock
  `/usr/lib/systemd/systemd` (same inode, `--system --deserialize 142`), so
  `/proc/1/exe` no longer points at the `/run` alias. The mask survived.
- Home (Enlightenment), `eth0` networking (gateway ping), SSH, `tv-blockd`,
  `tv-patchd` and `tv-authd` were all fine.
- `tv-blockd status` worked. Re-applying its current config through `set`
  returned `errors: []` and reconciled with `failed=0`, and the mask was
  untouched.
- Flipping an option whose units overlap an early mask is a Phase 3 check:
  tv-blockd's policy does not include `dlogutil`.

## Phase 3 — static boot policy

Generate a small root-owned manifest from the same policy data as `tv-blockd`;
do not maintain another handwritten unit list. Cover the update units, enabled
telemetry/service options, and existing stock condition markers. The wrapper
only creates masks and removes nothing else. It does not call vconf, fetch
lists, stop processes, or launch apps.

`tv-blockd` retains UI toggles, undo, vconf restoration, pkgmgr disables,
AMD/preload handling, status, and runtime drift reconciliation.

### Phase 3 implementation (offline, 2026-11-29)

- `SERVICES` moved from `daemon.rs` to the host-testable
  `tv_blockd::services`. `early_policy(&Config)` emits a `mask` line for each
  unit of each service option that is on.
- The daemon writes `/opt/tv-suite/etc/early-policy` after every reconcile
  (0600, fsynced, atomic rename, only on change). `undo` turns every option
  off, so the file is reduced to its header.
- Host tests check that every generated unit passes `tv-early-init`'s parser
  rule (one bad line fails the whole early policy open) and that the policy
  follows the options. 17 tests pass, and the daemon type-checks for
  `armv7-unknown-linux-gnueabi`.
- **No wrapper change.** The only brake, `/tmp/eltlaunch.cond`, gates
  `emergency-log-transmitter.service`, which is already in the telemetry
  list. `/tmp` is a tmpfs that systemd mounts (`tmp.mount`), so an early
  file there would be hidden anyway. Samsung's update markers are removed,
  not created, so they stay with tv-blockd.
- On the TV, `systemctl mask --runtime` on an early-masked unit returns 0,
  and `unmask --runtime` removes the early mask. tv-blockd's on/off works
  unchanged.
- tv-living's current options (`otn_lock`, `telemetry`,
  `multiview_preload`) give 40 masks. None of the 40 has a hard reverse
  dependency: `RequiredBy`, `BoundBy` and `RequisiteOf` are all empty. The
  only links are soft `WantedBy=` from targets, bus names and
  `pisa-service.socket` as triggers, so an early mask cannot fail another
  unit through a dependency.
- Known ceiling: switching an option off after an early-masked boot unmasks
  its units but does not start them (nothing was recorded as stopped). They
  return at the next boot or on demand.

### Phase 3 TV result (2026-11-29)

Deployment:
- tv-blockd was built with the normal `cross-build.sh gnueabi --locked`
  against the TV sysroot (sha256 `240140d0…`). The blocked `zip` was not
  needed.
- It replaced `/opt/tv-suite/bin/tv-blockd` with the label kept
  (`System::Shared`). Backups: `.tv-blockd.pre-phase3` and
  `.early-policy.phase2`.
- Its first reconcile logged `early policy: 39 masks` for `otn_lock`,
  `telemetry` and `multiview_preload`. (The earlier "40" counted a phrase
  from a code comment.)

Rehearsal: as label `_`, the wrapper's test mode parsed all 39 lines and
created 39 `/dev/null` links.

Late-mask baseline (boot `689e6711…`): 7 of the 39 units were started before
tv-blockd masked them: `was-background-update.path` and `.service`,
`appbinary-manager`, `adagent-service`, `pisa-service.path`,
`org.tizen.tv.sp-kpi` and `issue_report_agent`. Five of those ran a main
process.

Armed boot (`a6d6c052…`):
- Evidence: hook `armed`; wrapper `policy masks=39 pid=1` then `handoff`;
  watchdog `real_pid_detected` then `booted`. The cover was gone, PID 1 is
  the stock inode, and the cache disarmed itself.
- All 39 units are `masked`, with **zero start attempts** (no
  `ConditionTimestamp` and no `InactiveExitTimestamp`) at both 20 s and
  199 s.
- `appbinary-manager` is `masked`, never started, `Result=success`. The
  Phase 1 boot's stop timeout is gone.
- Failed units at 199 s are the stock boot's list minus `adagent-service`,
  which no longer fails because it never starts.
- Toggling `multiview_preload` off unmasked
  `com.samsung.tv.multiscreen.service` (the early link was removed, the unit
  showed `loaded`) and regenerated a 38-mask policy. Switching it on again
  re-masked the unit and restored 39 masks, with `errors: []` both times.
- `systemctl daemon-reexec` re-exec'd the stock systemd with all 39 masks
  intact.
- Home, `eth0` networking, SSH, `tv-blockd`, `tv-patchd` and `tv-authd`
  were all fine.

## Phase 4 — close the DNS window

Persist the last valid generated hosts file as
`/opt/tv-suite/var/hosts-early`. When host blocking is enabled, the wrapper
bind-mounts it over `/etc/hosts` before real systemd starts. The existing
namespace reconciler remains responsible for new namespaces, propagation gaps,
configuration changes, and unmounting when disabled.

### Phase 4 implementation and TV result (2026-11-29)

Design: there is no separate early hosts file to keep in sync.
- tv-blockd keeps its last generated hosts file at
  `/opt/tv-suite/var/hosts-early` (0600, atomic, fsynced). While `hosts` is
  on, it adds a `hosts` line to the early policy.
- The wrapper checks that this file starts with tv-blockd's marker and is
  under 32 MiB. It then copies it to tv-blockd's own live path,
  `/run/tv-suite/hosts`, and binds that over `/etc/hosts`.
- tv-blockd rewrites the live file in place, so its updates reach the early
  bind through the same inode. Its namespace reconciler finds the marker
  and leaves the bind alone, and `hosts` off unmounts it as before.
- The wrapper skips the bind if `/etc/hosts` is already marked (a wrapper
  run again by `daemon-reexec`), and fails open on any error.
- The TV's original hosts lines moved from `/run` to
  `/opt/tv-suite/var/hosts.original`. After an early bind, PID 1's
  `/etc/hosts` is ours from the start, so a runtime copy would capture the
  blocked file. A mid-boot upgrade migrates the old `/run` copy.

Tests:
- A host unit test covers staging: missing, unmarked and valid files.
- The container end-to-end test checks that PID 1 sees the early file, and
  that tv-blockd-style in-place rewrites reach the bind.
- On the TV, the wrapper's test mode was rehearsed as label `_` through a
  `/run` alias. The staged file got `System::Run`, the same label as
  tv-blockd's file.
- UEP was enforcing on that boot and refused execs from `/opt`. The boot path
  only execs through the cover and `/run` aliases, which are outside UEP's
  prefixes, so it is unaffected.

Armed boot (`286e32fa…`):
- Evidence: hook `armed`; wrapper `policy masks=39`, `hosts mounted` and
  `handoff`, all at uptime about 1 s; watchdog `booted`.
- The `/etc/hosts` bind is mount ID 81, taken before systemd's mounts. All
  293 processes saw tv-blockd's marked file.
- tv-blockd's first reconcile reported `mounted=0`, because every namespace
  had inherited the bind. The previous boot needed a late mount.
- The live file kept the stock localhost aliases, and a blocked host
  (`acr0.samsungcloudsolution.com`) resolved to `::`.
- `hosts` off removed the early bind (PID 1 sees the stock file, and the
  policy dropped `hosts`). `hosts` on re-mounted it.
- `daemon-reexec` kept the bind. All 39 masks were in place, the cache
  disarmed itself, and Home, network and the suite were fine.

## Phase 5 — persistent rollout

- Protect every early input with root ownership and restrictive modes.
- Validate exact firmware hashes at installation.
- Test missing/corrupt policy, missing binaries, mount/unmount failure,
  interrupted installation, late arrival, watchdog timeout, stop-file recovery,
  option toggles, global undo, daemon reexec, and boot without a PC.
- Repeat coordinated cold boots, then enable the payload persistently.
- Keep AT-HUB service supervision and recovery rather than replacing everything.

### Phase 5 implementation and TV result (2026-11-29)

Persistent mode keeps the recovery contract:
- The hook still restores the stock cache value before its first mount on
  every boot.
- With `/opt/tv-suite/early/persistent`, it starts the watchdog with
  `--rearm cache_version.armed cache_version.txt`. The watchdog writes the
  armed value back (atomic, fsynced) only after `booted`.
- A hung boot (watchdog reboot), a failed boot or a power loss before the
  marker is therefore followed by a stock boot, and stays stock until
  someone re-arms.
- Re-arming at `real_pid_detected` was rejected: a boot that breaks after
  systemd starts would loop.
- The hook keeps one 64 KiB generation of each evidence log.

`rooting/payloads/early/deploy.sh` (`TV_HOST` required) provides `check`,
`install`, `arm`, `persist`, `disable`, `enable`, `status` and
`uninstall`. It:
- refuses any build other than `T-PTMDEUC-REL-202602250226`;
- checks the SHA-256 of `init.wrapper`, `keymap_update.sh`,
  `run_enlightenment.sh` and `systemd`;
- installs `/opt/tv-suite/early` as root 0700 with files at 0600 (the binary
  0700, label `System::Tools`);
- saves the stock cache value only while the cache is stock;
- renames last, so an interrupted install leaves the previous files whole;
- only arms from an explicit `arm`/`persist`.

Container tests (13 cases; 14 with the cold-boot `bypass` case) add:
- persistent re-arm after a good boot;
- no re-arm after a watchdog reboot (the cache is a volume, so it is checked
  after the container is killed);
- a missing binary (`watchdog_alias_failed`, stock boot);
- a corrupt policy (`policy_error`, fail-open).

Unit tests cover re-arm on good and hung boots and a bad armed value.

On tv-living:
- The re-arm path was first rehearsed without a reboot (`CAP_SYS_BOOT`
  dropped, label `System`, `/run` alias, scratch cache).

| Boot | Setup | Result |
|---|---|---|
| `4a02800f…` | `deploy.sh install` + `persist`, reboot | `armed`; `policy masks=39`, `hosts mounted`, `handoff`; `booted`, `rearmed` at about 12 s; 39 masked, hosts bound, no cover |
| `ff61fa04…` | reboot, no intervention | same again: the loop sustains itself |
| `5d1e4ef7…` | policy corrupted just before reboot | `policy_error invalid policy line 2`, `handoff`, `booted`, `rearmed`; no early masks or hosts; tv-blockd regenerated the 39-mask policy and masked and mounted late |
| `2c73c171…` | stop file with the cache armed | no hook evidence for this boot, cache still armed, no aliases, stock PID 1, Home and tv-blockd up |

Then `deploy.sh enable` removed the stop file, so persistent mode is live.

Not re-tested in Phase 5:
- **Option toggles and `daemon-reexec`:** passed in Phases 3–4 with the same
  wrapper logic.
- **Global undo:** not run live. Its early-boot effect is covered by
  tv-blockd's unit test: with every option off, the policy has no masks and
  no `hosts`.

### Cold boot false alarm (2026-11-30)

Two power cycles (unplugged for 30 s) each produced a failed armed boot,
`ea0765e7…` and `0c487985…`. The recovery contract held both times without a
PC: the watchdog rebooted, and the next boot was stock, so Home came up. In
the second cycle an armed boot (`a719fd01…`) also handed off and re-armed
normally about 7 minutes before the failed one.

Evidence from each failed boot:
- The hook logged `armed`, so the cover was mounted and PID 1 was not yet
  real systemd.
- The wrapper left no evidence at all: no `/opt` line and no tmpfs step trace
  (`diag trace <No such file>`). It never ran.
- At 15 s, `/proc/1/exe` read `/usr/lib/systemd/systemd` but did not match
  the real alias's inode, so the watchdog logged `RebootHandoffTimeout`.
- `diag syscall` showed PID 1 asleep with user `pc=0xb6042d40`. The wrapper is
  a static non-PIE binary with code at `0x28198`–`0x754ce`, so that `pc` is
  not the wrapper. The same read on a stock boot gives `pc=0xb612fd40` in
  `libc-2.30.so` (base `0xb605c000`), offset `0xd3d40`, with the same
  arguments (fd 8, timeout -1). The failed boot's `pc` sits at that same
  offset from a page-aligned base. PID 1 was stock systemd idle in its
  `epoll_wait` loop.

Conclusion: on these boots stock systemd started without passing through the
cover, and the watchdog rebooted a working (unmasked) boot.

Root cause, found with the new `armed` line on the next warm boot
(`b5b33c5d…`): at arming time the real alias resolved to
`45845:40322`, the wrapper's inode on `/opt`, not stock systemd
(`45843:4704`).
- `/` is a shared mount, so the alias bind under `/run` is its propagation
  slave (`master:1`).
- The cover mounted over `/usr/lib/systemd/systemd` therefore landed on the
  alias as well. It came off again only when the wrapper's detach
  propagated.
- On a cold boot the hook runs after `init.wrapper` has already exec'd
  systemd; on a warm boot the hook armed at 1.13 s and the wrapper started
  at 1.13 s, so the margin is near zero.
- The hook's late check then compared stock PID 1 with the covered alias
  and logged `armed` instead of `late`, leaving the cover in place. The
  watchdog compared against the same alias, saw no real PID 1, and
  rebooted.

Fix: the hook marks the alias `--make-private` before mounting the cover.
The container now gives `/` shared propagation and `/run` its own tmpfs,
as on the TV; without the fix its `late` case logs `armed`. On tv-living
(`b40e0977…`) the `armed` line shows `real_id=45843:4704`, and the boot
handed off with 49 masks, then `booted`, `rearmed`. A cold boot that loses
the race is now expected to log `late` and boot stock without early masks
(tv-blockd masks late), then re-arm.

Power cycle after the fix (2026-11-30, boot `2e445b0a…`, unplugged 30 s):
the hook armed at 1.10 s with `real_id=45843:4704`; the wrapper traced
`start` through `exec` at 1.21 s (`policy masks=49`, `hosts mounted`,
`handoff`); the watchdog logged `real_pid_detected`, `booted` and `rearmed`.
PID 1 is `/run/tv-suite/systemd.real`, and Home and tv-blockd are up. This
cold boot won the race. The earlier two lost it, so a later cold boot may
still come up `late` (stock, re-armed).

Changes:
- **Watchdog:** at the 15 s deadline it reboots only if PID 1 is the same
  inode as itself, the wrapper. Otherwise it logs `handoff_bypassed`,
  lazily detaches the cover (so a later `daemon-reexec` cannot reach the
  wrapper with no watchdog running), and applies the 180 s boot deadline.
  A good bypassed boot re-arms as usual.
- **Watchdog evidence:** at the deadline it also logs `pid1 exe= real=
  wrapper=` (`dev:ino`, or the `stat` error), PID 1's `Name`, `PPid`,
  `CapEff` and label, and its own.
- **Hook:** it logs uptime instead of the still-unset wall clock. Its `armed`
  line now records PID 1's exe path and `dev:ino` next to the real alias's.
  The restored cache is kept at the stock mode 644 (it was 600, copied from
  `cache_version.orig`); `deploy.sh` cache writes do the same.
- **Tests:** the container `hang` cases now block the wrapper itself as
  PID 1 (the policy is a FIFO; `diag stack` shows `fifo_open`). A new
  `bypass` case runs a PID 1 that never execs the cover on a boot that
  completes: no reboot, cover detached, re-armed. A unit test covers both
  the bypass and its boot deadline.

## Tizen 9 (tv-bureau)

Prepared 2026-12-27; **the hook has not run at boot there yet**. Differences from
tv-living that matter, all read or tried on the running TV:

- `keymap_update.sh` is byte-identical; `init.wrapper`, `run_enlightenment.sh`
  and `systemd` differ, with the same order: `/run`, then
  `run_enlightenment.sh &`, `sleep 0.5`, `exec systemd`. On one boot
  `enlightenment`, which starts right after the keymap step, started at 1.04 s
  and systemd at 2.08 s, so the hook should have more room than on tv-living.
- UEP refuses the writable binds tv-living accepts, at the `/run` alias and at
  systemd's path. Tried in a private mount namespace with `tv-pkg`:

  | Mount | Exec |
  |---|---|
  | `/run` alias, rw | EPERM |
  | over `/usr/lib/systemd/systemd`, rw | EPERM |
  | `/run` alias, `-o bind,ro` | runs |
  | over `/usr/lib/systemd/systemd`, bound from that alias | runs |

- `kernel.panic` is 0 on both TVs and neither has `/dev/watchdog`: a PID 1 that
  cannot exec the wrapper would hang until the plug is pulled. The hook now sets
  it to 5 s before the cover. Whether the TV then reboots is untested.
- No unit outside the masked set that a normal boot needs `Requires=` a masked
  one; `ipa.service` requires `com.samsung.tv.context-aware-service.service`,
  which tv-blockd already masks there after boot.

Still to do on the TV: this branch's tv-blockd (it writes the policy and hosts
files), then `deploy.sh install`, `dry-run`, `arm` without a policy file, `arm`
with it, `persist`.

## Explicitly out of scope

- AMD/app launch prevention beyond existing pkgmgr/buxton controls;
- moving TizenTube or other application patches into early boot;
- early network access or remote blocklist downloads;
- claiming protection against standalone update boot before `init.wrapper`'s
  earlier mode selection is addressed separately.
