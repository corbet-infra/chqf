//! The storage catalogue: ONE declared TOML tree that drives tofu, nix, csrm and o11y. csrm only reads it.

use std::collections::BTreeMap;

use serde::Deserialize;

/// Parses `3TiB`, `10GB`, `500MiB`, `1024` (bytes). SI (`kB`, `MB`, `GB`, `TB`) and IEC (`KiB`, `MiB`, `GiB`, `TiB`) units.
pub fn parse_bytes(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: f64 = num.parse().map_err(|_| format!("not a number: {s:?}"))?;
    let mult: f64 = match unit.trim() {
        "" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        other => return Err(format!("unknown unit {other:?} in {s:?}")),
    };
    Ok((n * mult).round() as u64)
}

/// A byte amount written as an integer or as a string with a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bytes(pub u64);

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            N(u64),
            S(String),
        }
        match Raw::deserialize(d)? {
            Raw::N(n) => Ok(Bytes(n)),
            Raw::S(s) => parse_bytes(&s).map(Bytes).map_err(serde::de::Error::custom),
        }
    }
}

// The catalogue schema is declared in full (generators, the v2 levers and the o11y screens read the fields csrm v1 does not yet).
#[allow(dead_code)]
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Allowance {
    pub stored_bytes: Option<Bytes>,
    pub transfer_bytes_month: Option<Bytes>,
    pub class_a_per_month: Option<u64>,
    pub class_b_per_month: Option<u64>,
    pub class_b_per_day: Option<u64>,
    pub class_c_per_day: Option<u64>,
}

#[allow(dead_code)] // declared schema, see Allowance
#[derive(Clone, Debug, Deserialize)]
pub struct Provider {
    /// `s3` (account counters are ours) or `local` (VersityGW on ZFS, report only).
    pub kind: String,
    pub account: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    pub allowance: Allowance,
    /// The line csrm acts at, as a share of the allowance below the never-pass line (`0.035` = 3.5 %).
    #[serde(default = "default_headroom")]
    pub headroom_ratio: f64,
    /// Peak write rate of all writers together (bytes per second), for the projection.
    #[serde(default)]
    pub peak_write_bytes_per_sec: Option<Bytes>,
    /// Detection interval in seconds (how often csrm collects).
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    /// Calls csrm itself may spend per hour on this provider (listing budget).
    #[serde(default)]
    pub list_calls_per_hour: Option<u64>,
}

fn default_headroom() -> f64 {
    0.03
}
fn default_interval() -> u64 {
    600
}

#[allow(dead_code)] // declared schema, see Allowance
#[derive(Clone, Debug, Deserialize)]
pub struct Bucket {
    pub provider: String,
    pub owner: String,
    pub class: String,
    #[serde(default)]
    pub priority: u8,
    /// Levers csrm may pull for this bucket, in order (names of eviction steps).
    #[serde(default)]
    pub eviction: Vec<String>,
    /// Name of the secret/credentials the collector uses (resolved by the deployment, never stored here).
    #[serde(default)]
    pub credentials: Option<String>,
}

#[allow(dead_code)] // declared schema, see Allowance
#[derive(Clone, Debug, Deserialize)]
pub struct Volume {
    /// `juicefs`
    pub store: String,
    /// Environment variable that holds the metadata database URL (psql syntax); the URL itself is a secret. Not needed with `meta_pod`.
    #[serde(default)]
    pub meta_env: String,
    /// Reach the metadata database by `kubectl exec` into a pod instead (`namespace/pod`, container `postgres`): how srv reads the pgEdge copy that lives on its own k3s.
    #[serde(default)]
    pub meta_pod: Option<String>,
    /// Database name inside that pod (`jfs-a`); defaults to the volume name.
    #[serde(default)]
    pub meta_db: Option<String>,
    pub bucket: String,
    #[serde(default = "default_trash_days")]
    pub trash_days: u32,
    /// Measured stored/logical ratio of the volume (compression + encryption); re-measured by the listing reconciliation.
    #[serde(default = "default_ratio")]
    pub stored_ratio: f64,
    /// Buckets (top-level directories) of the volume that are caches, for the cache garbage step.
    #[serde(default)]
    pub cache_dirs: Vec<String>,
}

fn default_trash_days() -> u32 {
    7
}
fn default_ratio() -> f64 {
    1.0
}

#[derive(Clone, Debug, Deserialize)]
pub struct Catalogue {
    #[serde(default)]
    pub provider: BTreeMap<String, Provider>,
    #[serde(default)]
    pub bucket: BTreeMap<String, Bucket>,
    #[serde(default)]
    pub volume: BTreeMap<String, Volume>,
    /// The global garbage order, step names by rank.
    #[serde(default = "default_order")]
    pub order: Vec<String>,
}

