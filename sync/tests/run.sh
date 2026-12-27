#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Offline fixture tests for sync-preseed and sync-verify. Stub `ip`, `ssh`, `rsync` and
# `curl` on PATH (or via IP_BIN/SSH_BIN/RSYNC_BIN/CURL_BIN); no network, no real ssh,
# no real Syncthing. Fixture API keys are plain synthetic strings.
set -u
d=$(cd "$(dirname "$0")/.." && pwd)
preseed=$d/bin/sync-preseed
verify=$d/bin/sync-verify
t=$(mktemp -d)
stubdir=$t/bin
mkdir -p "$stubdir"
trap 'find "$t" -depth -delete 2>/dev/null || true' EXIT

fails=0
check() { # $1 = description, rest = command; pass when it succeeds
  local desc=$1; shift
  if "$@" >/dev/null 2>&1; then
    printf 'ok   %s\n' "$desc"
  else
    printf 'FAIL %s\n' "$desc"
    fails=$((fails + 1))
  fi
}
rc=0
out=
run() { # run a command, capturing rc and combined output without tripping set -e habits
  out=$("$@" 2>&1) && rc=0 || rc=$?
}
contains() { case $out in *"$1"*) return 0 ;; *) return 1 ;; esac; }

# ---- stubs ------------------------------------------------------------------------------------
cat >"$stubdir/ip" <<'EOF'
#!/usr/bin/env bash
# Prints the route line held in $STUB_ROUTE.
printf '%s\n' "${STUB_ROUTE:-}"
EOF
cat >"$stubdir/ssh" <<'EOF'
#!/usr/bin/env bash
# Skips ssh options and the "user@host" operand, then runs the script handed on stdin
# under bash exactly as sync-verify/sync-preseed intend (assignments line included).
while (( $# )); do
  case $1 in
    bash) shift; break ;;
    *) shift ;;
  esac
done
(( $# )) && case $1 in -s) shift ;; esac
(( $# )) && case $1 in --) shift ;; esac
exec bash -s -- "$@"
EOF
cat >"$stubdir/rsync" <<'EOF'
#!/usr/bin/env bash
# Records its arguments, one per line, to $STUB_RSYNC_LOG and copies nothing.
printf '%s\n' "$@" >"${STUB_RSYNC_LOG:?STUB_RSYNC_LOG unset}"
exit "${STUB_RSYNC_EXIT:-0}"
EOF
cat >"$stubdir/curl" <<'EOF'
#!/usr/bin/env bash
# Serves fixture JSON by socket (remote iff the socket path says so) and URL path.
# Also checks the X-API-Key header carries the fixture key for that end.
sock= key= url=
while (( $# )); do
  case $1 in
    --unix-socket) sock=$2; shift ;;
    -H) key=${2#X-API-Key: }; shift ;;
    http://*) url=$1 ;;
  esac
  shift
done
case $sock in
  *remote.sock*) want=test-key-remote; db=${STUB_REMOTE_DB:?}; conn=${STUB_REMOTE_CONN:?}; id=${STUB_REMOTE_ID:?} ;;
  *) want=test-key-local; db=${STUB_LOCAL_DB:?}; conn=${STUB_LOCAL_CONN:?}; id=${STUB_LOCAL_ID:?} ;;
esac
[ "$key" = "$want" ] || { printf 'curl stub: bad api key\n' >&2; exit 9; }
case $url in
  */rest/db/status*) cat "$db" ;;
  */rest/system/connections*) cat "$conn" ;;
  */rest/system/status*) cat "$id" ;;
  *) printf 'curl stub: unexpected url %s\n' "$url" >&2; exit 9 ;;
esac
EOF
chmod +x "$stubdir/ip" "$stubdir/ssh" "$stubdir/rsync" "$stubdir/curl"

# ---- sync-preseed fixtures ----------------------------------------------------------------------
mkdir -p "$t/src" "$t/dst-empty" "$t/dst-stfolder" "$t/dst-stray"
printf 'alpha\n' >"$t/src/a.txt"
printf 'x\n' >"$t/dst-stfolder/.stfolder"
printf 'stray\n' >"$t/dst-stray/stray.txt"
rsync_log=$t/rsync.log
export IP_BIN=$stubdir/ip SSH_BIN=$stubdir/ssh RSYNC_BIN=$stubdir/rsync STUB_RSYNC_LOG=$rsync_log

