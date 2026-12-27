//! The `czfs` command: print a plan; execute it only with `--apply`; sample
//! ZIL load; prove the volume-root guard.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use cdrv::Timestamp;
use clap::{Parser, Subcommand};

use czfs::disks::{CLEAN, plan_reset};
use czfs::fixture::{FixtureFs, FixtureState, FixtureZfs};
use czfs::layout::{CommandSfdisk, LayoutDecl};
use czfs::plan::{CommandRunner, Plan};
use czfs::zil::{CollectOptions, Group, RemoteOptions, SecondsError};
use czfs::{CommandZfs, Declaration, Error, RealFs, Result};

#[derive(Debug, Parser)]
#[command(
    name = "czfs",
    version,
    about = "Storage convergence and instance disks for the VM/GPU system"
)]
struct Cli {
    /// Wire shape of the stderr event lines (`legacy` or `cloud_events`;
    /// default from `CZFS_EVENTS_WIRE`, else `cloud_events`).
    #[arg(long, global = true, env = "CZFS_EVENTS_WIRE")]
    events_wire: Option<String>,
    /// Append the events to this file (CloudEvents 1.0, one per line), whose
    /// numbers go on across runs, and print each recorded line; without it
    /// there are no events. `CZFS_HOST` names the host in them, else the
    /// kernel. A plan without `--apply` has none.
    #[arg(long, global = true, env = "CZFS_EVENTS_OUT")]
    events_out: Option<OsString>,
    #[command(subcommand)]
    command: Command,
}

/// Wire shape of the stderr event lines. CloudEvents 1.0 is now the
/// default; legacy remains selectable via `--events-wire legacy` or
/// `CZFS_EVENTS_WIRE=legacy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum EventsWire {
    Legacy,
    #[default]
    CloudEvents,
}

