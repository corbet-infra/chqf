//! `czfs attach`: give a RUNNING LXC container the host's CURRENT mount of a
//! volume.
//!
//! A container's `lxc.mount.entry` binds the volume when the container starts.
//! A bind of a FUSE mount is a copy of that one mount: when the process behind
//! it restarts on the host (a crash, a restart of rclone), the host gets a new
//! mount and the container keeps the old one, whose FUSE connection is gone
//! (every access: "Transport endpoint is not connected") until the container
//! restarts. Mount propagation cannot carry it when the volume IS the mount
//! point (it would, for mounts made below a bound directory).
//!
//! As root on the host: clone the host's mount tree at SOURCE (`open_tree`,
//! `OPEN_TREE_CLONE | AT_RECURSIVE`), enter the container's mount namespace,
//! and if TARGET there is not already the same file system (`st_dev`), detach
//! the stale mounts at TARGET (lazily: an open file of a dead mount cannot
//! block it) and attach the clone (`move_mount`). Nothing but FUSE mounts at
//! TARGET is ever detached; anything else is refused. A stopped container is
//! left alone (its mount entry binds the current mount at its next start). A
//! running container that has no TARGET yet (it started before the volume
//! existed) gets the directory, as its mount entry's `create=dir` would make it
//! at a start.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;

use rustix::fs::{CWD, Mode, OFlags};
use rustix::mount::{MoveMountFlags, OpenTreeFlags, UnmountFlags};
use rustix::thread::LinkNameSpaceType;

/// Why a run ends without the mount attached, with the exit status that says it:
/// 64 for a wrong call, 2 for a SOURCE that is not mounted, 1 otherwise.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The exit status.
    pub code: u8,
    /// The line for standard error, without the `attach: ` before it.
    pub message: String,
}