preseed_env() { env SYNC_USER=testuser SRV_HOST= IP_BIN=$stubdir/ip SSH_BIN=$stubdir/ssh RSYNC_BIN=$stubdir/rsync STUB_RSYNC_LOG=$rsync_log "$@"; }

# 1. Missing --host fails.
run preseed_env "$preseed" "$t/src" "$t/dst-empty"
check "preseed: missing host is refused" test "$rc" -ne 0
check "preseed: missing host says so" contains "missing --host"

# 2a. Tunnel device is refused and rsync is never invoked.
: >"$rsync_log"
run preseed_env STUB_ROUTE="192.0.2.10 dev ygg0 src 100.64.1.5 uid 1000" \
  "$preseed" --host 192.0.2.10 "$t/src" "$t/dst-empty"
check "preseed: tunnel device refused" test "$rc" -eq 1
check "preseed: tunnel device not copied" test ! -s "$rsync_log"

# 2b. CGNAT source address is refused even on a LAN-looking device.
: >"$rsync_log"
run preseed_env STUB_ROUTE="100.64.1.9 dev eth0 src 100.64.1.5 uid 1000" \
  "$preseed" --host 100.64.1.9 "$t/src" "$t/dst-empty"
check "preseed: CGNAT source refused" test "$rc" -eq 1
check "preseed: CGNAT not copied" test ! -s "$rsync_log"

# 2c. Cross-subnet source IP is refused.
: >"$rsync_log"
run preseed_env STUB_ROUTE="192.0.2.10 dev eth0 src 10.20.30.5 uid 1000" \
  "$preseed" --host 192.0.2.10 "$t/src" "$t/dst-empty"
check "preseed: cross-subnet source refused" test "$rc" -eq 1
check "preseed: cross-subnet not copied" test ! -s "$rsync_log"

lan_route="192.0.2.10 dev eth0 src 192.0.2.5 uid 1000"

# 3. Non-empty destination refused without --resume; allowed with it.
: >"$rsync_log"
run preseed_env STUB_ROUTE="$lan_route" "$preseed" --host 192.0.2.10 "$t/src" "$t/dst-stray"
check "preseed: non-empty destination refused" test "$rc" -eq 1
check "preseed: non-empty not copied" test ! -s "$rsync_log"
run preseed_env STUB_ROUTE="$lan_route" "$preseed" --host 192.0.2.10 --resume "$t/src" "$t/dst-stray"
check "preseed: --resume allows partial destination" test "$rc" -eq 0

# 4. Valid LAN route + empty destination (Syncthing metadata ignored) runs rsync -a.
: >"$rsync_log"
run preseed_env STUB_ROUTE="$lan_route" \
  "$preseed" --host 192.0.2.10 --user testuser --dry-run --exclude archive "$t/src" "$t/dst-stfolder"
check "preseed: valid LAN pre-seed exits 0" test "$rc" -eq 0
check "preseed: rsync got -a" grep -Fxq -- "-a" "$rsync_log"
check "preseed: rsync got --exclude" grep -Fxq -- "--exclude" "$rsync_log"
check "preseed: rsync got the excluded path" grep -Fxq -- "/archive" "$rsync_log"
check "preseed: rsync got --dry-run" grep -Fxq -- "--dry-run" "$rsync_log"
check "preseed: rsync source is testuser@192.0.2.10" grep -Fxq -- "testuser@192.0.2.10:$t/src/" "$rsync_log"

# ---- sync-verify fixtures -----------------------------------------------------------------------
mkdir -p "$t/vlocal/sub" "$t/vremote" "$t/localcfg" "$t/remotecfg"
printf 'alpha\n' >"$t/vlocal/a.txt"
printf 'beta\n' >"$t/vlocal/sub/b.txt"
printf 'meta\n' >"$t/vlocal/.stfolder"
cp -a "$t/vlocal/." "$t/vremote/"
printf '<configuration><gui><apikey>test-key-local</apikey></gui></configuration>\n' >"$t/localcfg/config.xml"
printf '<configuration><gui><apikey>test-key-remote</apikey></gui></configuration>\n' >"$t/remotecfg/config.xml"

