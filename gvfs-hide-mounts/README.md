# gvfs-hide-mounts

**Superseded by [`czfs hide`](../czfs/); it stays only until the configuration calls that.**

Tag every mount of a configured filesystem type with the `x-gvfs-hide`
userspace mount option in `/run/mount/utab`, so it never shows as an
ejectable Device in Thunar/Nautilus. Standard library only; the only
per-host input is a comma-separated list of filesystem types on argv,
for example `nfs4,nfs,cifs,smb3` on a client that mounts NFS/SMB shares
itself.

`src/main.rs` carries the full design rationale (GVfs's `should_include()`
default, real vs. synthetic utab records, the marker-tagged prune). It
moved here from the configuration repository's `pkgs/gvfs-hide-mounts/main.rs` (one line and one test
added); the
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

It has no release of its own (a product name has no hyphen); the configuration compiles its
own copy of the source. `czfs hide` is released with `czfs`.

`LGPL-3.0-only WITH LGPL-3.0-linking-exception`. See `LICENSE.md`.
