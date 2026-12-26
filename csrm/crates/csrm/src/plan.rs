//! The projection and the eviction plan. A pure function of the catalogue and the observations: v1 only plans, it never acts.

use crate::config::{Catalogue, Provider};
use crate::model::{Observations, Plan, PlannedStep, Projection, kind_of_step};

/// Projected use of a provider account:
/// `stored (collected) + staging in flight (measured) + peak write rate x (interval + age of the oldest collection)`.
pub fn project(
    name: &str,
    p: &Provider,
    cat: &Catalogue,
    obs: &Observations,
    now: i64,
) -> Option<Projection> {
    let allowance = p.allowance.stored_bytes?.0;
    let mine: Vec<_> = cat
        .bucket
        .iter()
        .filter(|(_, b)| b.provider == name)
        .collect();
    let stored: u64 = mine
        .iter()
        .filter_map(|(n, _)| obs.buckets.get(*n))
        .map(|o| o.bytes)
        .sum();
    let oldest = mine
        .iter()
        .map(|(n, _)| obs.buckets.get(*n).map(|o| o.collected_at).unwrap_or(0))
        .min()
        .unwrap_or(0);
    let stale = if oldest == 0 {
        0
    } else {
        (now - oldest).max(0) as u64
    };
    let rate = p.peak_write_bytes_per_sec.map(|b| b.0).unwrap_or(0);
    let rate_term = rate.saturating_mul(p.interval_secs.max(stale));
    let staging = obs.staging.get(name).copied().unwrap_or(0);
    let projected = stored.saturating_add(staging).saturating_add(rate_term);
    let line = (allowance as f64 * (1.0 - p.headroom_ratio)) as u64;
    Some(Projection {
        provider: name.to_string(),
        allowance,
        stored,
        staging,
        rate_term,
        projected,
        line,
        headroom_ratio: p.headroom_ratio,
    })
}

