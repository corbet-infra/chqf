//! The volume-root guard proof against a fake system backend.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use czfs::guard::{Sys, run};

#[derive(Default)]
struct State {
    immutable: bool,
    mounted: bool,
    files: HashSet<PathBuf>,
    mounted_files: HashSet<PathBuf>,
    dirs: HashSet<PathBuf>,
    cleaned: bool,
    temp_created: usize,
}

struct FakeSys {
    root: bool,
    chattr_works: bool,
    mount_allows_write: bool,
    temp: PathBuf,
    state: RefCell<State>,
}

impl FakeSys {
    fn new(root: bool) -> Self {
        Self {
            root,
            chattr_works: true,
            mount_allows_write: true,
            temp: PathBuf::from("/run/volume-guard-proof.fake"),
            state: RefCell::new(State::default()),
        }
    }

    fn blocked(&self, state: &State) -> bool {
        state.immutable && !state.mounted
    }
}

impl Sys for FakeSys {
    fn is_root(&self) -> bool {
        self.root
    }

    fn temp_dir(&self) -> std::io::Result<PathBuf> {
        self.state.borrow_mut().temp_created += 1;
        Ok(self.temp.clone())
    }

    fn mkdir(&self, path: &Path) -> std::io::Result<()> {
        let mut state = self.state.borrow_mut();
        if path == self.temp.join("vol") {
            state.dirs.insert(path.to_path_buf());
            return Ok(());
        }
        if self.blocked(&state) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        state.dirs.insert(path.to_path_buf());
        Ok(())
    }

    fn chattr(&self, _path: &Path, immutable: bool) -> std::io::Result<()> {
        if self.chattr_works {
            self.state.borrow_mut().immutable = immutable;
        }
        Ok(())
    }

    fn write_file(&self, path: &Path) -> std::io::Result<()> {
        let mut state = self.state.borrow_mut();
        if state.mounted {
            if !self.mount_allows_write {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            state.mounted_files.insert(path.to_path_buf());
            return Ok(());
        }
        if self.blocked(&state) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        state.files.insert(path.to_path_buf());
        Ok(())
    }

    fn exists(&self, path: &Path) -> bool {
        let state = self.state.borrow();
        if state.mounted {
            state.mounted_files.contains(path)
        } else {
            state.files.contains(path)
        }
    }

    fn mount_tmpfs(&self, _path: &Path) -> std::io::Result<()> {
        let mut state = self.state.borrow_mut();
        state.mounted = true;
        state.mounted_files.clear();
        Ok(())
    }

    fn umount(&self, _path: &Path) -> std::io::Result<()> {
        let mut state = self.state.borrow_mut();
        state.mounted = false;
        state.mounted_files.clear();
        Ok(())
    }

    fn is_mounted(&self, _path: &Path) -> bool {
        self.state.borrow().mounted
    }

    fn cleanup_tree(&self, _root: &Path) -> std::io::Result<()> {
        let mut state = self.state.borrow_mut();
        state.cleaned = true;
        state.files.clear();
        state.mounted_files.clear();
        state.dirs.clear();
        Ok(())
    }
}

fn run_fake(sys: &FakeSys) -> (u8, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run(sys, &mut out, &mut err).expect("guard run");
    (
        code,
        String::from_utf8(out).expect("utf8 stdout"),
        String::from_utf8(err).expect("utf8 stderr"),
    )
}

#[test]
fn all_four_verdicts_hold_and_cleanup_runs() {
    let sys = FakeSys::new(true);
    let (code, out, err) = run_fake(&sys);
    assert_eq!(code, 0);
    assert!(err.is_empty());
    let expected = "\
1 write while unmounted (immutable empty mount point)          refused, as wanted
2 mkdir while unmounted                                        refused, as wanted
3 write with a volume mounted over it                          works, as wanted
4 write after the unmount                                      refused again, as wanted
";
    assert_eq!(out, expected);
    let state = sys.state.borrow();
    assert!(state.cleaned, "cleanup removes the temporary tree");
    assert!(!state.immutable, "cleanup clears the immutable attribute");
    assert!(!state.mounted, "cleanup unmounts");
}

#[test]
fn a_noop_chattr_fails_the_three_unmounted_checks() {
    let mut sys = FakeSys::new(true);
    sys.chattr_works = false;
    let (code, out, _err) = run_fake(&sys);
    assert_eq!(code, 1);
    assert!(out.contains(
        "1 write while unmounted (immutable empty mount point)          FAIL: written\n"
    ));
    assert!(out.contains(
        "2 mkdir while unmounted                                        FAIL: created\n"
    ));
    assert!(out.contains(
        "3 write with a volume mounted over it                          works, as wanted\n"
    ));
    assert!(out.contains(
        "4 write after the unmount                                      FAIL: written\n"
    ));
}

#[test]
fn a_mount_that_refuses_the_write_fails_check_three() {
    let mut sys = FakeSys::new(true);
    sys.mount_allows_write = false;
    let (code, out, _err) = run_fake(&sys);
    assert_eq!(code, 1);
    assert!(out.contains(
        "3 write with a volume mounted over it                          FAIL: refused\n"
    ));
    assert!(out.contains(
        "4 write after the unmount                                      refused again, as wanted\n"
    ));
}

#[test]
fn not_root_prints_needs_root_and_exits_two_without_touching_the_system() {
    let sys = FakeSys::new(false);
    let (code, out, err) = run_fake(&sys);
    assert_eq!(code, 2);
    assert!(out.is_empty());
    assert_eq!(err, "needs root\n");
    assert_eq!(sys.state.borrow().temp_created, 0);
}
