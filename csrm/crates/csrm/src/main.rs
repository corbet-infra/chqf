#![forbid(unsafe_code)]
//! csrm: Storage Resource Management. v1 is DRY-RUN ONLY: it observes, projects and plans; it deletes nothing and freezes nothing.

mod collect;
mod config;
mod disks;
mod metrics;
mod model;
mod plan;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};

use config::Catalogue;
use model::{Observations, Plan};

#[derive(Parser)]
#[command(
    name = "csrm",
    version,
    about = "Storage Resource Management (v1: dry-run only)"
)]
struct Cli {
    /// The storage catalogue (TOML), generated from infra catalog/storage.
    #[arg(
        long,
        env = "CSRM_CATALOGUE",
        global = true,
        default_value = "/etc/csrm/catalogue.toml"
    )]
    catalogue: PathBuf,
    /// The observations file written by `collect` and read by the other commands.
    #[arg(
        long,
        env = "CSRM_STATE",
        global = true,
        default_value = "/var/lib/csrm/observations.json"
    )]
    state: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Validate the catalogue and exit.
    Check,
    /// Collect observations (JuiceFS metadata; `--s3` also lists buckets that carry credentials, within the call budget).
    Collect {
        /// Also the heavier trash and cache queries.
        #[arg(long)]
        deep: bool,
        #[arg(long)]
        s3: bool,
        /// Measured writeback staging in flight, `provider=bytes` (repeatable).
        #[arg(long = "staging", value_name = "PROVIDER=BYTES")]
        staging: Vec<String>,
    },
    /// Print the projection and the eviction plan per provider.
    Plan {
        #[arg(long)]
        json: bool,
    },
    /// Same plan as `plan`; refuses to run without `--dry-run`: v1 has no real levers.
    Evict {
        #[arg(long)]
        dry_run: bool,
    },
    /// A short human report of every bucket and account.
    Report,
    /// Prometheus text exposition (stdout, or atomically to `--textfile`).
    Metrics {
        #[arg(long)]
        textfile: Option<PathBuf>,
    },
    /// What lies on our own disks (work folders, compile caches, model files) and what of it nobody needs. Only reads.
    Disks {
        /// Where to look and what stays (TOML), see examples/disks.toml.
        #[arg(long, env = "CSRM_DISKS")]
        rules: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// The service entry: collect, plan, write the state and the metrics textfile.
    Run {
        #[arg(long)]
        deep: bool,
        #[arg(long)]
        s3: bool,
        #[arg(long)]
        textfile: Option<PathBuf>,
        #[arg(long = "staging", value_name = "PROVIDER=BYTES")]
        staging: Vec<String>,
    },
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn load_catalogue(p: &Path) -> Result<Catalogue, String> {
    Catalogue::parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?)
}

fn load_state(p: &Path) -> Result<Observations, String> {
    serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?)
        .map_err(|e| format!("{}: {e}", p.display()))
}

fn write_atomic(p: &Path, text: &str) -> Result<(), String> {
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, p).map_err(|e| format!("{}: {e}", p.display()))
}

fn parse_staging(items: &[String]) -> Result<Vec<(String, u64)>, String> {
    items
        .iter()
        .map(|s| {
            let (p, b) = s
                .split_once('=')
                .ok_or_else(|| format!("--staging wants PROVIDER=BYTES, got {s:?}"))?;
            Ok((p.to_string(), config::parse_bytes(b)?))
        })
        .collect()
}

fn collect_all(
    cat: &Catalogue,
    deep: bool,
    s3: bool,
    staging: &[String],
    previous: Option<Observations>,
    now: i64,
) -> Result<Observations, String> {
    let mut obs = previous.unwrap_or_default();
    for (name, vol) in &cat.volume {
        let (url, runner): (String, Box<dyn collect::juicefs::Sql>) = match &vol.meta_pod {
            Some(np) => {
                let (namespace, pod) = np.split_once('/').unwrap_or(("", np));
                (
                    String::new(),
                    Box::new(collect::juicefs::KubectlPsql {
                        namespace: namespace.into(),
                        pod: pod.into(),
                        db: vol.meta_db.clone().unwrap_or_else(|| name.clone()),
                    }),
                )
            }
            None => match std::env::var(&vol.meta_env) {
                Ok(u) => (u, Box::new(collect::juicefs::Psql)),
                Err(_) => {
                    eprintln!("csrm: volume {name}: ${} is not set, skipped", vol.meta_env);
                    continue;
                }
            },
        };
        match collect::juicefs::collect_volume(runner.as_ref(), &url, vol, deep, now) {
            Ok(mut o) => {
                if let (false, Some(old)) = (deep, obs.buckets.get(&vol.bucket)) {
                    o.garbage = old.garbage.clone(); // keep the last deep numbers between deep runs
                }
                obs.buckets.insert(vol.bucket.clone(), o);
            }
            Err(e) => eprintln!("csrm: volume {name}: {e}"),
        }
    }
    if s3 {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        for (name, b) in &cat.bucket {
            let (Some(cred), Some(p)) = (&b.credentials, cat.provider.get(&b.provider)) else {
                continue;
            };
            if cat.volume.values().any(|v| &v.bucket == name) {
                continue; // volumes have the cheaper truth
            }
            match collect::s3::operator(name, p, cred).and_then(|op| {
                rt.block_on(collect::s3::list_sum(
                    &op,
                    p.list_calls_per_hour.unwrap_or(1000),
                    now,
                ))
            }) {
                Ok((o, partial)) => {
                    if partial {
                        eprintln!(
                            "csrm: bucket {name}: listing stopped at the call budget (partial)"
                        );
                    }
                    obs.buckets.insert(name.clone(), o);
                }
                Err(e) => eprintln!("csrm: bucket {name}: {e}"),
            }
        }
    }
    for (p, b) in parse_staging(staging)? {
        obs.staging.insert(p, b);
    }
    Ok(obs)
}

