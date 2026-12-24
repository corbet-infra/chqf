#!/usr/bin/env bash
# The behaviour of znapzend-sync.sh against stub `zfs` and `znapzendzetup` (the stubs keep each dataset's local
# org.znapzend:* properties as files; every write is logged to $STATE.log). Cases: an empty manifest is refused,
# a new plan lands in ONE `zfs set` (derived mbuffer keys included, `src` itself excluded), a current declaration
# writes nothing, drift touches only differing keys with stale keys inherited after the set and undeclared stored
# plans deleted, a dry run writes nothing, and one bad plan never blocks the others.
# ZNAPZEND_POOLS names the synthetic pools the stub scans, so no real pool is needed.
#   usage: znapzend-sync.test.sh [SCRIPT]       (default: the script next to this file)
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script=${1:-$here/znapzend-sync.sh}
root=$(mktemp -d)
rmtree() { [ ! -e "$1" ] || find "$1" -delete; }
trap 'rmtree "$root"' EXIT
bin=$root/bin
mkdir -p "$bin"

fail() { echo "FAIL: $*" >&2; exit 1; }
has() { grep -qF -- "$2" "$1" || { echo "--- $1:" >&2; cat "$1" >&2; fail "expected in $1: $2"; }; }
hasnt() { if grep -qF -- "$2" "$1"; then echo "--- $1:" >&2; cat "$1" >&2; fail "unexpected in $1: $2"; fi; }
count() { grep -cF -- "$2" "$1" || true; }

