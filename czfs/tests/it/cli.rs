//! The `czfs plan converge --apply` command line: what a tolerated error prints and the exit status.
//!
//! The stubs are `/bin/sh` scripts that use shell builtins only and sit in a directory placed BEFORE the inherited PATH.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("czfs-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// A stub that appends its own name and arguments to `$CZFS_STUB_LOG`, then exits with the status `body` computes.
fn write_stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    let script = format!("#!/bin/sh\necho \"{name} $*\" >> \"$CZFS_STUB_LOG\"\n{body}\n");
    std::fs::write(&path, script).expect("write stub");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

fn inherited_path(stubs: &Path) -> std::ffi::OsString {
    let mut dirs = vec![stubs.to_path_buf()];
    dirs.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(dirs).expect("PATH")
}

/// Run `czfs plan converge --apply` over the fixtures, with the owner and mode drift of `drifted`, and these stubs.
fn converge_apply(name: &str, stubs: &[(&str, &str)]) -> (Output, Vec<String>) {
    let dir = scratch(name);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("stub dir");
    let log = dir.join("calls.log");

    let mut state = common::state();
    state.paths.get_mut("/tank/media").expect("path").mode = "0755".to_owned();
    let data = state.paths.get_mut("/tank/apps/data").expect("path");
    data.uid = 0;
    data.gid = 0;
    let state_file = dir.join("state.json");
    std::fs::write(
        &state_file,
        serde_json::to_string(&state).expect("state json"),
    )
    .expect("state");
    let decl_file = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/declaration.json");

    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env("PATH", inherited_path(&bin))
        .env("CZFS_STUB_LOG", &log)
        .args(["plan", "converge", "--apply", "--decl"])
        .arg(&decl_file)
        .arg("--state")
        .arg(&state_file);
    let output = common::run_gated(
        || {
            for (stub, body) in stubs {
                write_stub(&bin, stub, body);
            }
        },
        &mut command,
    );
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    (output, calls)
}

fn stderr_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The archive vanished after the walk: its chown fails, the rest of the plan runs, and the pass ends 0.
#[test]
fn a_vanished_path_costs_one_line_a_summary_and_exit_zero() {
    let (output, calls) = converge_apply(
        "vanished",
        &[
            (
                "chown",
                "case \"$*\" in\n  *archive*) echo \"chown: cannot access: No such file or directory\" >&2; exit 1 ;;\nesac\nexit 0",
            ),
            ("chmod", "exit 0"),
            ("zfs", "exit 0"),
        ],
    );
    let lines = stderr_lines(&output);

    assert_eq!(output.status.code(), Some(0), "{lines:?}");
    let skipped: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("czfs: skipped: "))
        .collect();
    assert_eq!(
        skipped.len(),
        1,
        "one line for the one failed chown: {lines:?}"
    );
    assert!(
        skipped[0].contains("No such file or directory"),
        "{skipped:?}"
    );
    assert_eq!(
        lines.last().map(String::as_str),
        Some("czfs: skipped 1 error(s)"),
        "the pass ends with the count: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.starts_with("czfs: applied ")),
        "{lines:?}"
    );
    // the actions after the failed chown still ran, the other root's included
    let after = calls
        .iter()
        .position(|call| call.starts_with("chown") && call.contains("archive"))
        .expect("the failing chown ran");
    assert!(
        calls[after + 1..]
            .iter()
            .any(|call| call == "chmod 2750 /tank/media"),
        "{calls:?}"
    );
    assert!(
        calls[after + 1..]
            .iter()
            .any(|call| call == "chown -h 3002:3002 /tank/apps/data"),
        "{calls:?}"
    );
}

#[test]
fn a_pass_with_nothing_skipped_says_so_and_exits_zero() {
    let (output, _calls) = converge_apply(
        "clean",
        &[("chown", "exit 0"), ("chmod", "exit 0"), ("zfs", "exit 0")],
    );
    let lines = stderr_lines(&output);
    assert_eq!(output.status.code(), Some(0), "{lines:?}");
    assert_eq!(
        lines.last().map(String::as_str),
        Some("czfs: skipped 0 error(s)"),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|line| line.starts_with("czfs: skipped: ")));
}

/// Only the ownership actions are tolerated: a failing `zfs set` still ends the pass with status 1.
#[test]
fn a_failing_zfs_set_still_ends_the_pass_with_status_one() {
    let (output, calls) = converge_apply(
        "zfs",
        &[
            ("zfs", "echo \"zfs: busy\" >&2; exit 1"),
            ("chown", "exit 0"),
            ("chmod", "exit 0"),
        ],
    );
    let lines = stderr_lines(&output);
    assert_eq!(output.status.code(), Some(1), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("czfs: ") && line.contains("busy"))
    );
    assert!(
        calls.iter().all(|call| call.starts_with("zfs")),
        "nothing ran after the failed zfs set: {calls:?}"
    );
}

/// A configuration problem keeps its status: 1 for a missing declaration, 2 for a usage error.
#[test]
fn config_errors_keep_their_codes() {
    let dir = scratch("config");
    let mut missing = Command::new(env!("CARGO_BIN_EXE_czfs"));
    missing
        .args(["plan", "converge", "--decl"])
        .arg(dir.join("absent.json"))
        .arg("--state")
        .arg(dir.join("absent-state.json"));
    let output = common::run_gated(|| {}, &mut missing);
    assert_eq!(output.status.code(), Some(1), "{:?}", stderr_lines(&output));

    let mut usage = Command::new(env!("CARGO_BIN_EXE_czfs"));
    usage.args(["plan", "converge", "--no-such-flag"]);
    let output = common::run_gated(|| {}, &mut usage);
    assert_eq!(output.status.code(), Some(2), "{:?}", stderr_lines(&output));
    std::fs::remove_dir_all(&dir).expect("cleanup");
}
