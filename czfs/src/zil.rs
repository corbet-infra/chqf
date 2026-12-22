//! ZIL sampling: `collect` on the node, `report` locally, `run` over an ssh
//! command.
//!
//! The report is a pure function of one [`Collected`] document, so it can be
//! compared byte for byte against another implementation without a pool, a
//! node or timing. All deployment-specific facts (dataset groups, metrics
//! endpoint and service name, journal unit and match text) are inputs.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use signal_hook::consts::signal::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::error::{Error, Result};

/// The default interval of `collect` and `run`, in seconds.
pub const DEFAULT_SECONDS: u64 = 60;

/// The default kstat directory on a Linux ZFS node.
pub const DEFAULT_KSTAT_ROOT: &str = "/proc/spl/kstat/zfs";

/// One dataset group: datasets matching `prefix` (at a path boundary) get
/// `label`. An empty prefix is a catch-all for unmatched datasets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// The group's display label in the report.
    pub label: String,
    /// Dataset prefix; empty means the catch-all group.
    pub prefix: String,
}

impl Group {
    /// Parse one `LABEL=PREFIX` (or bare `LABEL` for a catch-all) group.
    ///
    /// The last `=` separates the label from the prefix, so a label may
    /// itself contain `=` (for example `name (sync=always)`).
    pub fn parse(spec: &str) -> std::result::Result<Self, String> {
        let (label, prefix) = match spec.rsplit_once('=') {
            Some((label, prefix)) => (label, prefix),
            None => (spec, ""),
        };
        if label.is_empty() {
            return Err("group label must not be empty".to_owned());
        }
        Ok(Self {
            label: label.to_owned(),
            prefix: prefix.to_owned(),
        })
    }
}

/// One dataset's counters read from one `objset-*` kstat file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KstatRow {
    /// The dataset name (`dataset_name`).
    pub dataset: String,
    /// The `writes` counter.
    pub writes: u64,
    /// The `nwritten` counter, in bytes.
    pub nwritten: u64,
    /// The `zil_commit_count` counter.
    pub zil_commit_count: u64,
}

/// One collection: two kstat snapshots, two metrics snapshots, the last
/// `zpool iostat` line, three probe timings, two journal counts and the
/// caller's report configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collected {
    /// The sampling interval, in seconds. Must be positive.
    pub seconds: u64,
    /// The pool name; a label stored in the JSON.
    pub pool: String,
    /// Dataset groups in display order; matching uses the longest prefix.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// The service name used in the report headings.
    #[serde(default)]
    pub metrics_service: String,
    /// The metrics endpoint URL collected from.
    #[serde(default)]
    pub metrics_url: String,
    /// The journal unit name.
    #[serde(default)]
    pub journal_unit: String,
    /// The journal line match text.
    #[serde(default)]
    pub journal_match: String,
    /// The kstat snapshot taken before the interval.
    #[serde(default)]
    pub before: Vec<KstatRow>,
    /// The kstat snapshot taken after the interval.
    #[serde(default)]
    pub after: Vec<KstatRow>,
    /// The metrics histogram values before the interval.
    #[serde(default)]
    pub metrics_before: BTreeMap<String, f64>,
    /// The metrics histogram values after the interval.
    #[serde(default)]
    pub metrics_after: BTreeMap<String, f64>,
    /// The last line `zpool iostat -l -H -p <pool> <secs> 2` printed.
    #[serde(default)]
    pub io_last_line: String,
    /// The three O_DSYNC probe timings, in microseconds per write.
    #[serde(default)]
    pub probes: Vec<u64>,
    /// Matching lines in the journal over the last hour.
    #[serde(default)]
    pub journal_last_hour: u64,
    /// Matching lines in the journal over the last 24 hours.
    #[serde(default)]
    pub journal_last_day: u64,
}

