#!/bin/sh
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Cross-builds the package juicefs-corbet for FreeBSD 15.2 aarch64 on Linux: JuiceFS with our patches and the patched
# juicedata/go-fuse fork, from the files listed in `pins` (each checked against its sha256). Nothing built here is run.
#   build.sh [--cache DIR] OUT      OUT gets juicefs-corbet-<version>.pkg and juicefs-corbet-<version>.pkg.sha256;
#                                   OUT/work is rebuilt
#   --cache DIR                     where downloads and GOMODCACHE are kept and looked for first (default OUT/dl)
#   JOBS (4)                        go build -p jobs (also default GOMAXPROCS)
#   SOURCE_DATE_EPOCH               if set, the date of every file in the package
# Needs: go, clang, ld.lld, curl, tar with xz and zstd, sha256sum, patch, readelf (or llvm-readelf), and FreeBSD's pkg
# to write the package: `nix shell nixpkgs#pkg -c sh build.sh OUT`.
set -eu
REVISION=2 # of our package: raise it when the same JuiceFS version is built differently
REV=p070 # names the patch set in `juicefs version`: its last patch
REVDATE=2026-12-30
TRIPLE=aarch64-unknown-freebsd15.2 ABI=FreeBSD:15:aarch64 ARCH=freebsd:15:aarch64:64
TAGS=nogateway,nowebdav,nocos,nobos,nohdfs,noibmcos,noobs,nooss,noqingstor,nosftp,noswift,noazure,nogs,noufile,nob2,nonfs,nodragonfly,nomysql,notikv,nobadger,noetcd,nocifs,nostorj,noqiniu,notos,noks3,nogspt
HERE=$(cd "$(dirname "$0")" && pwd)
JOBS=${JOBS:-4}
GOMAXPROCS=${GOMAXPROCS:-$JOBS}
CACHE=
[ "${1:-}" != --cache ] || { CACHE=$2; shift 2; }
[ $# = 1 ] || { echo "usage: build.sh [--cache DIR] OUT" >&2; exit 2; }
READELF=
for r in readelf llvm-readelf; do command -v "$r" >/dev/null && { READELF=$r; break; }; done
[ -n "$READELF" ] || { echo "missing tool: readelf or llvm-readelf (see the header of build.sh)" >&2; exit 2; }
for t in go clang ld.lld curl tar xz zstd sha256sum patch pkg; do
  command -v "$t" >/dev/null || { echo "missing tool: $t (see the header of build.sh)" >&2; exit 2; }
done
mkdir -p "$1"; OUT=$(cd "$1" && pwd)
CACHE=${CACHE:-$OUT/dl}; mkdir -p "$CACHE"; CACHE=$(cd "$CACHE" && pwd)
W=$OUT/work; [ ! -e "$W" ] || { chmod -R u+w "$W" 2>/dev/null || true; rm -rf -- "$W"; }
SRC=$W/src R=$W/sysroot ROOT=$W/root LOG=$OUT/log
mkdir -p "$SRC" "$R" "$ROOT/usr/local/bin" "$W/bin" "$LOG"

GOCACHE=${GOCACHE:-$W/gocache}
GOMODCACHE=${GOMODCACHE:-$CACHE/gomodcache}
mkdir -p "$GOCACHE" "$GOMODCACHE"
GOCACHE=$(cd "$GOCACHE" && pwd)
GOMODCACHE=$(cd "$GOMODCACHE" && pwd)
export GOCACHE GOMODCACHE GOMAXPROCS GOFLAGS=-modcacherw

log() { n=$1; shift; "$@" >"$LOG/$n.log" 2>&1 || { echo "$n failed, see $LOG/$n.log" >&2; tail -n 30 "$LOG/$n.log" >&2; exit 1; }; echo "$n ok"; }
pins() { grep -v '^#' "$HERE/pins"; }
version() { pins | awk -v n="$1" '$2 == n { print $3 }'; }
JFS=$(version juicefs) GOFUSE=$(version go-fuse)

# fetch every pinned file; sources are unpacked into src, base into the sysroot
pins >"$W/pins"
while read -r kind name ver origin sha url; do
  case $kind in src) f=$name-$ver.tar.${url##*.tar.} ;; base) f=base-$ver.txz ;; *) echo "pins: unknown kind $kind" >&2; exit 2 ;; esac
  [ -f "$CACHE/$f" ] || { curl -sSfL --max-time 900 -o "$CACHE/$f.part" "$url" && mv "$CACHE/$f.part" "$CACHE/$f"; } || { echo "cannot fetch $url" >&2; exit 1; }
  [ "$(sha256sum "$CACHE/$f" | cut -d' ' -f1)" = "$sha" ] || { echo "checksum of $CACHE/$f is wrong" >&2; exit 1; }
  case $kind in
    src) tar -xf "$CACHE/$f" -C "$SRC" ;;
    base) tar --warning=no-unknown-keyword -xf "$CACHE/$f" -C "$R" ./lib ./usr/lib ./usr/include ;;
  esac
