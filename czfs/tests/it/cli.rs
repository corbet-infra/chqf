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

/// The archive vanished after the walk: its chown fails, the rest of the plan runs, and the pass ends 1: a failed action was not applied.
#[test]
fn a_vanished_path_costs_one_line_and_a_failed_exit() {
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

    assert_eq!(output.status.code(), Some(1), "{lines:?}");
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
    assert!(
        lines.contains(&"czfs: skipped 1 error(s)".to_owned()),
        "{lines:?}"
    );
    let applied = format!("czfs: applied {} action(s)", calls.len() - 1);
    assert!(
        lines.contains(&applied),
        "the failed chown is not counted: {lines:?}"
    );
    assert!(
        lines
            .last()
            .is_some_and(|line| line.contains("1 of ") && line.contains("were not applied")),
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

fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A program the system cannot start is a failed action, named with the reason.
#[test]
fn a_command_that_cannot_start_is_not_applied() {
    let (output, calls) = converge_apply(
        "cannot-start",
        &[
            ("chmod", "exit 0"),
            ("zfs", "exit 0"),
            ("chown", "exit 126"),
        ],
    );
    let lines = stderr_lines(&output);
    assert_eq!(output.status.code(), Some(1), "{lines:?}");
    let chowns = calls
        .iter()
        .filter(|call| call.starts_with("chown"))
        .count();
    assert!(chowns > 0, "{calls:?}");
    assert!(
        lines.contains(&format!("czfs: applied {} action(s)", calls.len() - chowns)),
        "{lines:?}"
    );

    let missing = czfs::plan::CommandRunner;
    let action = czfs::plan::Action::tolerant(["/nonexistent/chown", "-h", "1:1", "/tank"]);
    let error = czfs::plan::Runner::run(&missing, &action).expect_err("it cannot start");
    assert!(
        error.to_string().contains("could not be started"),
        "{error}"
    );
}

/// A sample whose programs cannot run ends with the reason, never with zeros.
#[test]
fn a_zil_sample_without_its_programs_fails_with_the_reason() {
    let dir = std::env::temp_dir().join(format!("czfs-cli-zil-{}", std::process::id()));
    let empty = dir.join("bin");
    let probe = dir.join("probe");
    std::fs::create_dir_all(&empty).expect("empty PATH dir");
    std::fs::create_dir_all(&probe).expect("probe dir");
    let output = Command::new(env!("CARGO_BIN_EXE_czfs"))
        .args([
            "zil-sample",
            "collect",
            "--seconds",
            "1",
            "--pool",
            "tank",
            "--probe-dir",
        ])
        .arg(&probe)
        .args([
            "--metrics-url",
            "http://127.0.0.1:1/metrics",
            "--metrics-service",
            "s",
        ])
        .args(["--journal-unit", "u", "--journal-match", "m"])
        .env("PATH", &empty)
        .output()
        .expect("czfs runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty(), "no sample is printed");
    assert!(stderr.contains("could not be started"), "{stderr}");
    assert_eq!(
        std::fs::read_dir(&probe).expect("probe dir").count(),
        0,
        "the probe directory is gone"
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Live `plan converge` without `--state`: a stub `zfs` on PATH plus a real
/// temp directory for `RealFs` (mode mismatch on purpose). Dry run only:
/// the exact `zfs set` and `chmod` actions are printed, nothing executes.
#[test]
fn live_converge_without_state_plans_drift_without_executing() {
    use std::os::unix::fs::MetadataExt;

    let dir = scratch("live");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("stub dir");
    let log = dir.join("calls.log");

    let data = dir.join("data");
    std::fs::create_dir_all(&data).expect("data dir");
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).expect("data mode");
    let meta = std::fs::metadata(&data).expect("data meta");

    let decl = serde_json::json!({
        "classes": {
            "appdata": {
                "recordsize": "32K",
                "compression": "zstd",
                "properties": { "atime": "off" }
            }
        },
        "datasets": {
            "tank/example": { "class": "appdata" }
        },
        "reconciler": {
            "leaves": {
                data.display().to_string(): {
                    "uid": meta.uid(),
                    "gid": meta.gid(),
                    "mode": "0700"
                }
            }
        }
    });
    let decl_file = dir.join("decl.json");
    std::fs::write(&decl_file, decl.to_string()).expect("decl");

    // One dataset agreeing on compression/atime, drifting on recordsize
    // (inherited, wrong size) so exactly one `zfs set` is planned.
    let zfs_json = dir.join("zfs-get.json");
    std::fs::write(
        &zfs_json,
        serde_json::json!({
            "datasets": {
                "tank/example": {
                    "properties": {
                        "recordsize": { "value": "128K", "source": "inherited from tank" },
                        "compression": { "value": "zstd", "source": "local" },
                        "atime": { "value": "off", "source": "local" }
                    }
                }
            }
        })
        .to_string(),
    )
    .expect("zfs json");

    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env("PATH", inherited_path(&bin))
        .env("CZFS_STUB_LOG", &log)
        .env("CZFS_STUB_ZFS_JSON", &zfs_json)
        .args(["plan", "converge", "--decl"])
        .arg(&decl_file);
    let output = common::run_gated(
        || {
            write_stub(
                &bin,
                "zfs",
                "case \"$*\" in\n  *get*) cat \"$CZFS_STUB_ZFS_JSON\" ;;\n  *) exit 0 ;;\nesac",
            );
            write_stub(&bin, "chmod", "exit 0");
            write_stub(&bin, "chown", "exit 0");
        },
        &mut command,
    );

    let stdout = stdout_lines(&output);
    let calls: Vec<String> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    std::fs::remove_dir_all(&dir).expect("cleanup");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        stdout
            .iter()
            .any(|line| line == "zfs set recordsize=32K tank/example"),
        "exact zfs set planned: {stdout:?}"
    );
    assert!(
        stdout
            .iter()
            .any(|line| line.contains("chmod 0700") && line.contains("data")),
        "exact chmod planned: {stdout:?}"
    );
    assert!(
        calls.iter().any(|call| call.contains("get")),
        "stub zfs was queried: {calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.contains("set")),
        "dry run executes no zfs set: {calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.starts_with("chmod")),
        "dry run executes no chmod: {calls:?}"
    );
}

fn run_layout(name: &str, decl_json: &str) -> Output {
    let dir = scratch(name);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("stub dir");
    let log = dir.join("calls.log");
    let decl_file = dir.join("layout.json");
    std::fs::write(&decl_file, decl_json).expect("layout decl");

    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env("PATH", inherited_path(&bin))
        .env("CZFS_STUB_LOG", &log)
        .env_remove("NIXSTORAGE_LAYOUT_VERIFY_CONFIG")
        .args(["layout", "verify", "--decl"])
        .arg(&decl_file);
    let output = common::run_gated(|| {}, &mut command);
    std::fs::remove_dir_all(&dir).expect("cleanup");
    output
}

#[test]
fn layout_verify_empty_targets_skips_and_exits_zero() {
    let output = run_layout("layout-empty", r#"{"targets":{}}"#);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        stdout_text(&output).contains("SKIP"),
        "{}",
        stdout_text(&output)
    );
    assert!(
        stderr_text(&output).contains("layout.verified"),
        "{}",
        stderr_text(&output)
    );
}

#[test]
fn layout_verify_via_env_var_skips_and_exits_zero() {
    let dir = scratch("layout-env");
    let decl_file = dir.join("layout.json");
    std::fs::write(&decl_file, r#"{"targets":{}}"#).expect("layout decl");
    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env_remove("NIXSTORAGE_LAYOUT_VERIFY_CONFIG")
        .env("NIXSTORAGE_LAYOUT_VERIFY_CONFIG", &decl_file)
        .args(["layout", "verify"]);
    let output = common::run_gated(|| {}, &mut command);
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout_text(&output).contains("SKIP"));
    assert!(stderr_text(&output).contains("layout.verified"));
}

#[test]
fn layout_verify_invalid_device_prefix_fails_and_exits_one() {
    let output = run_layout(
        "layout-bad",
        r#"{"targets":{"bad":{"device":"/dev/sdz","partitions":[]}}}"#,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout_text(&output).contains("FAIL"),
        "{}",
        stdout_text(&output)
    );
    assert!(
        stderr_text(&output).contains("layout.drift"),
        "{}",
        stderr_text(&output)
    );
}

#[test]
fn layout_verify_absent_device_skips_and_exits_zero() {
    let output = run_layout(
        "layout-absent",
        r#"{"targets":{"missing":{"device":"/dev/disk/by-id/nonexistent-synthetic-test-dev","partitions":[]}}}"#,
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(
        stdout_text(&output).contains("SKIP"),
        "{}",
        stdout_text(&output)
    );
    assert!(
        stdout_text(&output).contains("device not attached"),
        "{}",
        stdout_text(&output)
    );
}

#[test]
fn layout_verify_sfdisk_flag_is_accepted_without_invoking_stub_for_absent_device() {
    // The absent `/dev/disk/by-*` device is skipped before `sfdisk` runs, so
    // pointing `--sfdisk` at a stub that would fail still exits 0 and the
    // stub is never called. This covers the flag wiring without real `/dev`.
    let dir = scratch("layout-sfdisk");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("stub dir");
    let log = dir.join("calls.log");
    let decl_file = dir.join("layout.json");
    std::fs::write(
        &decl_file,
        r#"{"targets":{"missing":{"device":"/dev/disk/by-id/nonexistent-synthetic-test-dev","partitions":[]}}}"#,
    )
    .expect("layout decl");
    let sfdisk_stub = bin.join("sfdisk");
    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env("PATH", inherited_path(&bin))
        .env("CZFS_STUB_LOG", &log)
        .env_remove("NIXSTORAGE_LAYOUT_VERIFY_CONFIG")
        .args(["layout", "verify", "--decl"])
        .arg(&decl_file)
        .arg("--sfdisk")
        .arg(&sfdisk_stub);
    let output = common::run_gated(
        || {
            write_stub(&bin, "sfdisk", "exit 1");
        },
        &mut command,
    );
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(stdout_text(&output).contains("SKIP"));
    assert!(
        calls.is_empty(),
        "stub sfdisk must not run for an absent device: {calls:?}"
    );
}