/// Options for `collect` (on the node).
#[derive(Debug, Clone)]
pub struct CollectOptions {
    /// Sampling interval, in seconds; must be positive.
    pub seconds: u64,
    /// Pool name.
    pub pool: String,
    /// The directory holding `<pool>/objset-*`.
    pub kstat_root: PathBuf,
    /// The metrics URL to scrape.
    pub metrics_url: String,
    /// The service name used in the report headings.
    pub metrics_service: String,
    /// The journal unit name.
    pub journal_unit: String,
    /// The journal line match text.
    pub journal_match: String,
    /// Dataset groups in display order.
    pub groups: Vec<Group>,
    /// An existing scratch directory in which `collect` creates its own
    /// uniquely named subdirectory for the probes.
    pub probe_dir: PathBuf,
}

/// Options for `run` (local, through an ssh command).
#[derive(Debug, Clone)]
pub struct RemoteOptions {
    /// The machine name passed to the ssh command and printed in the header.
    pub machine: String,
    /// Sampling interval, in seconds; must be positive.
    pub seconds: u64,
    /// The ssh command, invoked as `<ssh> <machine> <remote shell command>`
    /// with the binary on standard input.
    pub ssh: PathBuf,
    /// Pool name.
    pub pool: String,
    /// The scratch directory on the node for the probes.
    pub probe_dir: PathBuf,
    /// The kstat root on the node.
    pub kstat_root: PathBuf,
    /// The metrics URL on the node.
    pub metrics_url: String,
    /// The service name used in the report headings.
    pub metrics_service: String,
    /// The journal unit name.
    pub journal_unit: String,
    /// The journal line match text.
    pub journal_match: String,
    /// Dataset groups in display order.
    pub groups: Vec<Group>,
}

/// Why a seconds argument was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondsError {
    /// It was not a decimal digit sequence.
    NotNumber,
    /// It was zero (the old report divides by the interval).
    Zero,
}

/// Validate a seconds argument the way the old tool did: digits only, empty
/// means the default 60, and zero is refused because the report divides by
/// the interval.
pub fn parse_seconds(text: &str) -> std::result::Result<u64, SecondsError> {
    let text = if text.is_empty() { "60" } else { text };
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(SecondsError::NotNumber);
    }
    let seconds: u64 = text.parse().map_err(|_| SecondsError::NotNumber)?;
    if seconds == 0 {
        Err(SecondsError::Zero)
    } else {
        Ok(seconds)
    }
}

fn in_group(dataset: &str, prefix: &str) -> bool {
    !prefix.is_empty()
        && dataset
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Map a dataset to a group label.
///
/// A non-empty prefix matches only at a `/` boundary (or the whole name). The
/// longest matching prefix wins; equal lengths keep the earlier list entry.
/// An empty-prefix entry is the catch-all; without one unmatched datasets get
/// the label `other`.
#[must_use]
pub fn group_for<'a>(groups: &'a [Group], dataset: &str) -> &'a str {
    let mut best: Option<(&'a str, usize)> = None;
    for group in groups {
        if group.prefix.is_empty() || !in_group(dataset, &group.prefix) {
            continue;
        }
        if best.is_none_or(|(_, len)| group.prefix.len() > len) {
            best = Some((&group.label, group.prefix.len()));
        }
    }
    if let Some((label, _)) = best {
        return label;
    }
    groups
        .iter()
        .find(|group| group.prefix.is_empty())
        .map_or("other", |group| group.label.as_str())
}

/// Parse one `objset-*` kstat file the way the old snapshot awk did.
///
/// Returns `None` when the file has no `dataset_name` value.
#[must_use]
pub fn parse_kstat(text: &str) -> Option<KstatRow> {
    let mut dataset = String::new();
    let mut writes = 0_u64;
    let mut nwritten = 0_u64;
    let mut zil_commit_count = 0_u64;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(key) = fields.next() else {
            continue;
        };
        let _kind = fields.next();
        let value = fields.next();
        match key {
            "dataset_name" => dataset = value.unwrap_or("").to_owned(),
            "writes" => writes = value.and_then(|v| v.parse().ok()).unwrap_or(0),
            "nwritten" => nwritten = value.and_then(|v| v.parse().ok()).unwrap_or(0),
            "zil_commit_count" => {
                zil_commit_count = value.and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            _ => {}
        }
    }
    if dataset.is_empty() {
        None
    } else {
        Some(KstatRow {
            dataset,
            writes,
            nwritten,
            zil_commit_count,
        })
    }
}

