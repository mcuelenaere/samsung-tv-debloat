# Dropbear SSH on the Samsung TV

Build recipe for the TV's SSH server: **dropbear 2026.95** as a statically
linked ARMv7 multi-call binary. Root login uses public-key authentication only.

It ships as the `tv-dropbear` component, installed by `tv setup`. The unit is
[`dropbear.service`](../../rooting/payloads/persistence/dropbear.service); how it
starts at boot is in
[`../../rooting/payloads/persistence/README.md`](../../rooting/payloads/persistence/README.md).
No prebuilt binary or private key is stored here.

## Build

Requirements on the host:

- macOS or Linux with `shasum` and `file`;
- Docker with multi-platform/QEMU support.

Run:

```bash
cd third_party/dropbear
./build-dropbear.sh
```

The script fetches the commit-pinned `mkj/dropbear` release tag (`DROPBEAR_2026.95`,
commit `c83774d6d8271172def0d430af521b4605133e0d`) and builds inside `alpine:3.25`
using `linux/arm/v7`. Upstream's release tarballs are `git archive HEAD` of the
tagged commit (including `./configure`), so pinning the commit SHA lets Renovate
update the tag and commit digest together.

Output:

```text
third_party/dropbear/out/dropbear
```

The tested file identification is:

```text
ELF 32-bit LSB executable, ARM, EABI5, statically linked, stripped
```

The packaged build was also verified byte-for-byte against the binary deployed
on the TV:

```text
Size:    325772 bytes
SHA-256: 4ef0d338a255b8015db375890c2a0217a5d3b8b092335b92e9be8a7f7e58b536
```

The build includes `dropbear`, `dropbearkey`, `dbclient`, and `scp` in one
multi-call executable. The TV only gets `dropbear` and the `dropbearkey` alias. `LDFLAGS=-static` is intentional: Alpine ARMv7's static CRT objects
conflict with dropbear's default `-Wl,-pie` linker flags.

## On the TV

```text
/opt/tv-sshd/bin/dropbear                   the binary (root-only)
/opt/tv-sshd/bin/dropbearkey -> dropbear    relative alias
/opt/tv-sshd/authorized_keys                0600
/opt/tv-sshd/dropbear_ed25519_host_key      0600, made on the first start
/run/dropbear.log                           log, gone at reboot
```

An update replaces only the binary, its alias and the unit. Keys and the host
key stay.

## Why the unit looks the way it does

- **Runs from `/run`.** An unsigned ELF under `/opt` fails with
  `Operation not permitted` (UEP), so the unit bind-mounts `/opt/tv-sshd` at
  `/run/opt/tv-sshd`.
- **`-D /opt/tv-sshd`.** `/root` is read-only, so `~/.ssh` cannot be used.
  Dropbear also rejects a key folder with a group-writable parent, which rules
  out `/run`: `/run must be owned by user or root, and not writable by group or
  others`.
- **`dropbearkey` in `ExecStartPre`.** Dropbear does not create a host key named
  with `-r`; it exits with `No hostkeys available`. `-R` would make a new
  identity on every start.
- **The alias.** The binary picks its program from `argv[0]`, so `dropbear
  dropbearkey` starts the server.

Port 22 listens on every interface and no firewall rule is added: keep the TV on
a trusted network.

`wtmp_write ... /dev/null/wtmp` and `lastlog_openseek` in the log are harmless.
