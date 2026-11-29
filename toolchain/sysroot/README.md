# Minimal TV sysroot

The gnueabi build (`toolchain/cross-build.sh gnueabi`) links against a small set of ARMv7 soft-float TV shared libraries. It has two sources for them:

- **Stubs** (default without a TV; what CI uses). `stubs/tizen-<version>/*.syms` records each library's link interface for that Tizen version: SONAME, `DT_NEEDED`, exported function names with their symbol versions, and imported symbol names. `stubs/build.sh` turns each list into an empty `.so` with that interface, and `cross-build.sh` builds and uses them automatically (for the Tizen version named by `TV_STUBS`) when `tv-6.5/` is absent. Our binaries come out with the same `DT_NEEDED` entries, undefined symbols and symbol versions as with the real libraries; only the `.dynstr` order (and so the build ID) differs. The lists are interface data only (names and versions, no code). Exported data symbols are not listed: importing one fails the stub link until `extract.sh` learns about objects.
- **Real libraries**. `fetch-tv-sysroot.sh` copies them into the ignored `tv-6.5/` directory, which `cross-build.sh` prefers when present. Use it for byte-exact builds against the device, and to refresh the lists after adding a library or symbol: `stubs/extract.sh tv-6.5/usr/lib stubs/tizen-6.5` (needs `arm-linux-gnueabi` binutils, e.g. inside the gnueabi container). The `tizen-6.5` lists come from the collected target below, `tizen-9.0` from `T-RSLMFWWC-0090-REL-202608271949`; another Tizen version gets its own directory.

Release binaries link against the oldest version (`TV_STUBS`) and must run on all of them: `stubs/check.sh <binaries>` (CI runs it) fails when a binary imports a TV library function that some listed Tizen version does not export with the same symbol version. The lists differ little between versions and git delta-compresses them, so each extra version costs only a few KB in the repository.

The TV has no native headers or `pkg-config` records, so this is intentionally a link/ABI sysroot, not a complete SDK. Manual FFI declarations remain based on the public headers documented by the spike. Transitive EFL dependencies are resolved by the TV at runtime.

Collected target: `T-PTMDEUC-REL-202602250226`. The direct libraries are ARM
EABI5 **soft-float** (`0x5000200`), use SONAMEs matching the expected unversioned
link names, export every function declared by the EFL spike, and require at most
`GLIBC_2.29`; the TV supplies glibc 2.30. The script verifies each copied file's
recorded SHA-256.

The native approval UI additionally links `libecore.so.1.25.1`
(`ecore_timer_add`) and `libecore_wl2.so.1.25.1`
(`ecore_wl2_window_type_set`), collected with the same checksums
(`49727cc5…` for ecore and `304b5ca9…` for ecore_wl2).

The generated `tv-6.5/` tree is ignored and must not be committed: the libraries
carry LGPL source obligations and some are Samsung-proprietary. It contains
no keys or credentials. Copying these files is a read-only operation on the
device. Do not run the script unless the user has explicitly authorized
read-only TV access.
