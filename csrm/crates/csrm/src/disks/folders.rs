//! The work folders of people and programs: who works in one, what in it exists nowhere else, how long it has been still.
//!
//! The report decides nothing. A folder with anything unsaved belongs to its owner, and one without may be closed by the
//! owner. What cannot be judged counts as unsaved.

use super::{matches, read_with, rules};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Serialize)]
pub struct Folder {
    pub name: String,
    pub owner: String,
    pub idle_days: i64,
    pub bytes: u64,
    /// Of `bytes`, what a build made and can make again.
    pub build_output: u64,
    pub state: State,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum State {
    /// The rules say that it stays; nobody looked inside.
    Kept,
    /// A process runs inside.
    InUse,
    /// Work that exists nowhere else, in words.
    Unsaved { what: Vec<String> },
    /// Everything in its repositories is saved, but these folders have a part of theirs here and break without it.
    Lends { to: Vec<String> },
    /// Everything in its repositories is saved; beside them lie files, notes or results, that only the owner can judge.
    Loose { files: u64 },
    /// Everything in it is on the forge or can be built again.
    Saved,
}

impl State {
    pub fn say(&self) -> String {
        match self {
            State::Kept => "stays, by the rules".into(),
            State::InUse => "somebody works in it".into(),
            State::Unsaved { what } => format!("unsaved: {}", what.join("; ")),
            State::Lends { to } => format!("saved, but {} needs it", to.join(", ")),
            State::Loose { files } => {
                format!("saved, but for {files} files outside every repository")
            }
            State::Saved => "everything saved, may be closed".into(),
        }
    }
}

/// What the walk through one folder finds.
#[derive(Default)]
struct Walk {
    newest: i64,
    bytes: u64,
    build_output: u64,
    repositories: Vec<PathBuf>,
    /// Files outside every repository and every build output.
    loose: u64,
    unreadable: u64,
}

fn is_build_output(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == "node_modules")
        || dir.join("CACHEDIR.TAG").is_file()
        // Cargo writes the tag only into a folder that it makes itself, and this file into every one.
        || dir.join(".rustc_info.json").is_file()
}

fn is_bare(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir()
}

/// `inside`: below a repository, whose files git judges. Other file systems and links are not entered.
fn walk(dir: &Path, device: u64, mut inside: bool, mut output: bool, found: &mut Walk) {
    output = output || is_build_output(dir);
    if !output && dir.file_name().is_none_or(|n| n != ".git") {
        // `.git` is a file in a second worktree of a repository.
        if dir.join(".git").symlink_metadata().is_ok() || (!inside && is_bare(dir)) {
            found.repositories.push(dir.to_owned());
            inside = true;
        }
    }
    let Ok(entries) = fs::read_dir(dir) else {
        found.unreadable += 1;
        return;
    };
    for entry in entries {
        let Some((path, meta)) = entry
            .ok()
            .and_then(|e| Some((e.path(), e.metadata().ok()?)))
        else {
            found.unreadable += 1;
            continue;
        };
        found.newest = found.newest.max(meta.mtime());
        if meta.is_dir() {
            if meta.dev() == device {
                walk(&path, device, inside, output, found);
            }
            continue;
        }
        // A file with several names is counted under each: the sum is a rough picture, not a promise.
        found.bytes += meta.blocks() * 512;
        if output {
            found.build_output += meta.blocks() * 512;
        } else if !inside && meta.is_file() {
            found.loose += 1;
        }
    }
}

/// git, only reading: no lock, and no program that the repository's settings name. Git LFS would write into the store of
/// large files just to compare one; without it a touched large file may count as changed, which is the safe side.
/// [`read_with`] keeps git from fetching what a partial clone lacks.
fn git(repository: &Path, args: &[&str]) -> Result<String, String> {
    let place = repository.to_string_lossy();
    let mut all = vec![
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "safe.directory=*",
        "-c",
        "filter.lfs.clean=",
        "-c",
        "filter.lfs.process=",
        "-c",
        "filter.lfs.required=false",
        "-C",
        &place,
    ];
    all.extend(args);
    read_with("git", &all)
}

/// A commit as it can be found again after it was put onto another base: who writes it anew keeps the author's time and
/// the title. By its id, and by its content too, work that landed long ago would look unsaved.
fn keys(text: String) -> HashSet<String> {
    text.lines().map(str::to_owned).collect()
}

const KEY: &str = "--format=%at %s";

