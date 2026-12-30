# Samsung TV debloat & customization suite

Sets up a 2022 Samsung Tizen TV (PontusM: QN90B, S95B and siblings) from your
computer in one command and installs a small suite of on-TV services:

- **tv-blockd** turns off Samsung's ads, tracking, telemetry and firmware
  updates ([details](bins/tv-blockd/README.md)).
- **tv-patchd** runs TizenTube (ad blocking, SponsorBlock, ...) inside the stock
  YouTube app and skips ads in the VTM GO, VRT MAX and Play apps
  ([details](bins/tv-patchd/README.md)).
- **TV suite**, an app on the TV that manages installed packages, per-app
  admin grants and SSH keys ([details](bins/tv-auth-ui/README.md)).
- **SSH** on port 22 (Dropbear), with key-only login.
- **tv-authd**, an authorization broker that asks you on screen before any app
  may run commands as the system user ([details](bins/tv-authd/README.md)).

Everything comes back by itself after a reboot.

> [!WARNING]
> This changes how your TV boots and relies on a device-specific access
> technique. There is no one-click uninstall, and a factory reset may not
> remove every change. You use this at your own risk. Your warranty probably
> does not cover the result.

## Supported TVs

This only works on firmware the toolchain has been checked against. One
release bundle covers every build that `tv root --check` accepts; `tv setup`
refuses the rest. Setup also only replaces Samsung's boot hook when it is
byte-identical to the stock copy it was reviewed against, and fails closed
otherwise.

| Firmware build               | Status   |
| ---------------------------- | -------- |
| `T-PTMDEUC-REL-202602250226` | tested |
| `T-PTMAKUC-REL-202310071804` | tested |
| other `T-PTM…` builds        | untested; `tv root --check` reports `compatible-untested` |

The TV's Settings menu only shows a shortened version number. Step 4 below
prints the full build ID.

If Vetro is installed, use its "Restore the TV" and uninstall it first: its
blocker and tv-blockd fight over `/etc/hosts`, so `tv setup` refuses to run
while Vetro is present.

## Quick start

### 1. Download

