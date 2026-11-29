#!/bin/sh
# Build link-only stub libraries from the *.syms in $1 into $2. Each mirrors its real
# library's SONAME, DT_NEEDED, exported functions (each a `bx lr`) with their
# versions, and imports, so --as-needed links of our binaries record the same
# DT_NEEDED entries and symbol versions as against the real libraries.
set -eu
syms_dir=${1:?usage: build.sh <tizen-X/firmware> <outdir>}
out=${2:?usage: build.sh <tizen-X/firmware> <outdir>}
needed=$out/.needed
mkdir -p "$needed"
for syms in "$syms_dir"/*.syms; do
    lib=$out/$(basename "$syms" .syms).so
    awk '
        { n = $2; sub(/@.*/, "", n) }
        $1 == "T" { printf ".globl %s\n.type %s, %%function\n%s:\n", n, n, n }
        $1 == "U" { refs = refs "\n.word " n }
        END { print "bx lr"; if (refs != "") print ".data" refs }' "$syms" >"$lib.s"
    awk '
        $1 == "T" && split($2, a, "@@") == 2 { v[a[2]] = v[a[2]] " " a[1] ";" }
        END { for (k in v) print k " { global:" v[k] " };" }' "$syms" >"$lib.map"
    set -- -shared -nostdlib -Wl,-soname,"$(sed -n 's/^S //p' "$syms")" -o "$lib" "$lib.s" -Wl,--no-as-needed
    [ ! -s "$lib.map" ] || set -- "$@" -Wl,--version-script="$lib.map"
    for n in $(sed -n 's/^N //p' "$syms"); do
        # The toolchain's own glibc/libgcc gives imports their symbol versions
        # (an unversioned `ceil` would bind to Rust's hidden compiler_builtins
        # copy). ponytail: other imports stay unversioned.
        f=$(arm-linux-gnueabi-gcc -print-file-name="$n")
        if [ "$f" = "$n" ]; then
            # Empty placeholder that only carries the SONAME into DT_NEEDED.
            f=$needed/$n
            [ -e "$f" ] || arm-linux-gnueabi-gcc -shared -nostdlib -Wl,-soname,"$n" -o "$f" -x assembler /dev/null
        fi
        set -- "$@" "$f"
    done
    arm-linux-gnueabi-gcc "$@"
    rm "$lib.s" "$lib.map"
done
rm -r "$needed"