/// Every commit that the forge has, under whatever name: repositories are renamed, moved and merged, and a clone goes on
/// naming the old address. A copy that cannot be read is left out, so its commits count as unsaved.
fn published(root: &Path) -> Result<HashSet<String>, String> {
    let below = |dir: &Path| -> Result<Vec<PathBuf>, String> {
        let wrong = |e: std::io::Error| format!("{}: {e}", dir.display());
        let entries = fs::read_dir(dir).map_err(wrong)?;
        let all: Result<Vec<_>, _> = entries.map(|e| e.map(|e| e.path())).collect();
        Ok(all
            .map_err(wrong)?
            .into_iter()
            .filter(|p| p.is_dir())
            .collect())
    };
    let mut copies = Vec::new();
    for organisation in below(root)? {
        copies.extend(below(&organisation)?.into_iter().filter(|p| is_bare(p)));
    }
    if copies.is_empty() {
        return Err(format!("{}: no bare repository in it", root.display()));
    }
    let read = |copy: &PathBuf| {
        git(copy, &["log", KEY, "--branches"])
            .map(keys)
            .unwrap_or_default()
    };
    Ok(on_every_core(&copies, read).into_iter().flatten().collect())
}

/// Where a repository has its branches and objects.
struct Home {
    /// A second working copy: the branches belong to the first one and stay when this one goes.
    second: bool,
    /// Places it cannot live without: the first working copy, or stores of objects it borrows from.
    needs: Vec<PathBuf>,
}

fn home_of(repository: &Path) -> Result<Home, String> {
    let ask = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let said = git(repository, &ask)?;
    let mut lines = said.lines().map(PathBuf::from);
    let (Some(own), Some(common)) = (lines.next(), lines.next()) else {
        return Err("git does not say where it keeps its files".into());
    };
    let objects = common.join("objects");
    let borrowed = fs::read_to_string(objects.join("info/alternates")).unwrap_or_default();
    let mut needs: Vec<_> = borrowed
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| objects.join(l))
        .collect();
    let second = own != common;
    if second {
        needs.push(common);
    }
    Ok(Home { second, needs })
}

/// What of a repository exists nowhere else, in words; empty when everything is saved.
fn unsaved(
    repository: &Path,
    second: bool,
    published: &HashSet<String>,
) -> Result<Vec<String>, String> {
    let mut what = Vec::new();
    if git(repository, &["rev-parse", "--is-bare-repository"])?.trim() != "true" {
        let status = git(
            repository,
            &[
                "status",
                "--porcelain",
                "--untracked-files=normal",
                "--ignored=matching",
            ],
        )?;
        let (mut changed, mut ignored) = (0, 0);
        for line in status.lines() {
            match line.strip_prefix("!! ") {
                None => changed += 1,
                Some(path) => {
                    let path = repository.join(path.trim_matches('"').trim_end_matches('/'));
                    ignored += u64::from(!is_build_output(&path));
                }
            }
        }
        if changed > 0 {
            what.push(format!("{changed} changed files"));
        }
        if ignored > 0 {
            what.push(format!("{ignored} files that git ignores"));
        }
    }
    // Asked for one by one, since git refuses a name that is not there: a repository without a commit has no HEAD, and
    // most have nothing put aside.
    let there = |name: &&str| git(repository, &["rev-parse", "--verify", "--quiet", name]).is_ok();
    let mut own = vec!["log", KEY];
    if second {
        // Only what no branch holds goes with it.
        own.extend(["HEAD"].iter().filter(|n| there(n)));
        if own.len() == 2 {
            return Ok(what);
        }
        own.extend(["--not", "--branches", "--remotes"]);
    } else {
        own.push("--branches");
        own.extend(["HEAD", "refs/stash"].iter().filter(|n| there(n)));
        own.extend(["--not", "--remotes"]);
    }
    let own = keys(git(repository, &own)?);
    if own.is_empty() {
        return Ok(what);
    }
    let fetched = keys(git(repository, &["log", KEY, "--remotes"])?);
    let nowhere = own
        .iter()
        .filter(|k| !fetched.contains(*k) && !published.contains(*k))
        .count();
    if nowhere > 0 {
        what.push(format!("{nowhere} commits"));
    }
    Ok(what)
}

/// The working directories of all processes this account may see.
fn places_in_use() -> Vec<PathBuf> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|p| fs::read_link(p.path().join("cwd")).ok())
        .collect()
}

/// What the program that opens work folders leaves in each: whose it is.
const NOTE: &str = "work.json";

/// The owner in the folder's own note, else by the rules.
fn owner_of(dir: &Path, name: &str, rule: &rules::Folders) -> String {
    #[derive(serde::Deserialize)]
    struct Work {
        owner: String,
    }
    fs::read_to_string(dir.join(NOTE))
        .ok()
        .and_then(|t| serde_json::from_str::<Work>(&t).ok())
        .map(|w| w.owner)
        .or_else(|| {
            let known = rule.owners.iter().find(|(p, _)| matches(p, name));
            known.map(|(_, owner)| owner.clone())
        })
        .unwrap_or_else(|| "unknown".into())
}