fn parse_events_wire(text: Option<&str>) -> std::result::Result<EventsWire, ExitCode> {
    match text {
        None => Ok(EventsWire::CloudEvents),
        Some("legacy") => Ok(EventsWire::Legacy),
        Some(value) if value == "cloud_events" || value == "cloud-events" => {
            Ok(EventsWire::CloudEvents)
        }
        Some(_) => {
            eprintln!("czfs: events wire must be legacy or cloud_events");
            Err(ExitCode::from(2))
        }
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print a plan; nothing runs without --apply.
    Plan {
        #[command(subcommand)]
        command: PlanCommand,
    },
    /// Verify live partition tables against a layout declaration.
    Layout {
        #[command(subcommand)]
        command: LayoutCommand,
    },
    /// Sample the synchronous-write load of a ZFS pool.
    ZilSample {
        #[command(subcommand)]
        command: Box<ZilCommand>,
    },
    /// Prove the immutable volume-root guard (root only).
    GuardProof,
    /// Tag every mount of the named file system types `x-gvfs-hide`, and keep
    /// on, so that none shows as an ejectable Device (needs `findmnt`).
    Hide {
        /// The file system types, separated by commas, as in `nfs4,nfs,cifs`.
        types: String,
    },
    /// Give a running LXC container the host's current mount of a volume (root).
    /// It works on any FUSE mount, not only ZFS.
    Attach {
        /// The mount on the host, the container's init
        /// process, and the path inside the container.
        #[arg(value_name = "SOURCE PID TARGET", trailing_var_arg = true)]
        args: Vec<OsString>,
    },
}

#[derive(Debug, Subcommand)]
enum PlanCommand {
    /// Converge dataset shape and ownership from a declaration.
    Converge {
        /// The nixstorage-style declaration, as JSON.
        #[arg(long)]
        decl: PathBuf,
        /// Recorded zfs and filesystem observations; without it, live `zfs` and filesystem observations are used.
        #[arg(long)]
        state: Option<PathBuf>,
        /// Path or program name for `zfs` when `--state` is absent.
        #[arg(long, default_value = "zfs")]
        zfs: String,
        /// Execute the plan. Without it, only the commands are printed.
        #[arg(long)]
        apply: bool,
    },
    /// Plan a reset of an instance disk to its @clean snapshot.
    Reset {
        /// The instance whose disk to reset.
        instance: String,
        /// Recorded observations and the instance disk binding.
        #[arg(long)]
        state: PathBuf,
        /// Execute the plan. Without it, only the commands are printed.
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Debug, Subcommand)]
enum LayoutCommand {
    /// Verify live partition tables against a nixstorage.layout declaration (read-only).
    Verify {
        /// The nixstorage.layout JSON file (or $NIXSTORAGE_LAYOUT_VERIFY_CONFIG).
        #[arg(long, env = "NIXSTORAGE_LAYOUT_VERIFY_CONFIG")]
        decl: PathBuf,
        /// Path or program name for `sfdisk`.
        #[arg(long, default_value = "sfdisk")]
        sfdisk: String,
    },
}

#[derive(Debug, Subcommand)]
enum ZilCommand {
    /// Read kstat, metrics, zpool, probes and journal on the node; print one JSON object.
    Collect {
        /// Sampling interval, in seconds (positive decimal digits).
        #[arg(long, default_value = "60", allow_hyphen_values = true)]
        seconds: String,
        /// The pool whose `/proc/spl/kstat/zfs/<pool>/objset-*` is read.
        #[arg(long)]
        pool: String,
        /// An existing scratch directory; `collect` creates its own subdirectory inside it.
        #[arg(long)]
        probe_dir: PathBuf,
        /// The kstat root directory.
        #[arg(long, default_value = czfs::zil::DEFAULT_KSTAT_ROOT)]
        kstat_root: PathBuf,
        /// The metrics URL to scrape (required).
        #[arg(long)]
        metrics_url: String,
        /// The service name used in the report headings (required).
        #[arg(long)]
        metrics_service: String,
        /// The journal unit name (required).
        #[arg(long)]
        journal_unit: String,
        /// The journal line match text (required).
        #[arg(long)]
        journal_match: String,
        /// A dataset group as `LABEL=PREFIX` (or bare `LABEL` for a catch-all); repeatable.
        #[arg(long = "group", value_name = "LABEL=PREFIX")]
        groups: Vec<String>,
    },
    /// Format a collected JSON object as the report text.
    Report {
        /// The collected JSON file; standard input when omitted.
        #[arg(long)]
        input: Option<PathBuf>,
    },
    /// Collect through an ssh command (binary streamed on stdin) and print the report.
    Run {
        /// The machine name passed to the ssh command and printed in the header.
        machine: String,
        /// Sampling interval, in seconds (positive decimal digits).
        #[arg(default_value = "60", allow_hyphen_values = true)]
        seconds: String,
        /// The ssh command: invoked as `<ssh> <machine> <remote shell command>`.
        #[arg(long)]
        ssh: PathBuf,
        /// The pool whose datasets are sampled.
        #[arg(long)]
        pool: String,
        /// An existing scratch directory on the node; `collect` creates its own subdirectory inside it.
        #[arg(long)]
        probe_dir: PathBuf,
        /// The kstat root directory on the node.
        #[arg(long, default_value = czfs::zil::DEFAULT_KSTAT_ROOT)]
        kstat_root: PathBuf,
        /// The metrics URL on the node (required).
        #[arg(long)]
        metrics_url: String,
        /// The service name used in the report headings (required).
        #[arg(long)]
        metrics_service: String,
        /// The journal unit name (required).
        #[arg(long)]
        journal_unit: String,
        /// The journal line match text (required).
        #[arg(long)]
        journal_match: String,
        /// A dataset group as `LABEL=PREFIX` (or bare `LABEL` for a catch-all); repeatable.
        #[arg(long = "group", value_name = "LABEL=PREFIX")]
        groups: Vec<String>,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("czfs: {error}");
            ExitCode::FAILURE
        }
    }
}

fn resolve_seconds(text: &str) -> std::result::Result<u64, ExitCode> {
    match czfs::zil::parse_seconds(text) {
        Ok(seconds) => Ok(seconds),
        Err(SecondsError::NotNumber) => {
            eprintln!("czfs: seconds must be a number");
            Err(ExitCode::from(1))
        }
        Err(SecondsError::Zero) => {
            eprintln!("czfs: seconds must be greater than zero");
            Err(ExitCode::from(2))
        }
    }
}

