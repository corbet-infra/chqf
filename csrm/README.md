# csrm

Storage Resource Management: one framework (Rust) that governs all of our storage by an **account allowance** that is never passed,
a **declared eviction order** (garbage first) and one **report**. It reads and plans; it never sits in the data path and it never
creates buckets (tofu creates, nixstorage deploys). Design: `todo/backlog/csrm/DESIGN.md` in the brain.

- `crates/csrm-ledger` the account ledger (reserve, commit, release, reconcile, balance; one holder per account), shared with RADAR's admission
- `crates/csrm` the binary: `collect`, `plan`, `evict --dry-run`, `report`, `metrics`

v1 is DRY-RUN ONLY: it observes, projects and plans; it deletes nothing and freezes nothing.