fn default_order() -> Vec<String> {
    [
        "jfs-trash",
        "orphans",
        "incomplete-multipart",
        "cache",
        "app-priority",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Catalogue {
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Catalogue = toml::from_str(text).map_err(|e| e.to_string())?;
        c.check()?;
        Ok(c)
    }

    /// The catalogue must be self-consistent: every bucket names a known provider, every volume a declared bucket, every eviction step is in the order.
    pub fn check(&self) -> Result<(), String> {
        for (name, b) in &self.bucket {
            if !self.provider.contains_key(&b.provider) {
                return Err(format!("bucket {name}: unknown provider {:?}", b.provider));
            }
            for step in &b.eviction {
                if !self.order.contains(step) {
                    return Err(format!(
                        "bucket {name}: eviction step {step:?} is not in the global order"
                    ));
                }
            }
        }
        for (name, v) in &self.volume {
            if !self.bucket.contains_key(&v.bucket) {
                return Err(format!(
                    "volume {name}: bucket {:?} is not declared",
                    v.bucket
                ));
            }
            if v.meta_env.is_empty() && v.meta_pod.is_none() {
                return Err(format!("volume {name}: needs meta_env or meta_pod"));
            }
            if let Some(p) = &v.meta_pod
                && p.split('/').count() != 2
            {
                return Err(format!(
                    "volume {name}: meta_pod must be namespace/pod, got {p:?}"
                ));
            }
        }
        for (name, p) in &self.provider {
            if !(0.0..0.5).contains(&p.headroom_ratio) {
                return Err(format!(
                    "provider {name}: headroom_ratio {} out of range",
                    p.headroom_ratio
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_parse_si_and_iec() {
        assert_eq!(parse_bytes("3TiB").unwrap(), 3 * 1024u64.pow(4));
        assert_eq!(parse_bytes("10GB").unwrap(), 10_000_000_000);
        assert_eq!(parse_bytes("1.5GiB").unwrap(), 1_610_612_736);
        assert_eq!(parse_bytes("1024").unwrap(), 1024);
        assert!(parse_bytes("3 parsecs").is_err());
        assert!(parse_bytes("TiB").is_err());
    }

    const GOOD: &str = r#"
[provider.s4]
kind = "s3"
account = "mega-s4"
allowance = { stored_bytes = "3TiB", transfer_bytes_month = "15TiB" }
headroom_ratio = 0.035
peak_write_bytes_per_sec = "50MiB"

[bucket.wrm-jfs-a]
provider = "s4"
owner = "jfs-a"
class = "volume-data"
priority = 90
eviction = ["jfs-trash", "cache"]

[volume.jfs-a]
store = "juicefs"
meta_env = "CSRM_META_JFS_A"
bucket = "wrm-jfs-a"
cache_dirs = ["kache-trusted"]
"#;

    #[test]
    fn a_consistent_catalogue_parses() {
        let c = Catalogue::parse(GOOD).unwrap();
        assert_eq!(
            c.provider["s4"].allowance.stored_bytes,
            Some(Bytes(3 * 1024u64.pow(4)))
        );
        assert_eq!(c.provider["s4"].interval_secs, 600);
        assert_eq!(c.order[0], "jfs-trash");
        assert_eq!(c.volume["jfs-a"].trash_days, 7);
    }

    #[test]
    fn dangling_references_are_rejected() {
        let bad = GOOD.replace("provider = \"s4\"", "provider = \"nope\"");
        assert!(
            Catalogue::parse(&bad)
                .unwrap_err()
                .contains("unknown provider")
        );
        let bad = GOOD.replace("\"cache\"]", "\"mystery\"]");
        assert!(
            Catalogue::parse(&bad)
                .unwrap_err()
                .contains("not in the global order")
        );
        let bad = GOOD.replace("bucket = \"wrm-jfs-a\"", "bucket = \"wrm-x\"");
        assert!(Catalogue::parse(&bad).unwrap_err().contains("not declared"));
        let bad = GOOD.replace("0.035", "0.9");
        assert!(Catalogue::parse(&bad).unwrap_err().contains("out of range"));
        let bad = GOOD.replace("meta_env = \"CSRM_META_JFS_A\"\n", "");
        assert!(
            Catalogue::parse(&bad)
                .unwrap_err()
                .contains("needs meta_env or meta_pod")
        );
        let ok = GOOD.replace(
            "meta_env = \"CSRM_META_JFS_A\"",
            "meta_pod = \"dbs/pg-k8s-nas-1\"",
        );
        assert!(Catalogue::parse(&ok).is_ok());
        let bad = GOOD.replace(
            "meta_env = \"CSRM_META_JFS_A\"",
            "meta_pod = \"nonamespace\"",
        );
        assert!(
            Catalogue::parse(&bad)
                .unwrap_err()
                .contains("namespace/pod")
        );
    }
}
