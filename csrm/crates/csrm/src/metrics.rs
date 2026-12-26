//! Prometheus text exposition of what csrm knows. Names and labels are the agreed schema (DESIGN.md section 7):
//! base units, no free-text labels; growth, headroom ratio and days-to-full are recording rules on the o11y box, not exported here.

use std::fmt::Write;

use crate::config::Catalogue;
use crate::model::{GARBAGE_KINDS, Observations, Plan};

fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn help(out: &mut String, name: &str, ty: &str, text: &str) {
    let _ = writeln!(out, "# HELP {name} {text}");
    let _ = writeln!(out, "# TYPE {name} {ty}");
}

/// Renders the series. `plans` are the dry-run plans per provider; `now` is UTC seconds.
pub fn render(cat: &Catalogue, obs: &Observations, plans: &[Plan], now: i64) -> String {
    let mut o = String::new();
    help(
        &mut o,
        "csrm_bucket_bytes",
        "gauge",
        "Bytes stored in the bucket, by the cheapest truth.",
    );
    help(
        &mut o,
        "csrm_bucket_objects",
        "gauge",
        "Objects in the bucket.",
    );
    help(
        &mut o,
        "csrm_bucket_garbage_bytes",
        "gauge",
        "Garbage bytes in the bucket by kind (trash, orphan, multipart, cache, app).",
    );
    help(
        &mut o,
        "csrm_collect_age_seconds",
        "gauge",
        "Seconds since the bucket was collected (a bucket never collected has no series).",
    );
    help(
        &mut o,
        "csrm_collect_calls_total",
        "gauge",
        "Calls the last collection of the bucket cost, by call class.",
    );
    for (name, b) in &cat.bucket {
        let Some(ob) = obs.buckets.get(name) else {
            continue;
        };
        let l = format!("provider=\"{}\",bucket=\"{}\"", esc(&b.provider), esc(name));
        let _ = writeln!(
            o,
            "csrm_bucket_bytes{{{l},class=\"{}\"}} {}",
            esc(&b.class),
            ob.bytes
        );
        let _ = writeln!(o, "csrm_bucket_objects{{{l}}} {}", ob.objects);
        for kind in GARBAGE_KINDS {
            let _ = writeln!(
                o,
                "csrm_bucket_garbage_bytes{{{l},kind=\"{kind}\"}} {}",
                ob.garbage.get(kind).copied().unwrap_or(0)
            );
        }
        if ob.collected_at > 0 {
            let _ = writeln!(
                o,
                "csrm_collect_age_seconds{{bucket=\"{}\",source=\"{}\"}} {}",
                esc(name),
                esc(&ob.source),
                (now - ob.collected_at).max(0)
            );
        }
        let _ = writeln!(
            o,
            "csrm_collect_calls_total{{bucket=\"{}\",call_class=\"list\"}} {}",
            esc(name),
            ob.calls
        );
    }
    help(
        &mut o,
        "csrm_account_stored_bytes",
        "gauge",
        "Stored bytes of the provider account (sum of its buckets).",
    );
    help(
        &mut o,
        "csrm_account_allowance_bytes",
        "gauge",
        "The declared allowance of the account per dimension; never passed.",
    );
    help(
        &mut o,
        "csrm_account_transfer_month_bytes",
        "gauge",
        "Transfer used this month, where csrm counts it.",
    );
    help(
        &mut o,
        "csrm_account_projected_bytes",
        "gauge",
        "Stored + staging in flight + peak write rate x interval.",
    );
    help(
        &mut o,
        "csrm_account_line_bytes",
        "gauge",
        "The line csrm acts at: allowance x (1 - headroom).",
    );
    help(
        &mut o,
        "csrm_account_staging_bytes",
        "gauge",
        "Writeback staging in flight (measured), counted as already stored.",
    );
    help(
        &mut o,
        "csrm_plan_bytes",
        "gauge",
        "Bytes the dry-run plan WOULD evict, by step.",
    );
    help(
        &mut o,
        "csrm_hard_stop",
        "gauge",
        "1 when the dry-run plan ends in the hard stop (v1 never acts on it).",
    );
    help(
        &mut o,
        "csrm_evicted_bytes_total",
        "counter",
        "Bytes csrm evicted (v1 is dry-run only: always 0).",
    );
    help(
        &mut o,
        "csrm_evict_last_run_timestamp_seconds",
        "gauge",
        "UTC time of the last plan run.",
    );
    for (name, p) in &cat.provider {
        let l = format!("provider=\"{}\"", esc(name));
        if let Some(a) = p.allowance.stored_bytes {
            let _ = writeln!(
                o,
                "csrm_account_allowance_bytes{{{l},dim=\"stored\"}} {}",
                a.0
            );
        }
        if let Some(a) = p.allowance.transfer_bytes_month {
            let _ = writeln!(
                o,
                "csrm_account_allowance_bytes{{{l},dim=\"transfer_month\"}} {}",
                a.0
            );
        }
        let stored: u64 = cat
            .bucket
            .iter()
            .filter(|(_, b)| &b.provider == name)
            .filter_map(|(n, _)| obs.buckets.get(n))
            .map(|b| b.bytes)
            .sum();
        let _ = writeln!(o, "csrm_account_stored_bytes{{{l}}} {stored}");
        if let Some(t) = obs.transfer_month.get(name) {
            let _ = writeln!(o, "csrm_account_transfer_month_bytes{{{l}}} {t}");
        }
        let _ = writeln!(
            o,
            "csrm_account_staging_bytes{{{l}}} {}",
            obs.staging.get(name).copied().unwrap_or(0)
        );
        let _ = writeln!(o, "csrm_evicted_bytes_total{{{l},step=\"all\"}} 0");
    }
    for plan in plans {
        let l = format!("provider=\"{}\"", esc(&plan.projection.provider));
        let _ = writeln!(
            o,
            "csrm_account_projected_bytes{{{l}}} {}",
            plan.projection.projected
        );
        let _ = writeln!(o, "csrm_account_line_bytes{{{l}}} {}", plan.projection.line);
        let _ = writeln!(o, "csrm_hard_stop{{{l}}} {}", u8::from(plan.hard_stop));
        let _ = writeln!(o, "csrm_evict_last_run_timestamp_seconds{{{l}}} {now}");
        for s in &plan.steps {
            let _ = writeln!(
                o,
                "csrm_plan_bytes{{{l},step=\"{}\",bucket=\"{}\"}} {}",
                esc(&s.step),
                esc(&s.bucket),
                s.bytes
            );
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BucketObs;

    const CAT: &str = r#"
[provider.s4]
kind = "s3"
account = "mega-s4"
allowance = { stored_bytes = 1000, transfer_bytes_month = 5000 }

[bucket.a]
provider = "s4"
owner = "x"
class = "volume-data"
"#;

    #[test]
    fn the_agreed_names_and_labels_are_exported() {
        let cat = Catalogue::parse(CAT).unwrap();
        let mut obs = Observations::default();
        let mut g = std::collections::BTreeMap::new();
        g.insert("trash".to_string(), 7);
        obs.buckets.insert(
            "a".into(),
            BucketObs {
                bytes: 400,
                objects: 3,
                garbage: g,
                source: "jfs-meta".into(),
                calls: 2,
                collected_at: 900,
            },
        );
        obs.staging.insert("s4".into(), 25);
        let plan = crate::plan::plan("s4", &cat, &obs, 1000).unwrap();
        let text = render(&cat, &obs, &[plan], 1000);
        for want in [
            "csrm_bucket_bytes{provider=\"s4\",bucket=\"a\",class=\"volume-data\"} 400",
            "csrm_bucket_objects{provider=\"s4\",bucket=\"a\"} 3",
            "csrm_bucket_garbage_bytes{provider=\"s4\",bucket=\"a\",kind=\"trash\"} 7",
            "csrm_bucket_garbage_bytes{provider=\"s4\",bucket=\"a\",kind=\"orphan\"} 0",
            "csrm_collect_age_seconds{bucket=\"a\",source=\"jfs-meta\"} 100",
            "csrm_collect_calls_total{bucket=\"a\",call_class=\"list\"} 2",
            "csrm_account_stored_bytes{provider=\"s4\"} 400",
            "csrm_account_allowance_bytes{provider=\"s4\",dim=\"stored\"} 1000",
            "csrm_account_allowance_bytes{provider=\"s4\",dim=\"transfer_month\"} 5000",
            "csrm_account_staging_bytes{provider=\"s4\"} 25",
            "csrm_hard_stop{provider=\"s4\"} 0",
            "csrm_evict_last_run_timestamp_seconds{provider=\"s4\"} 1000",
            "csrm_evicted_bytes_total{provider=\"s4\",step=\"all\"} 0",
        ] {
            assert!(text.contains(want), "missing {want}\n{text}");
        }
        assert!(!text.contains(",class=\"list\""), "call_class, not class");
    }

    #[test]
    fn a_bucket_never_collected_has_no_age_series_and_labels_are_escaped() {
        let cat = Catalogue::parse(&CAT.replace("bucket.a", "bucket.\"we\\\"ird\"")).unwrap();
        let mut obs = Observations::default();
        obs.buckets.insert("we\"ird".into(), BucketObs::default());
        let text = render(&cat, &obs, &[], 5);
        assert!(!text.contains("csrm_collect_age_seconds{"));
        assert!(text.contains("bucket=\"we\\\"ird\""));
    }
}
