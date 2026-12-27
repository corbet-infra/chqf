# czfs — storage for the VM/GPU system

`czfs` is the storage software behind `nixstorage`'s declarations: dataset
shape convergence, ownership convergence, instance disks and a read-only
partition-layout check. It also carries two storage diagnostics: `zil-sample`
(collect and report ZFS ZIL synchronous-write load) and `guard-proof` (prove
the immutable volume-root guard on a throwaway directory). The crate is both a
library (`czfs`) and a binary (`czfs`). A pass only computes a plan; every
action runs only when `--apply` is given (`hide`, below, is a service and acts
at once; `attach`, one call for one container, too).

In the family, `czfs` depends on the `cdrv` crate for the shared event and
disk types, implements the `cdrv::DiskReset` trait, consumes declarations
rendered by `nixstorage`, and leaves identity resolution (a `nixiam` name to a
uid/gid) in the Nix declaration. The ownership reconciler is a port of
`nixstorage`'s `reconcile.sh`; the layout check is a port of
`layout-verify.sh`.

## The `czfs` command

```text
czfs plan converge --decl <PATH> [--state <PATH>] [--zfs <PATH>] [--apply]
czfs plan reset <INSTANCE> --state <PATH> [--apply]
czfs layout verify --decl <PATH> [--sfdisk <PATH>]
czfs zil-sample collect --pool <POOL> --probe-dir <DIR> --metrics-url <URL> --metrics-service <NAME> --journal-unit <UNIT> --journal-match <TEXT> [--group <LABEL=PREFIX>]... [--seconds <N>] [--kstat-root <PATH>]
czfs zil-sample report [--input <PATH>]
czfs zil-sample run <MACHINE> [SECONDS] --ssh <COMMAND> --pool <POOL> --probe-dir <DIR> --metrics-url <URL> --metrics-service <NAME> --journal-unit <UNIT> --journal-match <TEXT> [--group <LABEL=PREFIX>]... [--kstat-root <PATH>]
czfs guard-proof
czfs hide <TYPES>
czfs attach SOURCE PID TARGET
```

Every command takes `--events-wire` and `--events-out <FILE>` (see "Behaviour").

