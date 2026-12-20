#!/usr/bin/env bash
# The behaviour of o11y-zpool-textfile.sh against a stub `zpool` and fake `SYS_BLOCK_DIR` trees.
#   usage: o11y-zpool-textfile.test.sh [SCRIPT]       (default: the script next to this file)
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script=${1:-$here/o11y-zpool-textfile.sh}
root=$(mktemp -d)
rmtree() { [ ! -e "$1" ] || find "$1" -delete; }
trap 'rmtree "$root"' EXIT
bin=$root/bin
mkdir -p "$bin"

fail() { echo "FAIL: $*" >&2; exit 1; }
# `-F --`: the text is searched literally and can start with a dash
has() { grep -qF -- "$2" "$1" || { echo "--- $1:" >&2; cat "$1" >&2; fail "expected in $1: $2"; }; }
hasnt() { if grep -qF -- "$2" "$1"; then echo "--- $1:" >&2; cat "$1" >&2; fail "unexpected in $1: $2"; fi; }

# the build sandbox has no /usr/bin/env
printf '#!%s\n' "$BASH" > "$bin/zpool"
cat >> "$bin/zpool" <<'STUB'
if [ "$*" = "list -Hp -o name,size,allocated" ]; then
  cat "$FIX/zpool-list.tsv"
elif [ "$*" = "status -L -P" ]; then
  cat "$FIX/zpool-status.txt"
else
  echo "stub zpool: unexpected: $*" >&2
  exit 2
fi
STUB
chmod +x "$bin/zpool"
for t in awk ls basename dirname readlink cat mv; do command -v "$t" >/dev/null || fail "$t is not on PATH"; done

n=0
newcase() {
  n=$((n + 1))
  c=$root/case$n
  FIX=$c/fix
  sys=$c/sys
  block=$sys/block
  dev=$sys/devices
  mkdir -p "$FIX" "$block" "$dev"
  out=$c/zpool.prom
  err=$c/err
}

run_ok() {
  set +e
  env PATH="$bin:$PATH" FIX="$FIX" SYS_BLOCK_DIR="$block" bash "$script" "$out" > "$c/stdout" 2> "$err"
  rc=$?
  set -e
  [ "$rc" = 0 ] || { cat "$err" >&2; fail "case $n: exit $rc"; }
  [ ! -s "$c/stdout" ] || fail "case $n: unexpected stdout"
  [ ! -s "$err" ] || { cat "$err" >&2; fail "case $n: unexpected stderr"; }
}

# 1. Two pools (fast, archive): direct disk with hwmon (34500 -> 34.5), dm-crypt slave
#    (dm-0 -> sda1 partition -> parent sda with hwmon 41000 -> 41.0), and a disk with no hwmon (omitted cleanly).
newcase
printf 'fast\t1000000000000\t250000000000\narchive\t8000000000000\t3000000000000\n' > "$FIX/zpool-list.tsv"
cat > "$FIX/zpool-status.txt" <<'EOF'
  pool: fast
 state: ONLINE
config:

	NAME          STATE     READ WRITE CKSUM
	fast          ONLINE       0     0     0
	  /dev/nvme0  ONLINE       0     0     0
	  /dev/sde    ONLINE       0     0     0

  pool: archive
 state: ONLINE
config:

	NAME          STATE     READ WRITE CKSUM
	archive       ONLINE       0     0     0
	  /dev/dm-0   ONLINE       0     0     0
EOF

mkdir -p "$dev/nvme0/device/hwmon/hwmon0"
echo 34500 > "$dev/nvme0/device/hwmon/hwmon0/temp1_input"
ln -s ../devices/nvme0 "$block/nvme0"

mkdir -p "$dev/sde"
ln -s ../devices/sde "$block/sde"

mkdir -p "$dev/sda/sda1" "$dev/sda/device/hwmon/hwmon0"
echo 1 > "$dev/sda/sda1/partition"
echo 41000 > "$dev/sda/device/hwmon/hwmon0/temp1_input"
ln -s ../devices/sda "$block/sda"
ln -s ../devices/sda/sda1 "$block/sda1"

mkdir -p "$block/dm-0/slaves"
ln -s ../../sda1 "$block/dm-0/slaves/sda1"

