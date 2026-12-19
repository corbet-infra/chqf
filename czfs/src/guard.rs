//! The volume-root guard proof: an immutable empty mount point refuses a
//! write and a mkdir, a tmpfs mounted over it works, and after the unmount it
//! refuses again.
//!
//! The four verdict lines and their exit code are produced through the [`Sys`]
//! trait so they can be tested with a fake; the real system backend needs root
//! because the immutable attribute is a root privilege.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};

/// The system operations the proof needs.
pub trait Sys {
    /// Whether the process is root.
    fn is_root(&self) -> bool;
    /// Create a fresh temporary directory and return its path.
    fn temp_dir(&self) -> std::io::Result<PathBuf>;
    /// Create one directory.
    fn mkdir(&self, path: &Path) -> std::io::Result<()>;
    /// Set (`true`) or clear (`false`) the immutable attribute.
    fn chattr(&self, path: &Path, immutable: bool) -> std::io::Result<()>;
    /// `: > path`: create or truncate a file.
    fn write_file(&self, path: &Path) -> std::io::Result<()>;
    /// Whether `path` exists.
    fn exists(&self, path: &Path) -> bool;
    /// Mount an empty tmpfs of 1 MiB over `path`.
    fn mount_tmpfs(&self, path: &Path) -> std::io::Result<()>;
    /// Unmount `path`.
    fn umount(&self, path: &Path) -> std::io::Result<()>;
    /// Whether something is mounted on `path`.
    fn is_mounted(&self, path: &Path) -> bool;
    /// Remove the temporary tree at `root`.
    fn cleanup_tree(&self, root: &Path) -> std::io::Result<()>;
}

/// The real system backend: processes and the filesystem.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealSys;

fn run_command(command: &mut Command, what: &str) -> std::io::Result<()> {
    let status = command
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "{what} exited with {status}"
        )))
    }
}

impl Sys for RealSys {
    fn is_root(&self) -> bool {
        Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .is_some_and(|output| {
                output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "0"
            })
    }

    fn temp_dir(&self) -> std::io::Result<PathBuf> {
        use std::os::unix::fs::DirBuilderExt;
        let base = Path::new("/run");
        let pid = std::process::id();
        for attempt in 0..100_u32 {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos());
            let path = base.join(format!("volume-guard-proof.{pid}-{nanos}-{attempt}"));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create a temporary directory under /run",
        ))
    }

    fn mkdir(&self, path: &Path) -> std::io::Result<()> {
        std::fs::create_dir(path)
    }

    fn chattr(&self, path: &Path, immutable: bool) -> std::io::Result<()> {
        let flag = if immutable { "+i" } else { "-i" };
        run_command(Command::new("chattr").arg(flag).arg(path), "chattr")
    }

    fn write_file(&self, path: &Path) -> std::io::Result<()> {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map(|_| ())
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn mount_tmpfs(&self, path: &Path) -> std::io::Result<()> {
        run_command(
            Command::new("mount")
                .args(["-t", "tmpfs", "-o", "size=1m", "none"])
                .arg(path),
            "mount",
        )
    }

    fn umount(&self, path: &Path) -> std::io::Result<()> {
        run_command(Command::new("umount").arg(path), "umount")
    }

    fn is_mounted(&self, path: &Path) -> bool {
        Command::new("mountpoint")
            .arg("-q")
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn cleanup_tree(&self, root: &Path) -> std::io::Result<()> {
        std::fs::remove_dir_all(root)
    }
}

fn io_error(path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn write_error(what: &str, source: std::io::Error) -> Error {
    Error::Io {
        path: PathBuf::from(what),
        source,
    }
}

fn say(out: &mut dyn Write, label: &str, verdict: &str) -> Result<()> {
    writeln!(out, "{label:<62} {verdict}").map_err(|error| write_error("<stdout>", error))
}

fn cleanup(sys: &dyn Sys, root: &Path, volume: &Path) -> Result<()> {
    if sys.is_mounted(volume) {
        let _ = sys.umount(volume);
    }
    let _ = sys.chattr(volume, false);
    sys.cleanup_tree(root)
        .map_err(|error| io_error(root, error))
}

fn prove(sys: &dyn Sys, volume: &Path, out: &mut dyn Write) -> Result<u8> {
    let mut fail = 0_u8;
    sys.mkdir(volume).map_err(|error| io_error(volume, error))?;
    sys.chattr(volume, true)
        .map_err(|error| io_error(volume, error))?;

    let label = "1 write while unmounted (immutable empty mount point)";
    if sys.write_file(&volume.join("x")).is_ok() {
        say(out, label, "FAIL: written")?;
        fail = 1;
    } else {
        say(out, label, "refused, as wanted")?;
    }

    let label = "2 mkdir while unmounted";
    if sys.mkdir(&volume.join("d")).is_ok() {
        say(out, label, "FAIL: created")?;
        fail = 1;
    } else {
        say(out, label, "refused, as wanted")?;
    }

    sys.mount_tmpfs(volume)
        .map_err(|error| io_error(volume, error))?;
    let label = "3 write with a volume mounted over it";
    if sys.write_file(&volume.join("x")).is_ok() && sys.exists(&volume.join("x")) {
        say(out, label, "works, as wanted")?;
    } else {
        say(out, label, "FAIL: refused")?;
        fail = 1;
    }

    sys.umount(volume)
        .map_err(|error| io_error(volume, error))?;
    let label = "4 write after the unmount";
    if sys.write_file(&volume.join("y")).is_ok() {
        say(out, label, "FAIL: written")?;
        fail = 1;
    } else {
        say(out, label, "refused again, as wanted")?;
    }

    Ok(fail)
}

/// Run the proof and return the process exit code (0 all four hold, 1 a check
/// failed, 2 not root). The four verdict lines go to `out`; `needs root` goes
/// to `err`.
pub fn run(sys: &dyn Sys, out: &mut dyn Write, err: &mut dyn Write) -> Result<u8> {
    if !sys.is_root() {
        writeln!(err, "needs root").map_err(|error| write_error("<stderr>", error))?;
        return Ok(2);
    }
    let root = sys
        .temp_dir()
        .map_err(|error| io_error(Path::new("/run"), error))?;
    let volume = root.join("vol");
    let outcome = prove(sys, &volume, out);
    let cleaned = cleanup(sys, &root, &volume);
    match outcome {
        Ok(code) => {
            cleaned?;
            Ok(code)
        }
        Err(error) => {
            let _ = cleaned;
            Err(error)
        }
    }
}