/// Parse the four histogram lines from a metrics document.
#[must_use]
pub fn parse_metrics(text: &str) -> BTreeMap<String, f64> {
    const NAMES: [(&str, &str); 4] = [
        ("etcd_disk_wal_fsync_duration_seconds_sum", "w_sum"),
        ("etcd_disk_wal_fsync_duration_seconds_count", "w_count"),
        ("etcd_disk_backend_commit_duration_seconds_sum", "c_sum"),
        ("etcd_disk_backend_commit_duration_seconds_count", "c_count"),
    ];
    let mut values = BTreeMap::new();
    for line in text.lines() {
        for (metric, key) in NAMES {
            if let Some(rest) = line.strip_prefix(metric)
                && let Some(value) = rest
                    .strip_prefix(' ')
                    .and_then(|r| r.split_whitespace().next())
                && let Ok(value) = value.parse::<f64>()
            {
                values.insert(key.to_owned(), value);
            }
        }
    }
    values
}

fn endpoint_of(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// Format the full remote report (everything after the local `###` header).
pub fn report(collected: &Collected) -> Result<String> {
    if collected.seconds == 0 {
        return Err(Error::Refused(
            "seconds must be greater than zero".to_owned(),
        ));
    }
    let secs = collected.seconds as f64;
    let mut first: HashMap<&str, &KstatRow> = HashMap::new();
    for row in &collected.before {
        first.insert(row.dataset.as_str(), row);
    }
    let mut sums: BTreeMap<&str, (f64, f64, f64)> = BTreeMap::new();
    let mut top: HashMap<&str, f64> = HashMap::new();
    let mut total_commits = 0.0;
    let mut total_bytes = 0.0;
    let mut total_writes = 0.0;
    // The old awk used FNR==NR: when the first snapshot is empty, every line
    // of the second snapshot also satisfies FNR==NR, so it prints no rows.
    if !collected.before.is_empty() {
        for row in &collected.after {
            // The old awk computes `c0[d]` before `if (!(d in c0)) next`; in
            // gawk that reference creates the element, so a dataset absent
            // from the first snapshot is counted from a zero baseline.
            let (before_commits, before_bytes, before_writes) = first
                .get(row.dataset.as_str())
                .map_or((0.0, 0.0, 0.0), |before| {
                    (
                        before.zil_commit_count as f64,
                        before.nwritten as f64,
                        before.writes as f64,
                    )
                });
            let commits = row.zil_commit_count as f64 - before_commits;
            let bytes = row.nwritten as f64 - before_bytes;
            let writes = row.writes as f64 - before_writes;
            let group = group_for(&collected.groups, &row.dataset);
            let entry = sums.entry(group).or_insert((0.0, 0.0, 0.0));
            entry.0 += commits;
            entry.1 += bytes;
            entry.2 += writes;
            total_commits += commits;
            total_bytes += bytes;
            total_writes += writes;
            if commits > 0.0 {
                top.insert(row.dataset.as_str(), commits);
            }
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "{:<38} {:>12} {:>10} {:>10}\n",
        format!("group (interval {} s)", collected.seconds),
        "ZIL commit/s",
        "MB/s",
        "write ops/s"
    ));
    let mut label_order: Vec<&str> = Vec::new();
    for group in &collected.groups {
        if !label_order.contains(&group.label.as_str()) {
            label_order.push(&group.label);
        }
    }
    for label in sums.keys() {
        if !label_order.contains(label) {
            label_order.push(label);
        }
    }
    for label in label_order {
        if let Some((commits, bytes, writes)) = sums.get(label) {
            out.push_str(&format!(
                "{:<38} {:>12.2} {:>10.2} {:>10.1}\n",
                label,
                commits / secs,
                bytes / secs / 1_048_576.0,
                writes / secs
            ));
        }
    }
    out.push_str(&format!(
        "{:<38} {:>12.2} {:>10.2} {:>10.1}\n",
        "POOL TOTAL",
        total_commits / secs,
        total_bytes / secs / 1_048_576.0,
        total_writes / secs
    ));
    out.push_str("top datasets by ZIL commits/s:\n");

    let mut lines: Vec<(f64, String)> = top
        .iter()
        .map(|(dataset, commits)| {
            let rate = commits / secs;
            let printed = format!("{rate:>8.2}");
            // `sort -rn` compares the printed two-decimal number, then the
            // whole line descending (byte order in the C locale).
            let key = printed.trim().parse::<f64>().unwrap_or(rate);
            (key, format!("  {printed}  {dataset}\n"))
        })
        .collect();
    lines.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
    });
    for (_, line) in lines.into_iter().take(6) {
        out.push_str(&line);
    }

    out.push_str(&format!(
        "{} over the interval (its own histograms on {}):\n",
        collected.metrics_service,
        endpoint_of(&collected.metrics_url)
    ));
    let delta = |key: &str| -> f64 {
        collected
            .metrics_after
            .get(key)
            .map(|after| after - collected.metrics_before.get(key).copied().unwrap_or(0.0))
            .unwrap_or(0.0)
    };
    let w_count = delta("w_count");
    let w_sum = delta("w_sum");
    let c_count = delta("c_count");
    let c_sum = delta("c_sum");
    if w_count > 0.0 {
        out.push_str(&format!(
            "  WAL fsync: {:.0}/s, mean {:.2} ms;",
            w_count / secs,
            w_sum / w_count * 1000.0
        ));
    }
    if c_count > 0.0 {
        out.push_str(&format!(
            " backend commit: {:.1}/s, mean {:.2} ms",
            c_count / secs,
            c_sum / c_count * 1000.0
        ));
    }
    out.push('\n');

    out.push_str("pool average write waits over the interval (zpool iostat -l):\n");
    let fields: Vec<&str> = collected.io_last_line.split_whitespace().collect();
    let number = |index: usize| -> f64 {
        fields
            .get(index)
            .and_then(|field| field.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    out.push_str(&format!(
        "  total {:.2} ms, disk {:.2} ms, sync queue {:.2} ms; write ops/s {}\n",
        number(8) / 1e6,
        number(10) / 1e6,
        number(12) / 1e6,
        fields.get(4).copied().unwrap_or("")
    ));

    out.push_str("200 O_DSYNC writes of 4 KiB, microseconds per write (3 probes):\n");
    for probe in &collected.probes {
        out.push_str(&format!("{probe} "));
    }
    out.push('\n');
    out.push_str(&format!(
        "{} '{}' lines in the {} journal: last 1 h {}, last 24 h {}\n",
        collected.metrics_service,
        collected.journal_match,
        collected.journal_unit,
        collected.journal_last_hour,
        collected.journal_last_day
    ));
    Ok(out)
}

fn read_kstats(kstat_root: &Path, pool: &str) -> Vec<KstatRow> {
    let dir = kstat_root.join(pool);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("objset-"))
        })
        .collect();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    files
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| parse_kstat(&text))
        .collect()
}

