//! Filesystem facts, behind a trait so tests and `--state` use fixtures.
//!
//! The ownership reconciler ports `nixstorage`'s `reconcile.sh`: it only ever
//! reads ownership and mode, and the plan it builds is a set of `chown -h` and
//! `chmod` calls on the declared paths. Absent paths are reported, never
//! created.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Ownership and mode of a path, as `lstat` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    /// The owning uid.
    pub uid: u32,
    /// The owning gid.
    pub gid: u32,
    /// The mode bits, including setuid/setgid/sticky.
    pub mode: u32,
    /// Whether the path is a directory (a symlink is not followed).
    pub is_dir: bool,
}

impl FileMeta {
    /// The permission bits without the file-type bits.
    #[must_use]
    pub fn permissions(&self) -> u32 {
        self.mode & 0o7777
    }
}

/// Read-only filesystem facts.
pub trait Fs {
    /// Metadata of `path` itself (never following a symlink), or `None` when
    /// the path is absent.
    fn meta(&self, path: &Path) -> Result<Option<FileMeta>>;

    /// Every path at or beneath `root` not owned by `uid:gid`, with pruned
    /// subtrees excluded.
    ///
    /// This is the mis-owned-only walk from `reconcile.sh`: a converged tree
    /// costs one walk and no `chown` calls. Like the old `find`, the walk never
    /// fails as a whole: a directory it cannot read or an entry it cannot stat
    /// is recorded in [`Walk::skipped`] and the walk goes on.
    fn mis_owned(&self, root: &Path, uid: u32, gid: u32, prune: &[PathBuf]) -> Walk;
}

/// What a mis-owned walk found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Walk {
    /// The mis-owned paths, sorted.
    pub paths: Vec<PathBuf>,
    /// One line per path the walk could not read, each worded with its path.
    pub skipped: Vec<String>,
}

/// The real filesystem, through `lstat`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealFs;

impl Fs for RealFs {
    fn meta(&self, path: &Path) -> Result<Option<FileMeta>> {
        lstat(path)
    }

    fn mis_owned(&self, root: &Path, uid: u32, gid: u32, prune: &[PathBuf]) -> Walk {
        walk_tree(root, uid, gid, prune, &read_entries)
    }
}

/// One directory's entries: the listing itself may fail, and so may each entry.
type Entries = std::io::Result<Vec<std::io::Result<PathBuf>>>;

fn read_entries(path: &Path) -> Entries {
    Ok(std::fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect())
}

fn walk_tree(
    root: &Path,
    uid: u32,
    gid: u32,
    prune: &[PathBuf],
    entries: &dyn Fn(&Path) -> Entries,
) -> Walk {
    let mut walk = Walk::default();
    let target = Target { uid, gid, prune };
    visit(root, &target, entries, &mut walk, true);
    walk.paths.sort();
    walk
}

fn lstat(path: &Path) -> Result<Option<FileMeta>> {
    use std::os::unix::fs::MetadataExt;

    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(FileMeta {
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: metadata.mode(),
            is_dir: metadata.file_type().is_dir(),
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io(path, error)),
    }
}

struct Target<'a> {
    uid: u32,
    gid: u32,
    prune: &'a [PathBuf],
}

/// Visit `path` and, for a directory, its entries. An error costs the one
/// path it names (one line in `walk.skipped`); the walk goes on with the rest.
fn visit(
    path: &Path,
    target: &Target<'_>,
    entries: &dyn Fn(&Path) -> Entries,
    walk: &mut Walk,
    is_root: bool,
) {
    let metadata = match lstat(path) {
        Ok(Some(metadata)) => metadata,
        // Vanished mid-walk: nothing to chown.
        Ok(None) => return,
        Err(error) => {
            walk.skipped.push(error.to_string());
            return;
        }
    };
    if !is_root && is_pruned(path, target.prune) {
        return;
    }
    if metadata.uid != target.uid || metadata.gid != target.gid {
        walk.paths.push(path.to_path_buf());
    }
    if !metadata.is_dir {
        return;
    }
    match entries(path) {
        Ok(listed) => {
            for entry in listed {
                match entry {
                    Ok(child) => visit(&child, target, entries, walk, false),
                    Err(error) => walk.skipped.push(Error::io(path, error).to_string()),
                }
            }
        }
        Err(error) => walk.skipped.push(Error::io(path, error).to_string()),
    }
}

fn is_pruned(path: &Path, prune: &[PathBuf]) -> bool {
    prune.iter().any(|candidate| path.starts_with(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error as IoError, ErrorKind};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("czfs-fs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn an_unreadable_directory_and_a_bad_entry_cost_one_line_each() {
        use std::os::unix::fs::MetadataExt;

        let dir = scratch("walk");
        for sub in ["a", "b", "c"] {
            std::fs::create_dir(dir.join(sub)).expect("subdir");
            std::fs::write(dir.join(sub).join("file"), "x").expect("file");
        }
        let owner = std::fs::metadata(&dir).expect("stat").uid();
        // Every path here is owned by someone else than uid `owner + 1`.
        let other = owner + 1;
        let bad_dir = dir.join("a");
        let bad_entry_in = dir.join("b");
        let reader = |path: &Path| -> Entries {
            if path == bad_dir {
                return Err(IoError::from(ErrorKind::PermissionDenied));
            }
            let mut listed = read_entries(path)?;
            if path == bad_entry_in {
                listed.insert(0, Err(IoError::from(ErrorKind::InvalidData)));
            }
            Ok(listed)
        };

        let walk = walk_tree(&dir, other, u32::MAX, &[], &reader);

        assert_eq!(walk.skipped.len(), 2, "{:?}", walk.skipped);
        assert!(
            walk.skipped.iter().any(|line| line.contains("czfs-fs-")
                && line.starts_with(&bad_dir.display().to_string()))
        );
        assert!(
            walk.skipped
                .iter()
                .any(|line| line.starts_with(&bad_entry_in.display().to_string()))
        );
        // The directories after the failures were still walked.
        for kept in [
            dir.clone(),
            dir.join("a"),
            dir.join("b"),
            dir.join("b/file"),
            dir.join("c"),
            dir.join("c/file"),
        ] {
            assert!(walk.paths.contains(&kept), "{kept:?} in {:?}", walk.paths);
        }
        assert!(!walk.paths.contains(&dir.join("a/file")));
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
