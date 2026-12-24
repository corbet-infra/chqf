//! Ownership and top-directory mode convergence, the port of `reconcile.sh`.
//!
//! Order is the contract: roots first (a root's recursive sweep may reclaim a
//! nested app leaf, which must therefore run later), then leaves shallowest
//! first so the most specific declaration wins. `chown` is mis-owned-only and
//! always `-h`; `chmod` is the top directory only, never `-R`.
//!
//! Like `reconcile.sh` (`set -u` only, on purpose), one unreadable path costs
//! one logged line and never the pass: a walk error is recorded in
//! [`OwnershipReport::skipped`], and the `chown` and `chmod` actions are
//! [tolerant](crate::plan::Action::tolerant).

use std::path::{Path, PathBuf};

use cdrv::{EventLog, Severity, Subject, Timestamp};
use serde_json::json;

use crate::decl::{Declaration, Owned};
use crate::error::Result;
use crate::fs::Fs;
use crate::plan::{Action, Plan};

/// What ownership convergence found and planned.
#[derive(Debug, Clone, Default)]
pub struct OwnershipReport {
    /// Every ownership or mode change.
    pub changes: Vec<OwnershipChange>,
    /// Declared paths that are absent; they are never created.
    pub absent: Vec<PathBuf>,
    /// Paths declared `reconcile = false`, reported and never touched.
    pub carve_outs: Vec<PathBuf>,
    /// One line per path the planning could not read (a directory or entry the
    /// walk failed on, a root that could not be examined). Each cost that one
    /// path; every other root and leaf was planned as usual.
    pub skipped: Vec<String>,
}

/// One ownership or mode change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipChange {
    /// The declared root or leaf.
    pub path: PathBuf,
    /// `owner` or `mode`.
    pub field: &'static str,
    /// What the path has now.
    pub current: String,
    /// What the declaration wants.
    pub desired: String,
    /// How many paths the change covers (one for a top-directory change).
    pub paths: usize,
}

/// The most bytes of paths one `chown` call is given. A call whose arguments
/// do not fit the kernel's limit (about 2 MiB with the environment) never
/// starts, so a large tree takes several calls.
pub const CHOWN_PATH_BYTES: usize = 128 * 1024;

/// One `chown -h` per group of paths that fits [`CHOWN_PATH_BYTES`].
fn chown_actions(wanted: &str, paths: &[PathBuf]) -> Vec<Action> {
    let prefix = || vec!["chown".to_owned(), "-h".to_owned(), wanted.to_owned()];
    let mut actions = Vec::new();
    let mut argv = prefix();
    let mut bytes = 0;
    for path in paths {
        let path = path.display().to_string();
        // the NUL and the pointer each argument costs beside its own bytes
        let cost = path.len() + 9;
        if bytes + cost > CHOWN_PATH_BYTES && bytes > 0 {
            actions.push(Action::tolerant(std::mem::replace(&mut argv, prefix())));
            bytes = 0;
        }
        bytes += cost;
        argv.push(path);
    }
    if bytes > 0 {
        actions.push(Action::tolerant(argv));
    }
    actions
}

/// Which declaration a path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Root,
    Leaf,
}

/// Plan the ownership half of a convergence pass.
pub fn converge(
    decl: &Declaration,
    fs: &dyn Fs,
    log: &mut EventLog,
    at: Timestamp,
) -> Result<(Plan, OwnershipReport)> {
    // A malformed mode fails the whole pass before any action is planned.
    for owned in decl
        .reconciler
        .roots
        .values()
        .chain(decl.reconciler.leaves.values())
    {
        owned.mode_bits()?;
    }

    let mut prune: Vec<PathBuf> = decl.reconciler.prune.iter().map(PathBuf::from).collect();
    for (path, owned) in decl
        .reconciler
        .roots
        .iter()
        .chain(decl.reconciler.leaves.iter())
    {
        if !owned.reconcile {
            prune.push(PathBuf::from(path));
        }
    }

    let mut plan = Plan::new();
    let mut report = OwnershipReport::default();

    for (path, owned) in &decl.reconciler.roots {
        reconcile_one(
            Path::new(path),
            owned,
            Kind::Root,
            &prune,
            fs,
            log,
            at,
            &mut plan,
            &mut report,
        )?;
    }

    let mut leaves: Vec<(&String, &Owned)> = decl.reconciler.leaves.iter().collect();
    leaves.sort_by(|(left, _), (right, _)| {
        left.len().cmp(&right.len()).then_with(|| left.cmp(right))
    });
    for (path, owned) in leaves {
        reconcile_one(
            Path::new(path),
            owned,
            Kind::Leaf,
            &prune,
            fs,
            log,
            at,
            &mut plan,
            &mut report,
        )?;
    }

    Ok((plan, report))
}

