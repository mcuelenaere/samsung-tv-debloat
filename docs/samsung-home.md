# Samsung Home, app installs and package signatures

*Target: tv-living, `T-PTMDEUC-REL-202602250226` (Tizen 6.5). Collected
2026-11-08 to 2026-11-11, while building tv-authd's package support and the
dock. How the suite uses this is in the READMEs of
[tv-authd](../bins/tv-authd/README.md), [tv-auth-ui](../bins/tv-auth-ui/README.md)
and [custom-home](../tweaks/custom-home/README.md).*

## Samsung Home

- Home is `com.samsung.tv.csfs` + `com.samsung.tv.home.sidebar` +
  `com.samsung.tv.home.media`. `com.samsung.tv.coba.newhome` is installed, but
  launching it returns 0 and starts nothing.
- The Home key is not grabbed through e20. `tvctx-manager`
  (`KeyHandlerProduct::OnHomeKeyPressed`, then `ContextProduct::LaunchHomeApp`)
  launches the default app for `http://tizen.org/appcontrol/operation/main`,
  stored in `/opt/dbspace/user/5001/.appsvc.db`.
- That target can be changed with `app_operation_set_current_app`, by root or by
  uid 5001 with `System::Privileged`. The TV suite's own label gets -13.
  - It survives a cold boot and a reinstall of the target app.
  - Uninstalling the target makes the firmware reset it to csfs. A target that
    was never installed leaves the Home key dead.
  - `app_operation_get_default_app` keeps reporting csfs, the factory default.
- Autorun Smart Hub (`db/menu/smart_hub/ontvsetting/auto_start`) opens the
  factory default at power-on, so Samsung's Home, whatever the current target.
- uid 5001 with the TV suite's label cannot close Home: `app_manager_*` returns
  -13 and `aul_terminate_pid` -8. Root's `app_launcher -k` can.
- App launches and exits reach an EFL loop through
  `ecore_main_loop_glib_integrate()` with `aul_listen_app_launch_signal_v2` and
  `aul_listen_app_dead_signal`. After a Home press: csfs at about 40 ms, the
  sidebar at 1.25 s, media at 1.65 s.
- pkgmgr broadcasts `install`, `update` and `uninstall` on the system bus
  (`org.tizen.pkgmgr.signal`) with the package id, then `"end"`, `"ok"`.

## How an app gets into Home

Home lists the `widgetinfo` rows of `/opt/dbspace/.webappservice.db`, with icons
from `/opt/share/webappservice/apps_icon/all/<id>/`. Only `webappservice` writes
them:

- `pkgcmd -i` installs a package that runs, but adds no row.
- `sdb install` does add one: `sdbd` loads `libsdbd_plugin_release.so`, which
  runs wascmd's code in-process and calls `libwas_manager_api.so`, which calls
  `org.tizen.tv.webappservice.server` over D-Bus (system bus,
  `kernel:path=/sys/fs/kdbus/0-system/bus`, callers as uid 5001).
- `/usr/bin/wascmd` does the same, but exits at once when `/etc/release` exists.
  tv-authd runs it with an `/etc` that lacks the file.
- The D-Bus install method has no reply: the service calls back into an object
  the caller must own, so `dbus-send` cannot drive it.
- Samsung registers WGTs under the application id. Registering one under its
  package id makes `wascmd -u <appid>` fail later.
- WGT installs failed with `-4 Load archive info fail` through every backend on
  2026-11-08 and have worked since 2026-11-09. The cause was never found.

## Package signatures

- `libapp-installers.so` checks every signature file through
  `libcert-svc-vcore.so`. The chain must end in a CA under
  `/usr/share/ca-certificates/tizen/` whose SHA-1 is in the right domain of
  `/usr/share/ca-certificates/fingerprint/fingerprint_list.xml`.
- The author root must be in `tizen-developer`. The distributor root must be in
  `tizen-public` or `tizen-partner` and **not** in `tizen-developer`, else
  `-12 Invalid certificate chain`. So one CA cannot sign both.
- `libcert-svc-validator-plugin.so` has a device check for distributor
  certificates (`CheckDuid2`): it passes when any X.509 extension contains the
  TV's DUID (`db/comss/hwduid`), or when a Samsung-signed `device-profile.xml`
  lists it.
- `pkgmgr-server` validates in PID 1's mount namespace, so replaced trust files
  must be mounted there.
- A non-PEM file in the CA folder breaks every chain, also for Samsung-signed
  packages. macOS `tar` adds such files (`._*.pem`) unless
  `COPYFILE_DISABLE=1` is set.
- An upgrade signed by a different author is refused (`-12`).

## SDB

- `sdbd` answers `CNXN` directly, without an `AUTH` exchange.
- `shell:` accepts a fixed set of verbs (`0 vd_applist`, `0 getduid`, ...); it is
  not a shell.
- `pull` only works for a few paths, such as
  `/opt/usr/apps/<pkg>/author-signature.xml`. The rest return
  `FAIL You cannot pull files from this path.`
