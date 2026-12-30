# tv-blockd

System service that keeps Samsung's ads, tracking, telemetry and firmware
updates switched off. It replaces Vetro's blocker; uninstall Vetro first, or the
two fight over `/etc/hosts`.

Every 60 s, and right after each configuration change, it reconciles:

- **hosts**: writes `/run/tv-suite/hosts` (the TV's own entries plus
  `0.0.0.0`/`::` lines for every blocked name) and bind-mounts it over
  `/etc/hosts` in PID 1's mount namespace. `/` is shared there, so the mount
  propagates to the namespaces of services and apps, and new ones start with
  it. A forked child `setns`es in to do it, because the daemon has to stay in
  its own namespace. That one shows whether propagation works: if the mount
  does not arrive there, `status` has an error. Essential hosts (connectivity
  check, clock, developer certificate) are never blocked.
- **redirects**: names tv-patchd answers itself, from
  `/run/tv-suite/hosts.redirect` (`address name` lines, loopback addresses
  only), go into the same file, also while `hosts` is off. tv-blockd stays the
  only writer of `/etc/hosts`; it looks at that file every 2 s.
- **update lock** (`otn_lock`, on by default): Samsung's whole update stack
  off, because the menu value alone does not stop it: the SWU daemons still
  choose a background strategy at 0, and the app/package updater, the
  app-binary (EMP) manager, the VD system components, the preview updater and
  the boot-time apply of a staged image never read it.
  - vconf: `db/menu/support/softwareupdate/autoupdate`,
    `db/fw-update-service/service_onoff` and
    `db/menu/support/softwareupdate/enable_standaloneOTN` stay 0. Every value
    found is recorded and put back when the lock is turned off. The two extra
    switches are best-effort: a TV without one keeps it untouched, and
    `status` shows `null` for it.
  - units: `update::UNITS` in `src/update.rs` (Vetro's `FWUNITS`), masked and
    stopped like a service option below: the `swu-*` firmware units
    (auto-upgrade timer/path/service, verifier, core, service),
    `was-background-update` `.path`/`.service`, `fw-update-service`
    `.path`/`.service`, `fw-update-init-download`, `appbinary-manager`,
    `vdsystem-update-manager` `.timer`/`.service`,
    `com.samsung.tv.preview-updater` and `bootmode-system-update`.
  - apps: `com.samsung.tv.preview-updater` also runs as an amd-launched app
    (seen on tv-living), which masking its unit does not stop; the lock
    closes the app as well, like the other app-based options.
  - restore order: the vconf values go back before the units are unmasked
    and started, because `fw-update-service` exits at once while
    `service_onoff` is 0.
  - USB firmware update is not in this list. It runs through
    `fw-usb-update-service` but asks `org.tizen.tv.fwupdateservice`, which
    `fw-update-service` provides, so with the lock on a USB update is
    expected to fail rather than install (not confirmed on a TV).
  - markers: `/tmp/fw_update_ready`, `/tmp/.fw_download_ready` and
    `/run/user/5001/.swu-auto-upgrade-launch` are removed on every pass.
    They are Samsung's tmpfs files, recreated as needed.
  - `report.update` in `status` says whether every update unit is
    runtime-masked (`units_locked`), the current value of each vconf switch
    (`vconf`, `vconf_locked`) and how many markers went this pass.
  - the built-in `updates` host group sinkholes the two names one owner
    blocked to stop the "update available" notice
    (`otn2.samsungcloudcdn.com`, `qoe.samsungcloud.tv`). The lock stops the
    update; the hosts only stop the check.
- **service options** (`SERVICES` in `src/daemon.rs`): while an option is
  on, its units are `systemctl mask --runtime`d and stopped, its processes
  killed and its apps closed (when it is switched on, and once after each
  start of tv-blockd). Runtime masks live in `/run`, so a reboot without
  tv-blockd brings every service back. The lists cover several models: a
  unit or app a TV does not have is skipped harmlessly.
  - **otn_lock** (on): the update units listed above, and the
    preview-updater app.
  - **telemetry** (on by default): `canalysis`, `canalysis-service`,
    `adagent-service`, `dlog_logger`, `ep-agent`, `faultmgr`,
    `smart_deadlock`, `trace_manager`, `pisa-service` (and `.path`),
    `vision-data-recognition-service`, `elt-daemon`,
    `emergency-log-transmitter`, `contents-recognition-service`,
    `contents-ui-detector-service`, `mirroring-recognition-manager`,
    `kpi-logging`, `devicetracker`, `org.tizen.tv.sp-kpi`,
    `abnormal_user_behavior`, `issue_report_agent`, `com.samsung.tv.context-aware-service` and `-agent`
    (viewing history; Adaptive Volume learning),
    `com.samsung.tv.activity-inference-service`,
    `screen-analysis-service-manager` (the menu detector ACR uses; also AI
    subtitle positioning), `org.tizen.dseal.service`, `data-service` (DLF,
    the event-log hub behind libCLogger) and `tvs-ht` (diagnostic dumps,
    which starts hitcomp) with their `.busname` units
    (`org.tizen.tv.logger`, `org.tizen.tv.dataservice`,
    `com.samsung.ht.IControl`); closes `org.tizen.dseal` (promotions) and
    `com.samsung.hitcomp` (dlog recorder); kills `EdgeScraper` and
    `contents-ott-detector`; the `/tmp/eltlaunch.cond` brake. The
    `.busname` units matter: systemd holds those D-Bus activatable names
    and queues calls for the service, so with only the service masked
    every caller (about a hundred programs log through data-service) waits
    out the 25 s D-Bus timeout; with them stopped too, calls fail in
    ~25 ms (tested on tv-living, 2026-11-30).
  - **airplay** (off): `com.samsung.tv.airplay-service(-2)` `.service` and
    `.path`; closes `com.samsung.tv.airplay-app(-2)`. iPhones and Macs can no
    longer cast to the TV.
  - **multiview_preload** (off): `com.samsung.tv.multiscreen.service`;
    closes `com.samsung.tv.multiscreen`. Multi View then starts cold. The
    unit does not start while Samsung's own `/tmp/multiview_low_memory`
    exists, which the firmware creates when memory runs low; it is Samsung's
    and left alone.
- **app preload** (`app_preload`, off): keeps `db/was/preload_by_country`
  at `"false"`. With it `true`, webappservice preloads the first Home-bar
  and recently used streaming apps in the background at boot and every
  power-on (YouTube, Prime Video, Apple TV), and pvodservice preloads
  Netflix; on tv-living that was about 300 MB with swap full (2026-11-29).
  Samsung's app-list sync writes `true` back about a minute after boot and
  webappservice picks its preload list in that same instant, faster than
  any polling (tested: a 2 s re-pin still let Prime Video, Apple TV and
  YouTube load). So the key's buxton write privilege is also set to one no
  app holds (`buxton2ctl set-write-priv`): webappservice (uid 5001,
  `System::Privileged`) then gets "Operation not permitted", root still
  writes. The value survives a reboot but the privilege does not (seen on
  both TVs, 2026-12-27), so tv-blockd sets it again as soon as it starts,
  before that sync. As a safety net, every 5 s tv-blockd closes
  any `PRELOADED` app process launched with
  `launch_mode=backgroundAtStartup` that amd reports in the background and
  that it never saw on screen; processes already running when it starts
  are left alone, so a daemon restart never closes an app in use.
  Switching the option on also closes those apps once. Off puts back the
  privilege and the value tv-blockd found. The AirPlay app has its own
  preload (the `airplay` option); the browser's boot preload is not
  covered.
- **home preload** (`home_preload`, off): keeps Samsung Home from starting
  at boot. `/usr/bin/launch_root_app.sh` launches `get_root_app`'s answer in
  the background at every boot (`app_launcher -f ... entry_point
  cold_booting __K_BG_LAUNCH enable`); `get_root_app` prints
  `db/appfw/home_appid` (`com.samsung.tv.csfs`) unless
  `db/appfw/is_root_cold_boot` is 0, when it prints `NULL` and the script
  exits. tv-blockd keeps that key at 0 (buxton keeps it on disk, so it holds
  from the start of the next boot). Home's pages still start at boot without
  it: the Media page (`com.samsung.tv.home.media`; Home starts it too), the
  Art page (`com.samsung.tv.home.art`, started by art-app) and the sidebar
  (`com.samsung.tv.home.sidebar`, started by a root helper). Every 2 s
  tv-blockd closes Home and those three (`app_launcher -t`) once none of
  them has been on screen (amd focus or visible) or started for 60 s (Home
  is not on screen yet while it launches). Nothing starts them again
  (tested: Home stayed closed for 25 min; `app_launcher -S` keeps listing a
  closed Home). Home still opens from the Home key (when Custom Home is off)
  and the dock, and starts its pages again; each open is then a cold start
  of a few seconds. Settings opens without Home. Home's small helper service
  apps (preview-updater, content-tiles-provider, waapp-contents-provider,
  ContentServiceManager) are restarted by amd and left alone. On tv-living
  (2026-11-29) the pages used 205 MB + 15 MB swap when closed after boot,
  and Home itself about 110 MB. Off puts back the value tv-blockd found.
  Best with tv-patchd's Custom Home on: the Home key then opens the dock,
  and Samsung Home only starts when asked for; the dock's copies of Home's
  row and source caches are then refreshed only while Home runs.
- **permanent options** (`DISABLES` in `src/daemon.rs`, all off): service
  apps that amd restarts, disabled in pkgmgr's database with
  `pkgcmd -D -t app -n <app> --global` (run with a 20 s limit). This outlives
  a reboot and tv-blockd, so `changes.json` records each app tv-blockd
  disabled; switching the option off (or `undo`) runs `pkgcmd -A` and starts
  exactly those again. Apps disabled by something else are left alone. State
  is read from `/opt/dbspace/.pkgmgr_parser.db` with the TV's `sqlite3`.
  - **disable_hbbtv**: `org.tizen.hbbtv-service` (it relaunches HbbTV at boot
    and on source changes); closes `org.tizen.hbbtv`. HbbTV also runs
    Samsung TV Plus on this firmware.
  - **disable_acr**: `com.samsung.tv.acr`, and the programme recognition
    apps `com.samsung.tv.cis` and `com.samsung.tv.cis-api-service-app`
    (amd on-boot, auto-restart); web apps asking the TV which programme is
    on then get nothing.
  - **disable_ads**: `com.samsung.tv.targeted-ad-service`.
  - **disable_voice**: everything behind the microphone button and Bixby:
    `org.tizen.voice-app` (the button's handler), `org.tizen.voice-client`,
    `com.samsung.tv.vif` (voice framework), `org.tizen.multi-assistant-service`
    (assistant choice), `com.samsung.tv.bixbycapsuleviewer` (Bixby's answers),
    `com.samsung.tv.bixby-prov` (Bixby setup), `com.samsung.tv.farfieldvoice`
    (the TV's own microphone), `com.samsung.tv.ondevice-voice` (offline
    commands) and `com.samsung.tv.action-planner-service`. Closing them does
    not hold, so this is permanent: vif, the assistant service, bixby-prov,
    ondevice-voice and action-planner are amd on-boot and auto-restart apps
    (amd starts a closed one again within seconds; only
    `aul_terminate_pid_without_restart` keeps one down), and tvctx-manager
    relaunches voice-app whenever it stops (`voice-app.recovery` in
    `/etc/tvctx-manager/appctx-config.json`), which then starts voice-client
    and text to speech again (tested on tv-living, 2026-11-29). systemd starts
    voice-app's preload (`org.tizen.voice-app.service`), the assistant service
    and, through `.path` units, the far-field and on-device services. A
    disabled app is refused by amd whoever asks. Switching the option off
    starts the on-boot apps and restarts `org.tizen.voice-app.service` and
    `com.samsung.tv.farfieldvoice.service` (its conditions skip TVs without a
    far-field microphone); voice-client and the Bixby viewer start on demand.
    Text to speech (`org.tizen.tts-engine-vd`, Voice Guide) is left alone.
    With it on, the remote's microphone button does nothing (no message, no
    crash) and Home and text to speech keep running; switched off, all nine
    come back and the button answers again (tested on tv-living,
    2026-11-29). They took 53 MB of RSS and 31 MB of swap at the switch,
    about 127 MB of RSS before any of it was swapped. `aifw-msf-service` and
    `aifw-data-manager` (Samsung's AI framework) are not voice-only and stay.

  On tv-living the services the defaults stop took about 23 MB of RSS and
  27 MB of swap; AirPlay and the Multi View preload about 17 + 28 and
  25 + 27 MB, with swap full. Measured in a read-only survey, 2026-11-11.

Turning an option off undoes exactly what tv-blockd did for it, without a
reboot:
- **hosts**: unmounted (unless tv-patchd needs a redirect), and
  `/run/tv-suite/hosts` goes back to the TV's own entries, for a namespace that
  still has it mounted (an older tv-blockd mounted it in each one separately);
- **update lock**: puts back the vconf values it found, unmasks the update
  units and starts the ones it stopped;
- **service options**: deletes the brake file it created, unmasks the units,
  and starts the ones it stopped (recorded before its apps are closed).

`undo` (or **Undo all changes** in the manager) switches them all off. The
record lives in `/opt/tv-suite/var/changes.json`, because the vconf settings
outlive a reboot. Killed processes have no unit to restart; they come back at
the next boot.

Older builds braked telemetry with files under `/opt/usr/share/systemd/system`,
which outlived a reboot without tv-blockd. Every pass removes any such file
or directory that `changes.json` records as tv-blockd's (on tv-living: four,
on 2026-11-11).

Not done: Vetro's lock also deletes Samsung's standalone-update request,
`/mnt/systemrw/org.tizen.tv.swu/data/tv/STANDALONE`, and keeps a `/run`
path unit that deletes it again as soon as something writes it. A TV that
wrote that file restarts into Samsung's standalone (`otn2.0`) update boot,
where no tv-blockd code runs. tv-blockd does not touch the file yet, so a
standalone update boot is not guarded.

## Configuration

`/opt/tv-suite/etc/blockd.json`, created with defaults on first start:

| Field | Default | |
|---|---|---|
| `hosts` | `true` | sinkhole the selected hosts |
| `groups` | all but `home-images` | built-in host groups (`policy.rs`, evidence-labelled) |
| `custom` | `[]` | extra host names (max 500) |
| `lists` | `[]` | HTTPS hosts-format or domain-per-line lists (max 8), fetched daily, cached in `/opt/tv-suite/var/lists` |
| `otn_lock` | `true` | keep Samsung's update stack off: its vconf switches at 0, its units masked and stopped, its markers removed |
| `telemetry` | `true` | stop telemetry services |
| `airplay` | `false` | turn off the AirPlay receiver |
| `multiview_preload` | `false` | don't preload Multi View |
| `app_preload` | `false` | don't preload streaming apps |
| `home_preload` | `false` | don't preload Samsung Home |
| `disable_hbbtv`, `disable_acr`, `disable_ads`, `disable_voice` | `false` | permanent app disables |

## Control

`/run/tv-suite/blockd.sock` (`root:users 0660`), newline-delimited JSON:
`{"method":"status"}`, `{"method":"set","config":{...}}` (replaces the whole
config) and `{"method":"undo"}`; each answers with the new status, which
includes the `changes` record. `{"method":"system"}` answers the manager's
System tab: CPU (overall and per core, busy and system shares), memory
(free, buffers, cache as htop counts it), swap, GPU and IO rates since the
previous call (or over half a second), uptime, every process (pid, parent,
state, threads, CPU share, CPU time, start time after boot, RSS, swap) with
its owner, the running apps' labels from pkgmgr's database, the service units
from `systemctl list-units --type=service --all` (with, for the failed ones,
`Result`, restart count and exit from one `systemctl show`, and which option
keeps a unit stopped), and per option the processes it covers (its units' cgroups under
`/sys/fs/cgroup/systemd/system.slice`, its apps from `app_launcher -S`, its
process names) with their memory and CPU. The GPU figure averages Mali's
`dvfs_usage` (load over its last 20 ms, so one read is mostly 0), sampled
every 25 ms by a thread that runs only while the System tab asks; the NPU
figure is the share of its cores' time spent running requests, from each
Trinity core's `stat/app_status_kernel` table (runs × average latency per
request, under `/sys/bus/platform/drivers/triv2`). A process's owner is `kernel` for kernel threads, else
the innermost `.service` on its `name=systemd` cgroup line, else its app (id
from `app_launcher -S`, or package from a `User::Pkg::` SMACK label), else
its parent's owner; `other` is what reaches PID 1 without one (launchpad,
the boot scripts). Apps have no unit: launchpad starts them in `init.scope`. Times
from `/proc` are in clock ticks, `sysconf(_SC_CLK_TCK)`: 250 a second on
tv-living. `{"method":"unit","unit":"<name>.service"}` answers one service's
page: selected `systemctl show` properties (the command line taken out of
`ExecStart`), `systemctl cat` (up to 16 KiB) and the last 30 lines of its
log: TV suite's daemons' files (tv-blockd, tv-patchd, tv-authd,
tv-auth-popupd, and dropbear's `/run/dropbear.log`), else a `.log` file
under /tmp, /run or /opt/var/log that one of the unit's processes has open
(a few Samsung services keep one; the rest log nowhere: journald is off and
their output goes to `/dev/null`). The name must be a
`.service` unit name without options or globs. `tv-blockd system` and
`tv-blockd unit NAME` print both from a root shell inside the unit's
namespace.
SSH, SDB and SSH keys are tv-authd's (`access.*` in
`bins/tv-authd/PROTOCOL.md`), so every change to who can reach the TV is
in its audit log. Just before an option first stops
its processes, tv-blockd records what they used in `changes.json`
(`freed`). Callers: root, or uid 5001 with SMACK
label `User::Pkg::org.tvauth.ui` (the manager's **Tweaks** tab).

```sh
/run/opt/tv-suite/bin/tv-blockd status   # from root, inside the unit's namespace
tv-blockd set '{"hosts":true,"otn_lock":true}'
tv-blockd undo
```

Log: `/run/tv-suite/blockd.log` (one line per pass and per change).

## Early-boot policy

After each reconcile tv-blockd writes `/opt/tv-suite/etc/early-policy` (root,
0600, fsynced, rewritten only when it changes). It holds one `mask <unit>`
line for every unit of every service option that is on. It is the same
`SERVICES` table (`src/services.rs`) the daemon masks at runtime, so there is
no second unit list.

`tv-early-init` reads it before systemd's initial transaction, but only on a
boot where the XKB hook is armed (`docs/early-boot-migration-plan.md`). On
other boots the file is unused.

While `hosts` is on, the policy also has a `hosts` line, and tv-blockd keeps
its last generated hosts file at `/opt/tv-suite/var/hosts-early` (0600,
atomic, fsynced). The wrapper copies that file to `/run/tv-suite/hosts` and
binds it over `/etc/hosts` before systemd starts. The daemon's in-place
rewrites then reach every namespace through the same inode.

The TV's original entries are kept in `/opt/tv-suite/var/hosts.original`,
because an early-bound PID 1 never shows the stock file.

The policy has no early form of brakes. `/tmp/eltlaunch.cond` gates only
`emergency-log-transmitter.service`, which the same option already masks.
`/tmp` is also a tmpfs that systemd mounts later, so a file written there
before systemd would be hidden anyway.

On a boot where those masks were applied, switching an option off unmasks its
units at once. Units it never let start are not started then: they return at
the next boot or when something activates them.

## Build and install

```sh
bins/tv-blockd/build-armv7.sh            # gnueabi: links the TV's libvconf/libcurl
```

Binary at `/opt/tv-suite/bin/tv-blockd` (0755), unit
`systemd/tv-blockd.service` at `/opt/tv-units/tv-blockd.service` (0600); the
AT-HUB boot hook starts it. The unit runs the binary through a `/run` bind
mount because UEP rejects unsigned ELFs under `/opt`.

## Not included

A general bloatware disabler. `pkgcmd -D` (package level) hangs when run as
root, and `pkgcmd -D -t app … --uid 5001` reports success but changes
nothing visible; the app-level `--global` form the permanent options use
works (tv-living, 2026-11-11: about 140 ms each way).