/// The folder, and the places outside of it that its repositories cannot live without.
fn judge(
    dir: &Path,
    name: &str,
    rule: &rules::Folders,
    used: &[PathBuf],
    published: &HashSet<String>,
    now: i64,
) -> (Folder, Vec<PathBuf>) {
    let owner = owner_of(dir, name, rule);
    if rule.keep.iter().any(|p| matches(p, name)) {
        let kept = Folder {
            name: name.to_owned(),
            owner,
            idle_days: 0,
            bytes: 0,
            build_output: 0,
            state: State::Kept,
        };
        return (kept, Vec::new());
    }
    let mut found = Walk::default();
    match fs::metadata(dir) {
        Ok(meta) => {
            found.newest = meta.mtime();
            walk(dir, meta.dev(), false, false, &mut found);
            // The note of the program that opened the folder is no work.
            if !found.repositories.iter().any(|r| r == dir) && dir.join(NOTE).is_file() {
                found.loose = found.loose.saturating_sub(1);
            }
        }
        Err(_) => found.unreadable += 1,
    }
    let (mut what, mut needs) = (Vec::new(), Vec::new());
    let in_use = used.iter().any(|p| p.starts_with(dir));
    for repository in &found.repositories {
        let place = repository.strip_prefix(dir).unwrap_or(repository).display();
        // Asked in a folder in use as well: what it borrows must stay.
        let said = home_of(repository).and_then(|home| {
            needs.extend(home.needs.into_iter().filter(|n| !n.starts_with(dir)));
            if in_use {
                Ok(Vec::new())
            } else {
                unsaved(repository, home.second, published)
            }
        });
        match said {
            Ok(list) if list.is_empty() => {}
            Ok(list) => what.push(format!("{place} ({})", list.join(", "))),
            Err(e) => what.push(format!("{place} (cannot be judged: {e})")),
        }
    }
    if found.unreadable > 0 {
        what.push(format!("{} places that cannot be read", found.unreadable));
    }
    let state = if in_use {
        State::InUse
    } else if !what.is_empty() {
        State::Unsaved { what }
    } else if found.loose > 0 {
        State::Loose { files: found.loose }
    } else {
        State::Saved
    };
    let folder = Folder {
        name: name.to_owned(),
        owner,
        idle_days: (now - found.newest).max(0) / 86_400,
        bytes: found.bytes,
        build_output: found.build_output,
        state,
    };
    (folder, needs)
}

/// `work` on every item, on all cores.
fn on_every_core<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let one = || {
        let mut done = Vec::new();
        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
            done.push(work(item));
        }
        done
    };
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        let all: Vec<_> = (0..workers.min(items.len()))
            .map(|_| scope.spawn(one))
            .collect();
        let joined = all.into_iter().map(|w| w.join());
        // A worker that stopped takes the program with it: a list that lacks its part would look complete.
        joined
            .flat_map(|w| w.unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// Every folder below the root, the one that was still for the longest time first.
pub fn look(rule: &rules::Folders, now: i64) -> Result<Vec<Folder>, String> {
    let wrong = |e: std::io::Error| format!("{}: {e}", rule.root.display());
    let mut names = Vec::new();
    for entry in fs::read_dir(&rule.root).map_err(wrong)? {
        let entry = entry.map_err(wrong)?;
        if entry.file_type().map_err(wrong)?.is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    let used = places_in_use();
    let saved = rule
        .published
        .as_deref()
        .map_or(Ok(HashSet::new()), published)?;
    let judged = on_every_core(&names, |n| {
        judge(&rule.root.join(n), n, rule, &used, &saved, now)
    });
    // Who has a part of itself in whom. Folders that stay by the rules are not looked into, so what they borrow is not seen.
    let mut lends: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (folder, needs) in &judged {
        for place in needs {
            if let Some(lender) = place
                .strip_prefix(&rule.root)
                .ok()
                .and_then(|p| p.iter().next())
            {
                lends
                    .entry(lender.to_string_lossy().into_owned())
                    .or_default()
                    .insert(folder.name.clone());
            }
        }
    }
    let mut all: Vec<_> = judged.into_iter().map(|(folder, _)| folder).collect();
    for folder in &mut all {
        let Some(to) = lends.remove(&folder.name) else {
            continue;
        };
        let to: Vec<_> = to.into_iter().collect();
        match &mut folder.state {
            State::Unsaved { what } => what.push(format!("{} needs it", to.join(", "))),
            State::Saved | State::Loose { .. } | State::Lends { .. } => {
                folder.state = State::Lends { to }
            }
            State::Kept | State::InUse => {}
        }
    }
    all.sort_by(|a, b| {
        b.idle_days
            .cmp(&a.idle_days)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(all)
}
