// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `reconcile-s3`: make the users and bucket owners of a VersityGW match a
//! JSON list. This is the Rust replacement of `cvgw-reconcile`, meant as a
//! container postStart hook. Entries are independent: a failure is logged
//! and the next entry is tried. The run ends 1 if an entry failed or the
//! admin endpoint never answered, and 2 before any reconciliation if its
//! own invocation is broken (bad JSON, missing root credential, bad
//! `CVGW_WAIT`). A hook that must not fail its pod ignores the status.
//! Credentials come from the environment variables named in the list,
//! never from the file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One entry of the JSON list: the bucket and the environment variables
/// holding its owner's access key and secret key.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct BucketEntry {
    pub bucket: String,
    pub access_env: String,
    pub secret_env: String,
}

/// Anything that can run `versitygw admin <args...>`. The reconcile loop
/// only sees this trait, so tests inject a scripted fake.
pub trait AdminRunner {
    /// True when `versitygw admin <args...>` exits 0.
    fn admin(&mut self, args: &[&str]) -> bool;
}

/// The real runner: `versitygw admin ...` with the root credential in
/// `ADMIN_ACCESS_KEY` / `ADMIN_SECRET_KEY` and the endpoint in
/// `ADMIN_ENDPOINT_URL`, all in the child environment only. The child's
/// output is discarded, so no credential reaches stdout or stderr here.
pub struct RealAdminRunner {
    pub binary: PathBuf,
    access: String,
    secret: String,
    endpoint: String,
}

impl RealAdminRunner {
    pub fn new(binary: PathBuf, access: String, secret: String, endpoint: String) -> Self {
        Self {
            binary,
            access,
            secret,
            endpoint,
        }
    }
}

impl AdminRunner for RealAdminRunner {
    fn admin(&mut self, args: &[&str]) -> bool {
        Command::new(&self.binary)
            .arg("admin")
            .args(args)
            .env("ADMIN_ACCESS_KEY", &self.access)
            .env("ADMIN_SECRET_KEY", &self.secret)
            .env("ADMIN_ENDPOINT_URL", &self.endpoint)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .inspect_err(|e| eprintln!("cannot run {}: {e}", self.binary.display()))
            .is_ok_and(|s| s.success())
    }
}

/// Production log sink: append to PID 1's stderr when writable (the
/// postStart hook's own stderr may be a closed pipe, exactly like the
/// shell's `log`), falling back to our stderr.
fn log_line(msg: &str) {
    let line = format!("cvgw reconcile: {msg}\n");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .append(true)
        .open("/proc/1/fd/2")
        && f.write_all(line.as_bytes()).is_ok()
    {
        return;
    }
    eprint!("{line}");
}

/// Load the JSON bucket list; any unreadable or invalid file is an error
/// the caller reports with exit 2.
pub fn load_entries(path: &Path) -> Result<Vec<BucketEntry>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `CVGW_WAIT`: unset or empty means 30, anything that is not a
/// non-negative integer is an error.
fn parse_wait(value: Option<String>) -> Result<u64, String> {
    match value {
        None => Ok(30),
        Some(v) if v.is_empty() => Ok(30),
        Some(v) => v
            .trim()
            .parse::<u64>()
            .map_err(|_| format!("CVGW_WAIT is not an integer: {v}")),
    }
}