/// The standard output of a program the sample needs; one that cannot be
/// started or fails ends the sample with the reason, never with a zero.
fn needed(command: &mut Command) -> Result<std::process::Output> {
    let label = format!("{command:?}");
    let output = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| Error::Command {
            command: label.clone(),
            message: format!("could not be started: {error}"),
        })?;
    checked(label, output)
}

fn checked(command: String, output: std::process::Output) -> Result<std::process::Output> {
    if output.status.success() {
        return Ok(output);
    }
    Err(Error::Command {
        command,
        message: format!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    })
}

fn read_metrics(url: &str) -> Result<BTreeMap<String, f64>> {
    let output = needed(Command::new("curl").args(["-sS", "-m", "5", url]))?;
    Ok(parse_metrics(&String::from_utf8_lossy(&output.stdout)))
}

fn spawn_iostat(pool: &str, seconds: u64) -> Result<Child> {
    Command::new("zpool")
        .args(["iostat", "-l", "-H", "-p", pool])
        .arg(seconds.to_string())
        .arg("2")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Error::Command {
            command: "zpool iostat".to_owned(),
            message: format!("could not be started: {error}"),
        })
}

fn last_line(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .to_owned()
}

fn create_probe_subdir(parent: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let metadata = std::fs::metadata(parent).map_err(|error| Error::Io {
        path: parent.to_path_buf(),
        source: error,
    })?;
    if !metadata.is_dir() {
        return Err(Error::Refused(format!(
            "{} is not a directory",
            parent.display()
        )));
    }
    let canonical = std::fs::canonicalize(parent).map_err(|error| Error::Io {
        path: parent.to_path_buf(),
        source: error,
    })?;
    if canonical == Path::new("/") {
        return Err(Error::Refused(
            "the probe directory must not be /".to_owned(),
        ));
    }
    let pid = std::process::id();
    for attempt in 0..100_u32 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = parent.join(format!(".czfs-zil-probe-{pid}-{nanos}-{attempt}"));
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(Error::io(&path, error)),
        }
    }
    Err(Error::Refused(format!(
        "could not create a probe directory in {}",
        parent.display()
    )))
}

