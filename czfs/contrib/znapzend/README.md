# contrib/znapzend

Shell tools around [znapzend](https://www.znapzend.org/) for a host whose backup plans are
declared rather than set by hand. The deployment (units, timers, the plan manifest) lives in the
deployment repository; these scripts are the logic it runs. They are moved here as they are and
are candidates for a rewrite into the `czfs` binary, one script at a time, with the tests below
as the contract.

| File | Use |
|---|---|
| `znapzend-sync.sh MANIFEST` | Brings the `org.znapzend:*` plan properties of the host to their declaration with one atomic `zfs set` per dataset, touching only what differs. `MANIFEST` has one `<dataset><TAB><zetup file>` line per plan; a zetup file is `znapzendzetup export` output. `ZNAPZEND_SYNC_DRYRUN=1` only compares and prints. `ZNAPZEND_POOLS` overrides the pools scanned for stored plans (default `solid blackhole`). Needs `zfs`, `znapzendzetup`. |
| `znapzend-slot.sh check STAMP HH:MM:SS`, `done STAMP`, `ran STAMP` | Runs znapzend once per scheduled slot however often its timer elapses: `check` is the `ExecCondition=` of znapzend (exit 1 = skip); `done` is its `ExecStopPost=` and records a successful run, not one that was stopped, left a plan unfinished or logged an error of a plan (read from the run's own journal lines); `ran` is the `ExecCondition=` of a follower unit and lets it start only after a real, successful round of the slot. |
| `znapzend-proof.sh PLANS START` | The arrival proof of a znapzend round: every dataset of every plan took a snapshot in this round, and every mirror holds that snapshot. |
| `znapzend-bootstrap.sh` | Seeds every destination dataset that does not exist yet (znapzend's own creation does not), then pushes one verdict to a status endpoint. With `ZB_MANIFEST` it asks only the declared plans; without it, it searches the pool for datasets that store one. Environment: `ZB_TOKENFILE`, `ZB_PUSHURL`, `ZB_PUSHSUFFIX`, `ZB_GROUP` (required), `ZB_BUDGET` (seconds, default four hours), `ZB_MANIFEST`, `ZB_EXCLUDES`. |
| `znapzend-bootstrap.test.sh [SCRIPT]` | The behaviour of `znapzend-bootstrap.sh` against a stub `zfs` and a stub `curl`. |
| `znapzend-sync.test.sh [SCRIPT]` | The behaviour of `znapzend-sync.sh` against stub `zfs` and `znapzendzetup`. |
| `znapzend-slot.test.sh [SCRIPT]` | The behaviour of `znapzend-slot.sh` against a stub `systemctl`. |
| `znapzend-proof.test.sh [SCRIPT]` | The behaviour of `znapzend-proof.sh` against a stub `zfs`. |

The scripts name the source pool and the destination key (the property `org.znapzend:dst_<key>`)
as constants in their code; making them arguments is part of the rewrite.

## Check

```sh
bash contrib/znapzend/znapzend-bootstrap.test.sh
bash contrib/znapzend/znapzend-sync.test.sh
bash contrib/znapzend/znapzend-slot.test.sh
bash contrib/znapzend/znapzend-proof.test.sh
```
