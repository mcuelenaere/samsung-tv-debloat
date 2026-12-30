# tv-patchd

The root daemon that runs the suite's tweaks to apps and to the TV. It has a
config file, a control socket and a timer; what a tweak does is the tweak's own
business, in a crate of its own:

| Tweak | Key | What it does |
|---|---|---|
| [`tweaks/youtube`](../../tweaks/youtube/README.md) | `tizentube` | TizenTube in Samsung's YouTube |
| [`tweaks/vtmgo`](../../tweaks/vtmgo/README.md) | `vtmgo` | Skips ads in VTM GO |
| [`tweaks/vrtmax`](../../tweaks/vrtmax/README.md) | `vrtmax` | Skips what VRT MAX plays before a programme |
| [`tweaks/play`](../../tweaks/play/README.md) | `play` | Skips ads in Play |
| [`tweaks/custom-home`](../../tweaks/custom-home/README.md) | `custom_home` | The Home key opens the suite's dock |

## Adding a tweak

1. Make a crate in `tweaks/` that implements `tv_tweak::Tweak`
   (`crates/tv-tweak`):
   - `reconcile(on)` brings the TV in line with the switch. It runs at start,
     after every change and once a minute, so it does nothing when all is well;
     off puts everything back.
   - `switched(on)` runs after the user flipped the switch and returns what to
     tell them.
   - `status(on)` is how the TV suite app draws it: heading, title, subtitle,
     an Update button, a tile.
   - `update()` is optional.
2. Add it to the workspace dependencies (`Cargo.toml`), to this crate's, and to
   the list in `src/main.rs`.

The TV suite app needs no change: it draws what `status` lists. A tweak never
uses this crate or another tweak. For an app that is only a shell around a web
page there is nothing to implement: describe it with
[`tv_mitm::webapp`](../../crates/tv-mitm/README.md) and write the script. For
the TV's own libraries and databases, use `crates/tv-tizen`.

All tweaks run on the daemon's one thread, one after the other: a slow
`reconcile` delays the others and the control socket. Anything that waits for
events gets a thread of its own.

## Configuration and control

`/opt/tv-suite/etc/patchd.json`: every tweak switch `false` by default.
`/opt/tv-suite/etc/buttons.json`: per-button remote overrides
(`{"netflix": "disabled", "prime": "hold", "tvplus": "dock", "youtube": "app:<app_id>"}`),
empty by default.
Control socket `/run/tv-suite/patchd.sock` (`root:users 0660`; root or the
`org.tvauth.ui` manager), newline-delimited JSON:
`status`, `set` (`{"config":{"tizentube":true}}`; a tweak that is not listed goes
off), `set_buttons` (`{"buttons":{"netflix":"disabled"}}`; omitted or `"default"`
buttons behave normally), `undo` (everything off, all button overrides cleared),
`update` (`{"tweak":"tizentube"}` for only that one).

```sh
tv-patchd status
tv-patchd set '{"tizentube":true}'
tv-patchd buttons '{"netflix":"disabled","tvplus":"disabled","prime":"hold"}'
tv-patchd update
tv-patchd undo
```

Log: `/run/tv-suite/patchd.log`.

## Build and install

```sh
bins/tv-patchd/build-armv7.sh            # gnueabi: links libssl, libsqlite3, libcurl
```

Binary at `/opt/tv-suite/bin/tv-patchd` (0755), unit
`systemd/tv-patchd.service` at `/opt/tv-units/tv-patchd.service` (0600). The
sysroot needs `libssl.so` (`toolchain/sysroot/fetch-tv-sysroot.sh`).