fn probe_dsync(probe_dir: &Path) -> Result<Vec<u64>> {
    let probe_file = probe_dir.join("p");
    let mut timings = Vec::with_capacity(3);
    for _ in 0..3 {
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        needed(
            Command::new("dd")
                .arg("if=/dev/zero")
                .arg(format!("of={}", probe_file.display()))
                .args(["bs=4k", "count=200", "oflag=dsync"]),
        )?;
        let end = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let micros = end.saturating_sub(start) / 200 / 1000;
        timings.push(u64::try_from(micros).unwrap_or(u64::MAX));
    }
    Ok(timings)
}

fn journal_count(unit: &str, since: &str, matcher: &str) -> Result<u64> {
    let output =
        needed(Command::new("journalctl").args(["-u", unit, "--since", since, "--no-pager"]))?;
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(
        u64::try_from(text.lines().filter(|line| line.contains(matcher)).count())
            .unwrap_or(u64::MAX),
    )
}

fn sample(options: &CollectOptions, probe_dir: &Path) -> Result<Collected> {
    let io_child = spawn_iostat(&options.pool, options.seconds)?;
    let before = read_kstats(&options.kstat_root, &options.pool);
    let metrics_before = read_metrics(&options.metrics_url)?;
    std::thread::sleep(Duration::from_secs(options.seconds));
    let after = read_kstats(&options.kstat_root, &options.pool);
    let metrics_after = read_metrics(&options.metrics_url)?;
    let io = io_child
        .wait_with_output()
        .map_err(|error| Error::Command {
            command: "zpool iostat".to_owned(),
            message: error.to_string(),
        })?;
    let io_last_line = last_line(&checked("zpool iostat".to_owned(), io)?);
    let probes = probe_dsync(probe_dir)?;
    let journal_last_hour = journal_count(&options.journal_unit, "-1h", &options.journal_match)?;
    let journal_last_day = journal_count(&options.journal_unit, "-24h", &options.journal_match)?;
    Ok(Collected {
        seconds: options.seconds,
        pool: options.pool.clone(),
        groups: options.groups.clone(),
        metrics_service: options.metrics_service.clone(),
        metrics_url: options.metrics_url.clone(),
        journal_unit: options.journal_unit.clone(),
        journal_match: options.journal_match.clone(),
        before,
        after,
        metrics_before,
        metrics_after,
        io_last_line,
        probes,
        journal_last_hour,
        journal_last_day,
    })
}

