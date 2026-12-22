//! The `czfs` command: print a plan; execute it only with `--apply`; sample
//! ZIL load; prove the volume-root guard.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    match cli.command {
        Command::Plan { command } => match command {
            PlanCommand::Converge {
                decl,
                state,
                zfs,
                apply,
            } => {
                plan_converge(&decl, state.as_deref(), &zfs, apply, wire)?;
                Ok(ExitCode::SUCCESS)
            }
            PlanCommand::Reset {
                instance,
                state,
                apply,
            } => {
                plan_reset_command(&instance, &state, apply, wire)?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Layout { command } => match command {
            LayoutCommand::Verify { decl, sfdisk } => layout_verify(&decl, &sfdisk, wire),
        },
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

fn plan_converge(
    decl_path: &Path,
    state_path: Option<&Path>,
    zfs_program: &str,
    apply: bool,
    wire: EventsWire,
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
    print_plan(
        &converged.plan,
        apply,
        Some(&converged.report.ownership.skipped),
        wire,
    )
}

fn layout_verify(decl_path: &Path, sfdisk_program: &str, wire: EventsWire) -> Result<ExitCode> {
    let decl: LayoutDecl = read_json(decl_path, "layout declaration")?;
    let tables = CommandSfdisk::with_program(sfdisk_program);
    let mut log = cdrv::EventLog::new(hostname(), cdrv::Source::from_name(cdrv::Source::CZFS), 1);
    let (plan, report) = czfs::layout::verify(&decl, &tables, &mut log, now())?;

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

    print_events(&plan.events, wire)?;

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
    wire: EventsWire,
) -> Result<()> {
    let state: FixtureState = read_json(state_path, "state")?;
    let disk = state
        .instances
        .get(instance)
        .cloned()
        .ok_or_else(|| Error::UnknownInstance(instance.to_owned()))?;
    let zfs = FixtureZfs::new(&state);
    let fs = FixtureFs::new(&state);
    let mut log = cdrv::EventLog::new(hostname(), cdrv::Source::from_name(cdrv::Source::CZFS), 1);
    let plan = plan_reset(&disk, CLEAN, &zfs, &fs, &mut log, now())?;
    print_plan(&plan, apply, None, wire)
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

/// Print every event as one JSON line on standard error, in the chosen
/// wire shape. Legacy keeps today's conversion; CloudEvents never falls
/// back to legacy, so a run's event stream stays one shape.
fn print_events(events: &[cdrv::Event], wire: EventsWire) -> Result<()> {
    for event in events {
        let line = match wire {
            EventsWire::Legacy => {
                let legacy = event.to_legacy().map_err(|error| Error::Json {
                    what: "event".to_owned(),
                    source: serde_json::Error::io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        error.to_string(),
                    )),
                })?;
                serde_json::to_string(&legacy).map_err(|error| Error::Json {
                    what: "event".to_owned(),
                    source: error,
                })?
            }
            EventsWire::CloudEvents => {
                let cloud =
                    cevt::Event::from_legacy(event.to_legacy().map_err(|error| Error::Json {
                        what: "event".to_owned(),
                        source: serde_json::Error::io(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            error.to_string(),
                        )),
                    })?);
                serde_json::to_string(&cloud).map_err(|error| Error::Json {
                    what: "event".to_owned(),
                    source: error,
                })?
            }
        };
        eprintln!("{line}");
    }
    Ok(())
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
    wire: EventsWire,
) -> Result<()> {
    for action in &plan.actions {
        println!("{}", action.render());
    }
    print_events(&plan.events, wire)?;
    let mut skipped = 0_usize;
    for line in planning_skips.unwrap_or_default() {
        eprintln!("czfs: skipped: {line}");
        skipped += 1;
    }
    let mut failed = 0_usize;
    if apply {
        for line in plan.run(&CommandRunner)? {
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

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "localhost".to_owned())
}
