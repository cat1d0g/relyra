#!/bin/sh
# Stage the two pinned official dependencies into a NEW local Linux directory.
# No sudo, daemon, provider credentials, package scripts or network.
set -eu
umask 077
[ "$#" -eq 2 ] || { echo 'Usage: stage-pack.sh <offline-artifacts-dir> <new-destination>' >&2; exit 64; }
[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = aarch64 ] ||
 { echo 'Requires Linux ARM64' >&2; exit 64; }
src=$(cd -- "$1" && pwd -P)
dest=$2
case "$dest" in /*) ;; *) echo 'Destination must be absolute' >&2; exit 64;; esac
case "$dest" in */../*|*/..|*/./*|*/.|*/) echo 'Destination must be a new directory' >&2; exit 64;; esac
mkdir -m 700 -- "$dest"
complete=false
cleanup() { if [ "$complete" = false ]; then rm -rf -- "$dest"; fi; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
mkdir -m 700 -- "$dest/.inputs"
copy_pin() {
 file=$1
 digest=$2
 expected=$3
 [ -f "$src/$file" ] && [ ! -L "$src/$file" ]
 [ "$(stat -c %s -- "$src/$file")" = "$expected" ]
 # Copy into our freshly created private directory, then verify the actual
 # bytes to be extracted; no live links back into a shared input directory.
 cp -- "$src/$file" "$dest/.inputs/$file"
 [ "$(stat -c %s -- "$dest/.inputs/$file")" = "$expected" ]
 (cd -- "$dest/.inputs" && printf '%s  %s\n' "$digest" "$file" | sha256sum -c -)
}
copy_pin paseo-arm64.tar.gz 2f92cb82e8c97724f654f9ae065b3e92ad7ed9a1902abc552809a424a22f267e 45491483
copy_pin node-layer-arm64.tar.gz 042c2244eb12952989fd54fc98cf6e825a5c90ca290a0b2bc18288496fd8e684 50078470
# Same exact pinned inputs and selected paths as the earlier Linux SDK test.
tar -C "$dest" --no-same-owner --no-same-permissions -xzf "$dest/.inputs/node-layer-arm64.tar.gz" usr/local/bin/node
tar -C "$dest" --no-same-owner --no-same-permissions -xzf "$dest/.inputs/paseo-arm64.tar.gz" opt/paseo
rm -rf -- "$dest/.inputs"
# Check the official Node executable really runs on the target architecture
# and that the server package has the expected release. No daemon is started.
env -i HOME="$dest" PATH=/usr/bin:/bin "$dest/usr/local/bin/node" -e '
 const fs=require("fs"),path=require("path");
 if(process.platform!=="linux" || process.arch!=="arm64") process.exit(1);
 const manifest=path.join(process.argv[1],"opt/paseo/packages/server/package.json");
 if(JSON.parse(fs.readFileSync(manifest,"utf8")).version!=="0.22.4") process.exit(1);
' "$dest"
complete=true
echo 'relyra Paseo 0.22.4 staged; daemon not installed or started'
