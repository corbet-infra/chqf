<!-- SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception -->
# cvgw - VersityGW helpers

**Superseded** by `swfs-tool reconcile-s3` in [`../cswd/`](../cswd/), which does the same job from the same JSON list. Use that; this
script is kept as it was and has no release.

Small, generic code around [VersityGW](https://github.com/versity/versitygw), the S3 gateway over a POSIX directory.
This is c-level code (scripts, no deployment): how a gateway is run and where its list of buckets comes from belongs to the
deploying repository.

| File | What it does |
|---|---|
| `bin/cvgw-reconcile` | Takes a JSON bucket list and makes the gateway match it: each owner is a user (created, else updated to the same values) and owns its bucket (created, else taken over). Each entry is independent, a failure is logged and the script always ends 0, so it is safe as a container `postStart` hook. Credentials come from environment variables named in the list, never from the file. |
| `tests/run.sh` | Runs the script against a fake `versitygw`. |

```
[{"bucket": "backups", "access_env": "BACKUPS_ACCESS_KEY", "secret_env": "BACKUPS_SECRET_KEY"}]
```

## Verification

Judging a gateway by its outcome (root ListBuckets, a HeadBucket per owner, buckets that must be mounts of their own) is
`swfs-tool verify-s3`. It is generic and stays in the `swfs-tool` crate of [`cswd`](../cswd/)
(`tools/swfs-tool/src/verify_s3.rs`), because it shares the S3 signing code with the SeaweedFS roll gate.

## License

`LGPL-3.0-only WITH LGPL-3.0-linking-exception`; see `LICENSE`.
