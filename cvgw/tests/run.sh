#!/bin/sh
# SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
# Runs cvgw-reconcile against a fake `versitygw` that logs its calls.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/versitygw" <<'F'
#!/bin/sh
echo "$*" >> "$CALLS"
case "$*" in *"create-user --access bad"*) exit 1;; *"update-user --access bad"*) exit 1;; esac
case "$*" in *create-bucket*) exit 1;; esac
exit 0
F
chmod +x "$tmp/versitygw"
cat > "$tmp/b.json" <<'F'
[{"bucket":"b1","access_env":"A1","secret_env":"S1"},{"bucket":"b2","access_env":"A2","secret_env":"S2"},{"bucket":"b3","access_env":"A3","secret_env":"S3"}]
F
CALLS="$tmp/calls" PATH="$tmp:$PATH" ROOT_ACCESS_KEY=r ROOT_SECRET_KEY=r CVGW_WAIT=1 A1=bad S1=x A2=ok2 S2=y A3= S3= \
  "$here/../bin/cvgw-reconcile" "$tmp/b.json" 2>"$tmp/err" || { echo "must end 0"; exit 1; }
grep -q 'change-bucket-owner --bucket b2 --owner ok2' "$tmp/calls" || { echo "b2 not taken over"; exit 1; }
! grep -q 'bucket b1' "$tmp/calls" || { echo "b1 should stop at the user"; exit 1; }
# a list that cannot be read is said to be that, not "done"
echo '[{"bucket":' > "$tmp/broken.json"
PATH="$tmp:$PATH" CALLS="$tmp/calls" ROOT_ACCESS_KEY=r ROOT_SECRET_KEY=r CVGW_WAIT=1 \
  "$here/../bin/cvgw-reconcile" "$tmp/broken.json" 2>"$tmp/err2" || { echo "must end 0"; exit 1; }
grep -q 'FAILED .*broken.json' "$tmp/err2" || grep -q 'no identity reconciled' "$tmp/err2" || { echo "a broken list was not reported"; exit 1; }
# an entry that names nothing is a FAILED line, an empty list is none
for case in 'misspelt:[{"bukket":"b1"}]:1' 'empty:[]:0'; do
  name=${case%%:*}; rest=${case#*:}; want=${rest##*:}
  printf '%s\n' "${rest%:*}" > "$tmp/$name.json"
  PATH="$tmp:$PATH" CALLS="$tmp/calls" ROOT_ACCESS_KEY=r ROOT_SECRET_KEY=r CVGW_WAIT=1 \
    "$here/../bin/cvgw-reconcile" "$tmp/$name.json" 2>"$tmp/err3" || { echo "must end 0"; exit 1; }
  got=$(grep -c 'FAILED' "$tmp/err3" || true)
  [ "$got" = "$want" ] || { echo "$name list: $got FAILED lines, want $want"; exit 1; }
done
echo "cvgw tests: ok"