mkjson() { printf '%s\n' "$2" >"$1"; }
db_json='{"state":"idle","needFiles":0,"needBytes":0,"errors":0,"localFiles":3,"globalFiles":3}'
remote_id_json='{"myID":"DEVICE-REMOTE-1"}'
local_id_json='{"myID":"DEVICE-LOCAL-1"}'
remote_conn_json='{"connections":{"DEVICE-LOCAL-1":{"connected":true,"address":"192.0.2.10:8384","isLocal":true,"primary":{"address":"192.0.2.10:8384","type":"tcp-client"}}}}'
local_conn_json='{"connections":{"DEVICE-REMOTE-1":{"connected":true,"address":"192.0.2.10:8384","isLocal":true,"primary":{"address":"192.0.2.10:8384","type":"tcp-client"}}}}'
mkjson "$t/remote.db.json" "$db_json"
mkjson "$t/local.db.json" "$db_json"
mkjson "$t/remote.id.json" "$remote_id_json"
mkjson "$t/local.id.json" "$local_id_json"
mkjson "$t/remote.conn.json" "$remote_conn_json"
mkjson "$t/local.conn.json" "$local_conn_json"

verify_run() {
  env PATH="$stubdir:$PATH" SSH_BIN="$stubdir/ssh" CURL_BIN="$stubdir/curl" \
    STUB_LOCAL_DB=$t/local.db.json STUB_REMOTE_DB=$t/remote.db.json \
    STUB_LOCAL_ID=$t/local.id.json STUB_REMOTE_ID=$t/remote.id.json \
    STUB_LOCAL_CONN=${STUB_LOCAL_CONN:-$t/local.conn.json} \
    STUB_REMOTE_CONN=${STUB_REMOTE_CONN:-$t/remote.conn.json} \
    "$verify" --host 192.0.2.10 --user testuser --folder photos \
      --remote-config "$t/remotecfg" --remote-socket "$t/remote.sock" --srv-socket "$t/remote.sock" \
      --local-config "$t/localcfg" --local-socket "$t/local.sock" \
      "$@" "$t/vremote" "$t/vlocal"
}

# 1. Equal trees, matching sample and mutual peer IDs pass.
STUB_LOCAL_CONN= STUB_REMOTE_CONN=
run verify_run
check "verify: equal ends pass (rc 0)" test "$rc" -eq 0
check "verify: equal ends print PASS" contains "PASS:"

# Missing --host is a usage refusal (exit 2).
run env PATH="$stubdir:$PATH" "$verify" --folder photos --remote-config "$t/remotecfg" "$t/vremote" "$t/vlocal"
check "verify: missing host exits 2" test "$rc" -eq 2

# 2. Tree mismatch (extra file on the local end) fails.
printf 'extra\n' >"$t/vlocal/extra.txt"
run verify_run
check "verify: tree mismatch exits 1" test "$rc" -eq 1
check "verify: tree mismatch prints FAIL" contains "FAIL"
find "$t/vlocal/extra.txt" -delete

# 3. Mismatched Syncthing peer ID fails.
printf '%s\n' '{"connections":{"DEVICE-OTHER-9":{"connected":true,"address":"192.0.2.99:8384","isLocal":false,"primary":{"address":"192.0.2.99:8384","type":"tcp-client"}}}}' >"$t/remote.badconn.json"
STUB_REMOTE_CONN=$t/remote.badconn.json
run verify_run
check "verify: wrong peer ID exits 1" test "$rc" -eq 1
check "verify: wrong peer ID prints FAIL" contains "FAIL"
STUB_REMOTE_CONN=

# 4. --exclude prunes the excluded subtree on both ends.
mkdir -p "$t/vlocal/archive" "$t/vremote/archive"
printf 'only local\n' >"$t/vlocal/archive/local-only.txt"
printf 'only remote\n' >"$t/vremote/archive/remote-only.txt"
run verify_run --exclude archive
check "verify: --exclude prunes both ends (rc 0)" test "$rc" -eq 0
check "verify: --exclude prints PASS" contains "PASS:"

if (( fails > 0 )); then
  printf 'sync tests: %d check(s) failed\n' "$fails" >&2
  exit 1
fi
printf 'sync tests: ok\n'
