//! `csrm disks`: what lies on our own disks and what of it nobody needs any more. It reads and prints; there is no lever.
//!
//! Three kinds of things fill a machine that builds software, and each has a sign of its own that it is dead:
//!
//! | What | Dead when | Not a sign |
//! |---|---|---|
//! | a work folder ([`folders`]) | nobody works in it and nothing in it is unsaved | its age alone |
//! | a piece of a compile cache ([`compile`]) | nothing can ask for it: no installed compiler, no key format in use | its age, or that it was never reused |
//! | a model file ([`models`]) | the rules name its successor and nothing names the file | its size |
//!
//! How much a deletion frees is never added up from sizes. A pool that shares equal blocks, or that holds a snapshot, frees
//! nothing for a file whose blocks somebody else still has ([`pool`]): the report shows those numbers beside the lists.

pub mod compile;
pub mod folders;
pub mod models;
pub mod pool;
pub mod rules;

use serde::Serialize;
use std::path::Path;
use std::process::Command;

use rules::Rules;

/// The whole report; a part that could not be read stands in `failed`, so an empty list always means "nothing there".
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub folders: Vec<folders::Folder>,
    pub compile: Vec<compile::Group>,
    pub models: Vec<models::Model>,
    pub pool: Vec<pool::Pool>,
    pub failed: Vec<String>,
}

/// The output of a program that only reads. An answer that is not success is an error, never an empty text.
fn read_with(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{program}: {}",
            said.lines().next().unwrap_or("failed without a word")
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether `name` is meant by `pattern`; `*` stands for any text.
pub fn matches(pattern: &str, name: &str) -> bool {
    let Some((head, tail)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(rest) = name.strip_prefix(head) else {
        return false;
    };
    (0..=rest.len())
        .filter(|at| rest.is_char_boundary(*at))
        .any(|at| matches(tail, &rest[at..]))
}

pub fn report(rules: &Rules, now: i64) -> Report {
    let mut all = Report::default();
    for root in &rules.folders {
        match folders::look(root, now) {
            Ok(found) => all.folders.extend(found),
            Err(e) => all.failed.push(e),
        }
    }
    for index in &rules.compile {
        match compile::look(index) {
            Ok(found) => all.compile.extend(found),
            Err(e) => all
                .failed
                .push(format!("compile cache {}: {e}", index.name)),
        }
    }
    for store in &rules.models {
        match models::look(store) {
            Ok(found) => all.models.extend(found),
            Err(e) => all.failed.push(e),
        }
    }
    for pool in &rules.pool {
        match pool::look(pool) {
            Ok(found) => all.pool.push(found),
            Err(e) => all.failed.push(format!("pool {}: {e}", pool.name)),
        }
    }
    all
}

pub fn load(path: &Path) -> Result<Rules, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_073_741_824.0)
}

/// The report for a person.
pub fn print(report: &Report) {
    if !report.folders.is_empty() {
        println!(
            "## Work folders\n\n| Folder | Owner | Days since the last write | Holds GiB | State |\n|---|---|---|---|---|"
        );
        for f in &report.folders {
            println!(
                "| {} | {} | {} | {} | {} |",
                f.name,
                f.owner,
                f.idle_days,
                gib(f.bytes),
                f.state.say()
            );
        }
        println!();
    }
    if !report.compile.is_empty() {
        println!(
            "## Compile caches\n\n| Cache | Compiler | Key format | Pieces | GiB | Last asked for | Hours saved so far | State |\n|---|---|---|---|---|---|---|---|"
        );
        for g in &report.compile {
            println!(
                "| {} | {} | {} | {} | {} | {} | {:.0} | {} |",
                g.cache,
                g.compiler.as_deref().unwrap_or("none"),
                g.key_format,
                g.pieces,
                gib(g.bytes),
                g.last_used,
                g.saved_seconds as f64 / 3600.0,
                g.dead.as_deref().unwrap_or("in use")
            );
        }
        println!();
    }
    if !report.models.is_empty() {
        println!("## Models\n\n| Model | GiB | Named by | State |\n|---|---|---|---|");
        for m in &report.models {
            let named = if m.named_by.is_empty() {
                "none of the places read".to_owned()
            } else {
                m.named_by.join(", ")
            };
            let state = match &m.successor {
                Some(by) => format!("superseded by {by}"),
                None => "no successor known".to_owned(),
            };
            println!("| {} | {} | {named} | {state} |", m.name, gib(m.bytes));
        }
        println!();
    }
    for p in &report.pool {
        println!(
            "## Pool {}\n\nFree: {} GiB. Held once for several copies: {} GiB, which saves {} GiB: deleting one of those copies frees nothing.\n",
            p.name,
            gib(p.free),
            gib(p.shared_once),
            gib(p.shared_saved)
        );
        for d in &p.datasets {
            println!(
                "- {}: {} GiB, of which {} GiB only a snapshot still holds",
                d.name,
                gib(d.used),
                gib(d.by_snapshots)
            );
        }
        println!();
    }
    for f in &report.failed {
        println!("NOT READ: {f}");
    }
    println!(
        "Nothing was deleted or changed. Sizes are what is there, not what a deletion gives back."
    );
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn a_star_stands_for_any_text() {
        for (pattern, name, is) in [
            ("a", "a", true),
            ("a", "ab", false),
            ("a*", "ab", true),
            ("*b", "ab", true),
            ("a*c*e", "abcde", true),
            ("a*c*e", "abde", false),
            ("*", "", true),
        ] {
            assert_eq!(matches(pattern, name), is, "{pattern} {name}");
        }
    }
}
