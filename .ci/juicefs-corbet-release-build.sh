#!/usr/bin/env bash
# The file of a juicefs-corbet release, made by the release run (`cidr release build`): the FreeBSD aarch64 package
# that juicefs-freebsd/build.sh cross-builds, named juicefs-corbet-v<version>-aarch64-freebsd.pkg. The version is the
# one of juicefs-freebsd/package.json (the release); the package inside keeps the name juicefs-corbet and the version
# of JuiceFS. The tools come from [runtime] in .ci/ccid.toml.
set -euo pipefail
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
: "${CIDR_RELEASE_PLATFORMS:?run by cidr release build}"
[ "$CIDR_RELEASE_PLATFORMS" = freebsd-aarch64 ] || { echo "juicefs-corbet is built for freebsd-aarch64, not $CIDR_RELEASE_PLATFORMS" >&2; exit 1; }
root=$(git rev-parse --show-toplevel)
grep -q "\"version\": \"$CIDR_RELEASE_VERSION\"" "$root/juicefs-freebsd/package.json" \
  || { echo "juicefs-freebsd/package.json does not say version $CIDR_RELEASE_VERSION" >&2; exit 1; }
work=$(mktemp -d)
trap 'chmod -R u+w "$work" 2>/dev/null || true; rm -rf "$work"' EXIT
# the dates inside the package are the commit's, so the same commit gives the same file
SOURCE_DATE_EPOCH=$(git -C "$root" log -1 --format=%ct)
export SOURCE_DATE_EPOCH
JOBS=4 GOMAXPROCS=4 sh "$root/juicefs-freebsd/build.sh" "$work/out"
install -m 0644 "$work"/out/juicefs-corbet-*.pkg "$CIDR_RELEASE_DIR/juicefs-corbet-v$CIDR_RELEASE_VERSION-aarch64-freebsd.pkg"
