#!/bin/sh
# macOS-only integration test, isolated synthetic provider, no real model access.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 /absolute/path/to/clean/dist"; exit 64; }
[ "$(uname -s)" = Darwin ] || exit 64
dist=$(cd "$1" && pwd -P)
src=$(CDPATH='' cd -P -- "$(dirname "$0")" && pwd)
app="$HOME/Applications/Paseo.app/Contents"
helper="$app/Frameworks/Paseo Helper (Plugin).app/Contents/MacOS/Paseo Helper (Plugin)"
[ -x "$helper" ] && [ -x "$dist/Lyra.sh" ]
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Info.plist")" = 0.22.4 ] || { echo "Requires tested Paseo 0.22.4"; exit 64; }
# Sandbox literals must not carry quotes or escapes.
case "$HOME" in *\"*|*\\*) exit 64 ;; esac
umask 077
root=$(mktemp -d /private/tmp/lyra-paseo-live.XXXXXX)
echo "Private test log: $root/test.log"
mkdir -m 700 "$root/home" "$root/paseo" "$root/trust" "$root/work" "$root/state"
cp -R "$src" "$root/plugin"
cp -R "$src/test-fixtures/real-daemon/provider" "$root/fixture"
cp "$src/test-fixtures/real-daemon/smoke.mjs" "$root/start.mjs"
cat >"$root/profile.sb" <<EOF
(version 1)
(allow default)
(deny network*)
(allow network* (local ip "localhost:*"))
(allow network-outbound (remote ip "localhost:*"))
(allow network* (local unix-socket))
(allow network-outbound (remote unix-socket))
(deny file-read* (subpath "$HOME"))
(allow file-read* (subpath "$HOME/Applications/Paseo.app"))
(allow file-read-metadata (literal "$HOME") (literal "$HOME/Applications"))
(deny file-write*)
(allow file-write* (subpath "$root") (literal "/dev/null"))
EOF
# The Rust supervisor requires the OS setuid /bin/ps for PID/PGID/status
# cleanup proof, which macOS sandbox-exec refuses. Start the already verified
# offline-only Rust bundle separately with fresh state, no VM, no host tools.
env -i HOME="$root/home" TMPDIR="$root" PATH=/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin LYRA_RUST_STATE="$root/state" LYRA_RUST_DISPATCH_TRUST_DIR="$root/trust" "$dist/Lyra.sh" 0 >"$root/owner.log" 2>"$root/owner-error.log" &
owner=$!
stop_owner() {
 if kill -0 "$owner" 2>/dev/null; then kill -TERM "$owner"; fi
 wait "$owner"
}
trap 'stop_owner || true' EXIT
cd "$root"
# real daemon in new profile; static test provider; no real builtins, relay, credentials or remote accounts.
if env -i HOME="$root/home" TMPDIR="$root" PATH=/usr/bin:/bin:/usr/sbin:/sbin PASEO_HOME="$root/paseo" PASEO_RELAY_ENABLED=0 ELECTRON_RUN_AS_NODE=1 PASEO_NODE_ENV=production LYRA_RUST_DISPATCH_TRUST_DIR="$root/trust" /usr/bin/sandbox-exec -f "$root/profile.sb" "$helper" "$root/start.mjs" "$root" "$app" "$dist" >"$root/test.log" 2>&1; then
 stop_owner
 trap - EXIT
 [ ! -e "$root/state/.runtime-cleanup-required" ]
 [ -z "$(ls -A "$root/state/host-runtime")" ]
 [ -z "$(ls -A "$root/trust")" ]
 grep '^PASS REAL DAEMON' "$root/test.log"
 echo 'PASS Rust supervisor clean shutdown' 
else
 echo "Failed; inspect private log." >&2
 exit 1
fi