/// Collect one sample on this host and return the JSON document's data.
pub fn collect(options: &CollectOptions) -> Result<Collected> {
    if options.seconds == 0 {
        return Err(Error::Refused(
            "seconds must be greater than zero".to_owned(),
        ));
    }
    let mut signals = Signals::new([SIGHUP, SIGINT, SIGTERM]).map_err(|error| Error::Io {
        path: PathBuf::from("<signals>"),
        source: error,
    })?;
    let signal_handle = signals.handle();
    let probe_dir = create_probe_subdir(&options.probe_dir)?;
    let probe_for_signals = probe_dir.clone();
    let signal_thread = std::thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            let _ = std::fs::remove_dir_all(&probe_for_signals);
            std::process::exit(128 + signal);
        }
    });
    // the probe directory goes away whether or not the sample succeeds
    let sampled = sample(options, &probe_dir);
    let collected = sampled.inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&probe_dir);
    })?;
    let _ = std::fs::remove_dir_all(&probe_dir);
    signal_handle.close();
    let _ = signal_thread.join();
    Ok(collected)
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'_' | b'-' | b'.' | b'/' | b':' | b'=' | b'@' | b'%' | b'+' | b','
                )
        })
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// The remote shell command `run` sends: stream the binary to a `/run` file
/// and run `collect` from it, removing the file on exit.
#[must_use]
pub fn remote_command(options: &RemoteOptions) -> String {
    let mut groups = String::new();
    for group in &options.groups {
        let spec = if group.prefix.is_empty() {
            format!("{}=", group.label)
        } else {
            format!("{}={}", group.label, group.prefix)
        };
        groups.push_str(" --group ");
        groups.push_str(&shell_quote(&spec));
    }
    format!(
        "f=$(mktemp /run/czfs-zil.XXXXXX) || exit 1; \
         trap 'rm -f \"$f\"' EXIT; \
         cat > \"$f\" || exit 1; \
         chmod 700 \"$f\" || exit 1; \
         \"$f\" zil-sample collect --seconds {} --pool {} --probe-dir {} --kstat-root {} --metrics-url {} --metrics-service {} --journal-unit {} --journal-match {}{}",
        options.seconds,
        shell_quote(&options.pool),
        shell_quote(&options.probe_dir.to_string_lossy()),
        shell_quote(&options.kstat_root.to_string_lossy()),
        shell_quote(&options.metrics_url),
        shell_quote(&options.metrics_service),
        shell_quote(&options.journal_unit),
        shell_quote(&options.journal_match),
        groups
    )
}

