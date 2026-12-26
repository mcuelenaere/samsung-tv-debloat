# YouTube (`tizentube`)

TizenTube (ad blocking, SponsorBlock, DeArrow, ...) inside Samsung's own
YouTube app, with nothing installed and nothing in YouTube changed on disk.
This is the approach of Vetro's YouTube plugin
(`~/Projects/personal/vetro/app/examples/plugins/youtube`), as a
[tv-patchd](../../bins/tv-patchd/README.md) tweak.

## How it works

Samsung's YouTube is Cobalt (`com.samsung.tv.cobalt-yt`), started by the
wrapper `9Ur5IzDKqV.TizenYouTube`. Cobalt accepts `--proxy` and `--content` on
its command line.

1. **Flags.** The Home tile, the remote's YouTube key, voice and casting all
   go through the wrapper. The wrapper passes Cobalt the value of one row of
   webappservice's database (`/opt/dbspace/.webappservice.db`, `widgetinfo`,
   `reserved_string_6` of `9Ur5IzDKqV.TizenYouTube`).
   - tv-patchd writes Samsung's flags plus
     `--proxy=127.0.0.2:8102,direct:// --content=/opt/usr/home/owner/share/tvs`.
   - The wrapper cuts the value at 127 characters, so `--base_url=…/tv`
     (Cobalt's default anyway) makes room for ours.
   - Every write is a compare-and-swap. Afterwards the database and its
     journal get their owner and SMACK label back.
   - Samsung's value comes from the package manifest (`native.userdata` in
     `/opt/share/packages/9Ur5IzDKqV.xml`), so restoring needs nothing saved.
   - Samsung removes the wrapper from the app list at every boot, so the row
     cannot be patched for a while. A YouTube started in that window (the
     remote's key, voice) runs with Samsung's flags alone until it is closed,
     so every pass (60 s) looks at the command lines in `/proc` for Cobalt's
     launcher with exactly `--dial_name=YouTube` and no `--content=` folder at
     all, closes that YouTube, waits up to 5 s for it to exit and starts it
     again with the patched flags (`app_launcher -t`, then
     `-s com.samsung.tv.cobalt-yt -u 5001 USERDATA`, up to 3 tries). A Cobalt
     with any content folder (ours, Vetro's, TizenTube Standalone's) and other
     Cobalt apps (`YouTubeTV`, `YouTubeKids`) are never touched. After 2
     restarts in a row that leave YouTube unpatched, it is left alone until it
     closes, so restarts cannot loop.
2. **Trust.** A CA of its own (key root-only, in `/opt/tv-suite/var/patchd`)
   and a `www.youtube.com` certificate. The CA is added only to a copy of
   Cobalt's content folder (`…/share/tvs`, 2.6 MB), so no other app and not the
   TV's trust store trusts it.
3. **Proxy** on `127.0.0.2:8102`:
   - Every `CONNECT` is a plain tunnel, except `www.youtube.com:443`.
   - That one is TLS-terminated with our certificate and relayed request by
     request to the real site, with the TV's libssl and CA bundle.
   - The `/tv` page is fetched uncompressed, gets
     `<script src="/tv-suite/tizentube.js">` before `</body>` and a permissive
     CSP (Cobalt closes a page without one). The proxy serves the script itself.
   - `Alt-Svc` is dropped so Cobalt does not move to QUIC around the proxy.
   - Plain HTTP is refused, except to the TV's own web server: Cobalt's DIAL
     traffic (`POST http://localhost:8080/ws/apps/YouTube/dial_data` at the
     start of casting) is relayed to `127.0.0.1:8080`, request line rewritten
     to origin form and `Connection: close`. Only `localhost`/`127.0.0.1` on
     port 8080: no other host, no other port, and https is never reachable
     this way.
4. **Script.** TizenTube (reisxd, GPL-3.0) from npm via jsdelivr:
   - this build pins `1.15.2` with its SHA-256;
   - the file is checked on every load;
   - `update` installs npm's latest release (trust on download: npm publishes
     no hash of this file).

The proxy list ends in `direct://`, so if tv-patchd is not running YouTube
still opens, unpatched.

## Switching off

`tizentube: false` (or `undo`, or **Undo all changes** in the manager):
- writes Samsung's flags back;
- deletes the content copy;
- closes YouTube, so its next start uses the stock flags.

Without tv-patchd, a reboot leaves the row pointing at a dead proxy (YouTube
falls back to direct) and at the content copy (still on disk), so YouTube keeps
working.

Vetro, uninstalled without its restore, had left the row patched with its own
proxy. tv-patchd recognises that value (`other-proxy`) and replaces it with its
own when switched on. Vetro's files (`…/share/vyt`,
`…/share/vetro-youtube`) are not touched; on tv-living they were deleted by
hand on 2026-11-10.

## Not done

- The plan's `cobalt_launcher` bind-mount shim. Cobalt reads its flags from
  the launch bundle the wrapper builds from the database row, so there is no
  argument list for a shim to extend.
- The watch for an unpatched YouTube rides the row's own pass, once a minute:
  a YouTube started between boot and the row being patched can run unpatched
  for up to that minute before it is restarted (at most 2 restarts in a row,
  and never while `tizentube` is off).
- Only the TV's own web server (`localhost:8080`) is relayed for plain HTTP.
  Any other plain request from Cobalt (none is sent today) still gets a 405.
- Only `www.youtube.com`/`youtube.com` are opened. If YouTube ever serves its
  TV page from another host, that page tunnels and YouTube runs unpatched.
