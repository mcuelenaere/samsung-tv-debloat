# tv-authd — authorization broker with approval UI

`tv-authd` runs with system privileges, listens on a local Unix socket,
identifies callers through `SO_PEERCRED`/`SO_PEERSEC`, and executes a shell
command only after an exact package-level grant. It also installs, removes and
lists packages, after a prompt that shows what is in them, and controls remote
access (SSH and SDB).

The wire contract is in [`PROTOCOL.md`](PROTOCOL.md).

## How a request is decided

```text
ordinary package --exec--> tv-authd
                              │
                    exact persistent grant?
                    yes ──────┴──────> execute /bin/sh -c
                    no
                              │
                              ▼
                    ui.prompt over the same socket
                              │
              ┌───────────────┼───────────────┐
           deny            allow once      always allow
              │               │               │
          no execute       execute once    persist grant
                                          then execute
```

The approval UI is `User::Pkg::org.tvauth.ui` (configurable), UID 5001. It may
only use UI methods. Ordinary packages may use `exec` and prompted `pkg.*`;
uid 0 with the `System::Privileged` label may use `pkg.*` without a prompt
(never `exec`). A missing, unexpected, or non-package label is rejected.

Only one prompt is visible globally, and only one request per package label may
be pending. Prompt decisions are bound to a fresh 128-bit nonce, the prompt ID,
the registered UI connection, and a timeout. Timeouts, UI disconnects, a popup
that does not attach in time, and stale/nonce-mismatched decisions all deny
without executing.

## Host tests

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

Tests cover request parsing, framing limits, oversized frames, strict
grant-file parsing and corruption, package-signature binding and legacy
migration (including preserving `notify`), per-app notify modes, role
separation, approval queueing and queue exhaustion, deny/once/always, nonce
rejection, timeouts, UI disconnect, requester hangup, grant
persistence/revocation, execution, process-group timeouts, output truncation in
both streams, EINTR handling, package staging (allowlist, symlinks, size caps,
cleanup), zip hygiene and manifest parsing, identity/privilege policy,
signature labelling, trust material and mount parsing (two CAs), `pkgcmd`
output handling, the full install prompt/approve/deny/failure flows, uninstall
prompting and policy (`protected_package`, `unknown_package`), `pkg.list`
database parsing, the root role (prompt-free install/removal with a notice,
`exec` refused), and re-signing (templates, reference encoding, signature-file
recognition, author-mismatch refusal, archive rewrite), and the WAS backend
(`/etc` symlink overlay without `release`, wascmd invocation, pkgcmd+Home
fallback). The
integrated suite is 130 Linux tests. Linux integration
tests run in Docker:

```sh
docker run --rm --platform linux/amd64 -v "$PWD:/src" -w /src rust:1-bookworm \
  sh -eu -c 'cargo test --locked'
```

## ARMv7 build

```sh
./build-armv7.sh
```

This cross-compiles a static stripped ARMv7 musl binary into `out/tv-authd`
from a pinned native (amd64/arm64) Rust container (`toolchain/cross-build.sh`), linking with `rust-lld`, then
checks its `--help` output under ARM emulation. A full build takes about 8 s
(the previous fully emulated build took about 100 s).

## CLI defaults

| Option | Default | Purpose |
|---|---|---|
| `--socket` | `/run/tv-auth/broker.sock` | Unix socket |
| `--grants` | `/opt/tv-auth/grants.json` | persistent grants |
| `--log` | `/run/tv-auth/tv-authd.log` | bounded log |
| `--socket-gid` | `100` | `root:users` socket group |
| `--ui-package` | `org.tvauth.ui` | approved UI package |
| `--ui-uid` | `5001` | approved UI UID |
| `--prompt-timeout-ms` | `60000` | decision timeout |
| `--ui-attach-timeout-ms` | `10000` | wait for `tv-auth-popupd` to (re)attach |
| `--prompt-queue-max` | `8` | pending requests |
| `--staging-dir` | `/opt/tv-auth/staging` | package staging (`0711`, wiped at start) |
| `--max-package-bytes` | `134217728` (128 MiB) | staged package cap (max 256 MiB) |
| `--pkgcmd` | `/usr/bin/pkgcmd` | stock installer |
| `--sqlite3` | `/usr/bin/sqlite3` | read-only package database access |
| `--pkgdb` | `/opt/dbspace/.pkgmgr_parser.db` | pkgmgr package database |
| `--xmlsec1` | `/usr/bin/xmlsec1` | on-device XML-DSig signer |
| `--no-was` | off | use `pkgcmd` only (no Samsung Home registration) |
| `--trust-root` | `/opt/tv-auth/trust` | CA material and fingerprint list |
| `--no-trust` | off | skip trust enrollment (development only) |
| `--no-package-support` | off | serve `exec` only |
| `--enroll-trust` | off | verify/repair the bind mounts and exit |

