#!/bin/sh
# Write *.syms for the real TV libraries in $1 (fetch-tv-sysroot.sh output)
# into $2, one directory per system: tizen-<version>/<firmware>.
# One "<tag> <value>" per line: S soname, N needed library, T exported
# function (name[@@version]), U non-weak import (name[@version]).
# Needs arm-linux-gnueabi binutils, e.g. in the cross-build.sh gnueabi image.
set -eu
out=${2:?usage: extract.sh <tv-6.5/usr/lib> <tizen-X/firmware>}
mkdir -p "$out"
for so in "$1"/*.so; do
    {
        arm-linux-gnueabi-readelf -d "$so" |
            sed -n 's/.*(SONAME).*\[\(.*\)\]/S \1/p; s/.*(NEEDED).*\[\(.*\)\]/N \1/p'
        # ponytail: functions only (our FFI imports no data); a data import fails the stub link.
        arm-linux-gnueabi-nm -D "$so" | awk '$(NF-1) == "T" || $(NF-1) == "U" { print $(NF-1), $NF }'
    } >"$out/$(basename "$so" .so).syms"
done
