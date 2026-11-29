#!/bin/sh
# Fail if a binary imports a TV library function that some Tizen version
# under stubs/ does not export (with the same symbol version), so one release
# binary runs on all of them. Needs GNU readelf.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
status=0
for bin in "$@"; do
    readelf -W --dyn-syms "$bin" |
        awk '$7 == "UND" && $8 != "" && $8 !~ /@(GLIBC|GCC)_/ { print "I", $8 }' |
        awk -v bin="$bin" '
            FILENAME != "-" && $1 == "T" {
                n = split(FILENAME, p, "/"); v = p[n - 1]; vers[v]
                s = $2; sub(/@@/, "@", s); has[v, s]
                sub(/@.*/, "", s); has[v, s]; known[s]
            }
            FILENAME == "-" {
                s = $2; n = s; sub(/@.*/, "", n)
                if (!(n in known)) next
                for (v in vers) if (!((v, s) in has)) { print bin ": " s " not exported on " v; bad = 1 }
            }
            END { exit bad }' "$here"/*/*.syms - || status=1
done
exit $status
