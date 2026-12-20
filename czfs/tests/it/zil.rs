//! ZIL sample report and collection tests: synthetic fixtures only, no pool
//! or node.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use czfs::zil::{Collected, Group, KstatRow, parse_kstat, parse_metrics, report};

use crate::common;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/zil")
}

fn groups() -> Vec<Group> {
    [
        "other",
        "group-alpha=example-pool/apps/alpha",
        "group-beta=example-pool/apps/beta",
        "group-beta-wal=example-pool/apps/beta/wal",
        "group-gamma=example-pool/apps/gamma",
        "group-delta=example-pool/apps/delta",
    ]
    .iter()
    .map(|spec| Group::parse(spec).expect("group"))
    .collect()
}

fn read_objsets(dir: &Path) -> Vec<KstatRow> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture directory")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("objset-"))
        })
        .collect();
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    paths
        .into_iter()
        .map(|path| parse_kstat(&fs::read_to_string(&path).expect("kstat fixture")).expect("row"))
        .collect()
}

fn case(name: &str) -> Collected {
    let dir = fixtures().join(name);
    let io = fs::read_to_string(fixtures().join("io.txt")).expect("io fixture");
    let io_last_line = io.lines().last().unwrap_or("").to_owned();
    Collected {
        seconds: 10,
        pool: "example-pool".to_owned(),
        groups: groups(),
        metrics_service: "metrics".to_owned(),
        metrics_url: "http://metrics.example/metrics".to_owned(),
        journal_unit: "example-unit".to_owned(),
        journal_match: "slow sync".to_owned(),
        before: read_objsets(&dir.join("before")),
        after: read_objsets(&dir.join("after")),
        metrics_before: parse_metrics(
            &fs::read_to_string(fixtures().join("metrics_before.txt")).expect("metrics before"),
        ),
        metrics_after: parse_metrics(
            &fs::read_to_string(fixtures().join("metrics_after.txt")).expect("metrics after"),
        ),
        io_last_line,
        probes: vec![111, 222, 333],
        journal_last_hour: 7,
        journal_last_day: 42,
    }
}

#[test]
fn report_matches_the_expected_output_on_every_fixture() {
    for name in ["main", "empty", "absent_first", "zero_delta", "other_only"] {
        let expected = fs::read_to_string(fixtures().join(format!("{name}.expected")))
            .expect("expected fixture");
        assert_eq!(
            report(&case(name)).expect("report"),
            expected,
            "case {name}"
        );
    }
}

#[test]
fn report_handles_absent_metrics_and_write_fields() {
    let collected = Collected {
        seconds: 10,
        pool: "example-pool".to_owned(),
        groups: Vec::new(),
        metrics_service: "metrics".to_owned(),
        metrics_url: "http://metrics.example:9000/metrics".to_owned(),
        journal_unit: "example-unit".to_owned(),
        journal_match: "slow sync".to_owned(),
        before: Vec::new(),
        after: Vec::new(),
        metrics_before: Default::default(),
        metrics_after: Default::default(),
        io_last_line: String::new(),
        probes: Vec::new(),
        journal_last_hour: 0,
        journal_last_day: 0,
    };
    let text = report(&collected).expect("report");
    assert!(
        text.contains(
            "metrics over the interval (its own histograms on metrics.example:9000):\n\n"
        )
    );
    assert!(text.contains("  total 0.00 ms, disk 0.00 ms, sync queue 0.00 ms; write ops/s \n"));
    assert!(text.ends_with(
        "microseconds per write (3 probes):\n\nmetrics 'slow sync' lines in the example-unit journal: last 1 h 0, last 24 h 0\n"
    ));
}