## Package installation

`pkg.install` stages a wgt/tpk into `/opt/tv-auth/staging/` (`0711`; staged
files `0644`; wiped at startup), parses its manifest, and prompts with
`kind: "install"`. Only after
the user approves does it enroll trust and run `pkgcmd -i -t <type> -p <staged>`.
The source allowlist is `/opt/usr/home/owner/**`, `/opt/media/**`, and `/tmp/**`;
packages are capped at 128 MiB by default (`--max-package-bytes`, up to
256 MiB). Package operations never use the grant store and are always
interactive for app clients; see `PROTOCOL.md`.

Unsigned and foreign-signed packages are re-signed on-device after approval.
Tizen validates two chains with different domains: the author root must be
in `tizen-developer`, and the distributor root in `tizen-public`/`tizen-partner`
but *not* in `tizen-developer`. The daemon therefore enrolls two CAs and writes
`author-signature.xml` (`role-author`, all files) and `signature1.xml`
(`role-distributor`, the author signature plus all files) through `xmlsec1`.
It rewrites the staged archive in place, sets `re_signed: true`, and lets
`pkgcmd` validate the result. An upgrade is refused with
`author_mismatch_requires_reinstall` when the installed package was signed by a
different author, because Tizen rejects cross-author upgrades (`-12`).

Installs and removals go through **`webappservice`**, the same path `sdb
install` uses. The daemon runs the stock `/usr/bin/wascmd` under
`unshare -m` with a top-level symlink overlay of `/etc` that has no `release`
file, because that binary exits immediately on retail firmware. The overlay is
a directory of symlinks (one per `/etc` entry, pointing into a bind mount of
the real `/etc`) created in ~1 ms; no file data is copied:

- TPK installs now create the `widgetinfo` row and cached icon that Samsung
  Home ("My apps") reads, and removals delete them;
- the staged package keeps its `0711`/`0644` layout because `webappservice`
  copies it as UID 5001;
- the overlay is reused; only the top-level symlink list is rebuilt before each
  operation (one directory read), so startup and package operations are not
  delayed by `/etc` contents;
- `wascmd -u` refuses packages that were not installed through the SDK path
  (`is_sdk_app`); the daemon then falls back to `pkgcmd -u` plus an explicit
  Home cleanup (delete the `widgetinfo` row, remove the cached icon, set
  `memory/was/app_change=1`);
- `--no-was` restores the `pkgcmd`-only backend.

The firmware side of this (signature domains, `wascmd`, Samsung Home's
database) is in [`docs/samsung-home.md`](../../docs/samsung-home.md).

`pkg.uninstall` reads the installed package's metadata from
`/opt/dbspace/.pkgmgr_parser.db` through `sqlite3 -readonly` (the
`package_info` table joined with the "No Locale" label row). Reading the
database directly matters: `pkginfo --listpkg` enumerates every app over D-Bus
and takes about 16 s on this firmware, while the same rows are a ~10 ms query.
Only non-system, non-preload, removable `wgt`/`tpk` packages can be removed, and
platform-reserved package ids are refused first. `pkgcmd -u` takes the *package
id* via `-n` (`-p` is a package path and fails with `realpath fail`). Installs
and removals share one global lock.

`pkg.list` is the same read-only query and returns `pkgid`, `name`,
`pkg_version`, `pkg_type`, and `main_app_id` for every installed user package,
so an app store (for example Vetro) can tell what is installed or upgradable.

