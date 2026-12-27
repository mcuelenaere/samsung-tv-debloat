# tv-pkg

Installs, lists and removes the suite's components on the TV, one local
`.tvpkg` at a time. No daemon, network access or dependency solving:
`tv setup` decides the order. `tv package <tv> ...` runs it over SSH.

```text
tv-pkg verify <package.tvpkg> [--json]     check a package, change nothing
tv-pkg install <package.tvpkg> [--json]    no-op when the content is unchanged
tv-pkg list [--json]
tv-pkg status <component-id> [--json]      recorded digest and health
tv-pkg remove <component-id> [--json]      refuses modified files
```

## Package format

A ZIP with `component.json` and `payload/...`. `bins/tv-bundle` builds it from
the specs in `rooting/packages/` and adds the hashes. Unknown fields and
unlisted entries are rejected (`src/manifest.rs`, `src/archive.rs`).

A native component:

```json
{
  "format": 1,
  "id": "tv-dropbear",
  "version": "0.1.0",
  "kind": "native",
  "directories": [
    {"path": "/opt/tv-sshd/bin", "mode": "0755", "smack": "System::Shared"}
  ],
  "files": [
    {"source": "payload/tv-dropbear", "destination": "/opt/tv-sshd/bin/dropbear",
     "sha256": "<64 hex>", "mode": "0755", "smack": "System::Shared"}
  ],
  "links": [{"path": "/opt/tv-sshd/bin/dropbearkey", "target": "dropbear"}],
  "units": [
    {"source": "payload/dropbear.service", "name": "dropbear.service",
     "sha256": "<64 hex>"}
  ]
}
```

- Destinations must be below `/opt/tv-suite`, `/opt/tv-auth`, `/opt/tv-sshd` or
  `/opt/tv-units`. Everything is owned by root.
- Units go to `/opt/tv-units` (`0600`, `System::Shared`).
- `undo_command` (optional) is an argv array, run without a shell before
  removal. There are no other hooks.

An app has `"kind": "tpk"` or `"wgt"` and only a `package`, whose `pkgid` must
equal the component id. tv-pkg hands it to tv-authd, which does the signing,
trust and Samsung Home registration:

```json
"package": {"source": "payload/org.tvauth.ui-0.1.0.tpk", "sha256": "<64 hex>",
            "pkgid": "org.tvauth.ui"}
```

`version` is only for display. The SHA-256 of `component.json`, which lists
every payload hash, decides whether anything changed.

## Behaviour

- One operation at a time (`/run/tv-pkg.lock`); a second one gets `busy`.
- A native install is a transaction: files are staged on `/opt`, renamed into
  place, and put back when a unit does not stay up.
- An existing file that tv-pkg did not install, or that changed since, stops the
  install.
- State is one JSON file per component in
  `/opt/tv-suite/var/tv-pkg/components/`. Settings, grants and keys are not
  listed in any package, so install and remove leave them alone.