#[test]
fn top_datasets_sort_by_the_printed_rate_then_the_line() {
    let collected = Collected {
        seconds: 1000,
        pool: "example-pool".to_owned(),
        groups: vec![Group::parse("other").expect("group")],
        metrics_service: "metrics".to_owned(),
        metrics_url: "http://metrics.example/metrics".to_owned(),
        journal_unit: "example-unit".to_owned(),
        journal_match: "slow sync".to_owned(),
        before: vec![
            KstatRow {
                dataset: "example-pool/a".to_owned(),
                writes: 0,
                nwritten: 0,
                zil_commit_count: 0,
            },
            KstatRow {
                dataset: "example-pool/z".to_owned(),
                writes: 0,
                nwritten: 0,
                zil_commit_count: 0,
            },
        ],
        after: vec![
            KstatRow {
                dataset: "example-pool/a".to_owned(),
                writes: 0,
                nwritten: 0,
                zil_commit_count: 24,
            },
            KstatRow {
                dataset: "example-pool/z".to_owned(),
                writes: 0,
                nwritten: 0,
                zil_commit_count: 16,
            },
        ],
        metrics_before: Default::default(),
        metrics_after: Default::default(),
        io_last_line: String::new(),
        probes: Vec::new(),
        journal_last_hour: 0,
        journal_last_day: 0,
    };
    let text = report(&collected).expect("report");
    assert!(
        text.contains(
            "top datasets by ZIL commits/s:\n      0.02  example-pool/z\n      0.02  example-pool/a\n"
        ),
        "{text}"
    );
}

#[test]
fn an_empty_first_snapshot_prints_no_rows_like_the_old_awk() {
    let mut collected = case("empty");
    collected.after = vec![KstatRow {
        dataset: "example-pool/apps/alpha/item".to_owned(),
        writes: 10,
        nwritten: 10_485_760,
        zil_commit_count: 10,
    }];
    let text = report(&collected).expect("report");
    assert!(!text.contains("example-pool/apps/alpha/item"));
    assert!(
        text.lines()
            .any(|line| line.starts_with("POOL TOTAL")
                && line.ends_with("0.00       0.00        0.0"))
    );
}

#[test]
fn report_refuses_zero_seconds() {
    let mut collected = case("main");
    collected.seconds = 0;
    assert!(report(&collected).is_err());
}

#[cfg(unix)]
fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).expect("write stub");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

#[cfg(unix)]
fn tool_on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{name} is not on PATH"))
}

#[cfg(unix)]
fn install_stubs(stubs: &Path) {
    fs::create_dir_all(stubs).expect("stubs dir");
    write_executable(
        &stubs.join("zpool"),
        "#!/bin/sh\nprintf 'example-pool 1 2 3 4 5 6 7 8 9 10 11 12\\npool 1 2 3 45 6 7 8 2500000 9 1500000 10 1100000\\n'\n",
    );
    write_executable(
        &stubs.join("curl"),
        "#!/bin/sh\nprintf 'etcd_disk_wal_fsync_duration_seconds_sum 1.5\\netcd_disk_wal_fsync_duration_seconds_count 100\\netcd_disk_backend_commit_duration_seconds_sum 2.4\\netcd_disk_backend_commit_duration_seconds_count 50\\n'\n",
    );
    write_executable(&stubs.join("dd"), "#!/bin/sh\nexit 0\n");
    write_executable(
        &stubs.join("journalctl"),
        "#!/bin/sh\ncase \" $* \" in\n  *\" -1h \"*) printf 'slow sync\\n' ;;\n  *) printf 'slow sync\\nslow sync\\n' ;;\nesac\n",
    );
}

#[cfg(unix)]
fn collect_command(stubs: &Path, probe_dir: &Path, kstat_root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
    command
        .env("PATH", stubs)
        .args([
            "zil-sample",
            "collect",
            "--seconds",
            "1",
            "--pool",
            "example-pool",
        ])
        .arg("--probe-dir")
        .arg(probe_dir)
        .arg("--kstat-root")
        .arg(kstat_root)
        .args([
            "--metrics-url",
            "http://metrics.example/metrics",
            "--metrics-service",
            "metrics",
            "--journal-unit",
            "example-unit",
            "--journal-match",
            "slow sync",
            "--group",
            "other",
            "--group",
            "group-alpha=example-pool/apps/alpha",
        ]);
    command
}

