#!/bin/sh
# Build the host and the matching static Linux relay, then seal the v3 distribution.
set -eu
umask 077
cd "$(dirname "$0")"
case "$(uname -m)" in
  arm64|aarch64) arch=aarch64 ;;
  x86_64) arch=x86_64 ;;
  *) exit 64 ;;
esac
[ "$#" -eq 1 ] || { echo "Usage: $0 /absolute/private/output" >&2; exit 64; }
case "$1" in /*) ;; *) exit 64 ;; esac
[ ! -e "$1" ] && [ ! -L "$1" ] || { echo "Output already exists" >&2; exit 65; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/native/host/target}"
case "$CARGO_TARGET_DIR" in /*) ;; *) echo "CARGO_TARGET_DIR must be absolute" >&2; exit 64 ;; esac
export CARGO_NET_OFFLINE=true
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
target="$arch-unknown-linux-musl"
linker="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/rust-lld"
test -x "$linker"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$linker"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$linker"
# Public releases must not embed the build machine's personal paths. Use
# Cargo's unit-separated flags so absolute source paths may contain spaces.
separator=$(printf '\037')
encoded=${CARGO_ENCODED_RUSTFLAGS:-}
if [ -z "$encoded" ] && [ -n "${RUSTFLAGS:-}" ]; then
  # Cargo's unencoded RUSTFLAGS uses whitespace-separated arguments.
  set -f
  for flag in $RUSTFLAGS; do
    encoded="${encoded}${encoded:+$separator}$flag"
  done
  set +f
fi
remap() {
  [ -n "$1" ] && [ "$1" != / ] || return 0
  encoded="${encoded}${encoded:+$separator}--remap-path-prefix=$1=$2"
}
remap "${HOME:-}" /relyra-build/home
remap "${CARGO_HOME:-${HOME:-}/.cargo}" /relyra-build/cargo
remap "${RUSTUP_HOME:-${HOME:-}/.rustup}" /relyra-build/rustup
remap "$(pwd -P)" /relyra-build/runtime
remap "$CARGO_TARGET_DIR" /relyra-build/target
export CARGO_ENCODED_RUSTFLAGS="$encoded"
cargo build --manifest-path guest/relay/Cargo.toml --release --target "$target" --locked --offline
cargo build --manifest-path native/host/Cargo.toml --release --locked --offline
stage=$(mktemp -d "$CARGO_TARGET_DIR/runtime.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/native" "$stage/guest/relay-bin/$arch" "$stage/ui/vendor"
install -m 700 "$CARGO_TARGET_DIR/release/lyra-runtime" "$stage/native/"
install -m 700 "$CARGO_TARGET_DIR/$target/release/lyra-mounts" "$stage/guest/relay-bin/$arch/"
for f in index.html style.css app.js vendor/addon-fit.js vendor/addon-fit.LICENSE vendor/xterm.js vendor/xterm.css vendor/xterm.LICENSE; do
  install -m 600 "ui/$f" "$stage/ui/$f"
done
"$stage/native/lyra-runtime" build-distribution "$stage" "$1"
