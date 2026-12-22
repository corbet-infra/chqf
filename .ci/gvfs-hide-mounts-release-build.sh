#!/usr/bin/env bash
# The files of a gvfs-hide-mounts release, made by the release run (`cidr release build`; the tests ran on the commit):
#   gvfs-hide-mounts  one static x86_64 Linux binary (musl, linked by the toolchain's own rust-lld), named
#                     gvfs-hide-mounts-v<version>-x86_64-unknown-linux-musl. The crate has no dependencies;
#                     `cargo build --locked` needs no network.
# The version and the output directory come from the release run; promotion adds SHA256SUMS.
set -euo pipefail
umask 022
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
target=x86_64-unknown-linux-musl
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The letter holds several packages: archive only gvfs-hide-mounts/, so that every path below stays the one of the package root.
git -C "$root" archive HEAD:gvfs-hide-mounts | tar -x -C "$work"
cd "$work"
export CARGO_TARGET_DIR="$work/target"
export CARGO_INCREMENTAL=0

sysroot=$(rustc --print sysroot)
host=$(rustc -vV | sed -n 's/^host: //p')
cargo_home=${CARGO_HOME:-$HOME/.cargo}
# fetch first: on an empty CARGO_HOME the sources below would not exist yet and their paths would stay in the binary
cargo fetch --locked
# Build paths end up in panic messages: map every local prefix to a neutral one, so the binary names no machine.
remap=(--remap-path-prefix="$work=/src" --remap-path-prefix="$sysroot=/rustc")
for src in "$cargo_home"/registry/src/*/ "$cargo_home"/git/checkouts/; do
  [ -d "$src" ] && remap+=(--remap-path-prefix="${src%/}=/cargo")
done
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$sysroot/lib/rustlib/$host/bin/rust-lld"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static -C strip=symbols ${remap[*]}"
cargo build --locked --release --target "$target"

out="$CIDR_RELEASE_DIR/gvfs-hide-mounts-v${CIDR_RELEASE_VERSION}-$target"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/gvfs-hide-mounts" "$out"
# The release must be a static binary that runs anywhere, and must carry no build path.
file -b "$out" | grep -q 'static' || { echo "gvfs-hide-mounts is not statically linked: $(file -b "$out")" >&2; exit 1; }
if grep -a -q -E "$work|$cargo_home|$sysroot" "$out"; then echo "a build path is left in the binary" >&2; exit 1; fi