#[cfg(unix)]
#[test]
fn collect_reads_fixtures_through_stubs_and_keeps_sibling_files() {
    let root = std::env::temp_dir().join(format!("czfs-zil-collect-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let stubs = root.join("bin");
    let kstat_root = root.join("kstat");
    let probe_dir = root.join("probe");
    let pool_dir = kstat_root.join("example-pool");
    fs::create_dir_all(&pool_dir).expect("kstat dir");
    fs::create_dir_all(probe_dir.join("sub")).expect("probe dir");
    fs::write(probe_dir.join("keepme"), "keep me\n").expect("sibling file");
    fs::write(probe_dir.join("sub/f"), "nested\n").expect("nested sibling");
    let fixture = fixtures().join("main/before/objset-0x1");
    fs::copy(&fixture, pool_dir.join("objset-0x1")).expect("copy kstat");

    let output = common::run_gated(
        || install_stubs(&stubs),
        &mut collect_command(&stubs, &probe_dir, &kstat_root),
    );
    assert!(
        output.status.success(),
        "collect failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let collected: Collected =
        serde_json::from_slice(&output.stdout).expect("collect prints one JSON object");
    assert_eq!(collected.seconds, 1);
    assert_eq!(collected.pool, "example-pool");
    assert_eq!(collected.groups, {
        let mut expected = groups();
        expected.truncate(2);
        expected
    });
    assert_eq!(collected.before, collected.after);
    assert_eq!(collected.before.len(), 1);
    assert_eq!(collected.metrics_before.len(), 4);
    assert_eq!(collected.probes.len(), 3);
    assert_eq!(collected.journal_last_hour, 1);
    assert_eq!(collected.journal_last_day, 2);
    assert!(collected.io_last_line.contains("2500000"));

    assert!(probe_dir.is_dir(), "the given probe directory remains");
    assert_eq!(
        fs::read_to_string(probe_dir.join("keepme")).expect("keepme"),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(probe_dir.join("sub/f")).expect("sub/f"),
        "nested\n"
    );
    let mut names: Vec<String> = fs::read_dir(&probe_dir)
        .expect("probe dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["keepme", "sub"],
        "no probe subdirectory is left"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn failed_collect_keeps_sibling_files_and_never_removes_the_probe_dir() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("czfs-zil-collect-fail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let stubs = root.join("bin");
    let kstat_root = root.join("kstat");
    let probe_dir = root.join("probe");
    fs::create_dir_all(&kstat_root).expect("kstat dir");
    fs::create_dir_all(probe_dir.join("sub")).expect("probe dir");
    fs::write(probe_dir.join("keepme"), "keep me\n").expect("sibling file");
    fs::write(probe_dir.join("sub/f"), "nested\n").expect("nested sibling");
    fs::set_permissions(&probe_dir, fs::Permissions::from_mode(0o555)).expect("chmod");

    let output = common::run_gated(
        || install_stubs(&stubs),
        &mut collect_command(&stubs, &probe_dir, &kstat_root),
    );
    fs::set_permissions(&probe_dir, fs::Permissions::from_mode(0o755)).expect("chmod back");
    assert!(
        !output.status.success(),
        "collect must fail on a read-only probe dir"
    );
    assert_eq!(
        fs::read_to_string(probe_dir.join("keepme")).expect("keepme"),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(probe_dir.join("sub/f")).expect("sub/f"),
        "nested\n"
    );
    assert!(probe_dir.is_dir());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn signals_during_probe_remove_only_the_probe_subdir_and_exit_128_plus_signal() {
    let root = std::env::temp_dir().join(format!("czfs-zil-signal-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let stubs = root.join("bin");
    let kstat_root = root.join("kstat");
    let probe_dir = root.join("probe");
    let marker = root.join("dd.started");
    fs::create_dir_all(kstat_root.join("example-pool")).expect("kstat dir");
    fs::create_dir_all(probe_dir.join("sub")).expect("probe dir");
    let sleep = tool_on_path("sleep");
    let mut write_stubs = Some(|| {
        install_stubs(&stubs);
        write_executable(
            &stubs.join("dd"),
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$$\" > \"$MARKER\"\nexec '{}' 5\n",
                sleep.display()
            ),
        );
    });
    fs::write(probe_dir.join("keepme"), "keep me\n").expect("sibling file");
    fs::write(probe_dir.join("sub/f"), "nested\n").expect("nested sibling");

    for (signal, expected) in [("TERM", 143), ("INT", 130), ("HUP", 129)] {
        let _ = fs::remove_file(&marker);
        let child = common::spawn_gated(
            || write_stubs.take().map_or((), |write| write()),
            collect_command(&stubs, &probe_dir, &kstat_root)
                .env("MARKER", &marker)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
        let child_pid = child.id();
        let mut waited = 0;
        while !marker.exists() {
            assert!(waited < 100, "dd stub did not start for {signal}");
            std::thread::sleep(std::time::Duration::from_millis(50));
            waited += 1;
        }
        let kill_status = common::run_gated(
            || {},
            Command::new("kill").args([format!("-{signal}"), child_pid.to_string()]),
        )
        .status;
        assert!(kill_status.success(), "kill -{signal} failed");
        let status = child.wait_with_output().expect("wait collect");
        assert_eq!(status.status.code(), Some(expected), "signal {signal}");

        assert!(probe_dir.is_dir(), "given probe directory remains");
        assert_eq!(
            fs::read_to_string(probe_dir.join("keepme")).expect("keepme"),
            "keep me\n"
        );
        assert_eq!(
            fs::read_to_string(probe_dir.join("sub/f")).expect("sub/f"),
            "nested\n"
        );
        let mut names: Vec<String> = fs::read_dir(&probe_dir)
            .expect("probe dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["keepme", "sub"],
            "probe subdirectory removed after {signal}"
        );
        if let Ok(pid) = fs::read_to_string(&marker) {
            let _ = common::run_gated(|| {}, Command::new("kill").args(["-KILL", pid.trim()]));
        }
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn collect_refuses_a_probe_dir_that_is_missing_a_file_or_root() {
    let root = std::env::temp_dir().join(format!("czfs-zil-probe-bad-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("temp dir");
    let file = root.join("plain-file");
    fs::write(&file, "x").expect("file");
    let missing = root.join("missing");
    for probe in [&missing, &file, Path::new("/")] {
        let output = common::run_gated(
            || {},
            Command::new(env!("CARGO_BIN_EXE_czfs"))
                .args([
                    "zil-sample",
                    "collect",
                    "--seconds",
                    "1",
                    "--pool",
                    "example-pool",
                    "--kstat-root",
                    "/nonexistent",
                    "--metrics-url",
                    "http://metrics.example/metrics",
                    "--metrics-service",
                    "metrics",
                    "--journal-unit",
                    "example-unit",
                    "--journal-match",
                    "slow sync",
                ])
                .arg("--probe-dir")
                .arg(probe),
        );
        assert!(
            !output.status.success(),
            "probe dir {} must be refused",
            probe.display()
        );
    }
    assert!(!missing.exists(), "a missing probe dir is not created");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn seconds_validation_matches_the_old_acceptance_and_exit_codes() {
    let root = std::env::temp_dir().join(format!("czfs-zil-seconds-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("temp dir");
    let probe = root.join("probe");
    fs::create_dir_all(&probe).expect("probe dir");
    let base = |seconds: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_czfs"));
        command.args(["zil-sample", "collect", "--pool", "example-pool"]);
        command.arg("--seconds").arg(seconds);
        command.arg("--probe-dir").arg(&probe).args([
            "--kstat-root",
            "/nonexistent",
            "--metrics-url",
            "http://metrics.example/metrics",
            "--metrics-service",
            "metrics",
            "--journal-unit",
            "example-unit",
            "--journal-match",
            "slow sync",
        ]);
        command
    };
    for (seconds, expected) in [
        ("0", 2),
        ("00", 2),
        ("-5", 1),
        ("+5", 1),
        ("abc", 1),
        ("1.5", 1),
    ] {
        let output = common::run_gated(|| {}, &mut base(seconds));
        assert_eq!(
            output.status.code(),
            Some(expected),
            "collect --seconds {seconds}"
        );
    }
    let mut collected = case("main");
    collected.seconds = 0;
    let json = root.join("zero.json");
    fs::write(&json, serde_json::to_string(&collected).expect("json")).expect("write json");
    let output = common::run_gated(
        || {},
        Command::new(env!("CARGO_BIN_EXE_czfs"))
            .args(["zil-sample", "report", "--input"])
            .arg(&json),
    );
    assert_eq!(output.status.code(), Some(2));
    for (seconds, expected) in [("0", 2), ("-5", 1), ("+5", 1), ("abc", 1)] {
        let output = common::run_gated(
            || {},
            Command::new(env!("CARGO_BIN_EXE_czfs"))
                .args([
                    "zil-sample",
                    "run",
                    "example-node",
                    seconds,
                    "--ssh",
                    "false",
                    "--pool",
                    "example-pool",
                ])
                .arg("--probe-dir")
                .arg(&probe)
                .args([
                    "--metrics-url",
                    "http://metrics.example/metrics",
                    "--metrics-service",
                    "metrics",
                    "--journal-unit",
                    "example-unit",
                    "--journal-match",
                    "slow sync",
                ]),
        );
        assert_eq!(
            output.status.code(),
            Some(expected),
            "run seconds {seconds}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn run_prints_the_header_and_report_from_the_ssh_command() {
    let root = std::env::temp_dir().join(format!("czfs-zil-run-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("temp dir");
    let json = root.join("collected.json");
    let collected = case("main");
    fs::write(&json, serde_json::to_string(&collected).expect("json")).expect("write json");
    let received = root.join("stdin.bin");
    let args_log = root.join("args.txt");
    let ssh = root.join("fake-ssh.sh");
    let output = common::run_gated(
        || {
            write_executable(
                &ssh,
                &format!(
                    "#!/bin/sh\ncat > '{}'\nprintf '%s\\n%s\\n' \"$1\" \"$2\" > '{}'\ncat '{}'\n",
                    received.display(),
                    args_log.display(),
                    json.display()
                ),
            );
        },
        Command::new(env!("CARGO_BIN_EXE_czfs"))
            .args(["zil-sample", "run", "example-node", "5", "--ssh"])
            .arg(&ssh)
            .args([
                "--pool",
                "example-pool",
                "--probe-dir",
                "/example-pool/scratch",
                "--metrics-url",
                "http://metrics.example/metrics",
                "--metrics-service",
                "metrics",
                "--journal-unit",
                "example-unit",
                "--journal-match",
                "slow sync",
                "--group",
                "other",
                "--group",
                "group-alpha=example-pool/apps/alpha",
            ]),
    );
    assert!(
        output.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let header = lines.next().expect("header line");
    assert!(header.starts_with("### example-node "), "header: {header}");
    let body: String = stdout[header.len() + 1..].to_owned();
    assert_eq!(body, report(&collected).expect("report"));
    assert!(fs::metadata(&received).expect("stdin captured").len() > 0);
    let args = fs::read_to_string(&args_log).expect("args log");
    assert!(args.starts_with("example-node\n"));
    assert!(args.contains("--seconds 5"));
    assert!(args.contains("--pool example-pool"));
    assert!(args.contains("--probe-dir /example-pool/scratch"));
    assert!(args.contains("--metrics-url http://metrics.example/metrics"));
    assert!(args.contains("--metrics-service metrics"));
    assert!(args.contains("--journal-unit example-unit"));
    assert!(args.contains("--journal-match 'slow sync'"));
    assert!(args.contains("--group other="));
    assert!(args.contains("--group group-alpha=example-pool/apps/alpha"));
    let _ = fs::remove_dir_all(&root);
}
