# Custom Home (`custom_home`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`custom_home: true` makes the suite's dock (`org.tvauth.home`, a second app in
the `org.tvauth.ui` package) answer the remote's Home key (`XF86Home`, evdev
code 63) through [`tv-input`](../../crates/tv-input):
- tv-patchd grabs the physical remote input devices (`EVIOCGRAB`), mirrors
  every other key through a cloned `/dev/uinput` device so `enlightenment`
  sees the same device name and capabilities, swallows Home, and runs
  `app_launcher -s org.tvauth.home` to toggle the dock;
- it is enabled only once the dock is installed;
- `/opt/dbspace/user/5001/.appsvc.db` is left at Samsung's factory default
  (and reset automatically if an older build set `operation/main` to the dock);
- `custom_home: false`, `undo`, or stopping tv-patchd releases the grab so
  the Home key immediately returns to Samsung's Home.

The same `tv-input` router also handles tv-patchd's per-button remote
overrides (`/opt/tv-suite/etc/buttons.json`: Netflix, Samsung TV Plus, Prime
Video, YouTube, Disney+, WWW and extra app buttons).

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
