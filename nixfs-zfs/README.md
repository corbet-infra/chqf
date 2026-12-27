# nixfs-zfs

Create-only convergence of ZFS datasets against a declared catalog, plus a catalog
generator for live pools. Standard library only — no external crate dependencies —
so its supply chain is the standard library and JSON is parsed by `src/json.rs`.

Moved in verbatim from `corbet-nix/nixfs-corbet-ch/tools/nixfs-zfs/` (shared policy
`lib/zfs-policy.json` -> `zfs-policy.json`); only the `include_str!` path in
`src/policy.rs` changed, from `../../../lib/zfs-policy.json` to `../zfs-policy.json`.

## CLI

`nixfs-zfs` answers three subcommands, each taking its inputs on argv:

```
nixfs-zfs converge --manifest FILE [--apply | --report] [--no-create] [--mount-created]
                   [--status FILE] [--prometheus FILE] [--stamp FILE] [--fail-on-drift]
                   [--lock FILE] [--quiet] [--zfs PATH] [--zpool PATH]
                   [--read-only | --from-dump FILE]
nixfs-zfs catalog  --pool NAME --dump FILE [--zpool-dump FILE]
                   [--runtime-subtree DATASET]... [--keep-user-prefix PREFIX]...
                   [--notes FILE] [--out FILE]
nixfs-zfs nodes    --manifest FILE [--root DIR] [--check]
                   [--write [--replace-hand-written] [--dry-run]]
                   [--show DATASET|all]...
nixfs-zfs --version | --help
```

- `converge` reads a manifest (JSON) and the declared catalog policy
  (`zfs-policy.json`), plans which datasets to create and which mutable properties
  to set, and — unless `--report` — applies them. `--report` is a dry run that
  changes nothing in any pool. The manifest's own `mode = "report"` still creates
  missing datasets at boot while reporting drift without repairing it.
- `catalog` writes a catalog from a recorded live pool (`--dump` plus optional
  `--zpool-dump`), keeping only the properties the policy allows at creation time.
- `nodes` renders the master tree of storage locations from a manifest: root,
  check, write, and show modes.

The tool creates datasets only. It never destroys, renames, unmounts, rolls back,
promotes, sends or receives anything — those operations have no code path here.

## zfs-policy.json contract

`zfs-policy.json` is the one source shared with the Nix side
(`lib/zfs-policy.json` in `corbet-nix/nixfs`). The release carries the file as
`nixfs-zfs-policy-v<version>.json`, and a check there compares the two byte for byte. It declares:

- `creationOnly` — properties that may only be set at creation
  (`casesensitivity`, `normalization`, `utf8only`, `encryption`, `keyformat`,
  `pbkdf2iters`, `pbkdf2salt`, `volblocksize`);
- `required` — per-type properties that must be fully specified after inheritance
  (`casesensitivity`, `normalization`, `utf8only`, `acltype` for filesystems;
  `volsize`, `volblocksize` for volumes);
- `explicitAtCreate` — properties written explicitly at create time per type;
- `nonInherited`, `neverSet`, `reservationOnlyOnAirbag`, `applySafe` — the
  property classes the planner uses; and
- `enums` / `sizeProperties` — allowed values and size-typed properties.

Evaluation of the Nix module fails on a creation-time property that is not fully
specified after inheritance, and on any `neverSet` property. `applySafe`
properties (and user properties, `namespace:name`) may change on a live dataset.

## Origin

Imported from `corbet-nix/nixfs-corbet-ch` (`tools/nixfs-zfs/`, `lib/zfs-policy.json`,
`LICENSE-MIT`, `LICENSE-APACHE`) into `corbet-infra/chqf` as `nixfs-zfs/`. The
crate keeps its version synchronized with `czfs/Cargo.toml` (currently `0.3.0`) and is
released through this letter's existing `czfs` release program as a static
`x86_64-unknown-linux-musl` binary.

## Tests

`cargo test --locked` runs the unit tests in `src/*` (policy, plan, nodes, status,
zfs, canon, model, exec, catalog, json) and the `level_tests` depth-bounded backend
tests, plus `tests/report_e2e.rs` (the converge report never calls a mutating ZFS
operation). `cargo clippy --all-targets --locked -- -D warnings` and
`cargo fmt --check` are clean.

## Licence

`LGPL-3.0-only WITH LGPL-3.0-linking-exception`. See `LICENSE.md`; every source file
carries `// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception`.