| Command | Argument | Type | Required | Default | Meaning |
| --- | --- | --- | --- | --- | --- |
| `plan converge` | `--decl` | path | yes | — | the nixstorage-style declaration, as JSON |
| `plan converge` | `--state` | path | no | — | recorded ZFS and filesystem observations; without it, live `zfs` and filesystem observations are used |
| `plan converge` | `--zfs` | string | no | `zfs` | path or program name for `zfs` when `--state` is absent |
| `plan converge` | `--apply` | flag | no | off | execute the planned actions |
| `layout verify` | `--decl` | path | yes¹ | — | the nixstorage.layout JSON file |
| `layout verify` | `--sfdisk` | string | no | `sfdisk` | path or program name for `sfdisk` |
| `plan reset` | `<INSTANCE>` | string | yes | — | the instance whose disk to reset |
| `plan reset` | `--state` | path | yes | — | recorded observations and the instance disk binding |
| `plan reset` | `--apply` | flag | no | off | execute the planned actions |
| `zil-sample collect` | `--pool` | string | yes | — | pool whose `objset-*` kstat files are read |
| `zil-sample collect` | `--probe-dir` | path | yes | — | an existing directory; `collect` creates its own hidden subdirectory inside it and removes only that |
| `zil-sample collect` | `--seconds` | integer | no | 60 | positive decimal sampling interval, in seconds (zero and non-digits are refused) |
| `zil-sample collect` | `--kstat-root` | path | no | `/proc/spl/kstat/zfs` | directory holding `<pool>/objset-*` |
| `zil-sample collect` | `--metrics-url` | URL | yes | — | metrics endpoint to scrape |
| `zil-sample collect` | `--metrics-service` | string | yes | — | service name in the report headings (e.g. `metrics`) |
| `zil-sample collect` | `--journal-unit` | string | yes | — | systemd unit whose journal is counted |
| `zil-sample collect` | `--journal-match` | string | yes | — | substring counted in journal lines |
| `zil-sample collect` | `--group` | `LABEL=PREFIX` | no (repeatable) | — | dataset group; bare `LABEL` or `LABEL=` is the catch-all; longest matching prefix wins at a `/` boundary; unmatched datasets are `other` |
| `zil-sample report` | `--input` | path | no | standard input | one collected JSON object |
| `zil-sample run` | `<MACHINE>` | string | yes | — | machine name passed to the ssh command and printed in the header |
| `zil-sample run` | `[SECONDS]` | integer | no | 60 | positive decimal sampling interval, in seconds |
| `zil-sample run` | `--ssh` | path | yes | — | ssh command, invoked as `<COMMAND> <MACHINE> <remote shell command>` |
| `zil-sample run` | `--pool` | string | yes | — | pool whose datasets are sampled |
| `zil-sample run` | `--probe-dir` | path | yes | — | existing probe scratch directory on the node |
| `zil-sample run` | `--kstat-root` | path | no | `/proc/spl/kstat/zfs` | kstat root on the node |
| `zil-sample run` | `--metrics-url` | URL | yes | — | metrics endpoint on the node |
| `zil-sample run` | `--metrics-service` | string | yes | — | service name in the report headings |
| `zil-sample run` | `--journal-unit` | string | yes | — | systemd unit whose journal is counted |
| `zil-sample run` | `--journal-match` | string | yes | — | substring counted in journal lines |
| `zil-sample run` | `--group` | `LABEL=PREFIX` | no (repeatable) | — | dataset group, as for `collect` |
| `guard-proof` | — | — | — | — | prove the immutable volume-root guard (root only) |
| all | `-h`, `--help` | flag | no | — | print help and exit |
| all | `-V`, `--version` | flag | no | — | print the version and exit |
| all | `help [COMMAND]...` | subcommand | no | — | print help for a command |

¹ `layout verify --decl` may be omitted when `NIXSTORAGE_LAYOUT_VERIFY_CONFIG`
names the file.

`plan converge` reads no environment variables. `layout verify` reads
`NIXSTORAGE_LAYOUT_VERIFY_CONFIG` as the default for `--decl`. The crate
defines no cargo features. `zil-sample` and `guard-proof` run system tools
through `PATH` (`zpool`, `curl`, `dd`, `journalctl`, `date`, `id`, `chattr`,
`mount`, `umount`, `mountpoint`). Live `plan converge` runs `zfs` (`--zfs`)
and filesystem observation; `layout verify` runs `sfdisk` (`--sfdisk`).

Behaviour:

- Every planned command is printed to standard output, one per line, rendered
  shell-style by `Action::render`.
- Events are kept in an events file, `--events-out <FILE>` (or
  `CZFS_EVENTS_OUT`), written as CloudEvents 1.0 through `cevt`'s writer: its
  numbers go on across runs (in `<FILE>.seq`; rotation moves only `<FILE>`).
  Each recorded event is also printed to standard error as one JSON line, in
  the shape chosen with `--events-wire` (or `CZFS_EVENTS_WIRE`): CloudEvents by
  default, `legacy` for the pre-`cevt` JSON during rollout. `CZFS_HOST` names
  the host in them, else the kernel.
- Without an events file there are no event lines: a number that no file keeps
  would tell a reader of events that were lost.
- A plan without `--apply` has no events. An applied plan is recorded after it
  ran, and of a run that failed only the findings (severity above `info`). A
  write failure is one `czfs:` line and stops nothing; so is a lock on
  `<FILE>.lock` that is not free within 5 seconds. An empty `CZFS_EVENTS_OUT`
  names no file.
- A declared dataset that is missing, and a declared path with no directory, get
  one `czfs:` line on standard error each.
- Without `--apply`, the trailing summary is
  `czfs: N action(s) planned; nothing runs without --apply`.
