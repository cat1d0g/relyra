#!/bin/sh
# Actual packaged Paseo SDK/daemon and owner inbox; no command is executed.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 /absolute/path/to/clean/dist" >&2; exit 64; }
[ "$(uname -s)" = Darwin ] || exit 64
dist=$(cd "$1" && pwd -P)
src=$(CDPATH='' cd -P -- "$(dirname "$0")" && pwd)
app="$HOME/Applications/Paseo.app/Contents"
helper="$app/Frameworks/Paseo Helper (Plugin).app/Contents/MacOS/Paseo Helper (Plugin)"
[ -x "$helper" ] && [ -x "$dist/Lyra.sh" ]
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Info.plist")" = 0.22.4 ] || { echo 'Requires Paseo 0.22.4' >&2; exit 64; }
case "$HOME" in *\"*|*\\*) exit 64 ;; esac
umask 077
root=$(mktemp -d /private/tmp/lyra-paseo-shell.XXXXXX)
echo "Private test fixture: $root"
mkdir -m 700 "$root/home" "$root/home/project" "$root/paseo" "$root/trust" "$root/state"
cp -R "$src/paseo-host-shell-request-plugin" "$root/plugin"
cp "$src/test-rust-paseo-host-shell-local.mjs" "$root/smoke.mjs"
cat >"$root/profile.sb" <<PROFILE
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
PROFILE
env -i HOME="$root/home" TMPDIR="$root" PATH=/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin LYRA_RUST_STATE="$root/state" LYRA_RUST_HOST_SHELL=1 LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR="$root/trust" "$dist/Lyra.sh" 0 >"$root/owner.log" 2>"$root/owner-error.log" &
owner=$!
stop_owner() {
 if kill -0 "$owner" 2>/dev/null; then kill -TERM "$owner"; fi
 wait "$owner"
}
trap 'stop_owner || true' EXIT
cd "$root"
run_fixture() {
 env -i HOME="$root/home" TMPDIR="$root" PATH=/usr/bin:/bin:/usr/sbin:/sbin PASEO_HOME="$root/paseo" PASEO_RELAY_ENABLED=0 ELECTRON_RUN_AS_NODE=1 PASEO_NODE_ENV=production LYRA_RUST_HOST_SHELL_REQUESTS=1 "$@" LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR="$root/trust" /usr/bin/sandbox-exec -f "$root/profile.sb" "$helper" "$root/smoke.mjs" "$root" "$app" "$phase" >"$root/$phase.log" 2>&1
}
# Environment is captured when the daemon process starts. A plugin reload
# alone is not a new daemon configuration. Prepare and verify therefore
# run as separate packaged processes with the same private profile.
phase=prepare
if run_fixture && [ -f "$root/binding.json" ]; then
 phase=verify
 if run_fixture "LYRA_RUST_SHELL_PROPOSAL_BINDING=$(cat "$root/binding.json")"; then
  stop_owner
  trap - EXIT
  [ ! -e "$root/state/.runtime-cleanup-required" ]
  [ -z "$(ls -A "$root/state/host-runtime")" ]
  [ -z "$(ls -A "$root/trust")" ]
  grep '^PASS ' "$root/prepare.log" "$root/verify.log"
  echo 'PASS Rust supervisor clean shutdown'
  rm -rf "$root"
 else
  echo 'Failed verify phase; inspect private log.' >&2
  exit 1
 fi
else
 echo 'Failed prepare phase; inspect private log.' >&2
 exit 1
fi
