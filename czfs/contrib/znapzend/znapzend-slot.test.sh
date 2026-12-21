#!/usr/bin/env bash
# The behaviour of znapzend-slot.sh (no stubs needed for check/done; a stub `systemctl` serves `ran`).
# Cases: a manual start always runs and records nothing; a timer start writes its invocation into slot-run;
# `done` records only a successful end; a completed run inside the current slot skips, an older stamp runs;
# `ran` accepts only the slot round's own successful activation; an unknown subcommand exits 255.
#   usage: znapzend-slot.test.sh [SCRIPT]       (default: the script next to this file)
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script=${1:-$here/znapzend-slot.sh}
root=$(mktemp -d)
rmtree() { [ ! -e "$1" ] || find "$1" -delete; }
trap 'rmtree "$root"' EXIT
bin=$root/bin
mkdir -p "$bin"

fail() { echo "FAIL: $*" >&2; exit 1; }

# ── stub systemctl: serves `show -P PROP UNIT` from $STATE/props/<PROP>; every other form is an error ──────
printf '#!%s\n' "$BASH" > "$bin/systemctl"
cat >> "$bin/systemctl" <<'EOF'
set -u
[ "${1:-}" = show ] && [ "${2:-}" = -P ] || { echo "stub systemctl: unexpected $*" >&2; exit 2; }
prop=$3
[ -e "$STATE/props/$prop" ] && cat "$STATE/props/$prop" || { echo "no such property" >&2; exit 1; }
EOF
chmod +x "$bin/systemctl"

STATE=$root/state
mkdir -p "$STATE/props"
setprop() { printf '%s\n' "$2" > "$STATE/props/$1"; }
stamp=$root/stamp
slotrun=$root/slot-run
ok() { echo "ok $1: $2"; }

# A slot time safely in the past today, so the current slot has begun whatever the clock says.
past=$(date -d '2 hours ago' '+%H:%M:%S')

# ── case 1: a manual start (no TRIGGER_UNIT) always runs and records nothing ──────────────────────────────
rmtree "$stamp"; rmtree "$slotrun"
env -u TRIGGER_UNIT -u INVOCATION_ID bash "$script" check "$stamp" "$past" > "$root/out-1" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] || { cat "$root/out-1" >&2; fail "case 1: a manual start must exit 0"; }
[ ! -e "$slotrun" ] || fail "case 1: a manual start must not write slot-run"
ok 1 "manual check exits 0 and does not write slot-run"

# ── case 2: a timer start with no stamp yet runs and writes its invocation ────────────────────────────────
env TRIGGER_UNIT=znapzend.timer INVOCATION_ID=inv-1 bash "$script" check "$stamp" "$past" > "$root/out-2" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] || { cat "$root/out-2" >&2; fail "case 2: a due timer start must exit 0"; }
[ "$(cat "$slotrun")" = inv-1 ] || fail "case 2: slot-run must hold the invocation id"
ok 2 "timer-started check exits 0 and writes inv-1 into slot-run"

# ── case 3: done records only a successful end ────────────────────────────────────────────────────────────
rmtree "$stamp"
env SERVICE_RESULT=success EXIT_STATUS=0 bash "$script" done "$stamp" > "$root/out-3a" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] && [ -e "$stamp" ] || { cat "$root/out-3a" >&2; fail "case 3: a successful done must create the stamp"; }
before=$(stat -c %Y "$stamp")
sleep 1
env SERVICE_RESULT=exit-code EXIT_STATUS=1 bash "$script" done "$stamp" > "$root/out-3b" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] || fail "case 3: done must never fail"
[ "$(stat -c %Y "$stamp")" = "$before" ] || fail "case 3: a failed run must not update the stamp"
rmtree "$stamp"
env SERVICE_RESULT=exit-code EXIT_STATUS=1 bash "$script" done "$stamp" >/dev/null 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] && [ ! -e "$stamp" ] || fail "case 3: a failed run must not create the stamp"
ok 3 "done with success creates/updates the stamp; done with a failure does not"

# ── case 4: inside the current slot a completed run skips; an older stamp runs ────────────────────────────
env SERVICE_RESULT=success EXIT_STATUS=0 bash "$script" done "$stamp" >/dev/null 2>&1
env TRIGGER_UNIT=znapzend.timer INVOCATION_ID=inv-2 bash "$script" check "$stamp" "$past" > "$root/out-4a" 2>&1 && rc=0 || rc=$?
[ "$rc" = 1 ] || { cat "$root/out-4a" >&2; fail "case 4: a completed run inside the slot must skip with exit 1"; }
[ "$(cat "$slotrun")" = inv-1 ] || fail "case 4: a skipped round must not overwrite slot-run"
touch -d "@$(( $(date +%s) - 2 * 86400 ))" "$stamp"
env TRIGGER_UNIT=znapzend.timer INVOCATION_ID=inv-3 bash "$script" check "$stamp" "$past" > "$root/out-4b" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] || { cat "$root/out-4b" >&2; fail "case 4: a stamp predating the slot must run with exit 0"; }
[ "$(cat "$slotrun")" = inv-3 ] || fail "case 4: the due round must record its invocation"
ok 4 "after a completed stamp inside the slot check skips (1); with an older stamp it runs (0)"

# ── case 5: ran accepts only the slot round's own successful activation ───────────────────────────────────
printf '%s\n' inv-3 > "$slotrun"
setprop InvocationID inv-3
setprop Result success
setprop ExecMainStatus 0
setprop InactiveExitTimestampMonotonic 1000
setprop ExecMainExitTimestampMonotonic 2000
env PATH="$bin:$PATH" STATE="$STATE" bash "$script" ran "$stamp" > "$root/out-5a" 2>&1 && rc=0 || rc=$?
[ "$rc" = 0 ] || { cat "$root/out-5a" >&2; fail "case 5: the slot round's successful activation must exit 0"; }
setprop InvocationID inv-other
env PATH="$bin:$PATH" STATE="$STATE" bash "$script" ran "$stamp" > "$root/out-5b" 2>&1 && rc=0 || rc=$?
[ "$rc" = 1 ] || fail "case 5: a mismatched InvocationID must exit 1"
setprop InvocationID inv-3
setprop ExecMainStatus 1
env PATH="$bin:$PATH" STATE="$STATE" bash "$script" ran "$stamp" > "$root/out-5c" 2>&1 && rc=0 || rc=$?
[ "$rc" = 1 ] || fail "case 5: a non-zero ExecMainStatus must exit 1"
setprop ExecMainStatus 0
setprop Result failed
env PATH="$bin:$PATH" STATE="$STATE" bash "$script" ran "$stamp" > "$root/out-5d" 2>&1 && rc=0 || rc=$?
[ "$rc" = 1 ] || fail "case 5: a failed Result must exit 1"
ok 5 "ran exits 0 only for the matching successful activation; mismatch, bad status or result exit 1"

# ── case 6: an unknown subcommand exits 255 ───────────────────────────────────────────────────────────────
bash "$script" bogus "$stamp" > "$root/out-6" 2>&1 && rc=0 || rc=$?
[ "$rc" = 255 ] || { cat "$root/out-6" >&2; fail "case 6: an unknown subcommand must exit 255"; }
ok 6 "an unknown subcommand exits 255"

echo "znapzend-slot: all cases passed"
