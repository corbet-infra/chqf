# Changelog

## 0.2.0

- `cdrv` now comes from `corbet-infra/chql` with `cevt` from `corbet-infra/chqe`; CloudEvents 1.0 is the default stderr event wire, with `--events-wire legacy` as an opt-in.
- Live `CommandZfs`/`RealFs` backs `czfs plan converge` (with optional `--state`), and a read-only `czfs layout verify` CLI (via `CommandSfdisk`) checks the partition layout.
- The ownership reconcile goes on after one error, as `reconcile.sh` did: a walk error and a failed `chown` or `chmod` each cost one `czfs: skipped:` line, the pass ends with `czfs: skipped N error(s)` and exits 0. `Fs::mis_owned` returns a `Walk` (paths and skipped errors), `Action` has a `tolerant` flag and `Plan::run` returns the skipped errors.
- The `nixfs-zfs` static binary is bundled beside `czfs` in the release, at the same version.
- `contrib/textfiles/o11y-zpool-textfile.sh`, and offline tests for `znapzend-{sync,slot,proof}.sh`.

## 0.1.1 (first binary release)

- The first release published as files: the static `czfs` binary and the `contrib/` helper scripts as one tarball (the version 0.1.0 tag was a tag of the source only). No change of behaviour.

## 0.1.0 (tag; no binary release yet)

- `czfs plan converge` and `czfs plan reset`: dataset shape and ownership convergence, instance disks, the partition-layout check.
- `czfs zil-sample collect|report|run`: ZIL synchronous-write sampling, the byte-equal report formatter and the binary-over-stdin ssh transport.
- `czfs guard-proof`: the immutable volume-root guard proof behind a testable system trait.
- `contrib/znapzend`, `contrib/scrub`, `contrib/views`: the shell helpers, each with its test.
