#!/bin/sh
# Thin on-TV setup driver, run once by the managed FDET payload.
#
# It is suite orchestration, not a package manager: every native change is
# delegated to tv-pkg. The guarded AT-HUB persistence hook is applied last.
# With --uninstall it removes the suite instead (see `uninstall` below).
set -eu
umask 077
PATH=/usr/bin:/bin:/usr/sbin:/sbin
# The TV's locale (en_US, nl_NL) makes `sort` ignore hyphens, which reorders
# rows like `tv-authd` / `tv-auth-popupd` against the host's byte order and
# breaks the bundle digest below.
LC_ALL=C
export PATH LC_ALL

ROOT=
RUN=
# Bootstrap copy of tv-pkg; removed on exit. Not /opt/tv-suite/bin/tv-pkg: the
# tv-pkg package owns that, and refuses to replace a file it did not install.
BOOT=tv-suite/bin/.tv-pkg-setup
PLAN=
UNINSTALL=
PURGE=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --root) ROOT=${2:?--root needs a value}; shift 2 ;;
        --run) RUN=${2:?--run needs a value}; shift 2 ;;
        --plan) PLAN=${2:?--plan needs a value}; shift 2 ;;
        --uninstall) UNINSTALL=1; shift ;;
        --purge) PURGE=1; shift ;;
        *) echo "setup-driver: unknown argument $1" >&2; exit 2 ;;
    esac
done
[ -n "$ROOT" ] && [ -n "$RUN" ] && [ -n "$PLAN" ] ||
    { echo "setup-driver: --root, --run and --plan are required" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "setup-driver: must run as UID 0" >&2; exit 1; }

cleanup() {
    status=$?
    trap - EXIT
    [ "$status" -eq 0 ] || echo "setup-status=failed"
    rm -rf "$RUN" "/opt/$BOOT" || true
    exit "$status"
}
trap cleanup EXIT

fail() {
    echo "setup-driver: $*" >&2
    exit 1
}

# tv-authd serves the root role only to uid 0 with System::Privileged, but
# this driver runs under FDET as uid 0 with the label "User", so a TPK install
# through tv-authd is rejected. Run bundle ELFs as a transient unit of PID 1,
# which gets System::Privileged. </dev/null: this script itself arrives on stdin.
# UEP refuses unsigned ELFs below /opt, so they run from the boot hook's
# read-only mounts below /run/opt (see `mount_programs`). The unit starts a shell
# that execs the program: systemd-run itself refuses one it cannot see, and the
# archive route runs this script in a mount namespace those mounts do not reach.
privileged() {
    systemd-run --quiet --wait --pipe --collect \
        -p SmackProcessLabel=System::Privileged \
        /bin/sh -c 'exec "$0" "$@"' "$@" </dev/null
}

# Make /opt/tv-suite/bin and /opt/tv-auth runnable now, as the boot hook does at
# every boot. systemd-run: the mounts belong in PID 1's namespace.
mount_programs() {
    mkdir -p /opt/tv-suite/bin /opt/tv-auth
    chmod 755 /opt/tv-suite/bin
    chmod 711 /opt/tv-auth
    chown 0:0 /opt/tv-suite/bin /opt/tv-auth
    chsmack -a System::Shared /opt/tv-suite/bin /opt/tv-auth 2>/dev/null || true
    privileged /usr/bin/gawk -f "$ROOT/$hook_path" mounts || fail "cannot mount /run/opt"
}

bootstrap() {
    mount_programs
    cp "$ROOT/tv-pkg" "/opt/$BOOT"
    chmod 700 "/opt/$BOOT"
}

tvpkg() {
    privileged "/run/opt/$BOOT" "$@"
}

sha_file() {
    sha256sum "$1" | cut -d ' ' -f 1
}

plan_value() {
    sed -n "s/^$1=//p" "$PLAN" | head -n 1
}

