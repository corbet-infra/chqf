# chqf

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

Files and storage: the tools that shape pools, file systems and object stores. This repository is the
letter `f` of the `chq` family (the machines and what runs them). It holds several packages; each keeps
its own directory, its own licence files and its own manifest.

| Package | Kind | What | Where | Consumer |
|---|---|---|---|---|
| `czfs` | Rust crate: library and command | Converges the shape of ZFS datasets and the ownership of their files, resets instance disks and checks a partition layout read-only. A pass only prints a plan; it acts only with `--apply`. `czfs hide` is a service that keeps mounts of named types out of the file manager's device list. Ships helper scripts for scheduled snapshots, pool scrub health, per-group views, and ZFS pool textfile metrics | [`czfs/`](czfs/) (`src/`, `contrib/`, [`docs/`](czfs/docs/)) | the infrastructure repository reads the helper scripts of `contrib/` as files at a version tag |
| `crfs` | Ansible collection `corbet.crfs` | RustFS (an S3-compatible, erasure-coded object store) as rootless `systemd --user` units on unprivileged accounts, with a TLS leaf per node, bucket and user setup, and an account quota watch | [`crfs/`](crfs/) (`roles/`, `playbooks/`, `scripts/`, `tests/`) | the infrastructure repository's playbooks, installed as a git collection pinned by commit |
| `cswd` | Ansible collection `corbet.cswd`, with the Rust command `swfs-tool` | SeaweedFS as rootless `systemd --user` units with mutual TLS on unprivileged accounts, a filer watchdog and a health report per box. `swfs-tool` runs the rolling apply, judges an S3 gateway by outcome, and also holds the Rust replacement of `cvgw` (`swfs-tool reconcile-s3`, reconciling VersityGW users and bucket owners from a JSON list) | [`cswd/`](cswd/) (`roles/`, `playbooks/`, `tools/swfs-tool/`, `patches/`) | the infrastructure repository's playbooks (git collection pinned by commit); `swfs-tool` and the patched SeaweedFS archive as release files (version and checksum) |
| `cvgw` | POSIX shell script (needs `jq` and `versitygw`), superseded by `swfs-tool reconcile-s3` | Makes the users and bucket owners of a VersityGW match a JSON list | [`cvgw/`](cvgw/) (`bin/`, `tests/`) | no release |
| `gvfs-hide-mounts` | Rust command (std only), superseded by `czfs hide` | Tags every mount of a configured filesystem type with `x-gvfs-hide` in `/run/mount/utab`, so it never shows as an ejectable Device in Thunar/Nautilus. The job is now `czfs hide`; this program stays until the configuration calls that | [`gvfs-hide-mounts/`](gvfs-hide-mounts/) (`src/`) | no release; the infrastructure repository still compiles its own copy of the source |
| `cjfs` | bash script (needs `jq` and `yq`) | One set of JuiceFS client settings for every volume: the shared gateway Deployment and every CSI mountPodPatch entry carry the required flags/options with no resource limits; documented exceptions are listed in environment variables. Moved in from `corbet-infra/cjfs` byte for byte | [`cjfs/`](cjfs/) (`bin/`, `tests/`) | the infrastructure repository fetches the released tarball by version and checksum (`lib/cjfs-pin.json`, when a caller exists); today it has no caller |
| `nixfs-zfs` | Rust command (std only) | Create-only convergence of ZFS datasets against a declared catalog, and a catalog generator for live pools (`converge`, `catalog`, `nodes`), driven by the shared `zfs-policy.json`. Moved in from `corbet-nix/nixfs-corbet-ch/tools/nixfs-zfs/` (plus `lib/zfs-policy.json`) | [`nixfs-zfs/`](nixfs-zfs/) (`src/`, `tests/`, `zfs-policy.json`) | the `czfs` release ships its static binary and its policy file beside `czfs`; `corbet-nix/nixfs` fetches the binary by version and checksum and checks that its own copy of the policy is the released one |
| `csrm` | Rust workspace: the library `csrm-ledger` and the command `csrm` | Storage resource management: collects how full each provider account is, projects it, and prints the eviction plan in a declared order (dry run only: it deletes nothing). `csrm-ledger` is the account ledger with one holder per account | [`csrm/`](csrm/) (`crates/`, `examples/`) | `corbet-nix/nixstorage` deploys a package the deploying repository hands it; `csrm-ledger` is a Cargo dependency of its users |
| `sync` | bash scripts | Parameterized Syncthing pre-seed and verify helpers: a LAN-guarded first copy (`sync-preseed`, `rsync -a` at idle I/O, never deletes) and an equality proof (`sync-verify`: tree, content sample and mesh over the unix-socket REST API). No host, user or path is defaulted. Moved in from the `tools/` of the configuration repository with every machine-specific default removed | [`sync/`](sync/) (`bin/`, `tests/`) | used by hand on the machines that hold the folders; no release |
| `juicefs-freebsd` | build recipe (shell) | The package `juicefs-corbet` for FreeBSD 15.2 aarch64: JuiceFS 1.4.2 with our patches (`--staging-dir`, FreeBSD support, `umount --flush` fixes, cache directory recovery, appending to files on FreeBSD, opt-in `JFS_CACHE_IO_TIMEOUT`, and upstream #7768) and the patched `juicedata/go-fuse` fork, cross-built on Linux (`CGO_ENABLED=1`) against FreeBSD base only; binary and licence texts only, no service or account | [`juicefs-freebsd/`](juicefs-freebsd/) | the FreeBSD package consumer installs `juicefs-corbet` from the release `.pkg` |

## History

Every package was imported with its complete history from its former repository (`czfs`, `crfs`, `cswd`, `cjfs`, `cvgw`, `csrm`).
The original commits are in this repository; where the history held real addresses, a login name or dated internal notes, they
were replaced in it, and the commits that held them, with all commits after them, have new hashes and signatures. One commit per
package then moves the whole tree into the package's directory without changing a byte of content. Use
`git blame` for the origin of a line. `cvgw` came differently: a merge that changes no file carries its
history, so the history of its files is asked at that merge's `cvgw` parent, under the old paths. The same
merge carries the commits made in `czfs` and `cswd` after their import.

For the history of one file, ask twice: `git log --oneline main -- <package>/<file>` gives the move commit
and everything after it, `git log --oneline <move commit>^ -- <file>` gives the history before the move,
under the old path. Find the move commit with `git log --oneline --grep='^<package>: move into'`.
`git log --follow` is not reliable here: after the move it follows the old path through the history of
every package, so a file name such as `README.md` pulls in the other packages' commits, and started at the
move commit it misses everything after it.

`git describe` and `git bisect` across the merges of the packages are not meaningful: a range counts the
commits of every package, and the old commits have no `<package>/` directory. Inside one package's old
history they work as before; start `git bisect` with the old tip as the bad commit (`4342a18` czfs,
`5328d20` crfs, `07c4b23` cswd).

The old tags are carried with the package name in front (on the commits as they are now): `czfs-v0.1.0`,
`cswd-v0.1.0`, `cswd-v0.2.0`.
`csrm` came with its original commits and ids unchanged; it had no tag and no release.

## Checks and releases

`.ci/ccid.toml` declares every check of every package (rendered with `ccid render`; the generated files
are never edited by hand):

| Package | Checks |
|---|---|
| `czfs` | `cargo fmt`, `cargo test` and `cargo clippy` of the crate; the test scripts of `contrib/` (stand-ins for `zfs` and `curl`; no pool needed) |
| `crfs` | the two fixture tests (`tests/fixture/`) |
| `cswd` | the tests of the `swfs-tool` crate (a fake S3 and a fake runner; no network) and the Python unit tests of the helper scripts |
| `gvfs-hide-mounts` | `cargo fmt`, `cargo test` and `cargo clippy` of the crate |
| `cvgw` | `sh cvgw/tests/run.sh` (a stand-in for `versitygw`; needs `jq`) |
| `cjfs` | `bash cjfs/tests/run.sh` (the fixtures and a deliberately drifting copy; needs `jq` and `yq`) |
| `nixfs-zfs` | `cargo fmt`, `cargo test` and `cargo clippy` of the crate |
| `csrm` | `cargo fmt`, `cargo clippy` and `cargo test` of the workspace; `cargo deny check advisories` of its lock file (never cached) |
| `sync` | `bash sync/tests/run.sh` (stubbed `ip`, `ssh`, `rsync` and `curl`; offline) |

`cswd`, `czfs`, `cjfs`, `csrm` and `juicefs-corbet` have releases. They are built when dispatched, never on a commit:
`swfs-tool` as one static x86_64 Linux binary and the SeaweedFS archive with our patches, `czfs` as one
static x86_64 Linux binary (with `nixfs-zfs` as a second static binary of the same release, and its `zfs-policy.json` as a file beside it) and its `contrib/` tarball, `cjfs` as a tarball of the `cjfs-check-options` script with its licence files, `csrm` as one static x86_64 Linux binary, `juicefs-corbet` as a FreeBSD 15.2 aarch64 `.pkg` (binary and licence texts only), each plus `SHA256SUMS`. A release is tagged `<program>-v<version>`, the version being the one in
the program's `Cargo.toml` (`cswd/tools/swfs-tool/Cargo.toml`, `czfs/Cargo.toml`,
`cjfs/package.json`, `juicefs-freebsd/package.json`). The collections
are not published to a registry; they are installed from a git commit:

```sh
ansible-galaxy collection install 'git+https://git.corbet.ch/corbet-infra/chqf.git#/crfs/'
ansible-galaxy collection install 'git+https://git.corbet.ch/corbet-infra/chqf.git#/cswd/'
```

## Licences

The packages do not share one licence, so there is no licence file at the root. Each package states its
terms in its own directory: `czfs/`, `gvfs-hide-mounts/` and `nixfs-zfs/` are LGPL-3.0-only with the LGPL-3.0
linking exception (`LICENSE`, `LICENSE.md`, `LICENSES/`); `crfs/`, `cswd/`, `cvgw/`, `sync/` and the recipe in `juicefs-freebsd/` are the same
(`LICENSE`, `LICENSES/`); `cjfs/` is LGPL-3.0-or-later (`LICENSE`, with the GPL text in `COPYING`). The patches in
`juicefs-freebsd/patches/` have the licence of what they change, named in each: JuiceFS Apache-2.0, `go-fuse` BSD-3-Clause.
