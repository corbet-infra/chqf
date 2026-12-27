# attach against the failure it exists for, in an unprivileged user and mount namespace (no root, no FUSE: the volume is a
# tmpfs, so the runs name `tmpfs` as the volume's type). Usage: unshare -rm --propagation unchanged bash attach.sh BINARY DIR
set -eu
bin=$1
cd "$2"
mkdir -p host/vol ctr/vol ctr/other
: > ctr/file
mount --make-rshared /
mount -t tmpfs gen1 host/vol; echo gen1 > host/vol/id
unshare -m --propagation slave sh -c 'mount --rbind host/vol ctr/vol && mount --make-rslave ctr/vol && mount -t ramfs other ctr/other && echo $$ > ctr.pid && exec sleep 60' &
holder=$!
trap 'kill $holder 2>/dev/null || true' EXIT
while [ ! -s ctr.pid ]; do sleep 0.1; done
pid=$(cat ctr.pid)
fail() { echo "attach.sh: $*" >&2; exit 1; }
run() { "$bin" tmpfs "$PWD/host/vol" "$pid" "$PWD/$1"; }
seen() { nsenter -t "$pid" -m cat "$PWD/$1/id" 2>&1; }
[ "$(seen ctr/vol)" = gen1 ] || fail "start"
umount host/vol; mount -t tmpfs gen2 host/vol; echo gen2 > host/vol/id
[ "$(seen ctr/vol)" = gen1 ] || fail "the failure attach exists for is not there"
run ctr/vol > /dev/null
[ "$(seen ctr/vol)" = gen2 ] || fail "after attach the container sees $(seen ctr/vol)"
run ctr/vol | grep -q 'already the current mount' || fail "a second run is not idempotent"
if run ctr/other 2> /dev/null; then fail "attached over a foreign mount"; fi
if run ctr/file 2> /dev/null; then fail "attached over a file"; fi
run ctr/fresh > /dev/null
[ "$(seen ctr/fresh)" = gen2 ] || fail "no attach into a missing mount point"