#[allow(clippy::too_many_arguments)]
fn reconcile_one(
    path: &Path,
    owned: &Owned,
    kind: Kind,
    prune: &[PathBuf],
    fs: &dyn Fs,
    log: &mut EventLog,
    at: Timestamp,
    plan: &mut Plan,
    report: &mut OwnershipReport,
) -> Result<()> {
    let shown = path.display().to_string();
    let subject = || Subject::dataset(shown.clone());

    if !owned.reconcile {
        report.carve_outs.push(path.to_path_buf());
        plan.emit(log.emit(
            at,
            "dataset.converged",
            subject(),
            Severity::Info,
            json!({ "path": shown, "carve_out": true, "detail": "declared, never touched" }),
        ));
        return Ok(());
    }

    let metadata = match fs.meta(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            // reconcile.sh: "unreadable via stat -- skip".
            report.skipped.push(error.to_string());
            return Ok(());
        }
    };
    let Some(metadata) = metadata else {
        report.absent.push(path.to_path_buf());
        plan.emit(log.emit(
            at,
            "dataset.drift",
            subject(),
            Severity::Warn,
            json!({
                "path": shown,
                "reason": "absent",
                "detail": "absent paths are reported, never created",
            }),
        ));
        return Ok(());
    };
    if !metadata.is_dir {
        report.absent.push(path.to_path_buf());
        plan.emit(log.emit(
            at,
            "dataset.drift",
            subject(),
            Severity::Warn,
            json!({
                "path": shown,
                "reason": "not_a_directory",
                "detail": "only directories are reconciled",
            }),
        ));
        return Ok(());
    }

    let mode = owned.mode_bits()?;
    let recursive = kind == Kind::Leaf || owned.recurse;
    let wanted = format!("{}:{}", owned.uid, owned.gid);
    let mut changed = false;
    let mut skipped = 0;

    if recursive {
        let walk = fs.mis_owned(path, owned.uid, owned.gid, prune);
        skipped = walk.skipped.len();
        report.skipped.extend(walk.skipped);
        let paths = walk.paths;
        if !paths.is_empty() {
            for action in chown_actions(&wanted, &paths) {
                plan.push(action);
            }
            report.changes.push(OwnershipChange {
                path: path.to_path_buf(),
                field: "owner",
                current: "mis-owned paths".to_owned(),
                desired: wanted.clone(),
                paths: paths.len(),
            });
            plan.emit(log.emit(
                at,
                "dataset.drift",
                subject(),
                Severity::Warn,
                json!({
                    "path": shown,
                    "field": "owner",
                    "desired": wanted,
                    "recursive": true,
                    "paths": paths.len(),
                }),
            ));
            changed = true;
        }
    } else if (metadata.uid, metadata.gid) != (owned.uid, owned.gid) {
        plan.push(Action::tolerant([
            "chown".to_owned(),
            "-h".to_owned(),
            wanted.clone(),
            shown.clone(),
        ]));
        report.changes.push(OwnershipChange {
            path: path.to_path_buf(),
            field: "owner",
            current: format!("{}:{}", metadata.uid, metadata.gid),
            desired: wanted.clone(),
            paths: 1,
        });
        plan.emit(log.emit(
            at,
            "dataset.drift",
            subject(),
            Severity::Warn,
            json!({
                "path": shown,
                "field": "owner",
                "current": format!("{}:{}", metadata.uid, metadata.gid),
                "desired": wanted,
            }),
        ));
        changed = true;
    }

    if metadata.permissions() != mode {
        let desired_mode = format!("{mode:04o}");
        plan.push(Action::tolerant([
            "chmod".to_owned(),
            desired_mode.clone(),
            shown.clone(),
        ]));
        report.changes.push(OwnershipChange {
            path: path.to_path_buf(),
            field: "mode",
            current: format!("{:04o}", metadata.permissions()),
            desired: desired_mode.clone(),
            paths: 1,
        });
        plan.emit(log.emit(
            at,
            "dataset.drift",
            subject(),
            Severity::Warn,
            json!({
                "path": shown,
                "field": "mode",
                "current": format!("{:04o}", metadata.permissions()),
                "desired": desired_mode,
                "detail": "top directory only",
            }),
        ));
        changed = true;
    }

    if !changed && skipped == 0 {
        plan.emit(log.emit(
            at,
            "dataset.converged",
            subject(),
            Severity::Info,
            json!({ "path": shown }),
        ));
    } else if !changed {
        // What a walk could not read may be mis-owned: nothing found is not converged.
        plan.emit(log.emit(
            at,
            "dataset.drift",
            subject(),
            Severity::Warn,
            json!({
                "path": shown,
                "reason": "skipped",
                "skipped": skipped,
                "detail": "the walk skipped entries, so the tree is not proven converged",
            }),
        ));
    }
    Ok(())
}