/// The reconcile loop, with every side effect injected: `env_lookup`
/// resolves the per-entry key variables, `runner` runs the admin
/// commands, `sleep` waits one second between readiness polls and
/// `log_fn` receives one message at a time (without the
/// `cvgw reconcile: ` prefix). Every entry is tried; the result is 1 if
/// one failed or the admin endpoint never answered, else 0. A hook that
/// must not fail its pod ignores that status itself.
pub fn run_reconcile<R, S, E, L>(
    entries: &[BucketEntry],
    env_lookup: E,
    runner: &mut R,
    sleep: &mut S,
    wait_secs: u64,
    log_fn: &mut L,
) -> i32
where
    R: AdminRunner,
    S: FnMut(u64),
    E: Fn(&str) -> Option<String>,
    L: FnMut(&str),
{
    let mut ready = false;
    let mut i = 0;
    while i < wait_secs {
        if runner.admin(&["list-users"]) {
            ready = true;
            break;
        }
        i += 1;
        sleep(1);
    }
    if !ready {
        log_fn("FAILED the admin endpoint did not answer; no identity reconciled");
        return 1;
    }

    let mut failed = false;
    for entry in entries {
        let access = env_lookup(&entry.access_env).filter(|v| !v.is_empty());
        let secret = env_lookup(&entry.secret_env).filter(|v| !v.is_empty());
        let (access, secret) = match (access, secret) {
            (Some(a), Some(s)) => (a, s),
            _ => {
                log_fn(&format!(
                    "FAILED {}: {} or {} is not set",
                    entry.bucket, entry.access_env, entry.secret_env
                ));
                failed = true;
                continue;
            }
        };
        // The user (created, else updated to the same values) owns the
        // bucket (created, else taken over). A user that cannot be
        // created or updated stops this entry: no bucket call is made.
        let user_ok = runner.admin(&[
            "create-user",
            "--access",
            &access,
            "--secret",
            &secret,
            "--role",
            "user",
        ]) || runner.admin(&[
            "update-user",
            "--access",
            &access,
            "--secret",
            &secret,
            "--role",
            "user",
        ]);
        if !user_ok {
            log_fn(&format!("FAILED {}", entry.bucket));
            failed = true;
            continue;
        }
        let bucket_ok = runner.admin(&[
            "create-bucket",
            "--bucket",
            &entry.bucket,
            "--owner",
            &access,
        ]) || runner.admin(&[
            "change-bucket-owner",
            "--bucket",
            &entry.bucket,
            "--owner",
            &access,
        ]);
        if !bucket_ok {
            log_fn(&format!("FAILED {}", entry.bucket));
            failed = true;
            continue;
        }
    }

    log_fn("done (failures, if any, are listed above)");
    i32::from(failed)
}

/// CLI entry with an injectable environment lookup (production passes
/// `std::env::var`). Broken invocation — missing root credential,
/// invalid `CVGW_WAIT`, unreadable or invalid JSON — exits 2 before any
/// reconciliation, matching the shell's `set -eu` and parse failures.
pub fn run_cli_with(
    buckets: &Path,
    versitygw: &Path,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> i32 {
    let root_access = match env_lookup("ROOT_ACCESS_KEY").filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            eprintln!("ROOT_ACCESS_KEY is not set");
            return 2;
        }
    };
    let root_secret = match env_lookup("ROOT_SECRET_KEY").filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            eprintln!("ROOT_SECRET_KEY is not set");
            return 2;
        }
    };
    let endpoint = env_lookup("ADMIN_ENDPOINT_URL")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:7071".to_owned());
    let entries = match load_entries(buckets) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let wait_secs = match parse_wait(env_lookup("CVGW_WAIT")) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let mut runner =
        RealAdminRunner::new(versitygw.to_path_buf(), root_access, root_secret, endpoint);
    let mut sleep = |secs: u64| {
        if secs > 0 {
            std::thread::sleep(std::time::Duration::from_secs(secs));
        }
    };
    run_reconcile(
        &entries,
        |name| env_lookup(name),
        &mut runner,
        &mut sleep,
        wait_secs,
        &mut log_line,
    )
}

