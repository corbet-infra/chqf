// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The systemd wrapper around `roll` (`swfs-roll-run`): a start that finds
//! the cluster lock held by a live roll exits 0 "superseded" and the running
//! roll re-checks main at its end; a clean roll starts the fetch and roll of
//! a newer main commit that touches the roll's inputs; a roll that did not
//! end clean leaves a `<commit>.stopped` marker and starts nothing.
//! `--fetch-guard` is the ExecCondition of the fetch unit: exit 0 free,
//! 1 superseded by a live roll, 255 a lock held by a dead pid.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Whether a pid is alive. `std::process::Command` is never needed: the
/// production probe is the `/proc/<pid>` directory, and tests inject fakes.
pub trait PidProbe {
    fn alive(&self, pid: u32) -> bool;
}

/// The production [`PidProbe`]: `/proc/<pid>` exists exactly while the
/// process does.
struct ProcProbe;

impl PidProbe for ProcProbe {
    fn alive(&self, pid: u32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}

/// Everything `run_roll_run` needs, resolved from the environment once.
struct RollRunConfig {
    root: PathBuf,
    lock: PathBuf,
    logs: PathBuf,
    tool: String,
    systemctl: String,
    boxes: Vec<String>,
    retry_sleep: u64,
    workflow_path: String,
}

fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v,
        _ => default.to_owned(),
    }
}

/// `$HOME/.local/state/swfs-tool/lock`, the same lock directory `roll` takes.
fn default_lock() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_owned())?;
    Ok(PathBuf::from(home).join(".local/state/swfs-tool/lock"))
}

/// `$SWFS_TOOL`, else this executable, else the name on PATH.
fn default_tool() -> String {
    if let Ok(v) = std::env::var("SWFS_TOOL")
        && !v.is_empty()
    {
        return v;
    }
    match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => "swfs-tool".to_owned(),
    }
}

fn parse_retry_sleep(v: Option<String>) -> Result<u64, String> {
    match v {
        None => Ok(20),
        Some(s) => s.parse().map_err(|_| {
            format!(
                "invalid SWFS_RETRY_SLEEP '{s}': expected a non-negative integer number of seconds"
            )
        }),
    }
}

impl RollRunConfig {
    fn from_env() -> Result<Self, String> {
        Ok(Self {
            root: PathBuf::from(env_or("SWFS_ROOT", "/var/lib/swfs-roll/infra")),
            lock: match std::env::var("SWFS_LOCK") {
                Ok(v) if !v.is_empty() => PathBuf::from(v),
                _ => default_lock()?,
            },
            logs: PathBuf::from(env_or("SWFS_LOGS", "/var/lib/swfs-roll/logs")),
            tool: default_tool(),
            systemctl: env_or("SYSTEMCTL", "/run/current-system/sw/bin/systemctl"),
            boxes: std::env::var("SWFS_BOXES")
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            retry_sleep: parse_retry_sleep(std::env::var("SWFS_RETRY_SLEEP").ok())?,
            workflow_path: env_or("SWFS_WORKFLOW_PATH", ".forgejo/workflows/cld-roll.yml"),
        })
    }
}

/// The first `pid: <N>` line of a lock `owner` file.
fn owner_pid(owner: &str) -> Option<u32> {
    owner
        .lines()
        .find_map(|l| l.strip_prefix("pid: "))
        .and_then(|v| v.trim().parse().ok())
}

/// A lock directory whose owner pid is alive. A lock with a dead pid is a
/// crashed roll, not a running one, and stays a failure for a human.
fn lock_live<P: PidProbe>(lock_dir: &Path, probe: &P) -> bool {
    if !lock_dir.is_dir() {
        return false;
    }
    let owner = std::fs::read_to_string(lock_dir.join("owner")).unwrap_or_default();
    owner_pid(&owner).is_some_and(|pid| probe.alive(pid))
}

fn write_marker(logs: &Path, sha: &str, suffix: &str) -> Result<(), String> {
    std::fs::write(logs.join(format!("{sha}{suffix}")), "")
        .map_err(|e| format!("cannot write marker {sha}{suffix}: {e}"))
}