- With `--apply`, the actions run in order through `CommandRunner` and the
  summary is `czfs: applied N action(s)`, counting only those that ran and
  succeeded.
- An error is printed as `czfs: <error>` and the process exits non-zero;
  success exits zero. A failed or unstartable `chown` or `chmod` lets the other
  actions run and then exits non-zero.
- `plan reset` fails with an unknown-instance error when the state file has no
  binding for that instance.

ZIL sampling (`zil-sample`):

- `collect` exits `1` with the reason when `zpool`, `curl`, `dd` or
  `journalctl` cannot be started or fails; no sample is printed.

- `collect` reads `<kstat-root>/<pool>/objset-*` before and after the
  interval, starts `zpool iostat -l -H -p <pool> <secs> 2`, reads the WAL
  fsync and backend commit histogram counters from the metrics endpoint,
  measures 200 `O_DSYNC` 4 KiB writes three times in a fresh hidden
  subdirectory of `--probe-dir`, and counts lines containing
  `--journal-match` in the `--journal-unit` journal over the last hour and
  day. It prints one JSON object. `--probe-dir` must be an existing directory
  and must not resolve to `/`; `collect` creates its own uniquely named `0700`
  subdirectory inside it, writes only there, and removes only that
  subdirectory afterwards (also on error, and on `SIGTERM`, `SIGINT` or
  `SIGHUP`, where it removes that subdirectory and exits with 128 plus the
  signal number). It never removes `--probe-dir` or any sibling file.