done <"$W/pins"
# go.mod in juicefs replaces hanwen/go-fuse/v2 with ../go-fuse
mv "$SRC/go-fuse-$GOFUSE" "$SRC/go-fuse"
echo "fetch ok"

cd "$SRC/go-fuse"
for p in "$HERE"/patches/go-fuse-*.diff; do patch -s -F0 -p1 <"$p"; done
cd "$SRC/juicefs-$JFS"
for p in "$HERE"/patches/juicefs-*.diff; do patch -s -F0 -p1 <"$p"; done
echo "patch ok"

# the compiler by name, so that no path of this machine gets into what is built
cat >"$W/bin/$TRIPLE-cc" <<C
#!/bin/sh
exec clang --target=$TRIPLE --sysroot='$R' -fuse-ld=lld -Wno-unused-command-line-argument \
  -ffile-prefix-map='$W'=/build -ffile-prefix-map='$GOMODCACHE'=/gomod "\$@"
C
chmod +x "$W/bin/$TRIPLE-cc"

VERPKG=github.com/juicedata/juicefs/pkg/version
# CGO_ENABLED=1 is required for zstd, lz4, sqlite3 and FreeBSD bindings; Go asks for ld.bfd on freebsd/arm64, so pass -fuse-ld=lld last.
log build env CGO_ENABLED=1 GOOS=freebsd GOARCH=arm64 CC="$W/bin/$TRIPLE-cc" \
  go build -p "$JOBS" -trimpath -buildvcs=false -tags "$TAGS" \
  -ldflags "-s -w -X $VERPKG.revision=$REV -X $VERPKG.revisionDate=$REVDATE -extldflags=-fuse-ld=lld" \
  -o "$ROOT/usr/local/bin/juicefs" .

BIN="$ROOT/usr/local/bin/juicefs"
chmod 0755 "$BIN"
needed=$("$READELF" -d "$BIN" | sed -n 's/.*Shared library: \[\([^]]*\)\].*/\1/p' | LC_ALL=C sort | paste -sd, -)
[ "$needed" = "libc.so.7,libthr.so.3" ] || { echo "unexpected shared libraries: $needed" >&2; exit 1; }
if grep -a -q -E "$W|$GOMODCACHE|$GOCACHE" "$BIN"; then echo "a build path is left in $BIN" >&2; exit 1; fi
echo "verify binary ok"

# the package holds only /usr/local/bin/juicefs and the two licence texts; no service, no account
LICDIR="$ROOT/usr/local/share/licenses/juicefs-corbet"
mkdir -p "$LICDIR"
cp "$SRC/juicefs-$JFS/LICENSE" "$LICDIR/LICENSE.juicefs"
cp "$SRC/go-fuse/LICENSE" "$LICDIR/LICENSE.go-fuse"
chmod 0644 "$LICDIR/LICENSE.juicefs" "$LICDIR/LICENSE.go-fuse"

# every file belongs to root:wheel, whoever builds
(cd "$ROOT" && find . \( -type f -o -type l \) | sed 's/^\.//' | LC_ALL=C sort) >"$W/files"
while read -r f; do
  m=0644; [ ! -x "$ROOT$f" ] || m=0755
  echo "@(root,wheel,$m) $f"
done <"$W/files" >"$W/plist"

V=${JFS}_$REVISION
{
  printf 'name: juicefs-corbet\nversion: "%s"\norigin: filesystems/juicefs-corbet\n' "$V"
  printf 'comment: "JuiceFS %s with FreeBSD, staging-dir, cache guard and #7768 patches"\n' "$JFS"
  printf 'desc: "JuiceFS client %s built for FreeBSD 15.2 aarch64 with local patches. Binary and licence texts only."\n' "$JFS"
  printf 'maintainer: "none@localhost"\nwww: "https://juicefs.com"\nprefix: /usr/local\nabi: "%s"\narch: "%s"\n' "$ABI" "$ARCH"
  printf 'licenselogic: multi\nlicenses: [APACHE20, BSD3CLAUSE]\n'
} >"$W/manifest"
# pkg records the date of every file: with SOURCE_DATE_EPOCH all are that date, so that equal files make an equal package
[ -z "${SOURCE_DATE_EPOCH:-}" ] || find "$ROOT" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
pkg create -M "$W/manifest" -r "$ROOT" -p "$W/plist" -o "$OUT"
pkg query -F "$OUT/juicefs-corbet-$V.pkg" '%n %v %q'
(cd "$OUT" && sha256sum "juicefs-corbet-$V.pkg" >"juicefs-corbet-$V.pkg.sha256" && cat "juicefs-corbet-$V.pkg.sha256")
