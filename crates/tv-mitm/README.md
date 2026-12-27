# Standing in for an app's site (`tv-mitm`)

What the tweaks in [`tweaks/`](../../tweaks) share to add a script to an app's
web page. YouTube takes a proxy on its command line and uses only the proxy.
An app that is only a shell around a page on the web is described by a
`WebApp` (`webapp.rs`), and its requests get here like this:

1. **Certificate.** A CA and a certificate for the page's host in
   `/opt/tv-suite/var/patchd`, both for 397 days and renewed 30 days before
   that.
2. **Trust** (`trust.rs`). Tizen's web engine ignores `/etc/ssl`; it trusts the
   CAs in the NSS database `/opt/usr/home/owner/.pki/nssdb`, **which all web
   apps share**. So this CA is constrained to that one name, and its key is
   deleted once it has signed the certificate: nothing else can be issued from
   it. Apps can write to that folder, so the import runs in a child process
   (`tv-patchd nss-trust`) as the owner user, with the TV's `libnss3`.
3. **Listener** on port 443 of a loopback address of the app's own (VTM GO
   `127.0.0.2`, VRT MAX `127.0.0.3`). It relays to the real site, with the real
   certificate checked. It asks the name servers of `/etc/resolv.conf` for the
   address itself (`dns.rs`), because `/etc/hosts` now points here. Only the
   page changes; it is never cached.
4. **Redirect** (`redirect.rs`). `/run/tv-suite/hosts.redirect` makes tv-blockd
   add the host to `/etc/hosts`. It is written last and removed first, and the
   unit's `ExecStopPost` removes it however tv-patchd ends, so the app then
   opens unpatched within a few seconds. Without tv-blockd running there is no
   redirect (`details.state` is `waiting`).

The web engine may still have the real page in its cache (5 minutes for VRT
MAX), so an app that was used just before the switch went on can open unpatched
once more. A page with the script is never cached.

`false` or `undo` removes the redirect, the CA from the database and the
certificates, and closes the app. The TV suite app hides the switch where the
app is not installed.
