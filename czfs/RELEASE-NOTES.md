Changed since 0.2.0, for whoever calls `czfs`:

- New: `attach SOURCE PID TARGET` gives a running LXC container the current FUSE mount of a volume again, after the
  host has mounted it anew. It takes over the job of the `attach.py` of nixs3 (module `rclone-volumes`): same messages
  and exit statuses; a failure that ended in a traceback is now one line, still with status 1.
- Unchanged: the release also holds the `nixfs-zfs` binary and its property policy
  (`nixfs-zfs-policy-v<version>.json`), at the same version.