- `report` is pure: it formats that JSON object as the report text. The
  groups, their labels and prefixes, the metrics service name and URL, and the
  journal unit and match text all come from the caller (`--group`,
  `--metrics-service`, `--metrics-url`, `--journal-unit`, `--journal-match`);
  no deployment facts are compiled in. Groups print in first-occurrence list
  order; matching uses the longest matching prefix (ties keep the earlier
  entry); unmatched datasets use a catch-all group at its list position, or
  `other` last when no catch-all was given. A dataset absent from the first
  snapshot is counted from a zero baseline (the old awk's array reference
  created the entry before its skip test). If the first snapshot is empty,
  no rows are printed, matching the old awk's `FNR==NR` behaviour. Top
  datasets sort by the printed two-decimal rate, then the whole line in byte
  order (C locale; the old shell `sort` used the node's locale). The old awk's
  group iteration order was hash order; callers reproduce any desired order
  through the group list.
- `seconds` is a positive decimal digit sequence; an omitted or empty value
  is 60, `0` (or `00`) is refused with exit 2, and non-digits (including
  `+5`, `-5`, `1.5`) with exit 1. `report` refuses a JSON document with
  `seconds: 0`.
- `run` prints `### <machine> <date -Is>` (the argument as given, not a
  resolved alias), streams the current binary over the ssh command's standard
  input to a temporary file under `/run` on the node, runs `zil-sample
  collect` there and removes the file; no installation is needed. The node
  must execute the same architecture as the local binary (a static build is
  recommended). `--probe-dir`, `--pool`, `--metrics-url`, `--metrics-service`,
  `--journal-unit` and `--journal-match` have no default.
- If the probe subdirectory cannot be created, `collect` exits with an error
  and prints no JSON (the old shell streamed earlier sections before failing
  at the probe).

Volume-root guard proof (`guard-proof`, root only):

- Prints four verdict lines (exit 0 if all hold, 1 if a check failed, 2 when
  not root): an immutable empty mount point refuses a write and a mkdir, a
  tmpfs mounted over it accepts a write, and after the unmount the write is
  refused again. Cleanup unmounts, clears the immutable attribute and removes
  the throwaway directory under `/run`. The system calls sit behind
  `guard::Sys` and are tested with a fake; the real root proof is an operator
  step.

### Example

```sh
# Plan convergence from the synthetic fixtures; nothing is executed.
czfs plan converge --decl fixtures/declaration.json --state fixtures/state.json

# Plan convergence against the live host (`zfs` on PATH, real filesystem);
# `--zfs <PATH>` picks another program. Nothing runs without `--apply`.
czfs plan converge --decl <PATH> [--apply]

# Verify live partition tables, read-only. Prints PASS/FAIL/SKIP lines and
# exits 0 on match or skip, 1 on drift. `--decl` may come from
# $NIXSTORAGE_LAYOUT_VERIFY_CONFIG.
czfs layout verify --decl <PATH>

# Plan a reset of one instance to its @clean snapshot.
czfs plan reset example-vm --state fixtures/state.json

# Same reset, executed.
czfs plan reset example-vm --state fixtures/state.json --apply
```

With `--state`, the document carries what a live host would report:
`zfs get -j`, `zfs list -j`, `lstat`-like path entries and the instance disk
bindings. A deployment produces it from its own host and instance table; the
fixture in `fixtures/state.json` is the shape with synthetic names. Without
`--state`, `plan converge` observes the live host instead: `CommandZfs`
(`zfs get -j` / `zfs list -j`) and `RealFs`; the planned actions are the same
and still run only with `--apply`.

Layout verification (`layout verify`) is strictly read-only: it prints one
`PASS` / `FAIL` / `SKIP` line per check to standard output (including
`SKIP  <name>: device not attached` for an absent device and
`SKIP  no layout targets declared` for an empty declaration), records each
event when an events file is named (see "Behaviour"), and exits `0` when every attached
target matches (or is skipped) and `1` on drift. It never executes a write
action.

### `czfs hide <TYPES>`

A service: it tags every mount of the named file system types (separated by
commas, for example `nfs4,nfs,cifs` or `zfs,xfs,btrfs`) with `x-gvfs-hide` in
`/run/mount/utab`, so that none shows as an ejectable Device in Thunar or
Nautilus. It reconciles at the start and every 30 seconds, follows the mount
table with `findmnt --poll` (util-linux, on `PATH`), and drops a record it made
itself once the mount is gone. It runs until it is stopped, as root, in the
mount namespace whose mounts it is to see. It takes over from the
`gvfs-hide-mounts` program; `src/hide.rs` says how the records are treated.

### `czfs attach SOURCE PID TARGET`

It works on any FUSE mount, not only ZFS. It gives a running LXC container the
host's current mount of a volume: a container binds the mount it saw at its
start, so when the process behind a FUSE mount (rclone) restarts on the host,
the container keeps the dead one. SOURCE is the mount on the host, PID the
container's init process (`lxc-info -p`), TARGET the path inside the container.
As root on the host it clones the mount at SOURCE, enters the container's mount
namespace, detaches the stale FUSE mounts at TARGET and attaches the clone; a
TARGET that already is the current mount is left alone, one that holds any other
kind of mount is refused, and a missing one is made. Exit status: 0 done, 2
SOURCE is not a FUSE mount, 64 a wrong call, 1 otherwise. It needs Linux 5.2 or
later. `src/attach.rs` says more.

## Declaration document (`--decl`)

Top-level object; every key is optional and defaults to empty.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `classes` | object: name → class | `{}` | dataset classes, by name |
| `datasets` | object: full ZFS name → dataset | `{}` | datasets, keyed by full ZFS name |
| `reconciler` | object | empty | ownership and top-directory mode |

`classes.<name>`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `recordsize` | string | absent | the class's `recordsize` |
| `compression` | string | absent | the class's `compression` |
| `properties` | object: name → string | `{}` | any other `zfs set`-able property |

`datasets.<name>`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `class` | string or `null` | `null` | class to converge to; `null` declares the dataset but leaves it out of property convergence |
| `children` | `"ignore"`, `"inherit"` or `"reconcile"` | `"ignore"` | how children are treated; only `reconcile` descends and re-applies the class on every run |

`reconciler`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `roots` | object: absolute path → owned | `{}` | tree roots |
| `leaves` | object: absolute path → owned | `{}` | app leaves |
| `prune` | array of absolute paths | `[]` | subtrees no recursive pass may descend beneath |

`owned` (a root or leaf value):

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `uid` | integer (u32) | required | the uid the path converges to |
| `gid` | integer (u32) | required | the gid the path converges to |
| `mode` | string, octal (`"2750"`, `"0750"`, `"0o750"`) | required | the top-directory mode; bits above `0o7777` are refused |
| `reconcile` | boolean | `true` | `false` keeps the path declared and reported but never touched, and adds it to the prune list |
| `recurse` | boolean | `false` | sweep ownership through every file beneath a root; leaves are swept recursively regardless |

Convergence rules:

- Shape sets only properties that are not `local` or whose value differs, so
  an inherited property is set on the dataset itself. Size properties
  (`recordsize`, `volblocksize`, `recsize`, anything ending in `quota` or
  `reservation`) are compared in bytes, so `32K` equals `32768`, and `none`
  equals the `0` that `zfs get -p` writes. A declared `none` for a quota,
  reservation or count limit is not set where it already holds by default.
- A declared dataset that does not exist is reported as drift and never
  created.
- Names in `class` must exist in `classes`, and a class may not declare the
  same property twice with different values; both are declaration errors.
- Roots are processed first, then leaves shallowest-first (by path length,
  then lexicographically).
- `chown -h uid:gid` lists only mis-owned paths; a non-recursive root that is
  mis-owned gets a single-path `chown -h`.
- `chmod <mode>` applies to the declared top directory only, never
  recursively.
- Absent or non-directory paths are reported and never created. A malformed
  mode fails the whole pass before any action is planned.

Differences from `reconcile.sh` (the ownership half):

- `reconcile.sh` ran with `set -u` only, on purpose: a file that vanished
  mid-walk, or briefly returned `EACCES` against one path, had to cost one
  logged line and not abort convergence for every other declared root and
  leaf. `czfs` keeps that rule. What is tolerated, each costing one line on
  standard error and nothing else:
  - a directory the walk cannot list, an entry it cannot read, and a path it
    cannot `lstat` (other than one that is simply gone), and a declared root or
    leaf that cannot be examined at all. The walk goes on with the remaining
    entries, roots and leaves;
  - a failed `chown -h` (for example on a path that vanished after the walk;
    `chown` itself still changes every other path in that one call) and a
    failed `chmod`. The plan goes on with the remaining actions. A large tree
    takes several `chown` calls, each short enough to start.
- Each tolerated error is printed as `czfs: skipped: <error>` (a walk error
  while the plan is made, a `chown` or `chmod` error while it runs). A pass
  of `plan converge` ends with one more line, `czfs: skipped N error(s)`,
  where N counts those lines; it is `0` when nothing was skipped. The old
  script was silent about walk errors; this line is new.
- Exit status: a pass that only could not read some paths still exits `0`. A
  pass in which a `chown` or `chmod` failed or could not be started exits `1`
  (the old script exited `0`). The configuration checks keep their
  codes: `1` for a declaration or state file that is missing, unreadable or
  invalid, `2` for a usage error (the old script's `2` was an unknown
  argument). Everything else is unchanged: a failing `zfs set` (the shape
  half, which `reconcile.sh` never did) stops the plan at that action and
  exits `1`, and a malformed mode still fails the pass before any action.

## State document (`--state`)

Top-level object; every key is optional and defaults to empty.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `datasets` | ZFS JSON document | `{}` | as `zfs get -j` reports it |
| `snapshots` | ZFS JSON document | `{}` | as `zfs list -j -t snapshot` reports it |
| `paths` | object: absolute path → path entry | `{}` | `lstat`-like metadata |
| `instances` | object: name → instance disk | `{}` | instance disk bindings |

A ZFS JSON document has the shape `{"datasets": {"<name>": {"name": <string?>,
"properties": {"<property>": {"value": <string>, "source": <string?>}}}}`.
`source` is `local`, `default`, `inherited from ...`, `none` or `-`. Other
keys, such as `output_version`, are ignored.

`paths.<path>`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `uid` | integer (u32) | required | owning uid |
| `gid` | integer (u32) | required | owning gid |
| `mode` | string, octal | required | mode bits |
| `dir` | boolean | `false` | whether the path is a directory |

`instances.<name>`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `instance` | string | required | the instance id |
| `dataset` | string | required | the instance's dataset (a clone of the base) |
| `base` | string | required | the base image the instance was cloned from |
| `save_image` | path | absent | the libvirt managed-save image, when one is kept |

## Library

The crate forbids unsafe code (`#![forbid(unsafe_code)]`) and has no cargo
features.

| Item | Kind | Purpose |
| --- | --- | --- |
| `czfs::converge` | fn | shape, then ownership, from one `Declaration`; returns `ConvergePlan` |
| `ConvergePlan`, `ConvergeReport` | structs | the planned actions plus `ShapeReport` and `OwnershipReport` |
| `Declaration`, `ShapeClass`, `ShapeDataset`, `Reconciler`, `Owned`, `Children` | structs/enum | the declaration document (`czfs::decl`) |
| `decl::parse_mode` | fn | parse an octal mode string |
| `disks::CLEAN` | const | `"clean"`, the snapshot name an instance boots from |
| `disks::zvol_device` | fn | the 4Kn `BlockDevice` at `/dev/zvol/<name>` |
| `disks::plan_create_zvol` | fn | plan `zfs create -V <size>M -o volblocksize=4096 <name>`; refuses non-4Kn geometry, an empty name or a zero size |
| `disks::plan_clone_image` | fn | plan `zfs clone <base>@clean <target>` then `zfs snapshot <target>@clean`; refuses a missing base, an existing target, a base without `@clean`, a base whose `volblocksize` is not 4096, or base equal to target |
| `disks::plan_snapshot` | fn | plan `zfs snapshot <dataset>@<name>`; the name must be bare |
| `disks::plan_reset` | fn | plan `zfs rollback -r <dataset>@<snapshot>`, then the save-image removal when present; refuses a base image, an absent dataset, an origin other than `<base>@clean`, or a missing snapshot |
| `InstanceDisk`, `DiskResetter` | structs | the per-instance disk binding; `DiskResetter` implements `cdrv::DiskReset` |
| `save::plan_remove_worthless` | fn | an `rm -f` for a save image a rollback makes worthless, or `None` |
| `save::plan_after_restore`, `save::RestoreOutcome` | fn/enum | keep a failed restore's image and raise `save.failed_restore`; remove a leftover image after a successful restore |
| `shape::converge`, `ShapeReport`, `PropertyChange` | fn/structs | dataset property diff and the `zfs set` calls |
| `owner::converge`, `OwnershipReport`, `OwnershipChange` | fn/structs | ownership and mode diff and the `chown`/`chmod` calls |
| `layout::verify`, `LayoutDecl`, `LayoutTarget`, `LayoutPartition` | fn/structs | the read-only partition-table check |
| `layout::PartitionTables`, `layout::CommandSfdisk`, `SfdiskTable`, `TableRead` | trait/structs | partition-table observation; `CommandSfdisk` runs `sfdisk --json` |
| `layout::LayoutReport`, `TargetReport`, `Check` | structs | the verification result |
| `zfs::Zfs`, `zfs::CommandZfs`, `ZfsJson`, `PropertyValue`, `PropertyMap`, `PropertySets` | trait/structs | ZFS observation; `CommandZfs` runs `zfs get -j -p [-r]` and `zfs list -j` |
| `fs::Fs`, `fs::RealFs`, `fs::FileMeta`, `fs::Walk` | trait/structs | filesystem observation through `lstat`; a walk returns its mis-owned paths and its skipped errors |
| `plan::Action`, `plan::Plan`, `plan::Runner`, `plan::CommandRunner` | structs/trait | one argv, a list of actions plus events, and the executor |
| `fixture::FixtureState`, `FixtureMeta`, `FixtureZfs`, `FixtureFs`, `FixtureTables`, `RecordingRunner` | structs | fixture-backed observations and a recording runner |
| `units::parse_size` | fn | parse a ZFS size (`32K`, `1M`, `4096`, `1T`, ...) into bytes |
| `zil::collect`, `zil::report`, `zil::run_remote` | fns | collect a sample, format a report, run collect through an ssh command |
| `zil::Collected`, `zil::KstatRow`, `zil::Group`, `zil::CollectOptions`, `zil::RemoteOptions` | structs | the collected JSON document, one kstat row, one dataset group and the two option sets |
| `zil::parse_kstat`, `zil::parse_metrics`, `zil::group_for`, `zil::parse_seconds`, `zil::remote_command` | fns | kstat and metrics parsing, dataset grouping, seconds validation and the remote shell command |
| `guard::run`, `guard::Sys`, `guard::RealSys` | fn/trait/struct | the volume-root guard proof and its system seam |
| `Error`, `Result` | enum/alias | every failure and refusal |

### Events

The library emits these event names through `cdrv::EventLog`, with source
`cdrv::Source::CZFS` (with `cdrv` consumed from `corbet-infra/chql`):

| Event | Severity | When |
| --- | --- | --- |
| `dataset.drift` | warn | property drift, a missing dataset, ownership or mode drift, an absent path, a walk that skipped entries (`reason: skipped`, with their number) |
| `dataset.converged` | info | a dataset or path already matched, or a carve-out |
| `disk.created` | info | a zvol is planned |
| `image.cloned` | info | a base image is cloned |
| `snapshot.created` | info | a snapshot is planned |
| `disk.reset` | info | a rollback is planned |
| `save.removed` | info | a leftover save image is removed |
| `save.failed_restore` | error | a restore failed and its image is kept |
| `layout.verified` | info | a target matched, or no targets were declared |
| `layout.drift` | error | a target did not match |

## Layout declaration

Layout verification is available both as a library function and as the
read-only `czfs layout verify` subcommand (see "The `czfs` command").
`LayoutDecl` is a JSON document:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `toleranceMiB` | integer (u64) | `1` | allowed difference, in MiB, between a declared and a reported partition size |
| `targets` | object: name → target | `{}` | declared devices |

`targets.<name>`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `device` | path | required | the live device; it must start with `/dev/disk/by-` |
| `sectorSize` | integer (u32) | `4096` | the sector size the layout was built for |
| `partitions` | array | `[]` | the partitions, in on-disk order |

`partitions[]`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | required | the GPT partition name |
| `typeGuid` | string | required | the GPT type GUID, compared case-insensitively |
| `sizeMiB` | integer (u64) or `null` | `null` | the size in MiB; `null` is not asserted (the last partition that consumes the remainder) |

`verify` checks, per target, the sector size, the partition count, and then
each partition's name, type GUID and size within the tolerance. A device path
outside `/dev/disk/by-*` fails the `device` check without being resolved; an
absent device is skipped. It only reads (`sfdisk --json`); it plans no
actions.

## Safety rules

- Convergence never creates or destroys a dataset; an absent dataset is
  reported as drift and left alone.
- No dataset or snapshot is ever destroyed. A reset is `zfs rollback -r` on
  the instance's own dataset, and a dataset whose origin is not the declared
  base's `@clean` is refused, so a base image is never a rollback target.
- A zvol is created only with logical 4096 and physical 4096; 512 and 512e
  are refused, never substituted.
- Layout verification writes nothing to a block device.
- Ownership never follows a symlink (`chown -h`), and `chmod` is never
  recursive.
- `zil-sample` writes only inside a fresh hidden subdirectory it creates in
  the required existing `--probe-dir`, and removes only that subdirectory; it
  never deletes the given directory or its siblings. The probe path has no
  default. `guard-proof` needs root and touches only its own `/run` throwaway
  directory.
- The repository holds no host data: pool, dataset, device and path names in
  fixtures and tests are synthetic, and identity resolution stays in the Nix
  declaration.

## Build and test

The crate uses Rust edition 2024 and a stable toolchain (the `.prototools` at the
repository root pins `rust = "stable"`); `Cargo.toml` sets `unsafe_code = "forbid"` and the
dependencies are `cdrv` (git), `clap`, `serde`, `serde_json` and `thiserror`.

CI is declared once for the whole repository, in the root `.ci/ccid.toml`: the
check `czfs-rust` has the cargo actions `fmt`, `test` and `clippy` of this
crate, and `czfs-contrib` runs the test scripts of `contrib/`; both belong to
the `verify` job. The Forgejo workflows are generated from that file
(`.forgejo/workflows/` at the repository root). `deny.toml` sets the
dependency-license policy.

The corresponding local commands are:

```sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Integration tests live in `tests/it/` (entry point `tests/it/main.rs`) and
cover: only drifted properties being set; recursive children; inherited
properties being set locally; size equality across units; an absent dataset
being reported, never created; an undeclared class being a declaration error;
mis-owned-only `chown`; ownership idempotence; top-directory-only `chmod`;
prune and carve-outs; shallowest-first leaves; a malformed mode failing the
pass before any action; 4Kn refusal of 512/512e; clone, snapshot and reset
sequences against a fixture `Zfs`; a base image never being a rollback target;
a clone of another base being refused; the `DiskReset` seam executing a plan;
layout pass, failure and skip; the save-image rules; the ZIL report over
synthetic fixtures and edge cases, including printed-rate ties, an empty first
snapshot and seconds validation, `collect` against command stubs with probe
directory sibling preservation on success and failure, and `run` against a
fake ssh command; and the four guard-proof verdicts plus their failure paths
against a fake `Sys`. No test touches a pool or a real filesystem outside a
temporary directory.

## Backup helper scripts (`contrib/znapzend`)

`contrib/znapzend/` holds shell helpers around [znapzend](https://www.znapzend.org/): plan
properties synchronised from a manifest, a once-per-slot gate, an arrival proof and a bootstrap of
missing destination datasets. They are kept as they are until each is rewritten into the `czfs`
binary; see [contrib/znapzend/README.md](contrib/znapzend/README.md) for the scripts and their
test.

## Scrub and view helpers (`contrib/scrub`, `contrib/views`)

`contrib/scrub/` holds the scrub-cycle health check of a pool (`zpool-scrub-health.sh POOL...`; settings `TOKENFILE`, `PUSHURL`, `GROUP`, `PASS_MAX_DAYS` and `CYCLE_MAX_DAYS` are required, `PUSHSUFFIX` is optional) and `contrib/views/` the ID-mapped view mount of a dataset (`office-view-mount.sh up|down`). Each has its own README with usage and its test (`bash contrib/scrub/zpool-scrub-health.test.sh`, `bash contrib/views/office-view-mount.test.sh`). Like the znapzend helpers they are kept as they are until each is rewritten into the `czfs` binary.

## Run, release and deployment

Run: `cargo run --release -- plan converge --decl <PATH>` for a live plan, or with `--state <PATH>` for a recorded one (a plan only; see above). The `contrib/` scripts run as they are. Version 0.1.0 is a tag of the source; the first binary release is 0.1.1 (one static binary plus the `contrib/` scripts as a tarball). A release follows the family's rule: one static binary plus `SHA256SUMS` on the release page, and a deployment pins its version and checksum without compiling. See [CHANGELOG.md](CHANGELOG.md).

## Further reading

[docs/dataset-encoding.md](docs/dataset-encoding.md): the properties that cannot change after
creation, the encoding classes, converting an existing dataset's normalization, and the
compression and record-size findings behind the declared defaults.

## License

`LGPL-3.0-only WITH LGPL-3.0-linking-exception`; see `LICENSE`.