run_ok
cat > "$c/expected.prom" <<'EOF'
# HELP corbet_zpool_size_bytes Size of the ZFS pool (zpool list -p).
# TYPE corbet_zpool_size_bytes gauge
# HELP corbet_zpool_allocated_bytes Bytes allocated in the ZFS pool (zpool list -p).
# TYPE corbet_zpool_allocated_bytes gauge
corbet_zpool_size_bytes{pool="fast"} 1000000000000
corbet_zpool_allocated_bytes{pool="fast"} 250000000000
corbet_zpool_size_bytes{pool="archive"} 8000000000000
corbet_zpool_allocated_bytes{pool="archive"} 3000000000000
# HELP corbet_zpool_device 1 for each block device a pool sits on (zpool status -L -P).
# TYPE corbet_zpool_device gauge
corbet_zpool_device{pool="fast",device="nvme0"} 1
corbet_zpool_device{pool="fast",device="sde"} 1
corbet_zpool_device{pool="archive",device="dm-0"} 1
# HELP corbet_zpool_disk_temp_celsius Temperature of a physical disk under a pool (drivetemp hwmon).
# TYPE corbet_zpool_disk_temp_celsius gauge
corbet_zpool_disk_temp_celsius{pool="fast",device="nvme0"} 34.5
corbet_zpool_disk_temp_celsius{pool="archive",device="sda"} 41.0
EOF
diff -u "$c/expected.prom" "$out" || fail "case $n: output mismatch"
hasnt "$out" 'corbet_zpool_disk_temp_celsius{pool="fast",device="sde"}'

# 2. Multi-slave dm device (dm-1 -> sdb and sdc, both with hwmon temperatures) -> emits temp series for both leaf disks.
newcase
printf 'vault\t4000000000000\t1200000000000\n' > "$FIX/zpool-list.tsv"
cat > "$FIX/zpool-status.txt" <<'EOF'
  pool: vault
 state: ONLINE
config:

	NAME          STATE     READ WRITE CKSUM
	vault         ONLINE       0     0     0
	  /dev/dm-1   ONLINE       0     0     0
EOF

mkdir -p "$dev/sdb/device/hwmon/hwmon0" "$dev/sdc/device/hwmon/hwmon1"
echo 38200 > "$dev/sdb/device/hwmon/hwmon0/temp1_input"
echo 39700 > "$dev/sdc/device/hwmon/hwmon1/temp1_input"
ln -s ../devices/sdb "$block/sdb"
ln -s ../devices/sdc "$block/sdc"
mkdir -p "$block/dm-1/slaves"
ln -s ../../sdb "$block/dm-1/slaves/sdb"
ln -s ../../sdc "$block/dm-1/slaves/sdc"

run_ok
has "$out" 'corbet_zpool_device{pool="vault",device="dm-1"} 1'
has "$out" 'corbet_zpool_disk_temp_celsius{pool="vault",device="sdb"} 38.2'
has "$out" 'corbet_zpool_disk_temp_celsius{pool="vault",device="sdc"} 39.7'

# 3. Atomic write check: replaces prior content cleanly and leaves no leftover .new file alongside output.
newcase
printf 'tank\t500000000000\t100000000000\n' > "$FIX/zpool-list.tsv"
cat > "$FIX/zpool-status.txt" <<'EOF'
  pool: tank
 state: ONLINE
config:

	NAME         STATE     READ WRITE CKSUM
	tank         ONLINE       0     0     0
	  /dev/sdf   ONLINE       0     0     0
EOF
mkdir -p "$dev/sdf"
ln -s ../devices/sdf "$block/sdf"
echo "stale content" > "$out"

run_ok
[ -f "$out" ] || fail "case $n: output file missing"
[ ! -e "$out.new" ] || fail "case $n: leftover $out.new found"
has "$out" 'corbet_zpool_size_bytes{pool="tank"} 500000000000'
hasnt "$out" 'stale content'

# 4. Usage error: wrong arg count exits 2 with usage: on stderr.
newcase
set +e
bash "$script" > "$c/stdout0" 2> "$c/err0"
rc0=$?
bash "$script" a b > "$c/stdout2" 2> "$c/err2"
rc2=$?
set -e
[ "$rc0" = 2 ] || fail "case $n (0 args): expected exit 2, got $rc0"
has "$c/err0" "usage:"
[ "$rc2" = 2 ] || fail "case $n (2 args): expected exit 2, got $rc2"
has "$c/err2" "usage:"

echo "o11y-zpool-textfile.test.sh: $n cases passed"
