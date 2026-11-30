# tv-early-init

Small static handoff and recovery helper for the XKB early-boot research in
`docs/early-boot-migration-plan.md`. It is **not installed by setup yet**.

- As PID 1 (exec'd through the systemd cover) it reads a strict mask-only
  policy, creates runtime masks, lazy-unmounts its cover with `MNT_DETACH`, and
  execs real systemd with the **original argv** (`daemon-reexec` passes
  `--deserialize`). `handoff --real ...` is an explicit test mode with
  overridable paths.
- Every handoff error, including bad arguments, follows the same fail-open exec
  path. If no real init can be exec'd, it requests a reboot rather than
  returning from PID 1.
- `tv-early-init watchdog` writes `/run/tv-suite/early-watchdog` on start. It
  then waits for PID 1 to be the real-systemd *inode*, because the wrapper's
  exe path is the cover path. After that it waits for the stock AT-HUB
  marker. On either deadline it requests a reboot directly through the kernel.
  It has no systemd, network, SSH, or UI dependency. Defaults are 15 s
  and 180 s, against a measured stock boot of about 1.2 s to systemd and about
  12 s to the marker (see the plan).

The first TV validation is the separate marker-only XKB payload. A handoff must
be one-shot disarmed and have a validated watchdog before it is considered.

Build:

```sh
bins/tv-early-init/build-armv7.sh
```

Host unit tests (dependency-free, so no registry resolution is needed):

```sh
rustc --edition=2021 --test bins/tv-early-init/src/lib.rs -o /tmp/tv-early-init-tests
/tmp/tv-early-init-tests
```

The Linux mount/exec integration test is `tests/handoff-docker.sh`. It runs in
isolated containers with `CAP_SYS_ADMIN`, plus `CAP_SYS_BOOT` for the reboot
case, where `reboot(2)` kills only the container's PID namespace. Its fake
real init is a compiled binary, so `/proc/1/exe` exercises the same watchdog
check as on the TV. It also runs `rooting/payloads/early/xkb-handoff-once.sh`
end to end under a simulated `init.wrapper` (`tests/e2e-container.sh`).
