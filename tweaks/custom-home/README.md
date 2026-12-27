# Custom Home (`custom_home`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`custom_home: true` makes the suite's dock (`org.tvauth.home`, a second app in
the `org.tvauth.ui` package) the Home key's target:
- tvctx-manager launches the default app for
  `http://tizen.org/appcontrol/operation/main`, which tv-patchd sets with
  `app_operation_set_current_app`;
- it is stored in `/opt/dbspace/user/5001/.appsvc.db`;
- it is set only once the dock is installed (a target that names a missing
  app leaves Home doing nothing);
- it is checked on every pass;
- `custom_home: false` or `undo` resets it with
  `app_operation_reset_current_app`.

Uninstalling the package resets it to Samsung's Home as well.

While Custom Home is on, tv-patchd also mirrors Samsung Home's row
(`.appLayerCache.1` or `.2`, whichever is newer) and source cache
(`.sourceCache`) from `com.samsung.tv.home.media/data` to
`/run/tv-suite/home-row` and `home-sources` (`0644`, SMACK
`User::App::Shared`). Only Home's own label may read the originals; the dock
reads the copies. A thread re-copies them 300 ms after Home rewrites one
(inotify), and every pass checks them. Off or `undo` deletes them. With
tv-blockd's `home_preload` on, Home's Media page runs only after Home was
opened, so the caches (and the copies) keep their last contents until then.
How Samsung's Home and the Home key work is in
[`docs/samsung-home.md`](../../docs/samsung-home.md).

## TV suite's webappservice row

webappservice gives a multi-app TPK's row to an app of its own choosing, and
for `org.tvauth.ui` it picks the hidden dock (`tizen_id=org.tvauth.home`,
`is_hidden=1`). Samsung's launcher sends every launch of `org.tvauth.ui`
through that row, so the manager started the dock instead and was missing
from Samsung's Home. tv-patchd points the row back at the manager
(`tizen_id=org.tvauth.ui`, `is_hidden=0`) whenever webappservice writes
(inotify on `/opt/dbspace`) and on every pass, whatever the configuration.
Owner and SMACK label are restored as for the YouTube row. An install of the
suite rewrites the row, and it is repaired about 1 s later.

webappservice also sets `is_network=1` on the row. For such an app Samsung's
launcher (`litewebappservice`, used by Home and Apps) checks the gateway first
and shows a network popup instead of starting it, so the manager could not be
opened before the TV was online. The same repair sets `is_network=0`, as
Samsung does for its own offline apps such as the User Guide.
