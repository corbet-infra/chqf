//! `czfs hide`: tag every mount of a configured filesystem type with the
//! `x-gvfs-hide` userspace mount option in `/run/mount/utab`, the field GVfs's
//! `should_include()` (`monitor/udisks2/gvfsudisks2volumemonitor.c`) checks
//! before it falls through to "is this under `$HOME`? then show it", which is
//! why every network share and every container bind of a host file system shows
//! up as an ejectable Device in Thunar and Nautilus.
//!
//! By type, not by path: a declared share, an NFSv4 crossmnt child the kernel
//! makes on traversal and a nested dataset carried by a recursive bind are all
//! covered alike, with no list of shares to keep in step. A mount that has a
//! real utab record (made by `mount(8)`) gets the option appended and stays
//! libmount's own. A mount without one gets a synthetic record with a marker
//! option, so that it can be dropped once the mount is gone without ever
//! touching a record this did not make.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

const MARKER: &str = "x-nixarch-gvfs-hide-shim";
const SWEEP_INTERVAL: Duration = Duration::from_secs(30);

/// The files the tagging reads and writes.
#[derive(Debug, Clone)]
pub struct Files {
    /// libmount's table of userspace mount options.
    pub utab: PathBuf,
    /// The lock that guards it.
    pub lock: PathBuf,
    /// The kernel's mount table of this mount namespace.
    pub mountinfo: PathBuf,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            utab: "/run/mount/utab".into(),
            lock: "/run/mount/utab.lock".into(),
            mountinfo: "/proc/self/mountinfo".into(),
        }
    }
}

/// Tag every live mount of one of `types`, and drop the synthetic records whose
/// mount is gone.
///
/// # Errors
///
/// The table cannot be locked, read or written.
pub fn reconcile(files: &Files, types: &HashSet<String>) -> io::Result<()> {
    for (target, source) in sweep(files, types) {
        tag(files, &target, &source)?;
    }
    prune(files)
}

/// Reconcile, then follow the mount table with `findmnt --poll`, reconciling
/// again every 30 seconds. It returns only on an error of the table.
///
/// # Errors
///
/// The table cannot be locked, read or written.
pub fn watch(files: &Files, types: &HashSet<String>) -> io::Result<()> {
    let types_arg = types.iter().cloned().collect::<Vec<_>>().join(",");
    eprintln!("czfs hide: watching fstypes [{types_arg}]");
    reconcile(files, types)?;

    {
        let (files, types) = (files.clone(), types.clone());
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(SWEEP_INTERVAL);
                if let Err(error) = reconcile(&files, &types) {
                    eprintln!("czfs hide: {error}");
                }
            }
        });
    }

    loop {
        let mut child = match Command::new("findmnt")
            .args(["--poll", "--types", &types_arg])
            .args(["-o", "ACTION,TARGET,SOURCE", "-r", "-n"])
            .stdout(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                eprintln!("czfs hide: failed to spawn findmnt --poll: {error}");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        if let Some(stdout) = child.stdout.take() {
            // A line that cannot be decoded is skipped, not the end of the watch.
            for line in BufReader::new(stdout).split(b'\n') {
                let Ok(line) = line else { break };
                let Ok(line) = String::from_utf8(line) else {
                    continue;
                };
                let cols: Vec<&str> = line.splitn(3, ' ').collect();
                let (Some(&action), Some(&target)) = (cols.first(), cols.get(1)) else {
                    continue;
                };
                match action {
                    "mount" | "remount" => {
                        tag(files, target, cols.get(2).copied().unwrap_or(""))?;
                    }
                    "umount" => prune(files)?,
                    _ => {}
                }
            }
        }
        let _ = child.wait();
        eprintln!("czfs hide: findmnt --poll exited, restarting in 2s");
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// The lock of the table, held until the file is dropped.
fn lock(files: &Files) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&files.lock)?;
    file.lock()?;
    Ok(file)
}

/// The table's text; a table that is not there yet is empty. Any other failure
/// to read it is an error, so that it is never written over unread.
fn read_utab(files: &Files) -> io::Result<String> {
    match fs::read_to_string(&files.utab) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}

fn write_utab(files: &Files, lines: &[String]) -> io::Result<()> {
    let mut name = files.utab.clone().into_os_string();
    name.push(format!(".tmp.{}", std::process::id()));
    let temporary = PathBuf::from(name);
    {
        let mut file = File::create(&temporary)?;
        for line in lines {
            writeln!(file, "{line}")?;
        }
    }
    fs::rename(&temporary, &files.utab)
}

fn field(line: &str, prefix: &str) -> Option<String> {
    line.split_whitespace()
        .find_map(|token| token.strip_prefix(prefix).map(str::to_string))
}

/// See that `target`, mounted from `source`, carries `x-gvfs-hide`.
fn tag(files: &Files, target: &str, source: &str) -> io::Result<()> {
    let _lock = lock(files)?;
    let content = read_utab(files)?;
    let needle = format!("TARGET={target} ");
    let mut found = false;
    let mut changed = false;
    let mut out: Vec<String> = Vec::new();

    for line in content.lines() {
        if !line.contains(&needle) {
            out.push(line.to_string());
            continue;
        }
        found = true;
        if line.contains("x-gvfs-hide") {
            out.push(line.to_string());
        } else if line.contains("OPTS=") {
            changed = true;
            out.push(line.replacen("OPTS=", "OPTS=x-gvfs-hide,", 1));
        } else {
            changed = true;
            out.push(format!("{line} OPTS=x-gvfs-hide"));
        }
    }

    if !found {
        changed = true;
        out.push(format!(
            "SRC={source} TARGET={target} ROOT=/ OPTS=_netdev,x-gvfs-hide,{MARKER}"
        ));
    }

    if changed {
        write_utab(files, &out)?;
    }
    Ok(())
}