From the [latest release](https://github.com/mcuelenaere/samsung-tv-debloat/releases/latest),
download the archive for your computer and extract it:

| Computer              | Archive                              |
| --------------------- | ------------------------------------ |
| macOS (Apple Silicon) | `tv-suite-<version>-macos-arm64.tar.gz` |
| Linux (x86_64)        | `tv-suite-<version>-linux-x86_64.tar.gz` |
| Windows (x86_64)      | `tv-suite-<version>-windows-x86_64.zip` |

The folder contains `tv`, its helpers `tv-root` and `tv-setup`, and
`tv-setup-bundle/`, which holds what gets installed on the TV. Keep them
together, and run every command below from inside that folder. On Windows,
type `.\tv.exe` wherever this guide says `./tv`.

> v0.0.1 shipped the files separately. If that is what you downloaded, rename
> them to `tv`, `tv-root` and `tv-setup` (keep `.exe` on Windows), put them in
> one folder, and add `--bundle setup-bundle` to the `tv setup` command.

On macOS, the binaries are not notarized, so clear the download quarantine
first:

```bash
xattr -dr com.apple.quarantine .
```

### 2. Find the TV's IP address

Settings → General → Network → Network Status → IP Settings. Give the TV a
fixed address in your router if you can. The examples below use
`192.168.1.50`.

### 3. Turn on Developer Mode

1. On the TV, open **Apps**.
2. Type `1` `2` `3` `4` `5` on the remote (use the on-screen number pad if the
   remote has no digits).
3. Switch **Developer mode** to **On**, and enter **your computer's** IP
   address as the Host PC IP.
4. Restart the TV: hold the remote's power button until the Samsung logo
   appears.

The TV only accepts connections from that host IP. During setup it also opens
a connection back to your computer, so allow incoming connections if your
firewall asks (macOS, Windows Defender, Little Snitch, ...).

### 4. Check compatibility

This only reads information and changes nothing:

```bash
./tv root 192.168.1.50 --check
```

Look at the `Compatibility:` line. `tv setup` only runs when it is `tested` or
`compatible-untested`.

### 5. Install

```bash
./tv setup 192.168.1.50 --key ~/.ssh/id_ed25519.pub
```

`--key` is optional. It authorizes that public key for SSH login. Setup takes
up to a few minutes and ends with `setup=ok`. On some TVs it
also needs `openssl` on your computer, and says so if that is missing: macOS and
most Linux systems have it, on Windows you install it yourself. Reboot the TV once afterwards:
Samsung Home only adds **TV suite** to Apps after a restart. Re-running it is how you update.
It leaves unchanged components alone and is meant to keep your settings, grants
and keys.

### 6. Use it

- Open **TV suite** from the TV's app list.
- `ssh root@192.168.1.50`, if you passed `--key`.
- To add another SSH key later, run `./tv ssh-key add 192.168.1.50 <key.pub>`
  and accept the fingerprint prompt on the TV.
- Manage the installed components over SSH with `tv package`:

  ```bash
  ./tv package 192.168.1.50 list
  ./tv package 192.168.1.50 status tv-blockd
  ./tv package 192.168.1.50 install tv-setup-bundle/packages/tv-blockd.tvpkg
  ```

  It runs the TV's own `tv-pkg` as `root@<tv>`, so it needs the SSH key from
  `--key` (or one added with `tv ssh-key add`).

You can turn Developer Mode off afterwards. `tv setup` and `tv ssh-key add` go
through Developer Mode, so turn it back on when you need them.

## Uninstall

```bash
./tv uninstall 192.168.1.50
```

This removes every component in reverse install order. It also deletes the
boot-time unit list and puts Samsung's original boot hook back. `tv setup`
keeps a copy of that hook on the TV the first time it replaces it. Add
`--purge` to also delete your settings, SSH keys and host key, app grants and
the TV's own signing CA. Reboot the TV afterwards to clear what is still in
memory.

Like `tv setup`, this runs over Developer Mode, not SSH, and needs the
`tv-setup-bundle` for your firmware. A TV set up before the hook backup existed
has no copy of Samsung's original: pass a byte-exact copy with
`--original-hook <file>` (the TV must be running that exact firmware), or the
suite's hook stays in place, doing only Samsung's own boot step.

Apps the TV suite signed with the TV's own CA (anything you installed from its
store) stay installed. After `--purge`, a fresh `tv setup` creates a new CA, so
those apps must be reinstalled before they can be updated.

## Troubleshooting

| Message | What to do |
| ------- | ---------- |
| `TV did not connect to the callback within the deadline` | A firewall blocked the TV's connection back to your computer, or the Developer Mode Host PC IP isn't this computer's current IP. |
| connection refused / timeout on port 26101 | Developer Mode is off, the TV wasn't restarted after you turned it on, or the IP is wrong. |
| `setup bundle targets X, TV reports Y` | The release bundle was built for a different firmware. See [Supported TVs](#supported-tvs). |
| `busy: ...` | Another `tv root` / `tv setup` run against this TV is in progress on this computer. |
| `helper tv-setup was not found` | `tv-setup` isn't next to `tv` (or v0.0.1 files weren't renamed). |

Add `--verbose` to `tv root` or `tv setup` to log the SDB traffic.

## Development

Each component's README covers its design. Notes on the TV's firmware live in
`docs/`, the longer reverse-engineering write-ups in `research/`.

### Repository layout