# The only stock file the suite overwrites is Samsung's AT-HUB hook. Setup
# keeps the vendor original next to it; uninstall puts it back.
HOOK=/opt/etc/parseinfo.sh
HOOK_ORIGINAL=/opt/etc/parseinfo.sh.tv-suite-original
PRISTINE_HOOK_SHA=c6369e7dec69408e176daa252d436acf6f8e265f560504d8bd831c8023c71d61
PER_UNIT_HOOK_SHA=90c270f33fe31db75fc3bea38db2d9edfd1f0e8d2d380c08cc4b0276dd5c37c6
TRUST=/opt/tv-auth/trust
STOCK_FINGERPRINTS=/usr/share/ca-certificates/fingerprint/fingerprint_list.xml
STOCK_TIZEN_CA=/usr/share/ca-certificates/tizen

# Atomically replace the live hook with file $1, which must have SHA-256 $2.
install_hook() {
    tmp=$HOOK.tv-suite-new
    cp "$1" "$tmp" && [ "$(sha_file "$tmp")" = "$2" ] &&
        chown 0:0 "$tmp" && chmod 755 "$tmp" && chsmack -a _ "$tmp" && sync &&
        mv -f "$tmp" "$HOOK" || { rm -f "$tmp"; fail "cannot install hook $1"; }
}

# Install the suite's hook $1 (SHA-256 $2) over Samsung's original, which is
# kept for uninstall, over itself or over the suite's older hook, from when each
# unit had a mount of its own. Any other live hook is refused: when the suite's
# hook changes, accept the released one's hash here too.
persist_hook() {
    [ -f "$HOOK" ] && [ ! -L "$HOOK" ] || fail "$HOOK is not a regular file"
    case "$(sha_file "$HOOK")" in
        "$PRISTINE_HOOK_SHA")
            if [ ! -f "$HOOK_ORIGINAL" ]; then
                cp "$HOOK" "$HOOK_ORIGINAL.tmp" && chown 0:0 "$HOOK_ORIGINAL.tmp" &&
                    chmod 600 "$HOOK_ORIGINAL.tmp" &&
                    mv -f "$HOOK_ORIGINAL.tmp" "$HOOK_ORIGINAL" ||
                    fail "cannot back up the original hook"
                echo "hook-backup=saved"
            fi ;;
        "$2" | "$PER_UNIT_HOOK_SHA") ;;
        *) fail "unknown live hook $HOOK; refusing to replace it" ;;
    esac
    install_hook "$1" "$2"
}

# Remove every installed component (reverse install order: the UI goes while
# tv-authd still runs, SSH goes last), the persistence hook's units, the trust
# bind mounts and, with --purge, all settings, keys, grants and the signing CA.
uninstall() {
    ids=$(sed -n 's/^package //p' "$PLAN" | cut -d ' ' -f 1 | sed -n '1!G;h;$p')
    for id in $ids; do
        [ -f "/opt/tv-suite/var/tv-pkg/components/$id.json" ] || continue
        tvpkg remove "$id" || fail "tv-pkg remove failed: $id"
        echo "component-removed=$id"
    done
    # Older setups staged the hook in /opt/tv-deploy.
    rm -rf /opt/tv-units /opt/tv-deploy
    if [ -f "$HOOK_ORIGINAL" ]; then
        install_hook "$HOOK_ORIGINAL" "$PRISTINE_HOOK_SHA"
        rm -f "$HOOK_ORIGINAL"
        echo "hook=restored"
    elif [ -f "$ROOT/parseinfo.sh.original" ]; then
        install_hook "$ROOT/parseinfo.sh.original" "$PRISTINE_HOOK_SHA"
        echo "hook=restored"
    elif [ "$(sha_file "$HOOK")" = "$PRISTINE_HOOK_SHA" ]; then
        echo "hook=original"
    else
        echo "hook=kept"
    fi
    for target in "$STOCK_FINGERPRINTS" "$STOCK_TIZEN_CA"; do
        n=0
        while [ "$n" -lt 5 ] && privileged umount "$target" 2>/dev/null; do
            n=$((n + 1))
        done
    done
    privileged umount -l /run/opt/tv-suite/bin /run/opt/tv-auth || true
    rm -f /opt/tv-auth/tv-auth-ui "/opt/$BOOT"
    if [ -n "$PURGE" ]; then
        rm -rf /opt/tv-suite /opt/tv-sshd /opt/tv-auth
        echo "purge=done"
    fi
    rm -rf "$ROOT"
    echo "uninstall-status=ok"
}