/// The `paths:` entries of an `on.push` block: the lines after `    paths:`
/// that start with `      - `, until the first line that does not.
fn parse_paths_block(text: &str) -> Vec<String> {
    let mut in_paths = false;
    let mut paths = Vec::new();
    for line in text.lines() {
        if !in_paths {
            if line.starts_with("    paths:") {
                in_paths = true;
            }
            continue;
        }
        match line.strip_prefix("      - ") {
            Some(p) => paths.push(p.trim().to_owned()),
            None => break,
        }
    }
    paths
}

/// Run a command with an argv vector (never a shell); `None` when it could
/// not be spawned at all.
fn run_status(program: &str, args: &[String]) -> Option<i32> {
    Command::new(program)
        .args(args)
        .status()
        .inspect_err(|e| eprintln!("cannot run {program}: {e}"))
        .ok()
        .map(|s| s.code().unwrap_or(1))
}

/// `git -C <root> <args...>` and its stdout text. A non-zero exit is an
/// error (with git's stderr), never an empty result: a caller that cannot
/// tell "no commit matches" from "git failed" would silently skip the
/// follow-up roll.
fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("git {} failed with {}", args.join(" "), out.status)
        } else {
            format!("git {} failed: {detail}", args.join(" "))
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn superseded_message(sha: &str, lock: &Path, fetch_guard: bool) -> String {
    if fetch_guard {
        format!("superseded: a roll is running and fetches main at its end; {sha} is not fetched")
    } else {
        format!(
            "superseded: a roll is running (cld lock {}) and re-checks main at its end; nothing to do for {sha}",
            lock.to_string_lossy()
        )
    }
}

/// The whole state machine. Returns the process exit code.
fn run_roll_run<P: PidProbe>(
    cfg: &RollRunConfig,
    sha: &str,
    fetch_guard: bool,
    probe: &P,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> i32 {
    if fetch_guard {
        if lock_live(&cfg.lock, probe) {
            out(&superseded_message(sha, &cfg.lock, true));
            return 1;
        }
        if cfg.lock.is_dir() {
            err(&format!(
                "cld lock {} held by a dead pid: not fetching {sha}",
                cfg.lock.to_string_lossy()
            ));
            return 255;
        }
        return 0;
    }
    if cfg.boxes.is_empty() {
        err("SWFS_BOXES unset or empty: no boxes to roll");
        return 1;
    }
    if lock_live(&cfg.lock, probe) {
        out(&superseded_message(sha, &cfg.lock, false));
        return 0;
    }
    // The checkout must be exactly this commit: nothing was rolled on a
    // mismatch, so no marker is written.
    let root = cfg.root.to_string_lossy().into_owned();
    let checkout_ok = run_status(
        "git",
        &[
            "-C".to_owned(),
            root.clone(),
            "diff".to_owned(),
            "--quiet".to_owned(),
            sha.to_owned(),
            "HEAD".to_owned(),
        ],
    ) == Some(0);
    if !checkout_ok {
        err(&format!(
            "the roll checkout {} is not exactly {sha} (or lacks it): nothing is rolled",
            cfg.root.to_string_lossy()
        ));
        return 1;
    }
    let mut tool_args = vec!["--root".to_owned(), root.clone(), "roll".to_owned()];
    tool_args.extend(cfg.boxes.iter().cloned());
    let rc = match run_status(&cfg.tool, &tool_args) {
        Some(code) => code,
        None => {
            err(&format!("cannot run {}", cfg.tool));
            1
        }
    };
    if rc != 0 {
        // Lost the race for the lock between the check and the take.
        if lock_live(&cfg.lock, probe) {
            out(&superseded_message(sha, &cfg.lock, false));
            return 0;
        }
        if let Err(e) = write_marker(&cfg.logs, sha, ".stopped") {
            err(&e);
        }
        err(&format!(
            "roll of {sha} did not end clean (rc={rc}): STOPPED, no follow-up roll is started"
        ));
        return rc;
    }
    if let Err(e) = write_marker(&cfg.logs, sha, ".rolled") {
        err(&e);
        return 1;
    }

    // Clean roll: is there a newer commit that touches the inputs?
    let fetch_rc = run_status(
        "git",
        &[
            "-C".to_owned(),
            root.clone(),
            "fetch".to_owned(),
            "--quiet".to_owned(),
            "--depth=40".to_owned(),
            "origin".to_owned(),
            "main".to_owned(),
        ],
    );
    if fetch_rc != Some(0) {
        err(&format!(
            "roll of {sha} done, but git fetch failed (rc={fetch_rc:?}): a newer commit was not looked for"
        ));
        return fetch_rc.unwrap_or(1);
    }
    let workflow = match git_output(
        &cfg.root,
        &["show", &format!("origin/main:{}", cfg.workflow_path)],
    ) {
        Ok(w) => w,
        Err(e) => {
            err(&e);
            return 1;
        }
    };
    let paths = parse_paths_block(&workflow);
    if paths.is_empty() {
        err("no path filter found in cld-roll.yml on main");
        return 1;
    }
    let mut log_args: Vec<&str> = vec!["log", "-1", "--format=%H", "origin/main", "--"];
    log_args.extend(paths.iter().map(String::as_str));
    let newest_text = match git_output(&cfg.root, &log_args) {
        Ok(t) => t,
        Err(e) => {
            err(&e);
            return 1;
        }
    };
    let newest = newest_text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_owned();
    let ancestor = !newest.is_empty()
        && newest != sha
        && run_status(
            "git",
            &[
                "-C".to_owned(),
                root.clone(),
                "merge-base".to_owned(),
                "--is-ancestor".to_owned(),
                newest.clone(),
                sha.to_owned(),
            ],
        ) == Some(0);
    if newest.is_empty() || newest == sha || ancestor {
        out(&format!(
            "roll of {sha} done; it is the newest commit touching the roll's inputs"
        ));
        return 0;
    }
    if cfg.logs.join(format!("{newest}.rolled")).exists()
        || cfg.logs.join(format!("{newest}.stopped")).exists()
    {
        out(&format!(
            "roll of {sha} done; newer {newest} was already rolled or STOPPED (a STOPPED roll needs a human), leaving it"
        ));
        return 0;
    }
    out(&format!(
        "roll of {sha} done; main has newer {newest} touching the inputs: starting its fetch and roll"
    ));
    let mut fetched = false;
    for attempt in 1..=6u32 {
        if run_status(
            &cfg.systemctl,
            &[
                "start".to_owned(),
                format!("swfs-roll-fetch@{newest}.service"),
            ],
        ) == Some(0)
        {
            fetched = true;
            break;
        }
        err(&format!("fetch attempt {attempt} failed"));
        std::thread::sleep(Duration::from_secs(cfg.retry_sleep));
    }
    if !fetched {
        err(&format!(
            "could not fetch {newest}; it is NOT rolled (start swfs-roll-fetch@{newest}, then swfs-roll@{newest})"
        ));
        return 1;
    }
    run_status(
        &cfg.systemctl,
        &[
            "start".to_owned(),
            "--no-block".to_owned(),
            format!("swfs-roll@{newest}.service"),
        ],
    )
    .unwrap_or_else(|| {
        err(&format!("cannot run {}", cfg.systemctl));
        1
    })
}

/// `swfs-tool roll-run [--fetch-guard] <commit>`: resolve the environment
/// and run the state machine with the `/proc` probe.
pub fn run_cli(sha: &str, fetch_guard: bool) -> i32 {
    let cfg = match RollRunConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    run_roll_run(
        &cfg,
        sha,
        fetch_guard,
        &ProcProbe,
        &mut |s| println!("{s}"),
        &mut |s| eprintln!("{s}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

    /// A real temporary git origin + clone with stub `tool`/`systemctl`
    /// scripts recording every call, like `swfs-roll-run.test.sh`.
    struct Fixture {
        dir: PathBuf,
        origin: PathBuf,
        root: PathBuf,
        logs: PathBuf,
        lock: PathBuf,
        bin: PathBuf,
        calls: PathBuf,
        toolrc: PathBuf,
        sysrc: PathBuf,
        c1: String,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-c")
            .arg("user.name=t")
            .arg("-c")
            .arg("user.email=t@t")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// Writes the script through a child process: this process never holds it open for writing, so no other test that
    /// forks in the meantime can pass such a descriptor on and make the run of the script fail with "Text file busy".
    fn write_script(path: &Path, body: &str) {
        let written = std::process::Command::new("sh")
            .args(["-c", r#"printf '%s' "$2" > "$1""#, "sh"])
            .arg(path)
            .arg(body)
            .status()
            .expect("sh runs");
        assert!(written.success(), "the script was not written");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod stub");
    }

    impl Fixture {
        fn new() -> Self {
            let n = NEXT_ID.fetch_add(1, Ordering::SeqCst);
            let dir =
                std::env::temp_dir().join(format!("swfs-roll-run-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let origin = dir.join("origin");
            std::fs::create_dir_all(origin.join(".forgejo/workflows")).unwrap();
            std::fs::create_dir_all(origin.join("ansible")).unwrap();
            std::fs::create_dir_all(origin.join("docs")).unwrap();
            git(&origin, &["init", "-q", "-b", "main"]);
            std::fs::write(
                origin.join(".forgejo/workflows/cld-roll.yml"),
                "on:\n  push:\n    branches: [main]\n    paths:\n      - catalog/cld.toml\n      - ansible/**\njobs: {}\n",
            )
            .unwrap();
            std::fs::write(origin.join("ansible/a"), "1\n").unwrap();
            git(&origin, &["add", "-A"]);
            git(&origin, &["commit", "-qm", "c1"]);
            let c1 = git(&origin, &["rev-parse", "HEAD"]);
            let root = dir.join("root");
            let out = Command::new("git")
                .args(["clone", "-q", &format!("file://{}", origin.display())])
                .arg(&root)
                .output()
                .expect("git clone runs");
            assert!(out.status.success(), "git clone failed");
            let bin = dir.join("bin");
            let logs = dir.join("logs");
            let lock = dir.join("locks/cld");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
            let calls = dir.join("calls");
            let toolrc = dir.join("toolrc");
            let sysrc = dir.join("sysrc");
            let f = Self {
                dir,
                origin,
                root,
                logs,
                lock,
                bin,
                calls,
                toolrc,
                sysrc,
                c1,
            };
            write_script(
                &f.bin.join("tool"),
                &format!(
                    "#!/bin/sh\necho \"tool $*\" >> \"{}\"\nexit \"$(cat \"{}\" 2>/dev/null || echo 0)\"\n",
                    f.calls.display(),
                    f.toolrc.display()
                ),
            );
            f.write_systemctl_stub();
            f
        }

        fn write_systemctl_stub(&self) {
            write_script(
                &self.bin.join("systemctl"),
                &format!(
                    "#!/bin/sh\necho \"systemctl $*\" >> \"{}\"\nexit \"$(cat \"{}\" 2>/dev/null || echo 0)\"\n",
                    self.calls.display(),
                    self.sysrc.display()
                ),
            );
        }

        fn cfg(&self) -> RollRunConfig {
            RollRunConfig {
                root: self.root.clone(),
                lock: self.lock.clone(),
                logs: self.logs.clone(),
                tool: self.bin.join("tool").to_string_lossy().into_owned(),
                systemctl: self.bin.join("systemctl").to_string_lossy().into_owned(),
                boxes: vec!["b0".to_owned(), "b1".to_owned()],
                retry_sleep: 0,
                workflow_path: ".forgejo/workflows/cld-roll.yml".to_owned(),
            }
        }

        fn run(&self, sha: &str) -> (i32, Vec<String>, Vec<String>) {
            let _ = std::fs::write(&self.calls, "");
            let mut outs: Vec<String> = Vec::new();
            let mut errs: Vec<String> = Vec::new();
            let code = run_roll_run(
                &self.cfg(),
                sha,
                false,
                &ProcProbe,
                &mut |s| outs.push(s.to_owned()),
                &mut |s| errs.push(s.to_owned()),
            );
            (code, outs, errs)
        }

        fn run_with(&self, cfg: &RollRunConfig, sha: &str) -> (i32, Vec<String>, Vec<String>) {
            let _ = std::fs::write(&self.calls, "");
            let mut outs: Vec<String> = Vec::new();
            let mut errs: Vec<String> = Vec::new();
            let code = run_roll_run(
                cfg,
                sha,
                false,
                &ProcProbe,
                &mut |s| outs.push(s.to_owned()),
                &mut |s| errs.push(s.to_owned()),
            );
            (code, outs, errs)
        }

        fn guard(&self, sha: &str) -> (i32, Vec<String>, Vec<String>) {
            let mut outs: Vec<String> = Vec::new();
            let mut errs: Vec<String> = Vec::new();
            let code = run_roll_run(
                &self.cfg(),
                sha,
                true,
                &ProcProbe,
                &mut |s| outs.push(s.to_owned()),
                &mut |s| errs.push(s.to_owned()),
            );
            (code, outs, errs)
        }

        /// Fetch and detach the checkout at `sha`, like the unit's
        /// ExecStartPre did (ignored when the commit is unknown here).
        fn checkout(&self, sha: &str) {
            let _ = Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(["fetch", "-q", "origin", "main"])
                .status();
            let _ = Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(["checkout", "-q", "--detach", sha])
                .status();
        }

        fn calls_text(&self) -> String {
            std::fs::read_to_string(&self.calls).unwrap_or_default()
        }

        fn set_toolrc(&self, rc: &str) {
            std::fs::write(&self.toolrc, format!("{rc}\n")).unwrap();
        }

        fn commit_input(&self, content: &str) -> String {
            std::fs::write(self.origin.join("ansible/a"), content).unwrap();
            git(&self.origin, &["commit", "-qam", "input"]);
            git(&self.origin, &["rev-parse", "HEAD"])
        }

        fn make_lock(&self, pid: u32) {
            std::fs::create_dir_all(&self.lock).unwrap();
            std::fs::write(self.lock.join("owner"), format!("pid: {pid}\n")).unwrap();
        }

        fn remove_lock(&self) {
            let _ = std::fs::remove_file(self.lock.join("owner"));
            let _ = std::fs::remove_dir(&self.lock);
        }
    }

    #[test]
    fn live_lock_supersedes_even_an_unknown_commit() {
        let f = Fixture::new();
        f.make_lock(std::process::id());
        let (code, outs, _) = f.run(&f.c1);
        assert_eq!(code, 0);
        assert!(outs.iter().any(|l| l.contains("superseded")), "{outs:?}");
        assert!(f.calls_text().is_empty(), "tool ran under a live lock");

        let unk = "a".repeat(40);
        let (code, outs, _) = f.run(&unk);
        assert_eq!(code, 0, "a superseded start with an unknown commit");
        assert!(outs.iter().any(|l| l.contains("superseded")), "{outs:?}");
        assert!(f.calls_text().is_empty());
        assert!(
            !f.logs.join(format!("{unk}.rolled")).exists()
                && !f.logs.join(format!("{unk}.stopped")).exists(),
            "a superseded start left a marker"
        );
    }

    #[test]
    fn dead_pid_lock_is_not_superseded() {
        let f = Fixture::new();
        f.make_lock(999_999_999);
        f.set_toolrc("1");
        f.checkout(&f.c1);
        let (code, _, errs) = f.run(&f.c1);
        assert_eq!(code, 1, "a dead-pid lock must not be superseded");
        assert!(errs.iter().any(|l| l.contains("STOPPED")), "{errs:?}");
        assert!(f.logs.join(format!("{}.stopped", f.c1)).exists());
    }

    #[test]
    fn failed_roll_stops_and_wrong_checkout_writes_no_marker() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        f.set_toolrc("2");
        f.checkout(&f.c1);
        let (code, _, errs) = f.run(&f.c1);
        assert_eq!(code, 2, "a failed roll exits with the tool's rc");
        assert!(
            !f.calls_text().contains("systemctl"),
            "a STOPPED roll started a follow-up"
        );
        assert!(f.logs.join(format!("{}.stopped", f.c1)).exists());
        assert!(!f.logs.join(format!("{}.rolled", f.c1)).exists());
        assert!(errs.iter().any(|l| l.contains("STOPPED")), "{errs:?}");
        let _ = &c2;

        f.set_toolrc("0");
        let unk = "a".repeat(40);
        let (code, _, _) = f.run(&unk);
        assert_eq!(code, 1, "a wrong checkout must fail");
        assert!(f.calls_text().is_empty(), "tool ran on a wrong checkout");
        assert!(
            !f.logs.join(format!("{unk}.rolled")).exists()
                && !f.logs.join(format!("{unk}.stopped")).exists()
        );
    }

    #[test]
    fn clean_roll_chains_to_a_newer_input_commit() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        f.set_toolrc("0");
        f.checkout(&f.c1);
        let (code, _, _) = f.run(&f.c1);
        assert_eq!(code, 0);
        assert!(f.logs.join(format!("{}.rolled", f.c1)).exists());
        let calls = f.calls_text();
        assert!(
            calls.contains(&format!("systemctl start swfs-roll-fetch@{c2}.service")),
            "no fetch of newest: {calls}"
        );
        assert!(
            calls.contains(&format!(
                "systemctl start --no-block swfs-roll@{c2}.service"
            )),
            "no roll of newest: {calls}"
        );
    }

    #[test]
    fn newest_is_self_and_non_input_commits_are_ignored() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        f.set_toolrc("0");
        f.checkout(&c2);
        let (code, _, _) = f.run(&c2);
        assert_eq!(code, 0);
        assert!(
            !f.calls_text().contains("systemctl"),
            "follow-up for the newest"
        );

        std::fs::write(f.origin.join("docs/x"), "x\n").unwrap();
        git(&f.origin, &["add", "-A"]);
        git(&f.origin, &["commit", "-qm", "docs"]);
        f.checkout(&c2);
        let (code, _, _) = f.run(&c2);
        assert_eq!(code, 0);
        assert!(
            !f.calls_text().contains("systemctl"),
            "non-input commit rolled"
        );
    }

    #[test]
    fn log_only_newest_is_retried_stopped_and_rolled_are_skipped() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        let c4 = f.commit_input("3\n");
        std::fs::write(f.logs.join(format!("{c4}.log")), "fatal: bad object\n").unwrap();
        f.set_toolrc("0");
        f.checkout(&c2);
        let (code, _, _) = f.run(&c2);
        assert_eq!(code, 0);
        assert!(
            f.calls_text()
                .contains(&format!("systemctl start swfs-roll-fetch@{c4}")),
            "a commit whose only log is a failed start was not rolled: {}",
            f.calls_text()
        );

        std::fs::write(f.logs.join(format!("{c4}.stopped")), "").unwrap();
        f.checkout(&c2);
        let (code, _, _) = f.run(&c2);
        assert_eq!(code, 0);
        assert!(
            !f.calls_text().contains("systemctl"),
            "re-rolled a STOPPED commit"
        );

        std::fs::remove_file(f.logs.join(format!("{c4}.stopped"))).unwrap();
        std::fs::write(f.logs.join(format!("{c4}.rolled")), "").unwrap();
        f.checkout(&c2);
        let (code, _, _) = f.run(&c2);
        assert_eq!(code, 0);
        assert!(
            !f.calls_text().contains("systemctl"),
            "re-rolled a rolled commit"
        );
    }

    #[test]
    fn fetch_guard_exit_codes_are_1_255_0() {
        let f = Fixture::new();
        f.make_lock(std::process::id());
        let (code, outs, _) = f.guard(&f.c1);
        assert_eq!(code, 1, "live lock: the fetch unit is skipped");
        assert!(outs.iter().any(|l| l.contains("superseded")), "{outs:?}");

        std::fs::write(f.lock.join("owner"), "pid: 999999999\n").unwrap();
        let (code, _, errs) = f.guard(&f.c1);
        assert_eq!(code, 255, "a dead-pid lock is a failure");
        assert!(errs.iter().any(|l| l.contains("dead pid")), "{errs:?}");

        f.remove_lock();
        let (code, _, _) = f.guard(&f.c1);
        assert_eq!(code, 0, "a free lock passes the guard");
    }

    #[test]
    fn follow_up_starts_only_after_the_roll_released_its_lock() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        // The tool takes the cluster lock for its run and drops it on exit.
        write_script(
            &f.bin.join("tool"),
            &format!(
                "#!/bin/sh\nmkdir \"{}\" && printf 'pid: %s\\n' $$ > \"{}/owner\"\ntrap 'rm -r -- \"{}\"' 0\necho \"tool $*\" >> \"{}\"\n",
                f.lock.display(),
                f.lock.display(),
                f.lock.display(),
                f.calls.display()
            ),
        );
        // systemctl refuses (and says so) while the lock directory exists.
        write_script(
            &f.bin.join("systemctl"),
            &format!(
                "#!/bin/sh\nif [ -d \"{}\" ]; then echo \"systemctl $* WITH LOCK HELD\" >> \"{}\"; exit 1; fi\necho \"systemctl $*\" >> \"{}\"\n",
                f.lock.display(),
                f.calls.display(),
                f.calls.display()
            ),
        );
        f.checkout(&f.c1);
        let (code, _, _) = f.run(&f.c1);
        assert_eq!(code, 0);
        let calls = f.calls_text();
        assert!(
            calls.contains(&format!("systemctl start swfs-roll-fetch@{c2}.service")),
            "follow-up fetch missing or lock still held: {calls}"
        );
        assert!(
            !calls.contains("WITH LOCK"),
            "follow-up started under the roll's own lock: {calls}"
        );
    }

    #[test]
    fn owner_pid_and_paths_block_parse_like_the_shell() {
        assert_eq!(owner_pid("pid: 42\npid: 7\n"), Some(42));
        assert_eq!(owner_pid("host: x\ncmd: y\n"), None);
        let text =
            "on:\n  push:\n    paths:\n      - catalog/cld.toml\n      - ansible/**\njobs: {}\n";
        assert_eq!(
            parse_paths_block(text),
            vec!["catalog/cld.toml".to_owned(), "ansible/**".to_owned()]
        );
        assert!(parse_paths_block("on:\n  push:\n    branches: [main]\n").is_empty());
    }

    #[test]
    fn retry_sleep_defaults_to_twenty_and_parses_zero() {
        assert_eq!(parse_retry_sleep(None), Ok(20));
        assert_eq!(parse_retry_sleep(Some("0".to_owned())), Ok(0));
        assert_eq!(parse_retry_sleep(Some("5".to_owned())), Ok(5));
        assert!(parse_retry_sleep(Some("junk".to_owned())).is_err());
        assert!(parse_retry_sleep(Some("-1".to_owned())).is_err());
        assert!(parse_retry_sleep(Some("".to_owned())).is_err());
    }

    #[test]
    fn paths_block_allows_trailing_comment_like_awk() {
        let text = "on:\n  push:\n    paths:  # roll inputs\n      - ansible/**  \njobs: {}\n";
        assert_eq!(parse_paths_block(text), vec!["ansible/**".to_owned()]);
        let text2 = "on:\n  push:\n    paths:   \n      - ansible/**\njobs: {}\n";
        assert_eq!(parse_paths_block(text2), vec!["ansible/**".to_owned()]);
    }

    #[test]
    fn git_log_failure_is_an_error_not_empty_newest() {
        let f = Fixture::new();
        // Point the workflow path filter at a pathspec git rejects, so the
        // follow-up `git log` fails exactly as under `set -euo pipefail`.
        std::fs::write(
            f.origin.join(".forgejo/workflows/cld-roll.yml"),
            "on:\n  push:\n    paths:\n      - :(/)\njobs: {}\n",
        )
        .unwrap();
        git(&f.origin, &["commit", "-qam", "bad pathspec"]);
        f.set_toolrc("0");
        f.checkout(&f.c1);
        let (code, outs, errs) = f.run(&f.c1);
        assert_eq!(code, 1, "a failing git log must exit non-zero");
        assert!(
            errs.iter().any(|l| l.contains("git log")),
            "stderr should name the failing git log: {errs:?}"
        );
        assert!(
            !outs.iter().any(|l| l.contains("newest commit touching")),
            "a failing git log must not be treated as 'newest is self': {outs:?}"
        );
        assert!(f.logs.join(format!("{}.rolled", f.c1)).exists());
        assert!(
            git_output(
                &f.root,
                &["log", "-1", "--format=%H", "origin/main", "--", ":(/)"]
            )
            .is_err()
        );
        assert!(
            git_output(
                &f.root,
                &[
                    "log",
                    "-1",
                    "--format=%H",
                    "origin/main",
                    "--",
                    "ansible/**"
                ]
            )
            .is_ok()
        );
    }

    #[test]
    fn lost_race_after_failed_roll_is_superseded() {
        let f = Fixture::new();
        // Tool fails, but a rival roll now holds the lock with a live pid
        // (a long-lived sleeper whose pid is recorded), so this start was
        // superseded rather than stopped. The sleeper's pid is killed and
        // reaped through the fixture cleanup below.
        let keeper = f.dir.join("keeper.pid");
        write_script(
            &f.bin.join("tool"),
            &format!(
                "#!/bin/sh\nsleep 60 & echo $! > \"{}\"\nmkdir \"{}\" && printf 'pid: %s\\n' \"$(cat \"{}\")\" > \"{}/owner\"\necho \"tool $*\" >> \"{}\"\nexit 3\n",
                keeper.display(),
                f.lock.display(),
                keeper.display(),
                f.lock.display(),
                f.calls.display()
            ),
        );
        f.checkout(&f.c1);
        let (code, outs, errs) = f.run(&f.c1);
        let keeper_pid: Option<u32> = std::fs::read_to_string(&keeper)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        if let Some(pid) = keeper_pid {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
        assert_eq!(code, 0, "lost race must be superseded, errs={errs:?}");
        assert!(outs.iter().any(|l| l.contains("superseded")), "{outs:?}");
        assert!(!f.logs.join(format!("{}.stopped", f.c1)).exists());
        assert!(!f.logs.join(format!("{}.rolled", f.c1)).exists());
        f.remove_lock();
    }

    #[test]
    fn empty_boxes_exits_1_before_any_work() {
        let f = Fixture::new();
        let mut cfg = f.cfg();
        cfg.boxes = Vec::new();
        let (code, _, errs) = f.run_with(&cfg, &f.c1);
        assert_eq!(code, 1);
        assert!(errs.iter().any(|l| l.contains("SWFS_BOXES")), "{errs:?}");
        assert!(f.calls_text().is_empty(), "tool ran with no boxes");
        assert!(!f.logs.join(format!("{}.rolled", f.c1)).exists());
        assert!(!f.logs.join(format!("{}.stopped", f.c1)).exists());
    }

    #[test]
    fn fetch_retry_exhaustion_exits_1_after_six_attempts() {
        let f = Fixture::new();
        let c2 = f.commit_input("2\n");
        f.set_toolrc("0");
        std::fs::write(&f.sysrc, "1\n").unwrap();
        f.checkout(&f.c1);
        let (code, _, errs) = f.run(&f.c1);
        assert_eq!(code, 1, "exhausted fetch retries must exit 1");
        let calls = f.calls_text();
        let n = calls
            .lines()
            .filter(|l| l.contains(&format!("systemctl start swfs-roll-fetch@{c2}")))
            .count();
        assert_eq!(n, 6, "expected 6 fetch attempts, calls: {calls}");
        assert!(
            !calls.contains(&format!("systemctl start --no-block swfs-roll@{c2}")),
            "roll started despite fetch exhaustion: {calls}"
        );
        assert!(
            errs.iter().any(|l| l.contains("could not fetch")),
            "{errs:?}"
        );
    }
}
