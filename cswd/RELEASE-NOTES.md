Changed since 0.2.0, for whoever calls `swfs-tool`:

- `roll`: the health gate wants as many filers, volume servers and raft voters as `seaweed_master_boxes` declares
  (0.2.0: always 7 filers and 7 volume servers).
- `roll`: stops when a play or the check of the credential file modes did not succeed. Before, a mode check that could not
  run was read as "nothing exposed". With `--check`, a failed play now ends the run with exit status 1.
- New: `reconcile-s3`. It exits 1 when an entry failed or the admin endpoint never answered; a hook that must not fail
  has to ignore that status itself.
- New: `roll-run`, the systemd wrapper around `roll`.
