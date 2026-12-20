# gvfs-hide-mounts

Tag every mount of a configured filesystem type with the `x-gvfs-hide`
userspace mount option in `/run/mount/utab`, so it never shows as an
ejectable Device in Thunar/Nautilus. Standard library only; the only
per-host input is a comma-separated list of filesystem types on argv,
for example `nfs4,nfs,cifs,smb3` on a client that mounts NFS/SMB shares
itself.

`src/main.rs` carries the full design rationale (GVfs's `should_include()`
default, real vs. synthetic utab records, the marker-tagged prune). It
moved here byte for byte from infra `pkgs/gvfs-hide-mounts/main.rs`; the
package-local `[lints.clippy]` in `Cargo.toml` and `rustfmt.toml` exist so
that file passes this letter's `cargo clippy -- -D warnings` and
`cargo fmt --check` gates without a reformat.

Usage:

```text
gvfs-hide-mounts <comma,separated,fstypes>
```

The process loops forever: an initial sweep, a 30-second background
reconcile, and `findmnt --poll` reactions to mount/umount events. It
expects `findmnt` (util-linux) on `PATH` at runtime.

Released through this letter's cidr flow as one static x86_64 Linux
(musl) binary, `gvfs-hide-mounts-v<version>-x86_64-unknown-linux-musl`;
infra fetches that release by version and checksum instead of compiling
the source.

Licensed under the MIT license (`LICENSE`).
