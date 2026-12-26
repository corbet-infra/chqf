//! What the collectors observe and what the planner decides. Pure data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The kinds of garbage, matching the labels of `csrm_bucket_garbage_bytes`.
pub const GARBAGE_KINDS: [&str; 5] = ["trash", "orphan", "multipart", "cache", "app"];

/// The garbage kind that an eviction step frees.
pub fn kind_of_step(step: &str) -> &'static str {
    match step {
        "jfs-trash" => "trash",
        "orphans" => "orphan",
        "incomplete-multipart" => "multipart",
        "cache" => "cache",
        _ => "app",
    }
}

/// One bucket as seen by its cheapest truth.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BucketObs {
    pub bytes: u64,
    pub objects: u64,
    /// Bytes per garbage kind (see [`GARBAGE_KINDS`]).
    pub garbage: BTreeMap<String, u64>,
    /// Where the number came from (`jfs-meta`, `s3-list`, ...) and its cost.
    pub source: String,
    pub calls: u64,
    /// UTC seconds of the collection; 0 = never collected.
    pub collected_at: i64,
}

/// What csrm knows about a provider account at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observations {
    pub buckets: BTreeMap<String, BucketObs>,
    /// Provider -> bytes written but not yet uploaded (JuiceFS writeback staging), measured.
    pub staging: BTreeMap<String, u64>,
    /// Provider -> transfer used this month, where we count it ourselves.
    pub transfer_month: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Projection {
    pub provider: String,
    pub allowance: u64,
    pub stored: u64,
    pub staging: u64,
    /// Peak write rate x (interval + age of the oldest collection).
    pub rate_term: u64,
    pub projected: u64,
    /// `allowance * (1 - headroom)`: the line csrm acts at.
    pub line: u64,
    pub headroom_ratio: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlannedStep {
    pub rank: usize,
    pub step: String,
    pub bucket: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub projection: Projection,
    /// Bytes above the line (0 = nothing to do).
    pub excess: u64,
    pub steps: Vec<PlannedStep>,
    /// The declared garbage covers the excess.
    pub covered: bool,
    /// The last resort: even all declared garbage does not bring the projection under the allowance, or the account is already over it.
    pub hard_stop: bool,
    /// What the executor WOULD do for a hard stop (v1 never does it).
    pub hard_stop_lever: Option<String>,
}