The root role (UID 0 with the exact `System::Privileged` label) may call
`pkg.install`/`pkg.uninstall`/`pkg.list` without a prompt, with the same
staging, policy, trust, and audit pipeline. Successful prompt-free operations
queue a `ui.notice` (`kind: "install"`/`"uninstall"`) so the user sees a toast;
`exec` remains package-only. `tvauth-cli` (`../tv-auth-cli`) is a static ARMv7 client for
this role (run it from `/run`: the VDFS in `/opt` rejects unsigned ELFs).

Trust enrollment and signing need `/opt/tv-auth/trust/` containing
`user-root-ca.pem` (distributor root), `author-root-ca.pem` (author root),
`fingerprint_list.xml`, `tizen-ca/` (both roots), and the four signing files
`user-author.key`/`.pem` and `user-distributor.key`/`.pem` (keys `0600`). The daemon verifies the material and
bind-mounts it over the stock `/usr/share/ca-certificates/...` paths **in PID
1's mount namespace** (`nsenter -t 1 -m`). This matters when the daemon runs in
a mount namespace of its own, while `pkgcmd` delegates the install to `pkgmgr-server` (`package-manager.service`,
`User=app_fw`, `PrivateMounts=no`), which only sees the root namespace. Mounts in
the daemon's namespace would be invisible to the validator. The mounts are
re-established at daemon start and before each install; `tv-authd
--enroll-trust` runs the same check once and exits.

Host validation covers staging, zip hygiene, manifest parsing, policy refusals,
approval plumbing, and `pkgcmd` invocation with a fake installer.

### Native UI staging and self-protection

The approval UI is now a native `type="capp"` package. UEP refuses to map an
ELF under `/opt`, so `ui_alias.rs` moves the installed binary to
`/opt/tv-auth/tv-auth-ui` and replaces `bin/tv-auth-ui` with a symlink to
`/run/opt/tv-auth/tv-auth-ui`, the boot hook's read-only mount of that
directory. Both survive a reboot, so the app can be launched before this daemon
is up. The daemon puts the file back before an install/upgrade and links it
again afterwards, also after a failed upgrade; its start repairs an interrupted
switch. A missing UI package is a no-op.

Because the UI is signed with the on-device CA, Tizen's same-author check would
otherwise let an ordinary package replace or remove it. `pkg.install` and
`pkg.uninstall` for `--ui-package` are therefore root-only; ordinary packages
get `manifest_forbidden` / `protected_package`. Both guards were exercised on
the live TV on 2026-11-08.

The native UI was deployed live on 2026-11-08 (daemon `86a7bcee…`, UI TPK
`0b71a21f…`), then still with a mount per file made by the daemon. A cold boot recreated the `/run` alias (`ui_alias=mounted`), kept
the Home row and Vetro grant, and the UI rendered the manager with the expected
SMACK label and a `/run/tv-auth/ui-bin/tv-auth-ui` mapping. The previous M4
daemon is at `/opt/tv-auth/tv-authd.m4-20261108`. The managed UI source remains
at git commit `7b39883`; a Partner-signed rollback TPK produced before removal
was kept locally under `ui/out/` (not committed).