/// CLI entrypoint with the real process environment.
pub fn run_cli(buckets: &Path, versitygw: &Path) -> i32 {
    run_cli_with(buckets, versitygw, &|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};

    /// A fake `versitygw admin`: records every call as one space-joined
    /// line (like the shell test's `$*` log) and fails the calls its
    /// script says to fail.
    #[derive(Default)]
    struct FakeAdmin {
        calls: Vec<String>,
        list_users: VecDeque<bool>,
        fail_create_user_for: Vec<String>,
        fail_update_user_for: Vec<String>,
        fail_create_bucket: bool,
    }

    impl AdminRunner for FakeAdmin {
        fn admin(&mut self, args: &[&str]) -> bool {
            self.calls.push(args.join(" "));
            let has = |needle: &str| args.contains(&needle);
            if args[0] == "list-users" {
                return self.list_users.pop_front().unwrap_or(true);
            }
            if args[0] == "create-user" && self.fail_create_user_for.iter().any(|a| has(a)) {
                return false;
            }
            if args[0] == "update-user" && self.fail_update_user_for.iter().any(|a| has(a)) {
                return false;
            }
            if args[0] == "create-bucket" && self.fail_create_bucket {
                return false;
            }
            true
        }
    }

    fn entry(bucket: &str, access_env: &str, secret_env: &str) -> BucketEntry {
        BucketEntry {
            bucket: bucket.to_owned(),
            access_env: access_env.to_owned(),
            secret_env: secret_env.to_owned(),
        }
    }

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    fn run(
        entries: &[BucketEntry],
        env: &impl Fn(&str) -> Option<String>,
        runner: &mut FakeAdmin,
        wait_secs: u64,
    ) -> (i32, Vec<String>, Vec<u64>) {
        let mut logs: Vec<String> = Vec::new();
        let mut sleeps: Vec<u64> = Vec::new();
        let code = run_reconcile(
            entries,
            env,
            runner,
            &mut |s| sleeps.push(s),
            wait_secs,
            &mut |msg| logs.push(msg.to_owned()),
        );
        (code, logs, sleeps)
    }

    // The exact scenario of cvgw/tests/run.sh: b1's user cannot be
    // created or updated (so no bucket call for b1), b2's bucket cannot
    // be created (so it is taken over), b3's variables are empty.
    // Synthetic values only; nothing secret-shaped.
    #[test]
    fn three_entry_scenario_matches_the_shell_test() {
        let entries = [
            entry("b1", "A1", "S1"),
            entry("b2", "A2", "S2"),
            entry("b3", "A3", "S3"),
        ];
        let env = env_of(&[
            ("A1", "bad"),
            ("S1", "pw-a"),
            ("A2", "ok2"),
            ("S2", "pw-b"),
            ("A3", ""),
            ("S3", ""),
        ]);
        let mut runner = FakeAdmin {
            fail_create_user_for: vec!["bad".to_owned()],
            fail_update_user_for: vec!["bad".to_owned()],
            fail_create_bucket: true,
            ..Default::default()
        };
        let (code, logs, _sleeps) = run(&entries, &env, &mut runner, 30);
        assert_eq!(code, 1);
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c == "create-user --access bad --secret pw-a --role user"),
            "calls: {:?}",
            runner.calls
        );
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c == "update-user --access bad --secret pw-a --role user"),
            "calls: {:?}",
            runner.calls
        );
        assert!(
            !runner.calls.iter().any(|c| c.contains("--bucket b1")),
            "b1 must stop at the user, calls: {:?}",
            runner.calls
        );
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c == "change-bucket-owner --bucket b2 --owner ok2"),
            "b2 must be taken over, calls: {:?}",
            runner.calls
        );
        assert!(logs.iter().any(|l| l == "FAILED b1"), "logs: {logs:?}");
        assert!(
            logs.iter().any(|l| l == "FAILED b3: A3 or S3 is not set"),
            "logs: {logs:?}"
        );
        assert_eq!(
            logs.last().map(String::as_str),
            Some("done (failures, if any, are listed above)")
        );
    }

    #[test]
    fn update_user_fallback_then_create_bucket() {
        let entries = [entry("b1", "A1", "S1")];
        let env = env_of(&[("A1", "user-a"), ("S1", "pw-a")]);
        let mut runner = FakeAdmin {
            fail_create_user_for: vec!["user-a".to_owned()],
            ..Default::default()
        };
        let (code, logs, _sleeps) = run(&entries, &env, &mut runner, 30);
        assert_eq!(code, 0);
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c == "update-user --access user-a --secret pw-a --role user"),
            "calls: {:?}",
            runner.calls
        );
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c == "create-bucket --bucket b1 --owner user-a"),
            "calls: {:?}",
            runner.calls
        );
        assert!(
            !logs.iter().any(|l| l.starts_with("FAILED")),
            "logs: {logs:?}"
        );
    }

    #[test]
    fn admin_endpoint_never_answers() {
        let entries = [entry("b1", "A1", "S1")];
        let env = env_of(&[("A1", "user-a"), ("S1", "pw-a")]);
        let mut runner = FakeAdmin {
            list_users: VecDeque::from(vec![false, false, false]),
            ..Default::default()
        };
        let (code, logs, sleeps) = run(&entries, &env, &mut runner, 3);
        assert_eq!(code, 1);
        assert_eq!(
            logs,
            vec!["FAILED the admin endpoint did not answer; no identity reconciled"]
        );
        assert_eq!(runner.calls.len(), 3, "calls: {:?}", runner.calls);
        assert!(runner.calls.iter().all(|c| c == "list-users"));
        assert_eq!(sleeps, vec![1, 1, 1]);
    }

    #[test]
    fn admin_endpoint_answers_on_second_attempt() {
        let entries = [entry("b1", "A1", "S1")];
        let env = env_of(&[("A1", "user-a"), ("S1", "pw-a")]);
        let mut runner = FakeAdmin {
            list_users: VecDeque::from(vec![false, true]),
            ..Default::default()
        };
        let (code, logs, sleeps) = run(&entries, &env, &mut runner, 30);
        assert_eq!(code, 0);
        assert_eq!(sleeps, vec![1], "one failed poll, one sleep");
        assert!(
            runner
                .calls
                .iter()
                .any(|c| c.starts_with("create-user --access user-a")),
            "reconcile must proceed, calls: {:?}",
            runner.calls
        );
        assert!(
            !logs.iter().any(|l| l.starts_with("FAILED")),
            "logs: {logs:?}"
        );
    }

    #[test]
    fn wait_zero_never_polls() {
        let entries = [entry("b1", "A1", "S1")];
        let env = env_of(&[("A1", "user-a"), ("S1", "pw-a")]);
        let mut runner = FakeAdmin::default();
        let (code, logs, _sleeps) = run(&entries, &env, &mut runner, 0);
        assert_eq!(code, 1);
        assert!(runner.calls.is_empty(), "calls: {:?}", runner.calls);
        assert_eq!(
            logs,
            vec!["FAILED the admin endpoint did not answer; no identity reconciled"]
        );
    }

    #[test]
    fn a_gateway_binary_that_cannot_start_is_a_failed_run() {
        let entries = [entry("b1", "A1", "S1")];
        let env = env_of(&[("A1", "user-a"), ("S1", "pw-a")]);
        let mut runner = RealAdminRunner::new(
            PathBuf::from("/nonexistent/versitygw"),
            "a".to_owned(),
            "s".to_owned(),
            "http://127.0.0.1:1".to_owned(),
        );
        let mut logs: Vec<String> = Vec::new();
        let code = run_reconcile(&entries, &env, &mut runner, &mut |_| {}, 1, &mut |m| {
            logs.push(m.to_owned())
        });
        assert_eq!(code, 1, "{logs:?}");
    }

    fn temp_json(content: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "swfs-tool-reconcile-test-{}-{nanos}.json",
            std::process::id()
        ));
        std::fs::write(&path, content).expect("write temp json");
        path
    }

    #[test]
    fn invalid_json_exits_2() {
        let path = temp_json("{not json");
        let env = env_of(&[("ROOT_ACCESS_KEY", "root-a"), ("ROOT_SECRET_KEY", "root-b")]);
        let code = run_cli_with(&path, Path::new("versitygw"), &env);
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, 2);
    }

    #[test]
    fn unreadable_json_exits_2() {
        let env = env_of(&[("ROOT_ACCESS_KEY", "root-a"), ("ROOT_SECRET_KEY", "root-b")]);
        let stray = temp_json("[]");
        let code = run_cli_with(&stray.join("missing.json"), Path::new("versitygw"), &env);
        let _ = std::fs::remove_file(&stray);
        assert_eq!(code, 2);
    }

    #[test]
    fn missing_root_credentials_exit_2() {
        let path = temp_json("[]");
        let versitygw = Path::new("versitygw");
        let no_access = env_of(&[("ROOT_SECRET_KEY", "root-b")]);
        assert_eq!(run_cli_with(&path, versitygw, &no_access), 2);
        let empty_secret = env_of(&[("ROOT_ACCESS_KEY", "root-a"), ("ROOT_SECRET_KEY", "")]);
        assert_eq!(run_cli_with(&path, versitygw, &empty_secret), 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn invalid_wait_exits_2() {
        let path = temp_json("[]");
        let env = env_of(&[
            ("ROOT_ACCESS_KEY", "root-a"),
            ("ROOT_SECRET_KEY", "root-b"),
            ("CVGW_WAIT", "soon"),
        ]);
        let code = run_cli_with(&path, Path::new("versitygw"), &env);
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, 2);
    }
}