/// Walks the global order; inside a rank, buckets by ascending priority (the least important first).
pub fn plan(name: &str, cat: &Catalogue, obs: &Observations, now: i64) -> Option<Plan> {
    let p = cat.provider.get(name)?;
    let projection = project(name, p, cat, obs, now)?;
    let excess = projection.projected.saturating_sub(projection.line);
    let mut steps = Vec::new();
    let mut left = excess;
    if excess > 0 {
        for (rank, step) in cat.order.iter().enumerate() {
            let kind = kind_of_step(step);
            let mut candidates: Vec<_> = cat
                .bucket
                .iter()
                .filter(|(_, b)| b.provider == name && b.eviction.contains(step))
                .filter_map(|(n, b)| {
                    let g = obs.buckets.get(n)?.garbage.get(kind).copied().unwrap_or(0);
                    (g > 0).then_some((b.priority, n.clone(), g))
                })
                .collect();
            candidates.sort();
            for (_, bucket, g) in candidates {
                if left == 0 {
                    break;
                }
                let take = g.min(left);
                steps.push(PlannedStep {
                    rank,
                    step: step.clone(),
                    bucket,
                    bytes: take,
                });
                left -= take;
            }
            if left == 0 {
                break;
            }
        }
    }
    let covered = left == 0;
    let over_allowance =
        projection.stored.saturating_add(projection.staging) >= projection.allowance;
    let hard_stop = !covered && (projection.projected >= projection.allowance || over_allowance);
    let hard_stop_lever = hard_stop.then(|| "juicefs config --capacity <used> on every volume of the provider (new writes get ENOSPC; reads, deletes and staged uploads continue)".to_string());
    Some(Plan {
        projection,
        excess,
        steps,
        covered,
        hard_stop,
        hard_stop_lever,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BucketObs;

    const CAT: &str = r#"
[provider.s4]
kind = "s3"
account = "mega-s4"
allowance = { stored_bytes = 1000 }
headroom_ratio = 0.1
peak_write_bytes_per_sec = 1
interval_secs = 10

[bucket.a]
provider = "s4"
owner = "jfs-a"
class = "volume-data"
priority = 90
eviction = ["jfs-trash", "cache"]

[bucket.c]
provider = "s4"
owner = "cache"
class = "cache"
priority = 10
eviction = ["cache", "jfs-trash"]
"#;

    fn obs(a: u64, c: u64, a_trash: u64, c_trash: u64, c_cache: u64) -> Observations {
        let mut o = Observations::default();
        let mk = |bytes, trash, cache| {
            let mut g = std::collections::BTreeMap::new();
            g.insert("trash".to_string(), trash);
            g.insert("cache".to_string(), cache);
            BucketObs {
                bytes,
                objects: 1,
                garbage: g,
                source: "test".into(),
                calls: 0,
                collected_at: 1000,
            }
        };
        o.buckets.insert("a".into(), mk(a, a_trash, 0));
        o.buckets.insert("c".into(), mk(c, c_trash, c_cache));
        o
    }

    #[test]
    fn under_the_line_nothing_is_planned() {
        let cat = Catalogue::parse(CAT).unwrap();
        let p = plan("s4", &cat, &obs(400, 400, 50, 0, 0), 1000).unwrap();
        assert_eq!(
            (p.projection.projected, p.projection.line, p.excess),
            (810, 900, 0)
        );
        assert!(p.steps.is_empty() && p.covered && !p.hard_stop);
    }

    #[test]
    fn garbage_goes_first_in_the_declared_order_and_least_priority_first() {
        let cat = Catalogue::parse(CAT).unwrap();
        // stored 950 + rate 10 = 960; line 900; excess 60
        let p = plan("s4", &cat, &obs(500, 450, 20, 30, 100), 1000).unwrap();
        assert_eq!(p.excess, 60);
        // rank 0 (jfs-trash): bucket c (priority 10) first 30, then a 20 = 50; rank 3 (cache): c 10
        let got: Vec<_> = p
            .steps
            .iter()
            .map(|s| (s.step.as_str(), s.bucket.as_str(), s.bytes))
            .collect();
        assert_eq!(
            got,
            vec![
                ("jfs-trash", "c", 30),
                ("jfs-trash", "a", 20),
                ("cache", "c", 10)
            ]
        );
        assert!(p.covered && !p.hard_stop);
    }

    #[test]
    fn staging_in_flight_counts_as_stored() {
        let cat = Catalogue::parse(CAT).unwrap();
        let mut o = obs(400, 400, 0, 0, 0);
        o.staging.insert("s4".into(), 150);
        let p = plan("s4", &cat, &o, 1000).unwrap();
        assert_eq!(p.projection.staging, 150);
        assert_eq!(p.projection.projected, 960);
        assert_eq!(p.excess, 60);
    }

    #[test]
    fn a_stale_collection_adds_the_rate_over_its_age() {
        let cat = Catalogue::parse(CAT).unwrap();
        let p = plan("s4", &cat, &obs(400, 400, 0, 0, 0), 1100).unwrap(); // collected 100 s ago, interval 10: rate term = 1 x (10 + 90)
        assert_eq!(p.projection.rate_term, 100);
    }

    #[test]
    fn garbage_that_cannot_cover_it_ends_in_the_hard_stop_lever() {
        let cat = Catalogue::parse(CAT).unwrap();
        let p = plan("s4", &cat, &obs(600, 400, 5, 0, 0), 1000).unwrap(); // projected 1010 >= allowance 1000
        assert!(!p.covered && p.hard_stop);
        assert!(p.hard_stop_lever.unwrap().contains("--capacity"));
        // not covered but still under the allowance: no hard stop yet, the line is crossed
        let p = plan("s4", &cat, &obs(500, 420, 5, 0, 0), 1000).unwrap(); // 930
        assert!(!p.covered && !p.hard_stop);
    }

    #[test]
    fn a_provider_without_a_stored_allowance_has_no_plan() {
        let cat = Catalogue::parse(&CAT.replace(
            "allowance = { stored_bytes = 1000 }",
            "allowance = { class_b_per_day = 5 }",
        ))
        .unwrap();
        assert!(plan("s4", &cat, &Observations::default(), 0).is_none());
        assert!(plan("nope", &cat, &Observations::default(), 0).is_none());
    }
}