WAS registers WGTs under their application id (the `<tizen:application id>`,
like Samsung's own installs) and TPKs under their package id; `wascmd -u` is
given the same id back, so the `pkgcmd+home` fallback only runs for packages
installed some other way.

The daemon never launches a UI: prompts and toasts go to the persistent
`tv-auth-popupd` (`../tv-auth-popupd`), which systemd keeps running.

## Grant file and package identity

The default path is `/opt/tv-auth/grants.json`. It is root-only mode `0600` and
must not be group- or world-writable. The approval UI creates **Always allow**
entries and removes them on revoke:

```json
{
  "version": 2,
  "grants": {
    "User::Pkg::org.example.consumer": {
      "granted_at": 1790000000,
      "notify": "first",
      "package_fingerprint": "sha256:..."
    }
  }
}
```

The key is the exact SMACK package label observed by the daemon. `notify`
(`every`, `first` or `never`; see `PROTOCOL.md`) is optional and only written
when it is not `every`. `package_fingerprint` is a SHA-256 of the installed
package's `author-signature.xml`:

- TPK: `/opt/usr/apps/<pkgid>/author-signature.xml` (or `/usr/apps/...`);
- WGT: `/opt/usr/apps/<pkgid>/res/wgt/author-signature.xml` (or `/usr/apps/...`).

The signature covers the manifest and signed files. A package upgrade, changed
reinstall, or different signer produces a different fingerprint; the grant is
removed and the next request prompts again. An identical reinstall keeps the
grant. The signature file and package directory must not be symlinks or
group/world-writable, and missing identity fails closed. Version-1 label-only
grants are migrated on first use by binding them to the package currently
installed under that label; a non-default `notify` mode is preserved.

Daemons from before `notify` existed reject grant files that contain it, so roll
back only after resetting it to `every`. Updates use a temporary file plus
`rename`, so a crash cannot leave a partial JSON document. A corrupt or untrusted
grants file prevents startup (fail closed); move it aside to recover, then
re-approve applications. A root administrator may still pre-seed the file
manually; the running daemon only reads it at startup, so restart the service
after external edits.

## Runtime layout

```text
/opt/tv-units/
    tv-authd.service

/opt/tv-auth/              # 0711 (traversal for UID 5001)
    tv-authd
    grants.json            # 0600
    staging/               # 0711, 0644 files, wiped at daemon start
    trust/                 # 0700
        user-root-ca.pem
        fingerprint_list.xml
        tizen-ca/

/run/opt/tv-auth/          # per-service read-only bind mount of /opt/tv-auth
    tv-authd

/run/tv-auth/              # 0711
    broker.sock
    tv-authd.log
```

The systemd unit **bind-mounts** the root-only binary at `/run/opt/tv-auth`
(a private read-only mount, outside UEP's checked prefixes) and runs it from
there — nothing is copied into `/run`. `/run/tv-auth` is mode `0711`: apps can
traverse it to connect to the known socket path but cannot list runtime entries.
The socket is mode `0660`, owner `root:users` (gid 100 on this TV), so UID-5001
apps in the `users` group can connect; package identity is still enforced by the
daemon. The daemon log is mode `0600` (and repaired from older `0644` files on
startup). The VDFS in `/opt` rejects unsigned ELFs, so the daemon (and any
`tvauth-cli` test client) executes from a copy under `/run`, not from
`/opt/tv-auth` directly.

## Approval UI

Two processes share the `User::Pkg::org.tvauth.ui` identity:

- `../tv-auth-popupd/` — the persistent prompt/toast overlay, started by its
  own systemd unit; it registers with `ui.hello`;
- `../tv-auth-ui/` — the user-launched grant manager TPK (`org.tvauth.ui`),
  which only uses `grants.*`.

UEP rejects ELFs mapped from `/opt`, so the daemon's `ui_alias.rs` exposes the
installed manager binary through a `/run` bind mount, and the popup unit maps
`/opt/tv-auth` at `/run/opt/tv-auth` like this daemon's unit. See the two
READMEs for behavior, build, and deployment.

## Remote access

`src/access.rs` keeps SSH (Dropbear) and SDB on or off, the SDB host, and the
SSH keys, so every change to who can reach the TV is audited. The focused
enrollment path is `tv ssh-key add <tv> <public-key>`: the host validates the
key and pushes it to the drop file; `tv-authd` parses it, shows the
kind/comment/fingerprint prompt (`kind: "ssh_key"`) and merges only the keys the
user allowed, atomically and without duplicates. The host never edits
`authorized_keys` directly. See `PROTOCOL.md`.

## Test client

`../tv-auth-cli` (`tvauth-cli`) is a small static Rust client for the uid-0 role:

```sh
../tv-auth-cli/build-armv7.sh
# on the TV: copy out/tvauth-cli to /run and run
/run/tvauth-cli list
/run/tvauth-cli install tpk /tmp/org.example.app-0.1.0.tpk
/run/tvauth-cli uninstall org.example.app
```

To act as an untrusted app, which the daemon should prompt for, run
`tvauth-cli exec <command>` under `systemd-run -p User=owner
-p SmackProcessLabel=User::Pkg::<installed pkgid>`.
