# contrib/textfiles

Prometheus `node_exporter` textfile metric writers for a ZFS host. The deployment (unit, timer and textfile directory) lives in
the deployment repository; this script is the logic it runs. It is moved here as it was and is a candidate for a rewrite into the
`czfs` binary, with the test below as the contract.

| File | Use |
|---|---|
| `o11y-zpool-textfile.sh OUTPUT_FILE` | Writes `corbet_zpool_size_bytes`, `corbet_zpool_allocated_bytes`, `corbet_zpool_device` and `corbet_zpool_disk_temp_celsius` from `zpool list -Hp`, `zpool status -L -P` and sysfs hwmon temperatures, atomically via `OUTPUT_FILE.new`. Optional environment: `SYS_BLOCK_DIR` (default `/sys/class/block`, overridable for offline tests). |
| `o11y-zpool-textfile.test.sh [SCRIPT]` | The behaviour of `o11y-zpool-textfile.sh` against a stub `zpool` and fake `SYS_BLOCK_DIR` trees. |

## Check

```sh
bash contrib/textfiles/o11y-zpool-textfile.test.sh
```
