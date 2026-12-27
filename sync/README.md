# sync

Parameterized Syncthing pre-seed and verify helper scripts, moved in from the
infrastructure repository's `tools/` and stripped of every machine-specific
default (no host, user, address or path is chosen for you). Both scripts wrap
established open-source utilities (`rsync`, `ssh`, `ip route get`, `sha256sum`,
`curl` over a unix socket, `jq`) rather than reimplementing file transfer or
synchronization protocols.

| Script | What |
|---|---|
| `bin/sync-preseed` | The first copy of one Syncthing folder from a remote host to this machine, over the LAN only. Refuses unless the route to the host leaves through the LAN (same /24, non-tunnel device, no overlay/CGNAT source), copies with `rsync -a` at idle I/O priority, never deletes; the destination must be empty (Syncthing's own `.stfolder`/`.stignore`/`.stversions` excepted) unless `--resume` is given. |
| `bin/sync-verify` | Proves one folder is equal on both ends and quiet in Syncthing: tree comparison (type, size, mtime), a deterministic evenly-spaced `sha256sum` sample, and the mesh checks over each instance's unix-socket REST API (folder idle, zero need, zero errors, mutually named peer IDs). `--wait SEC` waits for the remote folder to settle. |

## Usage

```sh
sync-preseed --host 192.0.2.10 /mnt/source/photos /home/user/photos
sync-preseed --host 192.0.2.10 --dry-run --exclude archive /mnt/source/photos /home/user/photos
sync-verify --host 192.0.2.10 --folder photos \
    --remote-config /srv/syncthing/.config/syncthing \
    /mnt/source/photos /home/user/photos
sync-verify --host 192.0.2.10 --folder photos --exclude archive --wait 120 \
    --remote-config /srv/syncthing/.config/syncthing \
    /mnt/source/photos /home/user/photos
```

Then declare the folder on both ends; run `sync-verify` again once Syncthing
has settled and it should move nothing.

### Flags and environment

`sync-preseed`:

- `--host H` — required (environment `SYNC_HOST`, fallback `SRV_HOST`); there is no default host.
- `--user U` — environment `SYNC_USER`, fallback `SRV_USER`; default `${USER:-$(id -un)}`.
- `--exclude REL` — repeatable; the same relative path the folder's ignore rules name.
- `--dry-run`, `--resume` — see `--help`.
- Tool paths: `IP_BIN`, `SSH_BIN`, `RSYNC_BIN` (default `ip`, `ssh`, `rsync`).

`sync-verify`:

- `--host H` — required (environment `SYNC_HOST`, fallback `SRV_HOST`); exit 2 when unset.
- `--folder ID` — required (environment `SYNC_FOLDER`); exit 2 when unset.
- `--remote-config DIR` — required (environment `SYNC_REMOTE_CONFIG`); `--srv-config` is kept as an alias.
- `--remote-socket PATH` — default `/run/syncthing/gui.sock`; `--srv-socket` is kept as an alias.
- `--local-config DIR` — default `${HOME}/.local/state/syncthing`; `--local-socket PATH` — default `${HOME}/.local/state/syncthing/gui.sock`.
- `--user U` — environment `SYNC_USER`, fallback `SRV_USER`; default `${USER:-$(id -un)}`.
- `--exclude REL` (repeatable), `--sample N` (default 20), `--wait SEC` (default 0).
- Tool paths: `SSH_BIN`, `CURL_BIN` (default `ssh`, `curl`).

Exit codes: `sync-preseed` 0 on success, 1 on refusal/failure, 2 on usage
errors; `sync-verify` 0 when every check passes, 1 when a check fails, 2 on
usage/refusal.

## Tests

Offline fixture tests with stubbed `ip`, `ssh`, `rsync` and `curl` (no
network, no real ssh, no real Syncthing):

```sh
bash sync/tests/run.sh
```

## Licence

`LGPL-3.0-only WITH LGPL-3.0-linking-exception`; see `LICENSE`.
