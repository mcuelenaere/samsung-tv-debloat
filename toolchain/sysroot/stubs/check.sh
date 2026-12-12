#!/bin/sh
# Fail if a binary imports a TV library function that some Tizen version
# under stubs/ does not export (with the same symbol version), or imports a
# GLIBC symbol newer than Tizen 6.5's glibc 2.30, so one release binary runs
# on all supported TVs. Needs GNU readelf.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
MAX_GLIBC_MAJOR=2
MAX_GLIBC_MINOR=30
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

    readelf -W --dyn-syms "$bin" |
        awk -v bin="$bin" -v max_maj="$MAX_GLIBC_MAJOR" -v max_min="$MAX_GLIBC_MINOR" '
            $7 == "UND" && $8 ~ /@GLIBC_[0-9]+\.[0-9]+/ {
                ver = $8
                sub(/.*@GLIBC_/, "", ver)
                split(ver, p, ".")
                if (p[1] + 0 > max_maj || (p[1] + 0 == max_maj && p[2] + 0 > max_min)) {
                    print bin ": " $8 " exceeds GLIBC_" max_maj "." max_min
                    bad = 1
                }
            }
            END { exit bad }' || status=1
done
exit $status
