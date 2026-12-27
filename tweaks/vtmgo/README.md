# VTM GO (`vtmgo`)

A [tv-patchd](../../bins/tv-patchd/README.md) tweak.

`vtmgo: true` skips ad breaks in VTM GO (`P32gyYud3Y.VTMGO`). Blocking hosts
cannot do that: DPG stitches the ads into the stream itself. The app is only a
shell around `https://samsung.vtmgo.be/release/index.html`, so tv-patchd adds
a script (`src/vtmgo.js`) to that page:
- when the player reports an ad break, it calls the player's own
  `adBreak.skip()`, which seeks to the end of the break. Live TV is left
  alone: the end of a break has not been broadcast yet;
- it drops the pause ads from the play-config response.

VTM GO has no `--proxy` and `--content` flags like Cobalt's, so its requests
get here differently (all but the first of these is `crates/tv-mitm`):

1. **Certificate.** A CA and a `samsung.vtmgo.be` certificate in
   `/opt/tv-suite/var/patchd`, both for 397 days and renewed 30 days before
   that.
2. **Trust** (`trust.rs`). Tizen's web engine ignores `/etc/ssl`; it trusts the
   CAs in the NSS database `/opt/usr/home/owner/.pki/nssdb`, **which all web
   apps share**. So this CA is constrained to that one name, and its key is
   deleted once it has signed the certificate: nothing else can be issued from
   it. Apps can write to that folder, so the import runs in a child process
   (`tv-patchd nss-trust`) as the owner user, with the TV's `libnss3`.
3. **Listener** on `127.0.0.2:443`. It relays to the real site like the YouTube
   proxy, with the real certificate checked. It asks the name servers of
   `/etc/resolv.conf` for the address itself (`dns.rs`), because `/etc/hosts`
   now points here. Only the page changes; it is never cached.
4. **Redirect** (`redirect.rs`). `/run/tv-suite/hosts.redirect` makes tv-blockd
   add `127.0.0.2 samsung.vtmgo.be` to `/etc/hosts`. It is written last and
   removed first, and the unit's `ExecStopPost` removes it however tv-patchd
   ends, so VTM GO then opens unpatched within a few seconds. Without
   tv-blockd running there is no redirect (`details.state` is `waiting`).

`false` or `undo` removes the redirect, the CA from the database and the
certificates, and closes VTM GO. The TV suite app hides the switch where VTM GO
is not installed.

`cargo test -p tweak-vtmgo` also runs the script's test, when there is a
`node`.
