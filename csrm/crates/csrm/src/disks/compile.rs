//! Which pieces of a compile cache nothing can ask for any more.
//!
//! A compiled piece serves exactly one compiler version and one key format. When neither is in use the piece can never be
//! asked for again, however young it is; while both are, it may save time tomorrow, however old it is. A piece that was
//! never reused is not dead: it may be new.

use super::{read_with, rules};
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Group {
    pub cache: String,
    /// `None`: the piece came from no Rust compiler (C, for example), and only the key format can tell.
    pub compiler: Option<String>,
    pub key_format: i64,
    pub pieces: u64,
    pub bytes: u64,
    pub last_used: String,
    /// Compile time not spent because of these pieces.
    pub saved_seconds: u64,
    /// Why nothing can ask for them.
    pub dead: Option<String>,
}

const QUERY: &str = "select key_schema, coalesce(rustc_version, ''), count(*), sum(size), max(last_accessed), \
    sum(hit_count * compile_time_ms) / 1000 from entries group by 1, 2 order by 4 desc";

fn verdict(rule: &rules::Compile, compiler: Option<&str>, key_format: i64) -> Option<String> {
    if !rule.key_formats.contains(&key_format) {
        return Some("dead: no installed program uses this key format".into());
    }
    let compiler = compiler?;
    let live = rule
        .compilers
        .iter()
        .any(|c| compiler.starts_with(c.as_str()));
    (!live).then(|| "dead: nobody uses this compiler".into())
}

fn parse(rule: &rules::Compile, text: &str) -> Result<Vec<Group>, String> {
    text.lines()
        .map(|line| {
            let wrong = || format!("a line of the index that is not understood: {line:?}");
            let fields: Vec<&str> = line.split('\t').collect();
            let [format, compiler, pieces, bytes, last_used, saved] = fields[..] else {
                return Err(wrong());
            };
            let key_format = format.parse().map_err(|_| wrong())?;
            let compiler = (!compiler.is_empty()).then(|| compiler.to_owned());
            Ok(Group {
                cache: rule.name.clone(),
                dead: verdict(rule, compiler.as_deref(), key_format),
                compiler,
                key_format,
                pieces: pieces.parse().map_err(|_| wrong())?,
                bytes: bytes.parse().map_err(|_| wrong())?,
                last_used: last_used.to_owned(),
                saved_seconds: saved.parse().map_err(|_| wrong())?,
            })
        })
        .collect()
}

/// `sqlite3 -readonly`: the index is in use by every running build, and nothing here may ever write to it.
pub fn look(rule: &rules::Compile) -> Result<Vec<Group>, String> {
    let index = rule.index.to_string_lossy();
    let text = read_with("sqlite3", &["-readonly", "-separator", "\t", &index, QUERY])?;
    parse(rule, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> rules::Compile {
        rules::Compile {
            name: "jobs".into(),
            index: "/nowhere".into(),
            key_formats: vec![35],
            compilers: vec!["1.101.0 (".into(), "1.103.0-nightly (33686a574".into()],
        }
    }

    #[test]
    fn only_what_nothing_can_ask_for_is_dead() {
        let text = "35\t1.101.0 (4fe83d837)\t5\t100\t2026-01-02 03:04:05\t7200\n\
                    35\t1.100.1 (20ddd0171)\t9\t900\t2026-01-01 00:00:00\t0\n\
                    33\t1.101.0 (4fe83d837)\t1\t10\t2026-01-01 00:00:00\t0\n\
                    35\t\t2\t20\t2026-01-01 00:00:00\t1\n";
        let groups = parse(&rule(), text).unwrap();
        let dead: Vec<Option<&str>> = groups.iter().map(|g| g.dead.as_deref()).collect();
        assert_eq!(dead[0], None);
        assert!(dead[1].unwrap().contains("compiler"));
        assert!(dead[2].unwrap().contains("key format"));
        // A piece of no Rust compiler is judged by its key format alone.
        assert_eq!((dead[3], &groups[3].compiler), (None, &None));
        assert_eq!((groups[0].pieces, groups[0].saved_seconds), (5, 7200));
    }

    #[test]
    fn a_line_that_is_not_understood_is_an_error() {
        assert!(parse(&rule(), "35\t1.101.0\t5\n").is_err());
        assert!(parse(&rule(), "x\ty\t1\t1\tz\t1\n").is_err());
        assert_eq!(parse(&rule(), ""), Ok(vec![]));
    }
}
