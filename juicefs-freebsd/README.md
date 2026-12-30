# juicefs-freebsd

The package `juicefs-corbet` for FreeBSD 15.2 aarch64: JuiceFS 1.4.2 with our patches (`--staging-dir`, FreeBSD
support, `umount --flush` fixes, cache directory recovery, appending to files on FreeBSD, opt-in `JFS_CACHE_IO_TIMEOUT`, and upstream #7768) and the
patched `juicedata/go-fuse` fork. It installs `/usr/local/bin/juicefs` and the two licence texts under
`/usr/local/share/licenses/juicefs-corbet/` (`LICENSE.juicefs` Apache-2.0, `LICENSE.go-fuse` BSD-3-Clause), and nothing
else: no service, no account, no ports dependencies.

| File | What |
|---|---|
| `pins` | every file the build fetches: upstream JuiceFS and go-fuse archives and the FreeBSD 15.2 base system (sysroot), each with its sha256 |
| `patches/` | the patches, each with its reason and licence at the top |
| `package.json` | the release version read by the release tool |
| `build.sh` | fetches, checks, cross-builds on Linux (`CGO_ENABLED=1`) and writes the package and its sha256 |

```sh
nix shell nixpkgs#pkg -c sh build.sh OUT        # the other tools it needs are named in its header
```

The binary links only FreeBSD base `libc.so.7` and `libthr.so.3` (checked during the build). `CGO_ENABLED=1` is required
for zstd, lz4 and sqlite3. Nothing built here is executed, so a new version is tried on a FreeBSD machine before use.

## Release

The program `juicefs-corbet` of `.ci/release.toml` publishes one file,
`juicefs-corbet-v<version>-aarch64-freebsd.pkg`. `<version>` is the one of `package.json` here. The package inside
keeps the version of JuiceFS (`1.4.2_<REVISION>`). The job's tools are the `[runtime]` of `.ci/ccid.toml`.

## Changing a version

`pins` is the one place for the upstream sources and sysroot. `REVISION`, `REV` and `REVDATE` in `build.sh` are updated
with the patches (`REVISION` is raised when the same JuiceFS version is built differently).