/// Run `collect` on the machine through the ssh command and parse its JSON.
pub fn run_remote(options: &RemoteOptions) -> Result<Collected> {
    if options.seconds == 0 {
        return Err(Error::Refused(
            "seconds must be greater than zero".to_owned(),
        ));
    }
    let executable = std::env::current_exe().map_err(|error| Error::Io {
        path: PathBuf::from("current_exe"),
        source: error,
    })?;
    let bytes = std::fs::read(&executable).map_err(|error| Error::io(&executable, error))?;
    let remote = remote_command(options);
    let command_label = format!("{} {}", options.ssh.display(), options.machine);
    let mut child = Command::new(&options.ssh)
        .arg(&options.machine)
        .arg(&remote)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| Error::Command {
            command: command_label.clone(),
            message: error.to_string(),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&bytes);
    }
    let output = child.wait_with_output().map_err(|error| Error::Command {
        command: command_label.clone(),
        message: error.to_string(),
    })?;
    if !output.status.success() {
        return Err(Error::Refused(format!(
            "{command_label} exited with {}",
            output.status
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).map_err(|error| Error::Json {
        what: "collected".to_owned(),
        source: error,
    })
}

/// The local `date -Is` header value.
#[must_use]
pub fn now_iso() -> String {
    Command::new("date")
        .arg("-Is")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kstat_parser_takes_the_three_fields() {
        let text = "365 1 0x01 28\nname type data\ndataset_name 7 example-pool/apps/example/a\nwrites 4 12\nnwritten 4 345\nzil_commit_count 4 6\n";
        let row = parse_kstat(text).expect("dataset row");
        assert_eq!(row.dataset, "example-pool/apps/example/a");
        assert_eq!(row.writes, 12);
        assert_eq!(row.nwritten, 345);
        assert_eq!(row.zil_commit_count, 6);
        assert!(parse_kstat("name type data\nwrites 4 1\n").is_none());
    }

    #[test]
    fn metrics_parser_matches_the_old_awk_names() {
        let text = "# HELP x\netcd_disk_wal_fsync_duration_seconds_sum 1.5\netcd_disk_wal_fsync_duration_seconds_count 100\netcd_disk_backend_commit_duration_seconds_sum 2.25\netcd_disk_backend_commit_duration_seconds_count 4\nother 9\n";
        let values = parse_metrics(text);
        assert_eq!(values.get("w_sum"), Some(&1.5));
        assert_eq!(values.get("w_count"), Some(&100.0));
        assert_eq!(values.get("c_sum"), Some(&2.25));
        assert_eq!(values.get("c_count"), Some(&4.0));
        assert_eq!(values.len(), 4);
    }

    #[test]
    fn group_matching_honours_boundaries_and_longest_prefix() {
        let groups = vec![
            Group::parse("other").expect("group"),
            Group::parse("group-a=example-pool/apps/a").expect("group"),
            Group::parse("group-b=example-pool/apps/b").expect("group"),
            Group::parse("group-c (mode=always)=example-pool/apps/c").expect("group"),
            Group::parse("group-c-specific=example-pool/apps/c/special").expect("group"),
        ];
        assert_eq!(group_for(&groups, "example-pool/apps/a"), "group-a");
        assert_eq!(group_for(&groups, "example-pool/apps/a/item"), "group-a");
        assert_eq!(group_for(&groups, "example-pool/apps/a-old"), "other");
        assert_eq!(
            group_for(&groups, "example-pool/apps/c"),
            "group-c (mode=always)"
        );
        assert_eq!(
            group_for(&groups, "example-pool/apps/c/special/item"),
            "group-c-specific"
        );
        assert_eq!(group_for(&groups, "example-pool/apps/b/item"), "group-b");
        assert_eq!(group_for(&groups, "elsewhere"), "other");
        assert_eq!(group_for(&[], "elsewhere"), "other");
    }

    #[test]
    fn seconds_must_be_positive_digits() {
        assert_eq!(parse_seconds("60"), Ok(60));
        assert_eq!(parse_seconds(""), Ok(60));
        assert_eq!(parse_seconds("0"), Err(SecondsError::Zero));
        assert_eq!(parse_seconds("00"), Err(SecondsError::Zero));
        assert_eq!(parse_seconds("+5"), Err(SecondsError::NotNumber));
        assert_eq!(parse_seconds("-5"), Err(SecondsError::NotNumber));
        assert_eq!(parse_seconds("5x"), Err(SecondsError::NotNumber));
        assert_eq!(parse_seconds("1.5"), Err(SecondsError::NotNumber));
    }

    #[test]
    fn remote_command_quotes_its_arguments() {
        let options = RemoteOptions {
            machine: "example-node".to_owned(),
            seconds: 5,
            ssh: PathBuf::from("example-ssh"),
            pool: "example-pool".to_owned(),
            probe_dir: PathBuf::from("/example-pool/scratch"),
            kstat_root: PathBuf::from("/proc/spl/kstat/zfs"),
            metrics_url: "http://metrics.example/metrics".to_owned(),
            metrics_service: "metrics".to_owned(),
            journal_unit: "example-unit".to_owned(),
            journal_match: "slow sync".to_owned(),
            groups: vec![
                Group::parse("other").expect("group"),
                Group::parse("group-a=example-pool/apps/a").expect("group"),
            ],
        };
        let command = remote_command(&options);
        assert!(command.contains("mktemp /run/czfs-zil.XXXXXX"));
        assert!(command.contains("--seconds 5"));
        assert!(command.contains("--pool example-pool"));
        assert!(command.contains("--probe-dir /example-pool/scratch"));
        assert!(command.contains("--kstat-root /proc/spl/kstat/zfs"));
        assert!(command.contains("--metrics-url http://metrics.example/metrics"));
        assert!(command.contains("--metrics-service metrics"));
        assert!(command.contains("--journal-unit example-unit"));
        assert!(command.contains("--journal-match 'slow sync'"));
        assert!(command.contains("--group other="));
        assert!(command.contains("--group group-a=example-pool/apps/a"));
        assert!(!command.contains("--probe-dir /example-other"));
    }
}
