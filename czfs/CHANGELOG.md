# Changelog

## Unreleased

- `czfs attach SOURCE PID TARGET` gives a running LXC container the host's current FUSE mount of a volume (the job of `attach.py` of nixs3's rclone-volumes module). Verbs of the old script, its messages and exit statuses are unchanged; a failure it ended with a traceback is now one line, still with status 1.

## 0.2.0

- `znapzend-slot.sh done` no longer records a run that was stopped, left a plan unfinished or logged an error of a plan; the slot stays due and no follower starts.
- `czfs hide <TYPES>` takes over the job of the `gvfs-hide-mounts` program.
- `--events-out FILE` (or `CZFS_EVENTS_OUT`) records the events in a file whose numbers go on across runs, and prints each recorded line on standard error. A lock on the file is waited for at most 5 seconds; an empty `CZFS_EVENTS_OUT` names no file.
- Without an events file no event lines are printed, and a plan without `--apply` has no events. Missing datasets and absent paths are told in the ordinary log.
- `cdrv` now comes from `corbet-infra/chql` with `cevt` from `corbet-infra/chqe`; CloudEvents 1.0 is the default stderr event wire, with `--events-wire legacy` as an opt-in.
- Live `CommandZfs`/`RealFs` backs `czfs plan converge` (with optional `--state`), and a read-only `czfs layout verify` CLI (via `CommandSfdisk`) checks the partition layout.
- The ownership reconcile goes on after one error, as `reconcile.sh` did: a walk error and a failed `chown` or `chmod` each cost one `czfs: skipped:` line and the pass ends with `czfs: skipped N error(s)`; it exits 0 only if no `chown` or `chmod` failed or could not be started, and `applied N` counts only those that succeeded.
- A large tree takes several `chown` calls instead of one too long to start.
- `zil-sample collect` fails with the reason when `zpool`, `curl`, `dd` or `journalctl` cannot be run or fails. `Fs::mis_owned` returns a `Walk` (paths and skipped errors), `Action` has a `tolerant` flag and `Plan::run` returns the skipped errors.
- `CommandZfs::get` passes several properties as one comma-separated list; before, `czfs plan converge` without `--state` failed on a class with more than one property.
- The property and list documents of OpenZFS, where a source is an object (`{"type", "data"}`), are read; before, every live `zfs get -j` and `zfs list -j` answer was refused.
- A declared `quota`, `refquota`, `reservation` or `refreservation` of `none` equals the `0` that `zfs get -p` reports, and a `none` that holds by default is not set; before, it was set again in every run.
- A path whose walk skipped entries and found nothing is no longer told as `dataset.converged`, but as `dataset.drift` with `reason: skipped` and their number.
- The znapzend helpers and the recursive `CommandZfs::get` no longer walk snapshots (`-t filesystem,volume`). With `ZB_MANIFEST`, `znapzend-bootstrap.sh` asks only the declared plans and does not search the pool; a stored plan that is not declared is reported and removed by `znapzend-sync.sh` as before, and no longer named by the bootstrap.
- The `nixfs-zfs` static binary is bundled beside `czfs` in the release, at the same version.
- `contrib/textfiles/o11y-zpool-textfile.sh`, and offline tests for `znapzend-{sync,slot,proof}.sh`.

## 0.1.1 (first binary release)

- The first release published as files: the static `czfs` binary and the `contrib/` helper scripts as one tarball (the version 0.1.0 tag was a tag of the source only). No change of behaviour.

## 0.1.0 (tag; no binary release yet)

- `czfs plan converge` and `czfs plan reset`: dataset shape and ownership convergence, instance disks, the partition-layout check.
- `czfs zil-sample collect|report|run`: ZIL synchronous-write sampling, the byte-equal report formatter and the binary-over-stdin ssh transport.
- `czfs guard-proof`: the immutable volume-root guard proof behind a testable system trait.
- `contrib/znapzend`, `contrib/scrub`, `contrib/views`: the shell helpers, each with its test.
