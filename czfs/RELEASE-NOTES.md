Changed since 0.1.1, for whoever calls `czfs`:

- Events are written only with `--events-out FILE` (or `CZFS_EVENTS_OUT`): without it there are no event lines on
  standard error. With it each recorded event is printed, as CloudEvents 1.0 by default; `--events-wire legacy` or
  `CZFS_EVENTS_WIRE=legacy` gives the old shape.
- `plan converge`: a directory or entry that cannot be read no longer ends the run with an error. Each one costs a
  `czfs: skipped:` line and the exit status can still be 0; the closing `czfs: skipped N error(s)` line counts them.
- `plan converge --apply`: after a failed `chown` or `chmod` the other actions still run, and the run ends with exit
  status 1. A large tree takes several `chown` calls instead of one too long to start.
- `plan converge`: without `--state` it now reads the live system (before, `--state` was required).
- `plan converge`: a path where the walk skipped entries and found nothing is not told as `dataset.converged`; it is
  a `dataset.drift` with `reason: skipped` and their number.
- `zil-sample collect`: fails with the reason when a program it needs cannot run or fails, instead of printing zeros.
- New: `layout verify`, a read-only check of partition tables.
- New: `hide <TYPES>`, which takes over the job of the `gvfs-hide-mounts` program.
- The release also holds the `nixfs-zfs` binary and the property policy compiled into it
  (`nixfs-zfs-policy-v<version>.json`).
