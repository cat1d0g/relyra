#!/bin/sh
set -eu
cd "$(dirname "$0")"
umask 077
work=$(mktemp -d /private/tmp/lyra-regression.XXXXXXXX)
target=${LYRA_TEST_TARGET_DIR:-$work/target}
case "$target" in /*) ;; *) echo "LYRA_TEST_TARGET_DIR must be absolute" >&2; exit 64 ;; esac
echo "Temporary workspace $work"
# Preserve failed runs, including any owner cleanup fence.
env -i PATH="$PATH" HOME="$work" TMPDIR="$work" LYRA_RUST_STATE="$work/state" \
  CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
  CARGO_TARGET_DIR="$target" CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0 sh -eu <<'RUN'
failed=0
for manifest in native native/host guest/dispatch guest/harness guest/relay; do
  echo "== $manifest/Cargo.toml"
  cargo check --offline --locked --manifest-path "$manifest/Cargo.toml" || failed=1
  cargo test --offline --locked --manifest-path "$manifest/Cargo.toml" -- --test-threads=1 || failed=1
done

set --
for file in paseo_guest.test.mjs ui/*.test.mjs paseo-*-plugin/*.test.mjs dispatcher-sdk/*.test.mjs; do
  case "$file" in
    dispatcher-sdk/dispatch.test.mjs) dependency=dispatcher-sdk/node_modules/@getpaseo/client ;;
    paseo-chat-plugin/extensions.test.mjs) dependency=dispatcher-sdk/node_modules/zod ;;
    *) dependency= ;;
  esac
  if [ -n "$dependency" ] && [ ! -e "$dependency" ]; then
    echo "SKIP $file (missing $dependency)"
    continue
  fi
  set -- "$@" "$file"
done
node --test --test-timeout=60000 "$@" || failed=1
node test_sdk_receipts.mjs > "$HOME/receipts.json" && node -e '
  const rows = require(process.argv[1]);
  const actual = rows.map(([op, code, body]) => [op, code, JSON.parse(body).ok]);
  const expected = ["create","create","create","status","status","cancel","notify","notify","notify"]
    .map((op,i) => [op, Number([1,2,8].includes(i)), ![1,2,8].includes(i)]);
  require("node:assert/strict").deepEqual(actual, expected);
  console.log("OK: 9 synthetic SDK receipts");
' "$HOME/receipts.json" || failed=1

sh build-rust.sh "$HOME/dist" &&
  node test-rust-owner.mjs "$HOME/dist" &&
  node test-rust-runtime-recovery.mjs "$HOME/dist" || failed=1
exit "$failed"
RUN
rm -rf "$work"
