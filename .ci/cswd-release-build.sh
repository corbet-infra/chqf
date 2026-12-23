#!/usr/bin/env bash
# The files of a cswd release, made by the release run (`cidr release build`; the tests ran on the commit):
#   swfs-tool    one static x86_64 Linux binary (musl, linked by the toolchain's own rust-lld), named
#                swfs-tool-v<version>-x86_64-unknown-linux-musl. The crate's TLS library (ring) compiles a little C, for which the
#                build uses the machine's C compiler.
#   SeaweedFS    the upstream tag of patches/seaweedfs.pin with the patches of patches/ applied, as the archive the cold boxes' role
#                installs: seaweedfs-cw-<version>-<patch_level>-linux-amd64.tar.gz holds `weed` (a static Go binary, no cgo) beside
#                LICENSE and the patches. The Go toolchain comes from the release job's runtime; the go.mod of the tag names the
#                version it needs and Go fetches that official toolchain itself (checked against the Go checksum database).
# The version and the output directory come from the release run; promotion adds SHA256SUMS.
set -euo pipefail
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
target=x86_64-unknown-linux-musl
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
# Go unpacks a toolchain it fetched itself (GOPATH below) read-only, also under -modcacherw; without the chmod the cleanup fails
# and its status becomes the script's, after every file was built.
trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
# The letter holds several packages: archive only cswd/, so that every path below stays the one of the package root.
git -C "$root" archive HEAD:cswd | tar -x -C "$work"
cd "$work/tools/swfs-tool"
export CARGO_TARGET_DIR="$work/target"

sysroot=$(rustc --print sysroot)
host=$(rustc -vV | sed -n 's/^host: //p')
cargo_home=${CARGO_HOME:-$HOME/.cargo}
# fetch first: on an empty CARGO_HOME the sources below would not exist yet and their paths would stay in the binary
cargo fetch --locked
# Build paths end up in panic messages and C objects: map every local prefix to a neutral one, so the binary names no machine.
remap=(--remap-path-prefix="$work=/src" --remap-path-prefix="$sysroot=/rustc")
for src in "$cargo_home"/registry/src/*/ "$cargo_home"/git/checkouts/; do
  [ -d "$src" ] && remap+=(--remap-path-prefix="${src%/}=/cargo")
done
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$sysroot/lib/rustlib/$host/bin/rust-lld"
export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-cc}"
# aws-lc (in the lock file since cswd's S3 client came in) defines _GNU_SOURCE, and then the host's glibc headers (2.38 and
# newer) send strtol and sscanf to the C23 variants `__isoc23_*`, which musl does not have. A small object beside the link
# supplies exactly those names on top of musl's own functions.
cat > "$work/isoc23.c" <<'SHIM'
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
long __isoc23_strtol(const char *s, char **e, int b) { return strtol(s, e, b); }
unsigned long __isoc23_strtoul(const char *s, char **e, int b) { return strtoul(s, e, b); }
long long __isoc23_strtoll(const char *s, char **e, int b) { return strtoll(s, e, b); }
unsigned long long __isoc23_strtoull(const char *s, char **e, int b) { return strtoull(s, e, b); }
int __isoc23_sscanf(const char *s, const char *f, ...) { va_list a; va_start(a, f); int r = vsscanf(s, f, a); va_end(a); return r; }
SHIM
# Compiled before the C23 standard, so that the shim's own calls are not redirected to the names it defines.
"$CC_x86_64_unknown_linux_musl" -U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0 -fno-stack-protector -std=gnu17 \
  -ffile-prefix-map="$work"=/src -O2 -c "$work/isoc23.c" -o "$work/isoc23.o"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static -C strip=symbols ${remap[*]} -C link-arg=$work/isoc23.o"
export CFLAGS_x86_64_unknown_linux_musl="-ffile-prefix-map=$work=/src -ffile-prefix-map=${cargo_home}=/cargo"
cargo build --locked --release --target "$target"

out="$CIDR_RELEASE_DIR/swfs-tool-v${CIDR_RELEASE_VERSION}-$target"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/swfs-tool" "$out"
# The release must be a static binary that runs anywhere, and it must answer with the released version.
file -b "$out" | grep -q 'static' || { echo "swfs-tool is not statically linked: $(file -b "$out")" >&2; exit 1; }
[ "$(env -i "$out" --version)" = "swfs-tool $CIDR_RELEASE_VERSION" ] || { echo "swfs-tool --version does not name $CIDR_RELEASE_VERSION" >&2; exit 1; }
if grep -a -q -E "$work|$cargo_home|$sysroot" "$out"; then echo "a build path is left in the binary" >&2; exit 1; fi

# --- SeaweedFS with our patches -------------------------------------------------------------------------------------------
cd "$work"
# shellcheck source=../cswd/patches/seaweedfs.pin
. "$work/patches/seaweedfs.pin"
src="$work/seaweedfs-src.tar.gz"
curl --fail --silent --show-error --location --retry 3 --output "$src" "$source_url"
echo "$source_sha256  $src" | sha256sum --check --status || { echo "the SeaweedFS source archive does not match source_sha256 of patches/seaweedfs.pin" >&2; exit 1; }
mkdir "$work/seaweedfs"
tar -xzf "$src" -C "$work/seaweedfs" --strip-components=1
cd "$work/seaweedfs"
for p in $patches; do
  git apply -p1 --whitespace=nowarn "$work/patches/$p.patch" || { echo "patch $p does not apply to SeaweedFS $version" >&2; exit 1; }
done
export GOPATH="$work/gopath" GOCACHE="$work/gocache" GOFLAGS=-modcacherw CGO_ENABLED=0
# The patched code's own tests (the bound, the cancelled client, a slot freed in time; the heartbeat liveness watcher) plus the
# breaker's existing ones; the full upstream suite needs running servers.
go test ./weed/s3api/ -run 'TestUploadSlotWaitBound|TestLimit' -count=1
go test ./weed/server/ -run 'TestWatchMasterLiveness|TestVolumeServerStartsPastAHungSeedMaster|TestSilentMasterReleasesItsHeartbeatStream' -count=1
mkdir "$work/asset"
# `weed version` shows the upstream commit with the patch level, so a box tells which build it runs.
go build -trimpath -buildvcs=false -ldflags "-s -w -X github.com/seaweedfs/seaweedfs/weed/util/version.COMMIT=${rev:0:12}-${patch_level}" -o "$work/asset/weed" ./weed
install -m 0644 LICENSE "$work/asset/LICENSE"
for p in $patches; do install -m 0644 "$work/patches/$p.patch" "$work/asset/$p.patch"; done
chmod 0755 "$work/asset/weed"
files=(LICENSE)
for p in $patches; do files+=("$p.patch"); done
files+=(weed)
asset="$CIDR_RELEASE_DIR/seaweedfs-cw-${version}-${patch_level}-linux-amd64.tar.gz"
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --format=gnu -C "$work/asset" -cf - "${files[@]}" | gzip -9 -n > "$asset"
# The binary must be static, name the build it is, and carry no build path.
weed="$work/asset/weed"
kind=$(file -b "$weed")
grep -q 'statically linked' <<< "$kind" || { echo "weed is not statically linked: $kind" >&2; exit 1; }
shown=$(env -i "$weed" version)
grep -q "version 30GB ${version} ${rev:0:12}-${patch_level} linux amd64" <<< "$shown" || { echo "weed version does not name ${version} ${rev:0:12}-${patch_level}: $shown" >&2; exit 1; }
if grep -a -q -E "$work|/nix/store" "$weed"; then echo "a build path is left in weed" >&2; exit 1; fi
