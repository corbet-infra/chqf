# swfs-tool

> The `verify-s3` subcommand is generic (it judges any S3 gateway by outcome); the `roll` part drives the SeaweedFS volume playbook of this collection.

Rust replacement for `tools/swfs-roll.sh` (rolling apply) for a SeaweedFS cluster described by `catalog/cld.toml`.
Same flow, same messages, same exit codes; safe Rust only
(`#![forbid(unsafe_code)]`), no new Python or shell logic.

## Usage

Root defaults to the nearest parent of the cwd holding `catalog/cld.toml`:

```
swfs-tool [--root <dir>] roll [--check] box-N [box-M ...]
swfs-tool roll-run [--fetch-guard] <COMMIT>
swfs-tool verify-identities
swfs-tool verify-s3 --config <FILE>
swfs-tool reconcile-s3 [--versitygw <BIN>] <BUCKETS_JSON>
```

### roll

Rolling apply of the volume playbook, one box at a time, checked exactly like
swfs-roll.sh: derive `MASTERS` from `ansible/inventory/group_vars/swfs.yml`
(flow list `seaweed_master_boxes`), the per-box ports from
`ansible/inventory/host_vars/<box>.yml` and the eth0 address from
`ansible/facts/<box>.json`; `cluster_ok` needs as many filers, volume servers
and raft voters as the fleet declares in `seaweed_master_boxes` (`Masters`);
the printed `(want F/V/N)` line records the retired seven-box `cld` fleet as
the historical example (`7/7/7` for that fleet); `wait_healthy` tries 20
times, 15 s apart,
`cluster_ok` (no S3 write: the replication gate and its `health` bucket were dropped 2026-11-25). Prints only `ok=`/`FAILED`/`fatal` playbook
lines; `== <box> <time>` per box; `roll done` at the end.

`--check` (or `SWFS_ROLL_CHECK=1`) adds `--check` to ansible-playbook and
prints `changed=N` per box from the recap line; exit 0 only if every recap
shows `failed=0` and `unreachable=0`. Exit 2 on missing box list, 1 on
`not healthy before the roll; nothing changed` or
`STOP: cluster not healthy after <box>`.

Playbook: `$SWFS_PLAYBOOK` or corbet.cswd.seaweedfs_volume, the playbook the pinned collection ships (installed
at the commits of `ansible/requirements.yml` into `<root>/ansible/collections` at the start of every roll; it was a path in a cswd
working copy under `$HOME` until 2026-11-04, which does not exist on the deploy host).
All ansible runs use `./run` with argv vectors (no shell) in `<root>/ansible`
with `CPMD_AUTH=key`/`CRFS_AUTH=key`; the `$(id -u)` in the wrapper arg
expands on the box, not locally. Sleeps and retry intervals live in
`RollConfig` so tests run them at zero.

## Layout

- `main.rs` — clap CLI, root wiring, exit codes.
- `roll.rs` — the roll state machine behind the `Runner` trait, with fake-driven tests (healthy two-box roll, unhealthy start,
  unhealthy after box 1, `--check` output and exit codes).
- `runner.rs` — `./run` argv runner, root finder, fakes.
- `parse.rs` — pure parsers (catalog TOML, the three hand-read YAML/JSON
  shapes, weed-shell output, recap lines) plus a real-repo regression test.
- `sig.rs` — SigV4, tested against a vector from the old Python signer.
- `secret.rs` / `time_util.rs` — redacted secrets, UTC stamps.
- `identities.rs` — declared S3 identities from `swfs.yml` checked against each box's `s3.json` (the `verify-identities` check).
- `verify_s3.rs` — `verify-s3`: judge a VersityGW gateway by outcome from a TOML config.
- `reconcile_s3.rs` — `reconcile-s3`: make VersityGW users and bucket owners match a JSON list.
- `roll_run.rs` — `roll-run`: the systemd wrapper around `roll` (superseding, markers, chaining).

### roll-run

`swfs-tool roll-run [--fetch-guard] <COMMIT>` is the systemd wrapper around
`roll` (the Rust port of `swfs-roll-run`). A start that finds the cluster lock
held by a live roll exits 0 "superseded" and the running roll re-checks `main`
at its end; a clean roll writes a `<commit>.rolled` marker and starts the fetch
and roll of a newer `main` commit that touches the roll's inputs, while a roll
that did not end clean writes `<commit>.stopped` and starts nothing.
`--fetch-guard` is the `ExecCondition` of the fetch unit: exit 0 free, 1
superseded by a live roll, 255 a lock held by a dead pid. Environment:
`SWFS_ROOT` (checkout, default `/var/lib/swfs-roll/infra`), `SWFS_LOCK` (lock
directory), `SWFS_LOGS` (marker directory, default `/var/lib/swfs-roll/logs`),
`SWFS_TOOL` (this binary), `SYSTEMCTL` (`systemctl` command), `SWFS_BOXES`
(space-separated boxes, required), `SWFS_RETRY_SLEEP` (seconds between fetch
retries, default 20) and `SWFS_WORKFLOW_PATH` (path-filter workflow read on
`main`, default `.forgejo/workflows/cld-roll.yml`).

### reconcile-s3

`swfs-tool reconcile-s3 [--versitygw <BIN>] <BUCKETS_JSON>` is the Rust
replacement of `cvgw-reconcile`, meant as a container postStart hook. It reads a
JSON list of `{bucket, access_env, secret_env}` entries and makes the VersityGW
users and bucket owners match it: each entry's user is created or updated from
the environment variables named in the list, then its bucket is created or taken
over. Entries are independent: a failure is logged and the others are still
tried. The run ends 1 if an entry failed or the admin endpoint never answered
(also when `versitygw` cannot be started), 2 before any reconciliation if the
invocation is broken (bad JSON, missing root credential, bad `CVGW_WAIT`), else
0. A Kubernetes postStart hook must call it with `|| true`, since a failing
hook kills the pod. The root credential
comes from `ROOT_ACCESS_KEY`/`ROOT_SECRET_KEY`, the endpoint from
`ADMIN_ENDPOINT_URL` (default `http://127.0.0.1:7071`), and `CVGW_WAIT` bounds
the readiness poll (default 30 seconds); credentials are passed to the child
`versitygw admin` only through its environment, never logged.

### verify-identities

`swfs-tool verify-identities` (read-only, no lock) reads the identity names of `~/.seaweedfs/s3.json` on every box of `catalog/cld.toml`
and compares them with `seaweed_s3_app_identities` in `ansible/inventory/group_vars/swfs.yml`. Exit 1 prints `INCOMPLETE: <identity> missing on
<boxes>`. A real `roll` (not `--check`) runs the same check on ALL boxes at its end and exits 1 with `STOP: a declared S3 identity is
missing ...` instead of `roll done`'s silence, so a roll of a subset of the boxes can no longer pass for a complete rollout (2026-10-29:
`jfs-app` was rolled to box-0/2/4 only; the volume failed on the filers of the other nodes). A new jfs volume is complete when
`swfs-tool roll box-0 ... box-N` ends with `identities: N declared, present on all N boxes` (the
box list and count are the new fleet's; `box-6`/7 was the retired `cld` fleet).

