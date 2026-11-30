# `rooting/`: isolated root acquisition and one-shot setup

This nested Cargo workspace is intentionally excluded from the main workspace
and from sparse Claude Code checkouts. The only interface the ordinary host CLI
uses is the external-command boundary:

```text
tv root ...   -> tv-root ...
tv setup ...  -> tv-setup ...
```

## Layout

```text
bins/tv-root/          one-shot FDET root command
bins/tv-setup/         one-shot suite setup
crates/tv-root/        compatibility, injection/capture, FDET, bundle, setup
payloads/fdet/         managed .NET 6 and .NET Core 3.1 FDET payload
payloads/archive/      managed signed-archive launcher payload (model independent)
payloads/setup/        thin on-TV setup driver
payloads/persistence/  AT-HUB hook, guarded apply script, unit sources
packages/              reviewed component specs and fixed order
build-suite-bundle.sh  assemble component packages and the setup bundle
docs/                  hardware-validation records and remaining checks
```

## Host checks

```sh
cd rooting
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
```

Tests use temporary directories, a scripted in-process sdbd and a fake setup
transport. They do not contact a TV, run privileged installers or apply
persistence.

## `tv root`

```sh
tv-root <tv> --check
tv-root <tv> --payload-dir <dir> --command 'id'
```

The command connects with native SDB, runs the compatibility probe, selects
the .NET 6 or .NET Core 3.1 payload only after positively identifying the
runtime, stages only `FdetProbe.dll` and `FdetProbe.runtimeconfig.json`, runs
one command through FDET, requires root identity and exit status zero, and
removes staging.

### Routes

Two root routes are available; `--route auto` (the default) keeps FDET on every
build its profile accepts and falls back to the archive route elsewhere. Use
`--route fdet` or `--route archive` to force one, and `--check` to print both
assessments without staging anything.

| | `fdet` | `archive` |
| --- | --- | --- |
| Mechanism | `/dev/sdp_pqe_fdet` physical-memory exploit | Samsung's signed-archive launcher |
| Build gate | QN90B/PontusM profile | prerequisite probes only |
| Payload | `payloads/fdet/out/{modern,legacy}` | `payloads/archive/out/{modern,legacy}` |
| Host needs | the payload build | the payload build **and OpenSSL** |
| Kernel bug | yes | none |
| UEP bypass | separate, per-build | not provided |

The archive route generates a fresh RSA key pair per attempt, signs a one-member
archive containing the root command, and lets Samsung's capability-bearing
`dotnet` and `sdbd-tarlauncher` run it with root credentials inside a private
mount namespace. It verifies `/etc/passwd` and `/usr/share/sdbd/public.pem` are
unchanged afterwards and removes its staging, including the `on-demand` archive
and signature. See `payloads/archive/README.md` for the chain and its limits.

`tv setup` accepts the same `--route` option and prints the route it used.

### `tv root` on a TV without an FDET device

```sh
dotnet build rooting/payloads/archive/TvArchiveRoot.csproj -c Release \
    -o rooting/payloads/archive/out/modern
rooting/target/debug/tv-root <tv> --route archive --command 'id'
```

## `tv setup`

```sh
tv-setup <tv> --bundle <dir> [--key <public-key>]
```

The host verifies every bundle hash, takes a per-target lock, runs the
compatibility preflight and stages the managed payload, `tv-pkg`, the packages,
the setup driver, the plan and an optional initial public key. One-shot FDET
root runs the driver; the driver installs components in the fixed order through
`tv-pkg` and applies the guarded persistence hook last. No host SSH connection
or persistent root agent is used.

## Payload builds

The managed payload source is in `payloads/fdet/`. Build the modern and legacy
assemblies separately, then place them in the paths consumed by
`build-suite-bundle.sh`:

```text
payloads/fdet/out/modern/FdetProbe.dll
payloads/fdet/out/modern/FdetProbe.runtimeconfig.json
payloads/fdet/out/legacy/FdetProbe.dll
payloads/fdet/out/legacy/FdetProbe.runtimeconfig.json
```
