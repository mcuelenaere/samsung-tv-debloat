# Hardware validation remaining

The host-side implementation and its fixtures are complete. The following
checks still require an authorized TV and are intentionally not run by the
agent or the host test suite.

## Standalone root

- Run `tv root <tv> --check` on each reviewed build and confirm the
  fingerprint gates match the expected UID, build, kernel, Tizen, FDET and
  PontusM capabilities.
- Run `tv root <tv> --command 'id'` and confirm UID/GID 0 and the exit marker
  on the QN90B/S95B .NET 6 payload and on a positively identified .NET Core
  3.1 target.
- Confirm staged files are removed after success and after an ordinary error.
- Verify a concurrent `tv root` / `tv setup` attempt reports `busy`.

## Archive root route

Target evidence: on 2026-11-30 an LS32FM702 (`T-RSLMFWWC-0090-REL-202608271949`,
Tizen 9.0, armv7l, kernel 5.4.261, no `/dev/sdp_pqe_fdet`, but a world-writable
`/dev/sdp_mem`) was rooted with upstream v0.0.13 `archive-root probe`:
authenticated UID/EUID/GID/EGID 0, `CapEff 0000003fffffffff`, runtime 6.0
detected, system files unchanged, staging cleaned. Its prerequisites match this
route's probes: `/usr/bin/dotnet cap_setgid,cap_sys_admin=ei` and
`/usr/sbin/sdbd-tarlauncher cap_setgid,cap_setuid=eip`, and `tar --to-command`
is available.

The port in `crates/tv-root/src/archive.rs` is covered by host tests: key and
archive generation, signature verification, staging and cleanup ordering,
identity and exit-status parsing, and a complete `tv setup` run against a fake
transport. Those tests are not a substitute for a TV run.

- Run `tv root <tv> --check` and confirm the archive assessment reports the
  prerequisite markers and effective capabilities, and that a PontusM build
  still selects FDET under `auto`.
- Run `tv root <tv> --route archive --command 'id'`; confirm the identity
  markers, `archive-command-exit=0`, and that the staging directory and both
  `on-demand` files are gone afterwards.
- Repeat with a failing command; its own status must be reported and staging
  must still be removed.
- Run `tv setup <tv> --route archive` with a bundle built for that exact build;
  confirm the driver completes, `setup-status=ok`, and that the hashes of
  `/etc/passwd` and `/usr/share/sdbd/public.pem` are unchanged.
- Only then add that build to `compatibility::ARCHIVE.additional_tested_builds`.

## One-shot setup and packages

- Build the static ARM `tv-pkg` (separate implementation) and every suite
  component, then run `rooting/build-suite-bundle.sh`. The same bundle must
  install on every tested build.
- Fresh install: `tv setup <tv> --bundle <dir> [--key <pub>]`; confirm every
  component is registered, `tv-authd` answers on the broker socket, the UI is
  registered, and the five services are active.
- Idempotent update: rerun setup with identical packages (`tv-pkg` should
  report `unchanged`) and with a changed package (only that component should
  change). Confirm grants, trust, configuration, host keys and
  `authorized_keys` survive.
- Confirm the persistence hook is applied last and that an unknown live hook
  fails closed without replacement.
- Cold boot: confirm Dropbear, `tv-authd`, the popup daemon, blocker, proxy and
  UI startup, and that the manager/dock remains usable.

## SSH key enrollment

- `tv ssh-key add <tv> <public-key>` then confirm the TV prompt shows the
  expected fingerprint and comment.
- Deny leaves `authorized_keys` unchanged and deletes the drop file.
- Allow adds the key exactly once; repeating the same key does not duplicate
  it, and existing comments/keys remain intact.
- Confirm the drop is ignored when it is a symlink, too large, not text or
  contains no valid public key.

## Read-only results: tv-living.home, 2026-11-11

Target: `T-PTMDEUC-REL-202602250226`, Linux `5.4.77`, `armv7l`,
`sdbd 2.2.31`, plugin `3.8.5_TV_REL`, developer host `172.17.2.206`.

- SDB connect, `capability:` and ordinary shell verbs work with the native
  client.
- Plain `0 appinstall tpk nonexistent.tpk` reaches pkgcmd and reports
  `Package not found [-5]`.
- **The reference `samsung-tv-root` rooting method still works on this TV.**
  Its `qn90b root --command 'id'` completed the compatibility preflight,
  auto-selected the .NET Core 3.1 payload, reached `uid_after=0`,
  `euid_after=0`, `gid_after=0`, `egid_after=0`, and ran:
  `uid=0(root) gid=0(root) ... context="User"` with `[exit:0]`.
- The same reference call initially failed once with `self credential not
  found`; a retry succeeded. This matches the reference note about occasional
  lost injections.
- The native `tv-sdb` path is now fixed and matches the reference:
  `tv root 172.17.2.110 --check` passes, and
  `tv root 172.17.2.110 --command 'id'` returns UID/GID 0 with `exec_begin`.
  The three native fixes are recorded in
  [`sdb-foothold-blockers.md`](sdb-foothold-blockers.md): the bash callback
  URL must use `host/port`, an early shell CLSE is a normal redirected-output
  close rather than a refusal, and the FDET task tag must use the
  reference-compatible 14-character `qnroot…` form.
- Little Snitch/firewall was not the cause; the reference Python listener and
  the native listener both received callbacks once the URL syntax was fixed.
- `tv ssh-key add` validated the existing public key, pushed it to
  `/home/owner/share/tmp/sdk_tools/ssh-key.pub` and tv-authd logged
  `approval_queued label=sdb-push ... kind=ssh_key`. The prompt timed out, the
  daemon logged `access=ssh_key_denied ... reason=prompt_timeout`, deleted the
  drop file and left `authorized_keys` unchanged.

- All component artifacts built successfully: static musl `tv-authd` and
  `tvauth-cli`, gnueabi `tv-auth-popupd`, `tv-blockd` and `tv-patchd`, the
  `org.tvauth.ui` TPK, and static Dropbear. The setup bundle was assembled at
  `rooting/out/setup-bundle` with target
  `T-PTMDEUC-REL-202602250226` and bundle digest
  `be7f74398f7b1bd2d7345a1fe29b3fc3cba2bbaaddffdebb3b8e44656b0646fa`.
- The separate `tv-pkg` implementation verified every generated package:
  `org.tvauth.ui`, `tv-auth-popupd`, `tv-authd`, `tv-blockd`, `tv-dropbear`,
  `tv-patchd`, `tv-pkg` and `tvauth-cli` all report `ok`.

No setup, package install, persistence change or reboot was performed. The
reference tool's staged payloads and temporary scripts were removed after the
root test. The setup bundle was not pushed to the TV because setup was out of
scope for this run.