/// Every mount point live now: field 5 of the kernel's mount table.
fn live_targets(files: &Files) -> HashSet<String> {
    fs::read_to_string(&files.mountinfo)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_whitespace().nth(4).map(str::to_string))
        .collect()
}

/// `(target, source)` of every mounted file system whose type is in `types`
/// (mount table layout: ... mount point ... optional fields `-` type source
/// super options).
fn sweep(files: &Files, types: &HashSet<String>) -> Vec<(String, String)> {
    fs::read_to_string(&files.mountinfo)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let dash = parts.iter().position(|&part| part == "-")?;
            let fstype = *parts.get(dash + 1)?;
            let source = *parts.get(dash + 2)?;
            let target = *parts.get(4)?;
            types
                .contains(fstype)
                .then(|| (target.to_string(), source.to_string()))
        })
        .collect()
}

/// Drop the synthetic records whose target is no longer mounted. A record this
/// did not make is never touched.
fn prune(files: &Files) -> io::Result<()> {
    let live = live_targets(files);
    let _lock = lock(files)?;
    let content = read_utab(files)?;
    let mut changed = false;
    let mut out: Vec<String> = Vec::new();

    for line in content.lines() {
        if line.contains(MARKER)
            && let Some(target) = field(line, "TARGET=")
            && !live.contains(&target)
        {
            changed = true;
            continue;
        }
        out.push(line.to_string());
    }

    if changed {
        write_utab(files, &out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARE: &str = "40 1 0:40 / /mnt/share rw - nfs4 server:/share rw";
    const BIND: &str = "41 1 0:41 / /home/data rw shared:1 - zfs tank/data rw";
    const DISK: &str = "42 1 8:1 / / rw - ext4 /dev/sda1 rw";

    fn files(name: &str, mountinfo: &str, utab: Option<&str>) -> Files {
        let dir = std::env::temp_dir().join(format!("czfs-hide-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let files = Files {
            utab: dir.join("utab"),
            lock: dir.join("utab.lock"),
            mountinfo: dir.join("mountinfo"),
        };
        fs::write(&files.mountinfo, mountinfo).unwrap();
        match utab {
            Some(text) => fs::write(&files.utab, text).unwrap(),
            None => drop(fs::remove_file(&files.utab)),
        }
        files
    }

    fn types() -> HashSet<String> {
        ["nfs4", "zfs"].into_iter().map(str::to_string).collect()
    }

    fn lines(files: &Files) -> Vec<String> {
        let text = fs::read_to_string(&files.utab).unwrap();
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn a_real_record_gets_the_option_and_a_missing_one_is_made() {
        let files = files(
            "tag",
            &format!("{SHARE}\n{BIND}\n{DISK}\n"),
            Some("SRC=server:/share TARGET=/mnt/share ROOT=/ OPTS=_netdev\n"),
        );
        for _pass in 0..2 {
            reconcile(&files, &types()).unwrap();
            assert_eq!(
                lines(&files),
                [
                    "SRC=server:/share TARGET=/mnt/share ROOT=/ OPTS=x-gvfs-hide,_netdev",
                    "SRC=tank/data TARGET=/home/data ROOT=/ OPTS=_netdev,x-gvfs-hide,x-nixarch-gvfs-hide-shim",
                ]
            );
        }
        fs::remove_dir_all(files.utab.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_made_record_goes_with_its_mount_and_no_other_does() {
        let files = files("prune", &format!("{BIND}\n"), None);
        reconcile(&files, &types()).unwrap();
        assert_eq!(lines(&files).len(), 1);
        let mut text = fs::read_to_string(&files.utab).unwrap();
        text.push_str("SRC=other TARGET=/mnt/gone ROOT=/ OPTS=_netdev\n");
        fs::write(&files.utab, text).unwrap();
        fs::write(&files.mountinfo, format!("{DISK}\n")).unwrap();
        reconcile(&files, &types()).unwrap();
        assert_eq!(
            lines(&files),
            ["SRC=other TARGET=/mnt/gone ROOT=/ OPTS=_netdev"]
        );
        fs::remove_dir_all(files.utab.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_table_that_cannot_be_read_is_not_written_over() {
        let files = files("unread", &format!("{BIND}\n"), None);
        fs::write(&files.utab, [0xff, 0xfe, b'\n']).unwrap();
        assert!(reconcile(&files, &types()).is_err());
        assert_eq!(fs::read(&files.utab).unwrap(), [0xff, 0xfe, b'\n']);
        fs::remove_dir_all(files.utab.parent().unwrap()).unwrap();
    }

    #[test]
    fn field_reads_the_prefixed_token() {
        let line = "SRC=server:/share TARGET=/mnt/share ROOT=/ OPTS=_netdev,x-gvfs-hide";
        assert_eq!(field(line, "TARGET="), Some("/mnt/share".to_string()));
        assert_eq!(field(line, "SRC="), Some("server:/share".to_string()));
        assert_eq!(field(line, "MISSING="), None);
    }
}
