#!/bin/sh
# Opt-in local, offline integration: supplied trusted sealed release and
# unchanged official Ubuntu image. Scratch fixture only; no existing state.
set -eu
umask 077
[ "$#" -eq 3 ] || { echo "Usage: $0 /absolute/private/release trusted-manifest-pin /absolute/private/official-base.img" >&2; exit 64; }
case "$1" in /*) ;; *) exit 64 ;; esac
case "$3" in /*) ;; *) exit 64 ;; esac
bundle="$1/bundle"
host="$bundle/native/lyra-runtime"
[ -x "$host" ]
base=$(cd -P -- "${TMPDIR:-/tmp}" && pwd -P)
testdir=$(mktemp -d "$base/relyra-guest-pack-test.XXXXXXXX")
trap 'rm -rf "$testdir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -m 700 "$testdir/cache" "$testdir/bad-cache"
pack="$testdir/guest-pack.json"
pin="$2"
source="$3"
"$host" guest-pack-build "$bundle" "$2" "$pack"
"$host" guest-pack-build "$bundle" "$2" "$testdir/again.json"
cmp "$pack" "$testdir/again.json"
"$host" guest-pack-verify "$bundle" "$2" "$pack"
if "$host" guest-pack-build "$bundle" "$2" "$pack"; then echo 'overwrote pack' >&2; exit 1; fi
cp "$pack" "$testdir/corrupt.json"
printf '\n' >> "$testdir/corrupt.json"
if "$host" guest-pack-verify "$bundle" "$2" "$testdir/corrupt.json"; then echo 'accepted altered pack' >&2; exit 1; fi
printf 'invalid-image\n' > "$testdir/bad.img"
if "$host" guest-base-prepare "$bundle" "$2" "$pack" "$testdir/bad.img" "$testdir/bad-cache"; then echo 'accepted invalid base' >&2; exit 1; fi
[ -z "$(ls -A "$testdir/bad-cache")" ]
"$host" guest-base-prepare "$bundle" "$2" "$pack" "$3" "$testdir/cache"
set -- "$testdir/cache/"*.img
[ "$#" -eq 1 ] && [ -f "$1" ]
cmp "$1" "$source"
"$host" guest-base-prepare "$bundle" "$pin" "$pack" "$testdir/missing.img" "$testdir/cache"
"$host" guest-base-fetch "$bundle" "$pin" "$pack" "$testdir/cache"

echo "relyra guest pack and pinned base verified"
