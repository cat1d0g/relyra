#!/bin/sh
# Isolated actual Paseo 0.22.4 catalog RPC integration test on Darwin.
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
root=$(mktemp -d /private/tmp/lyra-paseo-catalogs.XXXXXX)
echo "Private test fixture: $root"
mkdir -m 700 "$root/home" "$root/paseo" "$root/skills" "$root/mcp" "$root/state"
cp -R "$src/paseo-skills-plugin" "$root/skills-plugin"
cp -R "$src/paseo-mcp-catalog-plugin" "$root/mcp-plugin"
cp "$src/test-rust-paseo-catalogs.mjs" "$root/smoke.mjs"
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
start_owner() {
 env -i HOME="$root/home" TMPDIR="$root" PATH=/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin LYRA_RUST_STATE="$root/state" LYRA_RUST_SKILLS_TRUST_DIR="$root/skills" LYRA_RUST_MCP_TRUST_DIR="$root/mcp" "$dist/Lyra.sh" 0 >"$root/owner.log" 2>"$root/owner-error.log" &
 owner=$!
}
stop_owner() {
 if kill -0 "$owner" 2>/dev/null; then kill -TERM "$owner"; fi
 wait "$owner"
}
# Initialize the fresh owner state, then seed one synthetic declaration while
# it is stopped. This is a fixture only; real manifests require the picker.
start_owner
trap 'stop_owner || true' EXIT
n=0
until [ -S "$root/skills/skills.sock" ] && [ -S "$root/mcp/mcp.sock" ]; do
 n=$((n+1)); [ "$n" -lt 100 ] || exit 1
 sleep .1
done
stop_owner
trap - EXIT
[ ! -e "$root/state/.runtime-cleanup-required" ]
manifest='{"version":1,"id":"fixture","name":"Fixture","description":"Synthetic declarations","tools":[{"name":"echo","description":"Echo fixture only","inputSchema":{"additionalProperties":false,"properties":{"value":{"type":"string"}},"required":["value"],"type":"object"}}]}'
sha=$(printf %s "$manifest" | /usr/bin/shasum -a 256 | cut -d ' ' -f1)
[ ! -e "$root/state/clean-mcp-metadata.json" ]
printf '{"version":1,"revision":1,"servers":{"fixture":{"manifest":%s,"manifest_sha256":"%s","enabled_intent":true,"revoked":[]}}}' "$manifest" "$sha" >"$root/state/clean-mcp-metadata.json"
start_owner
trap 'stop_owner || true' EXIT
cd "$root"
if env -i HOME="$root/home" TMPDIR="$root" PATH=/usr/bin:/bin:/usr/sbin:/sbin PASEO_HOME="$root/paseo" PASEO_RELAY_ENABLED=0 ELECTRON_RUN_AS_NODE=1 PASEO_NODE_ENV=production LYRA_RUST_SKILLS_TRUST_DIR="$root/skills" LYRA_RUST_MCP_TRUST_DIR="$root/mcp" /usr/bin/sandbox-exec -f "$root/profile.sb" "$helper" "$root/smoke.mjs" "$root" "$app" >"$root/test.log" 2>&1; then
 stop_owner
 trap - EXIT
 [ ! -e "$root/state/.runtime-cleanup-required" ]
 [ -z "$(ls -A "$root/state/host-runtime")" ]
 [ -z "$(ls -A "$root/skills")" ]
 [ -z "$(ls -A "$root/mcp")" ]
 grep '^PASS ' "$root/test.log"
 echo 'PASS Rust supervisor clean shutdown'
 rm -rf "$root"
else
 echo 'Failed; inspect private log.' >&2
 exit 1
fi
