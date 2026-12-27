#!/usr/bin/env bash
# The files of a czfs release, made by the release run (`cidr release build`; the tests ran on the commit):
#   czfs          one static x86_64 Linux binary (musl, linked by the toolchain's own rust-lld), named
#                 czfs-v<version>-x86_64-unknown-linux-musl. The crate has git dependencies on the forge
#                 (cdrv from chql, cevt from chqe); `cargo build --locked` fetches them.
#   nixfs-zfs     one static x86_64 Linux binary beside czfs, named
#                 nixfs-zfs-v<version>-x86_64-unknown-linux-musl, at the same version as czfs.
#   policy        nixfs-zfs-policy-v<version>.json: the zfs-policy.json compiled into that binary. The deployer
#                 (corbet-nix/nixfs) reads its own copy of the policy at evaluation and compares the two byte for byte.
#   contrib       a tarball of the contrib/ helper scripts (znapzend, scrub, views, textfiles), entries sorted, owned by
#                 0:0, mtime fixed to the commit time, so two builds give equal bytes.
# The version and the output directory come from the release run; promotion adds SHA256SUMS.
set -euo pipefail
# File modes in the contrib tarball follow the umask of whoever builds: fix it, so that two machines give equal bytes.
umask 022
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
target=x86_64-unknown-linux-musl
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The letter holds several packages: archive only czfs/, so that every path below stays the one of the package root.
git -C "$root" archive HEAD:czfs | tar -x -C "$work"
cd "$work"
export CARGO_TARGET_DIR="$work/target"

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

out="$CIDR_RELEASE_DIR/czfs-v${CIDR_RELEASE_VERSION}-$target"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/czfs" "$out"
# The release must be a static binary that runs anywhere, and it must answer with the released version.
file -b "$out" | grep -q 'static' || { echo "czfs is not statically linked: $(file -b "$out")" >&2; exit 1; }
[ "$(env -i "$out" --version)" = "czfs $CIDR_RELEASE_VERSION" ] || { echo "czfs --version does not name $CIDR_RELEASE_VERSION" >&2; exit 1; }
if grep -a -q -E "$work|$cargo_home|$sysroot" "$out"; then echo "a build path is left in the binary" >&2; exit 1; fi

# --- nixfs-zfs static binary (moved in from corbet-nix/nixfs-corbet-ch) ------------------------------------------
mkdir -p "$work/nixfs-zfs"
git -C "$root" archive HEAD:nixfs-zfs | tar -x -C "$work/nixfs-zfs"
(cd "$work/nixfs-zfs" && cargo build --locked --release --target "$target")
out_nixfs="$CIDR_RELEASE_DIR/nixfs-zfs-v${CIDR_RELEASE_VERSION}-$target"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/nixfs-zfs" "$out_nixfs"
file -b "$out_nixfs" | grep -q 'static' || { echo "nixfs-zfs is not statically linked: $(file -b "$out_nixfs")" >&2; exit 1; }
[ "$(env -i "$out_nixfs" --version)" = "nixfs-zfs $CIDR_RELEASE_VERSION" ] || { echo "nixfs-zfs --version does not name $CIDR_RELEASE_VERSION" >&2; exit 1; }
if grep -a -q -E "$work|$cargo_home|$sysroot" "$out_nixfs"; then echo "a build path is left in the nixfs-zfs binary" >&2; exit 1; fi
install -m 0644 "$work/nixfs-zfs/zfs-policy.json" "$CIDR_RELEASE_DIR/nixfs-zfs-policy-v${CIDR_RELEASE_VERSION}.json"

# --- contrib helper scripts ----------------------------------------------------------------------------------------
mtime=$(git -C "$root" log -1 --format=%ct HEAD)
asset="$CIDR_RELEASE_DIR/czfs-contrib-v${CIDR_RELEASE_VERSION}.tar.gz"
tar --sort=name --mtime="@$mtime" --owner=0 --group=0 --numeric-owner --format=gnu -C "$work" -cf - contrib | gzip -9 -n > "$asset"