# ── stub zfs: state = $STATE/<dataset with / as %>/{props/<name>}; writes are logged ───────────────────────
printf '#!%s\n' "$BASH" > "$bin/zfs" # the build sandbox has no /usr/bin/env
cat >> "$bin/zfs" <<'EOF'
set -u
d() { echo "$STATE/${1//\//%}"; }
cmd=$1; shift
case $cmd in
  get)
    echo "get $*" >> "$STATE.reads"
    out=; prop=; targets=()
    while [ $# -gt 0 ]; do
      case $1 in
        -o) out=$2; shift 2 ;;
        -t|-s) shift 2 ;;
        -H|-r|-p) shift ;;
        all) shift; while [ $# -gt 0 ]; do targets+=("$1"); shift; done ;;
        *) if [ -z "$prop" ]; then prop=$1; else targets+=("$1"); fi; shift ;;
      esac
    done
    case $out in
      name) # -o name org.znapzend:src_plan POOLS...: every dataset under a pool storing a plan
        for pool in "${targets[@]}"; do
          for dir in "$STATE"/*/; do
            [ -e "${dir}props/org.znapzend:src_plan" ] || continue
            n=$(basename "$dir"); n=${n//%//}
            case "$n" in "$pool"|"$pool"/*) echo "$n" ;; esac
          done
        done | sort -u ;;
      name,property,value) # all DS...: every local property of the named datasets, tab-separated
        rc=0
        for ds in "${targets[@]}"; do
          if [ ! -d "$(d "$ds")" ]; then echo "cannot open '$ds': dataset does not exist" >&2; rc=1; continue; fi
          for f in "$(d "$ds")/props/"*; do
            [ -e "$f" ] || continue
            printf '%s\t%s\t%s\n' "$ds" "$(basename "$f")" "$(cat "$f")"
          done
        done
        exit $rc ;;
      *) echo "stub zfs: unexpected get -o $out $*" >&2; exit 2 ;;
    esac ;;
  set)
    echo "set $*" >> "$STATE.log"
    for last; do :; done
    ds=$last
    for arg in "$@"; do
      [ "$arg" = "$ds" ] && continue
      printf '%s' "${arg#*=}" > "$(d "$ds")/props/${arg%%=*}"
    done ;;
  inherit)
    echo "inherit $*" >> "$STATE.log"
    rm -f "$(d "$2")/props/${1#org.znapzend:}" 2>/dev/null || true
    rm -f "$(d "$2")/props/$1" ;;
  *) echo "stub zfs: unexpected $cmd $*" >&2; exit 2 ;;
esac
EOF
chmod +x "$bin/zfs"

printf '#!%s\n' "$BASH" > "$bin/znapzendzetup"
cat >> "$bin/znapzendzetup" <<'EOF'
set -u
d() { echo "$STATE/${1//\//%}"; }
case ${1:-} in
  delete)
    echo "delete $2" >> "$STATE.log"
    for f in "$(d "$2")/props/"*; do [ -e "$f" ] && rm -f "$f"; done ;;
  *) echo "stub znapzendzetup: unexpected $*" >&2; exit 2 ;;
esac
EOF
chmod +x "$bin/znapzendzetup"

# ── a world: two declared plans on the synthetic pools tank and backup ────────────────────────────────────
STATE=$root/state
rmtree "$STATE"; rmtree "$STATE.log"; rmtree "$STATE.reads"
mkdir -p "$STATE"; : > "$STATE.log"
mkds() { # NAME [PROP=VALUE ...] with full property names such as org.znapzend:enabled=on
  local n=$1; shift
  mkdir -p "$STATE/${n//\//%}/props"
  local kv; for kv in "$@"; do printf '%s' "${kv#*=}" > "$STATE/${n//\//%}/props/${kv%%=*}"; done
}
setprop() { printf '%s' "$2" > "$STATE/${1//\//%}/props/${3:-org.znapzend:recursive}"; }
delprop() { rm -f "$STATE/${1//\//%}/props/${2:-org.znapzend:recursive}"; }
mkds tank/data
mkds backup/data
mkds tank/bad
mkds tank/nosrcplan

printf '%s\n' "enabled=on" "mbuffer=off" "mbuffer_size=1G" "recursive=on" "src=tank/data" \
  "src_plan=1weeks->1day" "tsformat=%Y-%m-%d-%H%M%S" "zend_delay=0" \
  "dst_backup=backup/data" "dst_backup_plan=1weeks->1day" > "$root/zetup-data"
printf '%s\n' "enabled=on" "recursive=off" "src=backup/data" "src_plan=1day" \
  "tsformat=%Y-%m-%d-%H%M%S" "dst_backup=-" > "$root/zetup-backup"
printf '%s\n' "enabled=on" "recursive=on" "src=tank/bad" "src_plan=1day" "bogus_key=1" > "$root/zetup-bad"
printf '%s\n' "enabled=on" "recursive=on" "src=tank/nosrcplan" > "$root/zetup-nosrcplan"
printf 'tank/data\t%s\nbackup/data\t%s\n' "$root/zetup-data" "$root/zetup-backup" > "$root/manifest"
printf 'tank/data\t%s\nbackup/data\t%s\ntank/bad\t%s\ntank/nosrcplan\t%s\n' \
  "$root/zetup-data" "$root/zetup-backup" "$root/zetup-bad" "$root/zetup-nosrcplan" > "$root/manifest-mixed"
: > "$root/manifest-empty"
manifest=$root/manifest

run() { # CASE [VAR=VALUE ...] → output in $root/out-CASE, exit status in $root/rc-CASE
  local c=$1; shift
  env PATH="$bin:$PATH" STATE="$STATE" ZNAPZEND_POOLS="tank backup" "$@" bash "$script" "$manifest" \
      > "$root/out-$c" 2>&1 && echo 0 > "$root/rc-$c" || echo $? > "$root/rc-$c"
}
nowrites() { # CASE: the write log must be empty
  [ ! -s "$STATE.log" ] || { cat "$STATE.log" >&2; fail "case $1: unexpected writes"; }
}

# ── case 1: an empty manifest is refused and writes nothing ───────────────────────────────────────────────
manifest=$root/manifest-empty
run 1
[ "$(cat "$root/rc-1")" = 1 ] || { cat "$root/out-1" >&2; fail "case 1: an empty manifest must exit 1"; }
nowrites 1
has "$root/out-1" "declares no plan; refusing"
echo "ok 1: an empty manifest exits 1 without any zfs set, inherit or delete"

# ── case 2: the initial sync writes each declared plan in one zfs set ─────────────────────────────────────
manifest=$root/manifest
run 2
[ "$(cat "$root/rc-2")" = 0 ] || { cat "$root/out-2" >&2; fail "case 2: exit status"; }
[ "$(count "$STATE.log" "set ")" = 2 ] || { cat "$STATE.log" >&2; fail "case 2: expected exactly one zfs set per dataset"; }
[ "$(grep -cE ' tank/data$' "$STATE.log" || true)" = 1 ] || fail "case 2: tank/data must be set in a single call"
[ "$(grep -cE ' backup/data$' "$STATE.log" || true)" = 1 ] || fail "case 2: backup/data must be set in a single call"
# every declared key plus the derived mbuffer keys; `src` itself is left out (org.znapzend:src= never appears)
for kv in "org.znapzend:enabled=on" "org.znapzend:recursive=on" "org.znapzend:src_plan=1weeks->1day" \
          "org.znapzend:tsformat=%Y-%m-%d-%H%M%S" "org.znapzend:dst_backup=backup/data" \
          "org.znapzend:dst_backup_plan=1weeks->1day" "org.znapzend:src_mbuffer=off" \
          "org.znapzend:src_mbuffer_size=1G" "org.znapzend:dst_backup_mbuffer=off" \
          "org.znapzend:dst_backup_mbuffer_size=1G"; do
  grep -E ' tank/data$' "$STATE.log" | grep -qF -- "$kv" || fail "case 2: tank/data set is missing $kv"
done
hasnt "$STATE.log" "org.znapzend:src="
[ "$(cat "$STATE/tank%data/props/org.znapzend:dst_backup_mbuffer_size")" = 1G ] || fail "case 2: derived dst mbuffer_size not stored"
[ ! -e "$STATE/tank%data/props/org.znapzend:src" ] || fail "case 2: src must not be stored as a property"
bad=$(grep -E -- ' -r( |$)' "$STATE.reads" | grep -vF -- ' -t filesystem,volume ' || true)
[ -z "$bad" ] || fail "case 2: a recursive read without a type walks snapshots: $bad"
[ "$(grep -cE -- ' -r( |$)' "$STATE.reads")" = 1 ] || fail "case 2: one recursive read, the search for stored plans"
echo "ok 2: the initial sync writes all declared and derived keys in one zfs set per dataset, src excluded"

# ── case 3: a re-run over a current declaration writes nothing ────────────────────────────────────────────
: > "$STATE.log"
run 3
[ "$(cat "$root/rc-3")" = 0 ] || { cat "$root/out-3" >&2; fail "case 3: exit status"; }
nowrites 3
has "$root/out-3" "declared plans are current; nothing to write"
echo "ok 3: an idempotent re-run performs zero set, inherit and delete calls"

# ── case 4: drift touches only differing keys; stale keys are inherited after the set ─────────────────────
setprop tank/data off org.znapzend:recursive
setprop tank/data "%Y%m%dT%H%M%S" org.znapzend:tsformat
delprop tank/data org.znapzend:zend_delay
setprop tank/data stale org.znapzend:oldkey
mkds tank/old org.znapzend:src_plan=1day org.znapzend:enabled=on
: > "$STATE.log"
run 4
[ "$(cat "$root/rc-4")" = 0 ] || { cat "$root/out-4" >&2; fail "case 4: exit status"; }
[ "$(count "$STATE.log" "set ")" = 1 ] || { cat "$STATE.log" >&2; fail "case 4: exactly one dataset may be set"; }
setline=$(grep '^set ' "$STATE.log")
case "$setline" in *" tank/data") : ;; *) fail "case 4: the set must target tank/data: $setline" ;; esac
hasnt "$STATE.log" "org.znapzend:enabled="
has "$STATE.log" "org.znapzend:recursive=on"
has "$STATE.log" "org.znapzend:tsformat=%Y-%m-%d-%H%M%S"
has "$STATE.log" "org.znapzend:zend_delay=0"
has "$STATE.log" "inherit org.znapzend:oldkey tank/data"
has "$STATE.log" "delete tank/old"
setnr=$(grep -n '^set ' "$STATE.log" | cut -d: -f1)
innr=$(grep -n '^inherit ' "$STATE.log" | cut -d: -f1)
[ "$setnr" -lt "$innr" ] || fail "case 4: the stale key must be inherited AFTER the zfs set"
[ "$(cat "$STATE/tank%data/props/org.znapzend:recursive")" = on ] || fail "case 4: drifted key not repaired"
[ ! -e "$STATE/tank%data/props/org.znapzend:oldkey" ] || fail "case 4: stale key still stored"
[ ! -e "$STATE/tank%old/props/org.znapzend:src_plan" ] || fail "case 4: the undeclared stored plan was not deleted"
echo "ok 4: drift changes only differing keys in one set, stale keys are inherited after it, undeclared plans deleted"

# ── case 5: a dry run reports the drift and writes nothing ─────────────────────────────────────────────────
setprop tank/data off org.znapzend:recursive
setprop tank/data stale org.znapzend:oldkey
mkds tank/old org.znapzend:src_plan=1day
: > "$STATE.log"
run 5 ZNAPZEND_SYNC_DRYRUN=1
[ "$(cat "$root/rc-5")" = 0 ] || { cat "$root/out-5" >&2; fail "case 5: exit status"; }
nowrites 5
has "$root/out-5" "org.znapzend:recursive is off, declared on"
has "$root/out-5" "org.znapzend:oldkey is stored but not declared"
has "$root/out-5" "a stored plan that is not declared"
has "$root/out-5" "would change (dry run)"
[ "$(cat "$STATE/tank%data/props/org.znapzend:recursive")" = off ] || fail "case 5: a dry run must not repair drift"
echo "ok 5: ZNAPZEND_SYNC_DRYRUN=1 reports drift and undeclared plans with zero writes"

# ── case 6: a bad plan fails alone; the valid plans in the same manifest are still applied ─────────────────
setprop tank/data off org.znapzend:recursive
: > "$STATE.log"
manifest=$root/manifest-mixed
run 6
[ "$(cat "$root/rc-6")" = 1 ] || { cat "$root/out-6" >&2; fail "case 6: a bad plan must make the run exit 1"; }
has "$root/out-6" "a key this script does not know (bogus_key)"
has "$root/out-6" "has no src_plan"
has "$STATE.log" "org.znapzend:recursive=on"
[ "$(grep -cE '^set .* tank/data$' "$STATE.log" || true)" = 1 ] || fail "case 6: the valid drifted plan must still be written"
[ ! -e "$STATE/tank%bad/props/org.znapzend:src_plan" ] || fail "case 6: the unknown-key plan must be left as it is"
[ ! -e "$STATE/tank%nosrcplan/props/org.znapzend:src_plan" ] || fail "case 6: the src_plan-less plan must be left as it is"
echo "ok 6: an unknown key or a missing src_plan fails only its own plan; the others are applied"

echo "znapzend-sync: all cases passed"
