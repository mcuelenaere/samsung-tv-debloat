# YouTube (`tizentube`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`tizentube: true` runs TizenTube (ad blocking, SponsorBlock, DeArrow, ...)
inside Samsung's own YouTube app, with nothing installed. YouTube is a shell
around `https://www.youtube.com/tv`, and TizenTube is a script on that page.

How the script gets there is in [`crates/tv-mitm`](../../crates/tv-mitm/README.md).
Two things differ from the other apps: who has to trust our certificate, and
where the script comes from.

Only `www.youtube.com` comes to tv-patchd. Video, pictures and what YouTube
sends the TV's own web server when a phone casts do not.

## Trust (`cobalt.rs`)

Samsung's YouTube is Cobalt (`com.samsung.tv.cobalt-yt`), not Tizen's web
engine, and has a folder of CAs of its own. It also updates itself, and each
version has its own folder:

| Version | Folder | How our CA gets in |
|---|---|---|
| Downloaded | `installation_*/content/ssl/certs` in `/opt/usr/home/owner/apps_rw/com.samsung.tv.cobalt/data` | A file, written as YouTube's own user (`tv-patchd cobalt-trust`) |
| Part of the TV | `/usr/apps/com.samsung.tv.cobalt/content/app/cobalt/content/ssl/certs`, read-only | A copy of the folder with our CA, mounted over it until the next boot |

Cobalt looks a CA up by file name, which is a hash of the CA's name: change
`CA` and `CA_FILE` together.

Every pass (60 s) looks at all of them, so a new version has the CA within a
minute after it was downloaded; Cobalt starts it the next time YouTube opens.
There is no redirect unless all versions have the CA. If the version that is
running did not have it yet, YouTube is closed: it reads its CAs only when it
starts, and would refuse our certificate.

Cobalt shows a white screen and closes after about 20 s when it cannot read
its CAs at all, for example because of a wrong SMACK label.

## Script

TizenTube (reisxd, GPL-3.0) from npm via jsdelivr:
- this build pins `1.15.2` with its SHA-256;
- the file is checked on every load;
- `update` installs npm's latest release (trust on download: npm publishes no
  hash of this file).

It goes before `</body>`, with a permissive CSP: Cobalt closes a page without
one.

## Launch flags (`flags.rs`)

YouTube runs with Samsung's own flags. Up to v0.0.3 tv-patchd changed them in
webappservice's database, to give YouTube a proxy and a content folder, as
[Vetro](../../THIRD_PARTY_NOTICES.md) does. A YouTube with such a folder does
not trust our CA, so a value with `--content=` in it is replaced by Samsung's,
from the package manifest. The old content folder and certificates are deleted.
Vetro's own files are not touched.

## Limits

- tv-blockd has to run: it writes the redirect.
- A YouTube opened in the first seconds after power-on, before tv-patchd is
  ready, runs without TizenTube until it is closed.
- If Cobalt downloads a new version and YouTube is reopened within the same
  minute, it does not open; the next try works.
