# csrm

Storage Resource Management: one framework (Rust) that governs all of our storage by an **account allowance** that is never passed,
a **declared eviction order** (garbage first) and one **report**. It reads and plans; it never sits in the data path and it never
creates buckets (tofu creates, nixstorage deploys). Design: `todo/backlog/csrm/DESIGN.md` in the brain.

- `crates/csrm-ledger` the account ledger (reserve, commit, release, reconcile, balance; one holder per account), shared with RADAR's admission
- `crates/csrm` the binary: `collect`, `plan`, `evict --dry-run`, `report`, `metrics`
- `csrm disks --rules FILE` looks at our own disks: work folders (who works there, what is saved nowhere else), compile caches
  (which pieces no compiler and no program can ask for any more), model files (who names them, what follows them) and what the
  pool has really free. It only reads. Rules: `examples/disks.toml`; the signs it goes by: `crates/csrm/src/disks/mod.rs`

v1 is DRY-RUN ONLY: it observes, projects and plans; it deletes nothing and freezes nothing.