impl Refusal {
    fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn failed(what: impl std::fmt::Display) -> impl FnOnce(rustix::io::Errno) -> Refusal {
    move |error| Refusal::new(1, format!("{what}: {error}"))
}

/// The file system types mounted at `target`, bottom first, in the mount table
/// `mountinfo`.
fn mounts_at(mountinfo: impl Read, target: &[u8]) -> std::io::Result<Vec<String>> {
    let mut text = Vec::new();
    let mut mountinfo = mountinfo;
    mountinfo.read_to_end(&mut text)?;
    let mut found = Vec::new();
    for line in text.split(|byte| *byte == b'\n') {
        let fields: Vec<&[u8]> = line
            .split(u8::is_ascii_whitespace)
            .filter(|field| !field.is_empty())
            .collect();
        if fields.get(4) != Some(&target) {
            continue;
        }
        if let Some(kind) = fields
            .iter()
            .position(|field| *field == b"-")
            .and_then(|dash| fields.get(dash + 1))
        {
            found.push(String::from_utf8_lossy(kind).into_owned());
        }
    }
    Ok(found)
}

/// Attach the mount at `source` at `target` inside the mount namespace of the
/// process `pid` (the container's init), and say what was done, one line each.
/// Only mounts of a file system type that begins with `volume_type` (`fuse`)
/// are taken as the volume or detached.
///
/// The calling process enters the container's mount namespace and stays there,
/// and it must have one thread only.
///
/// # Errors
///
/// A [`Refusal`]; nothing is detached or attached when TARGET holds another
/// kind of mount.
pub fn attach(
    source: &OsStr,
    pid: &str,
    target: &OsStr,
    volume_type: &str,
    mut say: impl FnMut(String),
) -> Result<(), Refusal> {
    let pid: u32 = pid
        .trim()
        .parse()
        .map_err(|_| Refusal::new(1, format!("PID is not a process number: {pid}")))?;
    let (source, target) = (Path::new(source), Path::new(target));
    if !(source.is_absolute() && target.is_absolute()) {
        return Err(Refusal::new(64, "SOURCE and TARGET must be absolute paths"));
    }
    let shown = (source.display(), target.display());
    // The volume's root: rclone answers it from memory.
    let want = fs::metadata(source)
        .map_err(|error| Refusal::new(1, format!("stat {}: {error}", shown.0)))?
        .dev();
    let source_types = File::open("/proc/self/mountinfo")
        .and_then(|table| mounts_at(table, source.as_os_str().as_bytes()))
        .map_err(|error| Refusal::new(1, format!("/proc/self/mountinfo: {error}")))?;
    if !source_types
        .last()
        .is_some_and(|kind| kind.contains(volume_type))
    {
        return Err(Refusal::new(
            2,
            format!(
                "{} is not a FUSE mount on this host: nothing to attach",
                shown.0
            ),
        ));
    }
    let tree = rustix::mount::open_tree(
        CWD,
        source,
        OpenTreeFlags::OPEN_TREE_CLONE
            | OpenTreeFlags::OPEN_TREE_CLOEXEC
            | OpenTreeFlags::AT_RECURSIVE,
    )
    .map_err(failed(format_args!("open_tree {}", shown.0)))?;
    // The host's /proc, kept open across setns: the container's own /proc belongs to its PID namespace, in which this
    // process has no entry, so /proc/self does not exist there. The container's mount table is read as
    // /proc/<its init>/mountinfo of the host's /proc instead, which shows the init's (= the container's) mount namespace.
    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let host_proc =
        rustix::fs::open("/proc", directory, Mode::empty()).map_err(failed("open /proc"))?;
    let namespace = File::open(format!("/proc/{pid}/ns/mnt"))
        .map_err(|error| Refusal::new(1, format!("/proc/{pid}/ns/mnt: {error}")))?;
    rustix::thread::move_into_link_name_space(
        std::os::fd::AsFd::as_fd(&namespace),
        Some(LinkNameSpaceType::Mount),
    )
    .map_err(failed(format_args!(
        "enter the mount namespace of pid {pid}"
    )))?;
    std::env::set_current_dir("/").map_err(|error| Refusal::new(1, format!("chdir /: {error}")))?;
    // No answer: the stale mount of a dead rclone.
    if fs::metadata(target).is_ok_and(|found| found.dev() == want) {
        say(format!(
            "{} in pid {pid}'s namespace is already the current mount",
            shown.1
        ));
        return Ok(());
    }
    let table = rustix::fs::openat(
        &host_proc,
        format!("{pid}/mountinfo"),
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(failed(format_args!("open the mount table of pid {pid}")))?;
    let stack = mounts_at(File::from(table), target.as_os_str().as_bytes())
        .map_err(|error| Refusal::new(1, format!("the mount table of pid {pid}: {error}")))?;
    if stack.iter().any(|kind| !kind.starts_with(volume_type)) {
        return Err(Refusal::new(
            1,
            format!(
                "{} in the container holds a non-FUSE mount ({}): refusing to touch it",
                shown.1,
                stack.join(", ")
            ),
        ));
    }
    for _ in &stack {
        rustix::mount::unmount(target, UnmountFlags::DETACH)
            .map_err(failed(format_args!("umount2 {}", shown.1)))?;
    }
    if fs::symlink_metadata(target).is_err() {
        // A container that ran before the volume existed: what create=dir does at a start.
        fs::DirBuilder::new()
            .mode(0o755)
            .create(target)
            .map_err(|error| Refusal::new(1, format!("mkdir {}: {error}", shown.1)))?;
        say(format!("made the mount point {} in the container", shown.1));
    }
    if !fs::symlink_metadata(target).is_ok_and(|found| found.is_dir()) {
        return Err(Refusal::new(
            1,
            format!("{} is not a directory in the container", shown.1),
        ));
    }
    rustix::mount::move_mount(
        &tree,
        "",
        CWD,
        target,
        MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH,
    )
    .map_err(failed(format_args!("move_mount to {}", shown.1)))?;
    say(format!(
        "{} attached at {} in pid {pid}'s namespace (detached {} stale mount(s))",
        shown.0,
        shown.1,
        stack.len()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &[u8] = b"21 1 0:20 / /vol rw shared:1 - tmpfs one rw\n\
        22 21 0:21 / /vol rw - fuse.rclone remote: rw,user_id=0\n\
        23 1 0:22 / /volume rw - ext4 /dev/x rw\n";

    #[test]
    fn the_types_at_a_path_come_bottom_first() {
        assert_eq!(mounts_at(TABLE, b"/vol").unwrap(), ["tmpfs", "fuse.rclone"]);
        assert_eq!(mounts_at(TABLE, b"/volume").unwrap(), ["ext4"]);
        assert!(mounts_at(TABLE, b"/vo").unwrap().is_empty());
    }

    #[test]
    fn relative_paths_and_a_bad_pid_are_refused() {
        let call = |source: &str, pid: &str, target: &str| {
            attach(source.as_ref(), pid, target.as_ref(), "fuse", |_| {})
                .unwrap_err()
                .code
        };
        assert_eq!(call("vol", "1", "/vol"), 64);
        assert_eq!(call("/vol", "1", "vol"), 64);
        assert_eq!(call("/vol", "x", "/vol"), 1);
    }

    #[test]
    fn a_source_that_is_not_the_volume_exits_2() {
        let refusal = attach("/proc".as_ref(), "1", "/vol".as_ref(), "fuse", |_| {}).unwrap_err();
        assert_eq!(refusal.code, 2);
    }
}
