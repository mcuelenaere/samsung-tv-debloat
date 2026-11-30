# Managed signed-archive payload

`TvArchiveRoot.cs` is the managed half of the **archive root route**: root
through Samsung's own `sdbd-tarlauncher` instead of a kernel exploit.

It is ported from `SamsungTvArchiveRoot.cs` in
[`chris-ritsen/samsung-tv-root`](https://github.com/chris-ritsen/samsung-tv-root)
(Unlicense; see `../../THIRD_PARTY_NOTICES.md`), with one functional change: the
launcher inherits stdout/stderr instead of redirecting them into `launcher.log`,
because our root command's output must reach the host callback.

## When this route applies

Use it on TVs that have no `/dev/sdp_pqe_fdet` (the FDET device), or any build
outside the FDET profile. It needs only:

| Prerequisite | Checked by |
|---|---|
| `/usr/bin/dotnet` with `cap_setgid,cap_sys_admin=ei` | `getcap`, parsed in `archive.rs` |
| `/usr/sbin/sdbd-tarlauncher` with `cap_setgid,cap_setuid=eip` | same |
| `/usr/bin/tar --to-command` | `tar-to-command` probe |
| a Microsoft.NETCore.App runtime, 3.1 or 6+ | the shared runtime probe |
| the `SVE-2025-50109` package-name foothold | `require_shell_injection` |

No kernel bug, no model-specific addresses, no system-file changes. Root and a
UEP bypass stay separate results: this route does not disable UEP, which is why
the on-TV services keep using the `/run/opt/<service>` bind-mount trick.

## How it works

1. The host generates a fresh RSA-2048 key pair with OpenSSL, a `passwd` view
   mapping `owner` to uid 0, and a gzip'd tar holding one `launch.sh`.
2. `launch.sh` is the whole root command plus the identity evidence; it is
   signed with the private key (`openssl dgst -sha256 -sign`) and the signature
   is verified locally before anything is staged.
3. The DLL runs under Samsung's capability-bearing `dotnet`, unshares a mount
   namespace, makes it private, and bind-mounts our `public.pem` over
   `/usr/share/sdbd/public.pem` and our `passwd` over `/etc/passwd`.
4. It then runs
   `sdbd-tarlauncher --package_name <pkg> -xzf on-demand/<pkg>.tar.gz --to-command=/bin/sh`.
   The launcher verifies the archive against our key and feeds `launch.sh` to
   `/bin/sh` with root credentials.
5. The mounts are detached again, the staging directory and both `on-demand`
   files are removed, and the host re-hashes `/etc/passwd` and
   `/usr/share/sdbd/public.pem` to prove they are unchanged.

The command travels **inside the archive**, not as a pushed script: bash
UEP-verifies scripts by path under `/home`, `/opt`, `/tmp` and `/var`, while a
script read from stdin has no path to verify. A side effect is that the root
command is not limited to the 510-byte appinstall injection budget.

## Build

```sh
dotnet build TvArchiveRoot.csproj -c Release -o out/modern      # .NET 6
dotnet build TvArchiveRoot31.csproj -c Release -o out/legacy    # .NET Core 3.1
```

Only `TvArchiveRoot.dll` is consumed; the runtime configuration is generated per
target by `archive::runtime_config`, so one build serves both CLR generations.
A 3.1 build needs the .NET Core 3.1 reference packs from NuGet.

```text
out/modern/TvArchiveRoot.dll
out/legacy/TvArchiveRoot.dll
```

`tv-root` and `tv-setup` read these through `--archive-payload-dir` /
`--archive-legacy-payload-dir` (or `TV_ARCHIVE_PAYLOAD` /
`TV_ARCHIVE_LEGACY_PAYLOAD`). Host OpenSSL is required at run time, not just at
build time, because each attempt generates and signs a fresh key.

## Bring-up helpers

Two Cargo examples prepare runs **without** contacting a TV, for hosts that
cannot run `tv-root`/`tv-setup` themselves:

```sh
cargo run -p tv-root --example prepare_archive -- 'id'
cargo run -p tv-root --example prepare_setup -- rooting/out/setup-bundle
```

`prepare_archive` prints the package, staging directory, host artifact
directory and the exact invocation for one root command. `prepare_setup` does
the same for a full install and additionally prints one `push <local> <remote>`
line per file to stage, so a manual install is: push those files, capture
`invocation`, then remove the staging directory and the two `on-demand` files.
Both keep their host artifacts, including a **private key**, for the manual run;
delete that directory when finished. `prepare_setup` assumes the .NET 6 runtime
— change its `runtime` value for a .NET Core 3.1 target.
