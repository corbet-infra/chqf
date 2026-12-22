Changed for whoever calls it:

- `swfs-tool roll`: stops when a play or the credential-mode check did not succeed. Before, a failed ansible run of the
  check was read as "nothing exposed".
- `swfs-tool reconcile-s3`: exits 1 when an entry failed or the admin endpoint never answered. A hook that must not fail
  has to ignore that status itself.
