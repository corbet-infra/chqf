#!/usr/bin/env bash
# The files of a cjfs release, made by the release run (`cidr release build`; the tests ran on the commit):
#   cjfs          a tarball of the cjfs-check-options script (bin/) with its licence files, entries sorted,
#                 owned by 0:0, mtime fixed to the commit time, so two builds give equal bytes.
#                 cjfs ships a script, not a binary: there is nothing to compile, and the consumer (the configuration repository, when it
#                 calls the checker) fetches the tarball by version and checksum like czfs's contrib tarball.
# The version and the output directory come from the release run; promotion adds SHA256SUMS.
set -euo pipefail
# File modes in the tarball follow the umask of whoever builds: fix it, so that two machines give equal bytes.
umask 022
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The letter holds several packages: archive only cjfs/, so that every path below stays the one of the package root.
git -C "$root" archive HEAD:cjfs | tar -x -C "$work"
[ -x "$work/bin/cjfs-check-options" ] || { echo "cjfs-check-options is not executable in the archived cjfs/" >&2; exit 1; }
head -1 "$work/bin/cjfs-check-options" | grep -q '^#!/usr/bin/env bash' || { echo "cjfs-check-options has no bash shebang" >&2; exit 1; }
mkdir "$work/asset"
cp -a "$work/bin" "$work/LICENSE" "$work/COPYING" "$work/README.md" "$work/asset/"
mtime=$(git -C "$root" log -1 --format=%ct HEAD)
asset="$CIDR_RELEASE_DIR/cjfs-v${CIDR_RELEASE_VERSION}.tar.gz"
tar --sort=name --mtime="@$mtime" --owner=0 --group=0 --numeric-owner --format=gnu -C "$work/asset" -cf - . | gzip -9 -n > "$asset"