# Create tv-authd's signing material on a TV that has none: an author root and
# a distributor root (Tizen requires different roots in tizen-developer and
# tizen-public/partner), one leaf each, the stock CA directory plus both roots,
# and the stock fingerprint list plus both roots. Keys never leave the TV.
generate_trust() {
    work=$1
    cat > "$work/ca.cnf" <<'CNF' || return 1
[req]
distinguished_name = dn
x509_extensions = root
[dn]
[root]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
[leaf]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
CNF
    for root in "author-root-ca:/CN=tv-auth author root CA/O=tv-auth" \
        "user-root-ca:/CN=tv-auth user root CA"; do
        name=${root%%:*}
        openssl req -config "$work/ca.cnf" -x509 -newkey rsa:4096 -nodes -days 7300 \
            -subj "${root#*:}" -keyout "$work/$name.key" -out "$work/$name.pem" \
            2>/dev/null || return 1
    done
    for leaf in "user-author:author-root-ca:/CN=tv-auth on-device author/O=tv-auth" \
        "user-distributor:user-root-ca:/CN=tv-auth distributor/O=tv-auth"; do
        name=${leaf%%:*}
        rest=${leaf#*:}
        ca=${rest%%:*}
        openssl req -config "$work/ca.cnf" -new -newkey rsa:2048 -nodes \
            -subj "${rest#*:}" -keyout "$work/$name.key" -out "$work/$name.csr" \
            2>/dev/null || return 1
        openssl x509 -req -in "$work/$name.csr" -CA "$work/$ca.pem" -CAkey "$work/$ca.key" \
            -set_serial "0x$(openssl rand -hex 16)" -days 3650 \
            -extfile "$work/ca.cnf" -extensions leaf -out "$work/$name.pem" 2>/dev/null ||
            return 1
        openssl verify -CAfile "$work/$ca.pem" "$work/$name.pem" >/dev/null || return 1
    done
    mkdir "$work/tizen-ca" && cp -a "$STOCK_TIZEN_CA/." "$work/tizen-ca/" &&
        cp "$work/author-root-ca.pem" "$work/user-root-ca.pem" "$work/tizen-ca/" || return 1
    author=$(openssl x509 -in "$work/author-root-ca.pem" -noout -fingerprint -sha1 | sed 's/.*=//')
    user=$(openssl x509 -in "$work/user-root-ca.pem" -noout -fingerprint -sha1 | sed 's/.*=//')
    awk -v author="$author" -v user="$user" '
        { print }
        /<CertificateDomain name="tizen-developer">/ { print "        <FingerprintSHA1>" author "</FingerprintSHA1>" }
        /<CertificateDomain name="tizen-(public|partner)">/ { print "        <FingerprintSHA1>" user "</FingerprintSHA1>" }
    ' "$STOCK_FINGERPRINTS" > "$work/fingerprint_list.xml" || return 1
    [ "$(grep -c "$author" "$work/fingerprint_list.xml")" = 1 ] &&
        [ "$(grep -c "$user" "$work/fingerprint_list.xml")" = 2 ] || return 1
    rm -f "$work/ca.cnf" "$work"/*.csr
    # Same modes and labels as the hand-made material validated on the TV:
    # pkgmgr-server (app_fw) reads tizen-ca/ and the fingerprint list through
    # tv-authd's bind mounts, so they must not inherit umask 077.
    chmod 600 "$work"/*.key &&
        chmod 644 "$work"/*.pem "$work/fingerprint_list.xml" "$work"/tizen-ca/* &&
        chmod 755 "$work/tizen-ca" &&
        chsmack -a System::Privileged "$work" "$work"/*.pem "$work"/*.key \
            "$work/tizen-ca" "$work"/tizen-ca/* &&
        chsmack -a System::Shared "$work/fingerprint_list.xml" || return 1
}

ensure_trust() {
    [ ! -e "$TRUST/user-root-ca.pem" ] || return 0
    [ ! -e "$TRUST" ] || fail "incomplete signing material in $TRUST; move it away and rerun setup"
    # A leftover enrollment mount would make the "stock" files ours already.
    [ ! -e "$STOCK_TIZEN_CA/user-root-ca.pem" ] ||
        fail "an old trust mount is still active; reboot the TV and rerun setup"
    work=$(mktemp -d /opt/tv-auth/.trust.XXXXXX) || fail "cannot create trust workspace"
    generate_trust "$work" || { rm -rf "$work"; fail "signing CA generation failed"; }
    chmod 700 "$work"
    mv "$work" "$TRUST" || { rm -rf "$work"; fail "cannot install signing CA"; }
    echo "trust=generated"
}

BUNDLE_SHA=$(plan_value bundle_sha256)
RUNTIME=$(plan_value runtime)
STAGING=$(plan_value staging)
KEY=$(plan_value key)
[ -n "$BUNDLE_SHA" ] && [ -n "$RUNTIME" ] ||
    { echo "setup-driver: incomplete plan" >&2; exit 1; }
[ "$STAGING" = "$ROOT" ] || { echo "setup-driver: plan root mismatch" >&2; exit 1; }

# Recompute the whole-bundle digest from the plan's digest rows. The host
# verified every byte before upload; this catches a partial or mixed upload.
digest_rows=$(mktemp)
trap 'rm -f "$digest_rows"; cleanup' EXIT
sed -n 's/^digest_row=//p' "$PLAN" | sort > "$digest_rows"
digest_body=$(cat "$digest_rows")
actual_bundle_sha=$(printf '%s' "$digest_body" | sha256sum | cut -d ' ' -f 1)
[ "$actual_bundle_sha" = "$BUNDLE_SHA" ] || fail "setup bundle digest mismatch"

# Verify every file the driver will use before changing anything.
for path in \
    "FdetProbe.dll" \
    "FdetProbe.runtimeconfig.json" \
    "tv-pkg" \
    "setup-driver.sh"
do
    expected=$(sed -n "s/^verify $path //p" "$PLAN" | head -n 1)
    [ -n "$expected" ] || fail "missing plan hash for $path"
    [ "$(sha_file "$ROOT/$path")" = "$expected" ] || fail "staged hash mismatch: $path"
done
# Plan rows are read one line at a time from fd 3. `for x in $(...)` would
# split every row on spaces, and fd 3 keeps the commands in a loop body from
# consuming the rows on stdin.
while read -r path expected <&3; do
    [ -n "$path" ] || continue
    [ -f "$ROOT/$path" ] || fail "missing staged file: $path"
    [ "$(sha_file "$ROOT/$path")" = "$expected" ] || fail "staged hash mismatch: $path"
done 3<<EOF
$(sed -n 's/^verify //p' "$PLAN")
EOF

mkdir -p "$RUN"
chmod 700 "$RUN"
hook_path=$(sed -n 's/^persistence_hook \([^ ]*\) .*/\1/p' "$PLAN")
hook_sha=$(sed -n 's/^persistence_hook [^ ]* //p' "$PLAN")
[ -n "$hook_path" ] && [ -n "$hook_sha" ] || fail "incomplete hook row in the plan"

if [ -n "$UNINSTALL" ]; then
    bootstrap
    uninstall
    exit 0
fi

# Vetro's blocker and tv-blockd both rewrite /etc/hosts and fight over it,
# and Vetro's root runtime overlaps this suite. Refuse before changing anything.
if [ -e /opt/usr/apps/vetrotvapp ] || [ -e /opt/vetro ]; then
    fail "Vetro is installed; restore the TV from Vetro and uninstall it, then rerun setup"
fi

bootstrap
mkdir -p /opt/tv-suite/etc /opt/tv-suite/var /opt/tv-sshd /opt/tv-units
chmod 700 /opt/tv-sshd /opt/tv-units
chown 0:0 /opt/tv-sshd /opt/tv-units
chsmack -a System::Shared /opt/tv-sshd 2>/dev/null || true
chsmack -a System::Shared /opt/tv-units 2>/dev/null || true

# Initial SSH key input: merge without overwriting existing keys.
if [ -n "$KEY" ] && [ "$KEY" != "-" ]; then
    [ -f "$ROOT/$KEY" ] || fail "missing initial SSH key"
    touch /opt/tv-sshd/authorized_keys
    chown 0:0 /opt/tv-sshd/authorized_keys
    chmod 600 /opt/tv-sshd/authorized_keys
    while IFS= read -r line || [ -n "$line" ]; do
        [ -n "$line" ] || continue
        grep -Fqx "$line" /opt/tv-sshd/authorized_keys || printf '%s\n' "$line" >> /opt/tv-sshd/authorized_keys
    done < "$ROOT/$KEY"
fi

# tv-authd's --enroll-trust below needs signing material; a fresh TV has none.
ensure_trust

# Install components in the fixed reviewed order, using the same tv-pkg path
# later updates use. The first package is Dropbear and tv-pkg support files.
while read -r id path _ <&3; do
    [ -n "$id" ] || continue
    tvpkg install "$ROOT/$path" || fail "tv-pkg install failed: $id"
    tvpkg status "$id" >/dev/null || fail "installed component unhealthy: $id"
    # The UI TPK is installed through tv-authd, so enroll trust as soon as the
    # daemon exists. Existing material is reused (ensure_trust only creates it
    # when missing).
    if [ "$id" = tv-authd ]; then
        [ -x /opt/tv-auth/tv-authd ] || fail "tv-authd binary missing after install"
        privileged /run/opt/tv-auth/tv-authd --enroll-trust >/dev/null ||
            fail "trust enrollment failed"
        systemctl try-restart tv-authd.service >/dev/null 2>&1 || true
    fi
done 3<<EOF
$(sed -n 's/^package //p' "$PLAN")
EOF

# Guarded persistence is deliberately last. tv-pkg already installed the units.
persist_hook "$ROOT/$hook_path" "$hook_sha"

for unit in tv-authd.service dropbear.service tv-auth-popupd.service tv-blockd.service tv-patchd.service; do
    systemctl is-active --quiet "$unit" || fail "service is not active: $unit"
done
[ -S /run/tv-auth/broker.sock ] || fail "broker socket missing"
[ -d /opt/usr/apps/org.tvauth.ui ] || fail "UI package is not registered"
privileged /bin/sh -c '[ -x /opt/usr/apps/org.tvauth.ui/bin/tv-auth-ui ]' ||
    fail "the UI's executable is not reachable"
while read -r id _ <&3; do
    [ -n "$id" ] || continue
    tvpkg status "$id" >/dev/null || fail "post-install status failed: $id"
done 3<<EOF
$(sed -n 's/^package //p' "$PLAN")
EOF

{
    printf 'setup completed %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf 'build=%s\n' "$(sed -n 's/^BUILD_ID=//p' /etc/tizen-release)"
    printf 'bundle_sha256=%s\n' "$BUNDLE_SHA"
    printf 'runtime=%s\n' "$RUNTIME"
} > /opt/tv-suite/var/setup.log

rm -rf "$ROOT"
echo "setup-status=ok"
