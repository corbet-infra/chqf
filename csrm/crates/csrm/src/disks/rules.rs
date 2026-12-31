//! The rules file of `csrm disks`: where to look, and what only a person can know (what stays, whose it is, what is still
//! in use, which model follows which). Every path and name comes from here; the program knows none.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default)]
    pub folders: Vec<Folders>,
    #[serde(default)]
    pub compile: Vec<Compile>,
    #[serde(default)]
    pub models: Vec<Models>,
    #[serde(default)]
    pub pool: Vec<Pool>,
}

/// A directory whose direct children are work folders.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folders {
    pub root: PathBuf,
    /// Names that are not looked into at all: they stay.
    #[serde(default)]
    pub keep: Vec<String>,
    /// Name pattern -> owner, for folders without a `work.json`.
    #[serde(default)]
    pub owners: BTreeMap<String, String>,
    /// Bare copies of the forge, `<here>/<organisation>/<repository>.git`: what is in them is saved. Without it, a clone's
    /// own memory of its remote counts, which is as old as its last fetch.
    #[serde(default)]
    pub published: Option<PathBuf>,
}

/// The index of a compile cache (SQLite, table `entries`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compile {
    pub name: String,
    pub index: PathBuf,
    /// The key formats an installed cache program writes or reads.
    pub key_formats: Vec<i64>,
    /// How the version text of each compiler begins that a repository or a machine still uses.
    pub compilers: Vec<String>,
}

/// A directory with model files.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub root: PathBuf,
    /// Settings and start scripts that may name a model: files, or directories read as a whole.
    #[serde(default)]
    pub named_in: Vec<PathBuf>,
    /// Name pattern -> its successor of the same maker, purpose and size.
    #[serde(default)]
    pub superseded: BTreeMap<String, String>,
}

/// A ZFS pool, and the datasets worth a line.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    pub name: String,
    #[serde(default)]
    pub datasets: Vec<String>,
}
