#!/usr/bin/env bash
# The behaviour of znapzend-proof.sh against a stub `zfs` (synthetic datasets tank/data and backup/data; the
# stub keeps each dataset's type, enabled flag and snapshots as files). Cases: a round where every dataset
# (recursive and not) snapped in time and the mirror holds the snapshot exits 0 with counts; an
# org.znapzend:enabled=off child is excluded; a stale or missing snapshot, a mirror missing the newest
# snapshot, and a planned source that does not exist each exit 1 naming the culprit.
#   usage: znapzend-proof.test.sh [SCRIPT]       (default: the script next to this file)
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script=${1:-$here/znapzend-proof.sh}
root=$(mktemp -d)
rmtree() { [ ! -e "$1" ] || find "$1" -delete; }
trap 'rmtree "$root"' EXIT
bin=$root/bin
mkdir -p "$bin"

fail() { echo "FAIL: $*" >&2; exit 1; }
has() { grep -qF -- "$2" "$1" || { echo "--- $1:" >&2; cat "$1" >&2; fail "expected in $1: $2"; }; }
hasnt() { if grep -qF -- "$2" "$1"; then echo "--- $1:" >&2; cat "$1" >&2; fail "unexpected in $1: $2"; fi; }

# ── stub zfs: state = $STATE/<dataset with / as %>/{snaps,props/org.znapzend:enabled}; reads only ──────────
printf '#!%s\n' "$BASH" > "$bin/zfs" # the build sandbox has no /usr/bin/env
cat >> "$bin/zfs" <<'EOF'
set -u
d() { echo "$STATE/${1//\//%}"; }
exists() { [ -d "$(d "$1")" ]; }
cmd=$1; shift
case $cmd in
  list)
    out=; type=; rec=; depth1=; ds=
    while [ $# -gt 0 ]; do
      case $1 in
        -H) shift ;;
        -o) out=$2; shift 2 ;;
        -t) type=$2; shift 2 ;;
        -r) rec=1; shift ;;
        -d) depth1=1; shift 2 ;;
        -s) shift 2 ;;
        *) ds=$1; shift ;;
      esac
    done
    if [ "$type" = snapshot ]; then
      exists "$ds" || exit 1
      while IFS=$'\t' read -r s t; do printf '%s@%s\n' "$ds" "$s"; done < "$(d "$ds")/snaps"
    elif [ "$out" = name ]; then
      case $ds in *@*) # a snapshot existence check (the mirror): the dataset and that snapshot must exist
        snapds=${ds%@*}; snapname=${ds#*@}
        if exists "$snapds" && [ -e "$(d "$snapds")/snaps" ]; then
          while IFS=$'\t' read -r s t; do [ "$s" = "$snapname" ] && { echo "$ds"; exit 0; }; done < "$(d "$snapds")/snaps"
        fi
        exit 1 ;;
      esac
      exists "$ds" || { echo "cannot open '$ds': dataset does not exist" >&2; exit 1; }
      echo "$ds"
    else
      echo "stub zfs: unexpected list $*" >&2; exit 2
    fi ;;
  get)
    out=; prop=; ds=
    while [ $# -gt 0 ]; do
      case $1 in
        -H|-p|-Hp|-pH) shift ;;
        -o) out=$2; shift 2 ;;
        -r) rec=1; shift ;;
        -d) shift 2 ;;
        -t) shift 2 ;;
        *) if [ -z "$prop" ]; then prop=$1; else ds=$1; fi; shift ;;
      esac
    done
    if [ "$prop" = creation ]; then
      snapds=${ds%@*}; snapname=${ds#*@}
      exists "$snapds" || exit 1
      [ -e "$(d "$snapds")/snaps" ] || exit 1
      found=
      while IFS=$'\t' read -r s t; do if [ "$s" = "$snapname" ]; then found=$t; break; fi; done < "$(d "$snapds")/snaps"
      [ -n "$found" ] || exit 1
      echo "$found"
      exit 0
    fi
    # org.znapzend:enabled enumeration: the dataset, and with -r its children too (sorted)
    exists "$ds" || exit 1
    for dir in "$STATE"/*/; do
      n=$(basename "$dir"); n=${n//%//}
      if [ -n "${rec:-}" ]; then case "$n" in "$ds"|"$ds"/*) : ;; *) continue ;; esac
      else [ "$n" = "$ds" ] || continue; fi
      v=on; [ -e "${dir}props/org.znapzend:enabled" ] && v=$(cat "${dir}props/org.znapzend:enabled")
      printf '%s\t%s\n' "$n" "$v"
    done | sort ;;
  *) echo "stub zfs: unexpected $cmd $*" >&2; exit 2 ;;
esac
EOF
chmod +x "$bin/zfs"

# ── a world: tank/data (recursive, with a child) replicated to backup/data; backup/data on its own ────────
now=$(date +%s)
start=$((now - 3600))
STATE=$root/state
mkdir -p "$STATE"
mkds() { # NAME [enabled VALUE]
  local n=$1
  mkdir -p "$STATE/${n//\//%}/props"
  if [ $# -ge 2 ]; then printf '%s' "$2" > "$STATE/${n//\//%}/props/org.znapzend:enabled"; fi
}
snaps() { # DATASET SNAP=CREATION ...
  local n=$1; shift; : > "$STATE/${n//\//%}/snaps"
  local s; for s in "$@"; do printf '%s\t%s\n' "${s%=*}" "${s#*=}" >> "$STATE/${n//\//%}/snaps"; done
}
good() { # every dataset has an in-round snapshot and the mirror holds it (reset enabled=off left by case 2)
  local n
  for n in tank/data tank/data/child backup/data backup/data/child; do
    mkds "$n"
    find "$STATE/${n//\//%}/props" -name 'org.znapzend:enabled' -delete
  done
  snaps tank/data "2026-01-01-030000=1000" "2026-01-02-030000=$((start + 100))"
  snaps tank/data/child "2026-01-02-030000=$((start + 100))"
  snaps backup/data "2026-01-02-030000=$((start + 100))"
  snaps backup/data/child "2026-01-02-030000=$((start + 100))"
}
plans=$root/plans
run() { # CASE
  env PATH="$bin:$PATH" STATE="$STATE" bash "$script" "$plans" "$start" > "$root/out-$1" 2>&1 && echo 0 > "$root/rc-$1" || echo $? > "$root/rc-$1"
}
ok() { echo "ok $1: $2"; }

# ── case 1: a full round, recursive and non-recursive, exits 0 and reports counts ──────────────────────────
good
printf 'tank/data backup/data on\nbackup/data - off\n' > "$plans"
run 1
[ "$(cat "$root/rc-1")" = 0 ] || { cat "$root/out-1" >&2; fail "case 1: exit status"; }
has "$root/out-1" "3 datasets snapshotted in this round, 2 of them present in their mirrors"
ok 1 "all datasets (recursive and not) snapshotted in the round with matching mirrors exits 0 and reports counts"

# ── case 2: a child with org.znapzend:enabled=off is excluded and needs no snapshot ────────────────────────
good
rmtree "$STATE/backup%data%child"
mkds tank/data/child off
snaps tank/data/child
snaps backup/data "2026-01-02-030000=$((start + 100))"
printf 'tank/data backup/data on\n' > "$plans"
run 2
[ "$(cat "$root/rc-2")" = 0 ] || { cat "$root/out-2" >&2; fail "case 2: the excluded child must not fail the proof"; }
has "$root/out-2" "1 datasets snapshotted in this round, 1 of them present in their mirrors"
ok 2 "an org.znapzend:enabled=off child is excluded and does not fail without a snapshot"

# ── case 3: a newest snapshot predating the round fails with an error on stderr ───────────────────────────
good
snaps tank/data "2026-01-01-030000=$((start - 100))"
run 3
[ "$(cat "$root/rc-3")" = 1 ] || { cat "$root/out-3" >&2; fail "case 3: a stale newest snapshot must exit 1"; }
has "$root/out-3" "tank/data took no snapshot in this round"
ok 3 "a dataset whose newest snapshot predates the start exits 1 naming it"

# ── case 4: no znapzend-formatted snapshot at all fails the same way ───────────────────────────────────────
good
snaps tank/data "golden-marker=$((start + 100))"
printf 'tank/data backup/data on\n' > "$plans"
run 4
[ "$(cat "$root/rc-4")" = 1 ] || { cat "$root/out-4" >&2; fail "case 4: a missing znapzend snapshot must exit 1"; }
has "$root/out-4" "tank/data took no snapshot in this round (newest: none)"
ok 4 "a dataset with no znapzend-formatted snapshot exits 1"

# ── case 5: a mirror lacking the source's newest snapshot fails, naming the mirror ────────────────────────
good
snaps backup/data "2026-01-01-030000=$((start + 50))"
printf 'tank/data backup/data on\n' > "$plans"
run 5
[ "$(cat "$root/rc-5")" = 1 ] || { cat "$root/out-5" >&2; fail "case 5: a mirror missing the newest snapshot must exit 1"; }
has "$root/out-5" "the mirror backup/data lacks 2026-01-02-030000"
ok 5 "a replicated plan whose mirror lacks the newest snapshot exits 1 naming the mirror"

# ── case 6: a planned source that does not exist fails, naming the source ─────────────────────────────────
good
printf 'tank/ghost backup/data off\n' > "$plans"
run 6
[ "$(cat "$root/rc-6")" = 1 ] || { cat "$root/out-6" >&2; fail "case 6: a missing source must exit 1"; }
has "$root/out-6" "the planned source tank/ghost does not exist"
ok 6 "a planned source dataset that does not exist exits 1 naming the missing source"

echo "znapzend-proof: all cases passed"
