#!/usr/bin/env bash
# o11y-zpool-textfile.sh OUTPUT_FILE: write ZFS pool size, allocation, backing block devices,
# and physical disk hwmon temperatures as Prometheus node_exporter textfile metrics (atomically).
#
# Environment:
#   SYS_BLOCK_DIR  path to sysfs block class directory (default: /sys/class/block)
# Commands used from PATH: zpool, awk, ls, basename, dirname, readlink, cat, mv.
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: o11y-zpool-textfile.sh OUTPUT_FILE" >&2; exit 2; }
out=$1
sys_block=${SYS_BLOCK_DIR:-/sys/class/block}

{
  zpool list -Hp -o name,size,allocated | awk -F '\t' '
    BEGIN {
      print "# HELP corbet_zpool_size_bytes Size of the ZFS pool (zpool list -p)."
      print "# TYPE corbet_zpool_size_bytes gauge"
      print "# HELP corbet_zpool_allocated_bytes Bytes allocated in the ZFS pool (zpool list -p)."
      print "# TYPE corbet_zpool_allocated_bytes gauge"
    }
    { printf "corbet_zpool_size_bytes{pool=\"%s\"} %s\ncorbet_zpool_allocated_bytes{pool=\"%s\"} %s\n", $1, $2, $1, $3 }'
  # which block devices (as node_exporter's node_disk_* names them) each pool sits on: the pool's IO is the sum over these (the kiosk's pool rows)
  zpool status -L -P | awk '
    BEGIN {
      print "# HELP corbet_zpool_device 1 for each block device a pool sits on (zpool status -L -P)."
      print "# TYPE corbet_zpool_device gauge"
    }
    $1 == "pool:" { pool = $2 }
    $1 ~ /^\/dev\// { d = $1; sub(/^\/dev\//, "", d); printf "corbet_zpool_device{pool=\"%s\",device=\"%s\"} 1\n", pool, d }'
  # the temperature of each physical disk under a pool (the drivetemp hwmon of the SATA/SAS disk): a pool device is a dm-crypt
  # mapping, so follow /sys/class/block/<dev>/slaves down to the disks (a partition counts as its disk). A disk without a hwmon temperature is absent.
  leaves() {
    local d=$1 s p
    if [ -f "$sys_block/$d/partition" ]; then
      p=$(basename "$(dirname "$(readlink -f "$sys_block/$d")")"); echo "$p"; return
    fi
    if [ -n "$(ls "$sys_block/$d/slaves" 2>/dev/null)" ]; then
      for s in "$sys_block/$d/slaves/"*; do leaves "$(basename "$s")"; done
    else
      echo "$d"
    fi
  }
  echo "# HELP corbet_zpool_disk_temp_celsius Temperature of a physical disk under a pool (drivetemp hwmon)."
  echo "# TYPE corbet_zpool_disk_temp_celsius gauge"
  zpool status -L -P | awk '$1 == "pool:" { pool = $2 } $1 ~ /^\/dev\// { d = $1; sub(/^\/dev\//, "", d); print pool, d }' | while read -r pool dev; do
    for disk in $(leaves "$dev"); do
      for t in "$sys_block"/"$disk"/device/hwmon/hwmon*/temp1_input; do
        [ -r "$t" ] || continue
        printf 'corbet_zpool_disk_temp_celsius{pool="%s",device="%s"} %s\n' "$pool" "$disk" "$(awk '{ printf "%.1f", $1 / 1000 }' "$t")"
      done
    done
  done
} | { cat > "$out.new" && mv -f "$out.new" "$out"; }