fn resolve_groups(specs: &[String]) -> std::result::Result<Vec<Group>, ExitCode> {
    specs
        .iter()
        .map(|spec| {
            Group::parse(spec).map_err(|message| {
                eprintln!("czfs: {message}");
                ExitCode::from(2)
            })
        })
        .collect()
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    let wire = match parse_events_wire(cli.events_wire.as_deref()) {
        Ok(wire) => wire,
        Err(code) => return Ok(code),
    };
    let events = Events {
        wire,
        // Set and empty, as a unit file may leave the variable, names no file.
        out: cli
            .events_out
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    };
    match cli.command {
        Command::Plan { command } => match command {
            PlanCommand::Converge {
                decl,
                state,
                zfs,
                apply,
            } => {
                plan_converge(&decl, state.as_deref(), &zfs, apply, &events)?;
                Ok(ExitCode::SUCCESS)
            }
            PlanCommand::Reset {
                instance,
                state,
                apply,
            } => {
                plan_reset_command(&instance, &state, apply, &events)?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Layout { command } => match command {
            LayoutCommand::Verify { decl, sfdisk } => layout_verify(&decl, &sfdisk, &events),
        },
        Command::Hide { types } => {
            let types = types.split(',').map(str::to_string).collect();
            czfs::hide::watch(&czfs::hide::Files::default(), &types).map_err(|source| {
                Error::Io {
                    path: czfs::hide::Files::default().utab,
                    source,
                }
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Attach { args } => Ok(attach(&args)),
        Command::ZilSample { command } => match *command {
            ZilCommand::Collect {
                seconds,
                pool,
                probe_dir,
                kstat_root,
                metrics_url,
                metrics_service,
                journal_unit,
                journal_match,
                groups,
            } => {
                let seconds = match resolve_seconds(&seconds) {
                    Ok(seconds) => seconds,
                    Err(code) => return Ok(code),
                };
                let groups = match resolve_groups(&groups) {
                    Ok(groups) => groups,
                    Err(code) => return Ok(code),
                };
                zil_collect(&CollectOptions {
                    seconds,
                    pool,
                    kstat_root,
                    metrics_url,
                    metrics_service,
                    journal_unit,
                    journal_match,
                    groups,
                    probe_dir,
                })?;
                Ok(ExitCode::SUCCESS)
            }
            ZilCommand::Report { input } => zil_report(input.as_deref()),
            ZilCommand::Run {
                machine,
                seconds,
                ssh,
                pool,
                probe_dir,
                kstat_root,
                metrics_url,
                metrics_service,
                journal_unit,
                journal_match,
                groups,
            } => {
                let seconds = match resolve_seconds(&seconds) {
                    Ok(seconds) => seconds,
                    Err(code) => return Ok(code),
                };
                let groups = match resolve_groups(&groups) {
                    Ok(groups) => groups,
                    Err(code) => return Ok(code),
                };
                zil_run(&RemoteOptions {
                    machine,
                    seconds,
                    ssh,
                    pool,
                    probe_dir,
                    kstat_root,
                    metrics_url,
                    metrics_service,
                    journal_unit,
                    journal_match,
                    groups,
                })?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::GuardProof => {
            let mut stdout = std::io::stdout();
            let mut stderr = std::io::stderr();
            let code = czfs::guard::run(&czfs::guard::RealSys, &mut stdout, &mut stderr)?;
            Ok(ExitCode::from(code))
        }
    }
}

fn attach(args: &[OsString]) -> ExitCode {
    let [source, pid, target] = args else {
        eprintln!("attach: usage: czfs attach SOURCE PID TARGET");
        return ExitCode::from(64);
    };
    let done = czfs::attach::attach(source, &pid.to_string_lossy(), target, "fuse", |line| {
        println!("attach: {line}");
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            eprintln!("attach: {}", refusal.message);
            ExitCode::from(refusal.code)
        }
    }
}

fn plan_converge(
    decl_path: &Path,
    state_path: Option<&Path>,
    zfs_program: &str,
    apply: bool,
    events: &Events,
) -> Result<()> {
    let decl: Declaration = read_json(decl_path, "declaration")?;
    let converged = match state_path {
        Some(state_path) => {
            let state: FixtureState = read_json(state_path, "state")?;
            let zfs = FixtureZfs::new(&state);
            let fs = FixtureFs::new(&state);
            czfs::converge(&decl, &zfs, &fs, &hostname(), now())?
        }
        None => czfs::converge(
            &decl,
            &CommandZfs::with_program(zfs_program),
            &RealFs,
            &hostname(),
            now(),
        )?,
    };
    // What no action of the plan shows belongs in the ordinary log.
    for dataset in &converged.report.shape.missing {
        eprintln!("czfs: missing dataset: {dataset} (never created)");
    }
    for path in &converged.report.ownership.absent {
        eprintln!("czfs: no directory at {} (never created)", path.display());
    }
    print_plan(
        &converged.plan,
        apply,
        Some(&converged.report.ownership.skipped),
        events,
    )
}

fn layout_verify(decl_path: &Path, sfdisk_program: &str, events: &Events) -> Result<ExitCode> {
    let decl: LayoutDecl = read_json(decl_path, "layout declaration")?;
    let tables = CommandSfdisk::with_program(sfdisk_program);
    let at = now();
    let mut log = builder_log(at);
    let (plan, report) = czfs::layout::verify(&decl, &tables, &mut log, at)?;

    if decl.targets.is_empty() {
        println!("SKIP  no layout targets declared");
    } else {
        for target in &report.targets {
            if target.skipped {
                println!("SKIP  {}: device not attached", target.name);
                continue;
            }
            for check in &target.checks {
                let verdict = if check.ok { "PASS" } else { "FAIL" };
                match check.partition {
                    Some(partition) => println!(
                        "{verdict}  {} partition {partition} {}: {}",
                        target.name, check.field, check.detail
                    ),
                    None => println!(
                        "{verdict}  {} {}: {}",
                        target.name, check.field, check.detail
                    ),
                }
            }
        }
    }

    events.record(&plan.events)?;

    Ok(if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn plan_reset_command(
    instance: &str,
    state_path: &Path,
    apply: bool,
    events: &Events,
) -> Result<()> {
    let state: FixtureState = read_json(state_path, "state")?;
    let disk = state
        .instances
        .get(instance)
        .cloned()
        .ok_or_else(|| Error::UnknownInstance(instance.to_owned()))?;
    let zfs = FixtureZfs::new(&state);
    let fs = FixtureFs::new(&state);
    let at = now();
    let mut log = builder_log(at);
    let plan = plan_reset(&disk, CLEAN, &zfs, &fs, &mut log, at)?;
    print_plan(&plan, apply, None, events)
}

fn zil_collect(options: &CollectOptions) -> Result<()> {
    let collected = czfs::zil::collect(options)?;
    let json = serde_json::to_string(&collected).map_err(|error| Error::Json {
        what: "collected".to_owned(),
        source: error,
    })?;
    println!("{json}");
    Ok(())
}

fn zil_report(input: Option<&Path>) -> Result<ExitCode> {
    let text = match input {
        Some(path) => std::fs::read_to_string(path).map_err(|error| Error::Io {
            path: path.to_path_buf(),
            source: error,
        })?,
        None => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| Error::Io {
                    path: PathBuf::from("<stdin>"),
                    source: error,
                })?;
            text
        }
    };
    let collected: czfs::zil::Collected =
        serde_json::from_str(&text).map_err(|error| Error::Json {
            what: "collected".to_owned(),
            source: error,
        })?;
    if collected.seconds == 0 {
        eprintln!("czfs: seconds must be greater than zero");
        return Ok(ExitCode::from(2));
    }
    print!("{}", czfs::zil::report(&collected)?);
    Ok(ExitCode::SUCCESS)
}

fn zil_run(options: &RemoteOptions) -> Result<()> {
    use std::io::Write;
    let mut stdout = std::io::stdout();
    writeln!(stdout, "### {} {}", options.machine, czfs::zil::now_iso()).map_err(|error| {
        Error::Io {
            path: PathBuf::from("<stdout>"),
            source: error,
        }
    })?;
    stdout.flush().map_err(|error| Error::Io {
        path: PathBuf::from("<stdout>"),
        source: error,
    })?;
    let collected = czfs::zil::run_remote(options)?;
    print!("{}", czfs::zil::report(&collected)?);
    Ok(())
}

/// How long an append waits for its turn at the events file. A run must never
/// hang on whoever holds the lock: past this its events are not written.
const EVENTS_WAIT_LIMIT: Duration = Duration::from_secs(5);

/// Where a run's events go: the events file, when one is named, and each
/// recorded line on standard error. Without a file there are no event lines:
/// a number that no file keeps would tell a reader of events that were lost.
struct Events {
    wire: EventsWire,
    out: Option<PathBuf>,
}

impl Events {
    /// The line of one event, in the chosen wire shape. CloudEvents never falls
    /// back to legacy, so a run's event stream stays one shape.
    fn line(&self, event: &cevt::Event) -> Result<String> {
        match self.wire {
            EventsWire::Legacy => serde_json::to_string(&event.to_legacy().map_err(event_error)?),
            EventsWire::CloudEvents => serde_json::to_string(event),
        }
        .map_err(|source| Error::Json {
            what: "event".to_owned(),
            source,
        })
    }

    /// The events file, if one is named. A host that names no machine gives
    /// none: it is said, and the run goes on.
    fn file(&self) -> Option<cevt::EventsFile> {
        let path = self.out.as_ref()?;
        cevt::host_name(std::env::var("CZFS_HOST").ok().as_deref())
            .and_then(|host| cevt::EventsFile::new(path, &host, cdrv::Source::CZFS))
            .inspect_err(|error| eprintln!("czfs: events are not recorded: {error}"))
            .ok()
            .map(|file| file.with_wait_limit(EVENTS_WAIT_LIMIT))
    }

    /// Append every event to the file and print it as written there. A failed
    /// write is said and stops nothing; a lock that is not free is waited for
    /// once, not once per event.
    fn record(&self, events: &[cdrv::Event]) -> Result<()> {
        let Some(file) = self.file() else {
            return Ok(());
        };
        for event in events {
            match file.append_event(cloud(event)?) {
                Ok(written) => eprintln!("{}", self.line(&written)?),
                Err(error @ cevt::EventsFileError::Busy(_)) => {
                    eprintln!("czfs: event not recorded: {error}; nor any after it");
                    break;
                }
                Err(error) => eprintln!("czfs: event not recorded: {error}"),
            }
        }
        Ok(())
    }
}

/// The CloudEvents form of an event of the library.
fn cloud(event: &cdrv::Event) -> Result<cevt::Event> {
    Ok(cevt::Event::from_legacy(
        event.to_legacy().map_err(event_error)?,
    ))
}

fn event_error(error: impl std::fmt::Display) -> Error {
    Error::Json {
        what: "event".to_owned(),
        source: serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            error.to_string(),
        )),
    }
}

/// Print the plan and, with `apply`, run it.
///
/// `planning_skips` is `Some` for a convergence pass: the errors planning
/// tolerated (as `reconcile.sh` did). Each is one `czfs: skipped:` line, each
/// failed `chown` or `chmod` adds one, and the pass ends with one
/// `czfs: skipped N error(s)` line. An action that could not be started or that
/// failed is not counted as applied and makes the run fail, after the other
/// actions have run. A path planning could not read leaves the exit status 0.
fn print_plan(
    plan: &Plan,
    apply: bool,
    planning_skips: Option<&[String]>,
    events: &Events,
) -> Result<()> {
    for action in &plan.actions {
        println!("{}", action.render());
    }
    let mut skipped = 0_usize;
    for line in planning_skips.unwrap_or_default() {
        eprintln!("czfs: skipped: {line}");
        skipped += 1;
    }
    let mut failed = 0_usize;
    // A plan that is only shown has no events; one that is run has them once it
    // has run.
    if apply {
        let ran = plan.run(&CommandRunner);
        // Of a run in which an action failed, only the findings hold: nothing
        // it planned to do is told as done.
        let whole = ran.as_ref().is_ok_and(Vec::is_empty);
        let holds: Vec<cdrv::Event> = plan
            .events
            .iter()
            .filter(|event| whole || event.severity != cdrv::Severity::Info)
            .cloned()
            .collect();
        events.record(&holds)?;
        for line in ran? {
            eprintln!("czfs: skipped: {line}");
            skipped += 1;
            failed += 1;
        }
        eprintln!("czfs: applied {} action(s)", plan.actions.len() - failed);
    } else {
        eprintln!(
            "czfs: {} action(s) planned; nothing runs without --apply",
            plan.actions.len()
        );
    }
    if planning_skips.is_some() {
        eprintln!("czfs: skipped {skipped} error(s)");
    }
    if failed > 0 {
        return Err(Error::Refused(format!(
            "{failed} of {} action(s) failed and were not applied",
            plan.actions.len()
        )));
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> Result<T> {
    let text = std::fs::read_to_string(path).map_err(|error| Error::Io {
        path: path.to_path_buf(),
        source: error,
    })?;
    serde_json::from_str(&text).map_err(|error| Error::Json {
        what: format!("{what} {}", path.display()),
        source: error,
    })
}

fn now() -> Timestamp {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        });
    Timestamp::from_millis(millis)
}

/// A log to build events with. Its host and numbers are never shown: the events
/// file gives each event its own.
fn builder_log(at: Timestamp) -> cdrv::EventLog {
    cdrv::EventLog::new(
        hostname(),
        cdrv::Source::from_name(cdrv::Source::CZFS),
        at.as_millis(),
    )
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "localhost".to_owned())
}