fn plans(cat: &Catalogue, obs: &Observations, now: i64) -> Vec<Plan> {
    cat.provider
        .keys()
        .filter_map(|n| plan::plan(n, cat, obs, now))
        .collect()
}

fn gib(b: u64) -> String {
    format!("{:.1} GiB", b as f64 / 1_073_741_824.0)
}

fn print_plan(p: &Plan) {
    let pr = &p.projection;
    println!(
        "{}: stored {} + staging {} + rate {} = projected {} against line {} (allowance {}, headroom {:.1} %)",
        pr.provider,
        gib(pr.stored),
        gib(pr.staging),
        gib(pr.rate_term),
        gib(pr.projected),
        gib(pr.line),
        gib(pr.allowance),
        pr.headroom_ratio * 100.0
    );
    if p.excess == 0 {
        println!("  nothing to do");
        return;
    }
    println!("  excess {}: the dry-run plan would free", gib(p.excess));
    for s in &p.steps {
        println!(
            "    [{}] {} on {}: {}",
            s.rank,
            s.step,
            s.bucket,
            gib(s.bytes)
        );
    }
    println!("  covered by declared garbage: {}", p.covered);
    if let Some(l) = &p.hard_stop_lever {
        println!("  HARD STOP condition (v1 does nothing): {l}");
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    // The disks have rules of their own: a machine without the storage catalogue can be looked at too.
    if let Cmd::Disks { rules, json } = &cli.cmd {
        let report = disks::report(&disks::load(rules)?, now());
        if *json {
            let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
            println!("{text}");
        } else {
            disks::print(&report);
        }
        return Ok(());
    }
    let cat = load_catalogue(&cli.catalogue)?;
    match cli.cmd {
        Cmd::Disks { .. } => {} // answered above
        Cmd::Check => println!(
            "catalogue ok: {} providers, {} buckets, {} volumes",
            cat.provider.len(),
            cat.bucket.len(),
            cat.volume.len()
        ),
        Cmd::Collect { deep, s3, staging } => {
            let t = now();
            let obs = collect_all(&cat, deep, s3, &staging, load_state(&cli.state).ok(), t)?;
            write_atomic(
                &cli.state,
                &serde_json::to_string_pretty(&obs).map_err(|e| e.to_string())?,
            )?;
            println!(
                "collected {} buckets into {}",
                obs.buckets.len(),
                cli.state.display()
            );
        }
        Cmd::Plan { json } => {
            let ps = plans(&cat, &load_state(&cli.state)?, now());
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ps).map_err(|e| e.to_string())?
                );
            } else {
                ps.iter().for_each(print_plan);
            }
        }
        Cmd::Evict { dry_run } => {
            if !dry_run {
                return Err("csrm v1 is dry-run only: pass --dry-run (real levers come after the plans have been reviewed)".into());
            }
            plans(&cat, &load_state(&cli.state)?, now())
                .iter()
                .for_each(print_plan);
            println!("dry run: nothing was deleted or frozen");
        }
        Cmd::Report => {
            let obs = load_state(&cli.state)?;
            let t = now();
            for (name, b) in &cat.bucket {
                match obs.buckets.get(name) {
                    Some(o) => println!(
                        "{:<22} {:<8} {:>12} {:>10} objects  garbage {:?}  ({}, {} s old)",
                        name,
                        b.provider,
                        gib(o.bytes),
                        o.objects,
                        o.garbage,
                        o.source,
                        t - o.collected_at
                    ),
                    None => println!("{name:<22} {:<8} never collected", b.provider),
                }
            }
            plans(&cat, &obs, t).iter().for_each(print_plan);
        }
        Cmd::Metrics { textfile } => {
            let t = now();
            let obs = load_state(&cli.state)?;
            let text = metrics::render(&cat, &obs, &plans(&cat, &obs, t), t);
            match textfile {
                Some(p) => write_atomic(&p, &text)?,
                None => print!("{text}"),
            }
        }
        Cmd::Run {
            deep,
            s3,
            textfile,
            staging,
        } => {
            let t = now();
            let obs = collect_all(&cat, deep, s3, &staging, load_state(&cli.state).ok(), t)?;
            write_atomic(
                &cli.state,
                &serde_json::to_string_pretty(&obs).map_err(|e| e.to_string())?,
            )?;
            let ps = plans(&cat, &obs, t);
            ps.iter().for_each(print_plan);
            if let Some(p) = textfile {
                write_atomic(&p, &metrics::render(&cat, &obs, &ps, t))?;
            }
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("csrm: {e}");
        std::process::exit(1);
    }
}