```text
bins/
  tv/               host CLI: `tv sdb`, `tv ssh-key`, external `tv-<name>`
  tv-bundle/        reproducible .tvpkg and setup-bundle builder
  tv-pkg/           on-TV component manager
  tv-authd/         authorization broker daemon
  tv-auth-cli/      tvauth-cli system-role client
  tv-auth-popupd/   persistent prompt/toast overlay
  tv-auth-ui/       org.tvauth.ui manager TPK
  tv-blockd/        hosts/telemetry/OTN blocker
  tv-early-init/    pre-systemd handoff and recovery helper (research)
  tv-patchd/        runs the tweaks
tweaks/
  youtube/          TizenTube in Samsung's YouTube
  vtmgo/            ad skipping in VTM GO
  vrtmax/           pre-roll skipping in VRT MAX
  play/             ad skipping in Play
  custom-home/      the Home key opens the suite's dock
crates/
  tv-proto/         tv-authd wire protocol and clients
  tv-sdb/           native SDB transport
  tv-ssh-key/       OpenSSH public-key parser and fingerprints
  tv-efl/           EFL/Elementary/Ecore FFI (TV sysroot)
  tv-tweak/         what a tweak is, and its switch
  tv-mitm/          server that adds a script to an app's pages (TV sysroot)
  tv-tizen/         vconf, pkgmgr DB, app launch, libcurl (TV sysroot)
third_party/
  dropbear/         third-party Dropbear build recipe
toolchain/
  cross-build.sh    pinned Rust cross-build containers
  sysroot/          TV shared-library fetch script and generated sysroot
research/re/        reverse-engineering notes
rooting/            nested workspace, excluded from the main one
  bins/tv-root/     external `tv root`
  bins/tv-setup/    external `tv setup`
  crates/tv-root/   access and compatibility checks, bundle and setup orchestration
  payloads/fdet/    managed .NET FDET helper assembly
  payloads/persistence/ AT-HUB hook and guarded persistence assets
  packages/         reviewed component package specs and fixed order
docs/               platform notes
```

`rooting/` is a nested Cargo workspace. The main workspace has no path
dependency on it, so `cargo build` and `cargo test` still work in a checkout
where `rooting/` is physically absent.

### Host checks

```sh
cargo fmt --all --check
cargo clippy -- -D warnings                  # default members
cargo test                                   # default members

cd rooting
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
```

The default members avoid linking TV libraries. `bins/tv-auth-ui`,
`tv-auth-popupd`, `tv-efl` and `tv-tizen` still need the TV sysroot or a Linux
host for their EFL-specific targets.

### Building `tv` from source

```sh
cargo build --release -p tv
target/release/tv sdb -s <tv> shell 0 vd_applist
target/release/tv ssh-key add <tv> ~/.ssh/id_ed25519.pub
target/release/tv root <tv> --command 'id'
target/release/tv setup <tv> --bundle <bundle-dir> --key ~/.ssh/id_ed25519.pub
```

`tv` handles `sdb`, `ssh-key` and `package` itself; `tv package` runs the
TV's installed `tv-pkg` over the system `ssh`. `tv root` / `tv setup` discover
`tv-root` / `tv-setup` beside the executable (then on `PATH`). Release archives place the helpers
together; a sparse checkout simply omits the rooting ones.

`tv ssh-key add` validates the public key locally and pushes it to
`/home/owner/share/tmp/sdk_tools/ssh-key.pub`. Nothing is authorized until the
user accepts the fingerprint prompt on the TV.

### Releasing

Raise the version in [`VERSION`](VERSION), which every component gets, and merge
that. Then run the **Release** workflow; it tags `v<version>`.

### TV builds

TV builds run in pinned Rust containers through `toolchain/cross-build.sh`
(except the dependency-free `tv-early-init`, which invokes `rustc` directly):

```sh
toolchain/sysroot/fetch-tv-sysroot.sh   # TV_HOST=root@<tv>; needed for gnueabi
bins/tv-authd/build-armv7.sh            # musl
bins/tv-auth-cli/build-armv7.sh         # musl
bins/tv-early-init/build-armv7.sh       # musl, direct rustc
bins/tv-auth-popupd/build-armv7.sh      # gnueabi
bins/tv-auth-ui/build-ui.sh             # gnueabi + unsigned TPK
bins/tv-blockd/build-armv7.sh           # gnueabi
bins/tv-patchd/build-armv7.sh           # gnueabi
toolchain/cross-build.sh gnueabi build --locked --release -p tv-tizen --example probe
```

Unsigned ELFs only execute from `/run` (UEP); see `docs/samsung-tv-uep.md`.

### Setup bundle

After the component binaries and the separately built static `tv-pkg` exist:

```sh
rooting/build-suite-bundle.sh
```

This emits every suite `.tvpkg` plus a setup bundle whose `setup-manifest.json`
hashes all payloads, packages, the thin on-TV driver and the guarded
persistence assets. The TV-side driver installs components through `tv-pkg`,
applies persistence last and prints a single `setup-status=ok` marker.

## License and attribution

Original code in this repository is licensed under the [MIT License](LICENSE).
Adapted third-party material remains under its original license; upstream
sources, revisions, and license notices are tracked in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
