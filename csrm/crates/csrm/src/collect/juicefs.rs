//! JuiceFS volume truth from its own metadata database (no object-store call): used bytes of every live slice, and, with `deep`, the bytes
//! sitting in the JuiceFS trash and in the declared cache directories. Read-only SELECTs through a [`Sql`] runner (psql by default).

use std::process::Command;

use crate::config::Volume;
use crate::model::BucketObs;

/// The inode of the JuiceFS trash directory (`TrashInode`).
pub const TRASH_INODE: i64 = 9_223_372_032_828_243_968;

pub trait Sql {
    /// Runs one read-only statement against the database at `url`; returns the unaligned, `|`-separated output.
    fn query(&self, url: &str, sql: &str) -> Result<String, String>;
}

/// `psql` as a subprocess (read-only statements only; the URL never reaches a log).
pub struct Psql;

impl Sql for Psql {
    fn query(&self, url: &str, sql: &str) -> Result<String, String> {
        let out = Command::new("psql")
            .args([url, "-v", "ON_ERROR_STOP=1", "-At", "-F", "|", "-c", sql])
            .output()
            .map_err(|e| format!("psql: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "psql failed: {}",
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// `kubectl exec` into the pgEdge pod (`psql -U postgres -d <db>` inside the pod, local socket): the way srv reads the copy on its own cluster.
pub struct KubectlPsql {
    pub namespace: String,
    pub pod: String,
    pub db: String,
}

impl Sql for KubectlPsql {
    fn query(&self, _url: &str, sql: &str) -> Result<String, String> {
        let out = Command::new("kubectl")
            .args([
                "-n",
                &self.namespace,
                "exec",
                &self.pod,
                "-c",
                "postgres",
                "--",
                "psql",
                "-U",
                "postgres",
                "-d",
                &self.db,
                "-v",
                "ON_ERROR_STOP=1",
                "-At",
                "-F",
                "|",
                "-c",
                sql,
            ])
            .output()
            .map_err(|e| format!("kubectl: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "kubectl exec psql failed: {}",
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

fn first_row(out: &str) -> Vec<&str> {
    out.lines().next().unwrap_or("").split('|').collect()
}

fn num(out: &str, col: usize) -> Result<u64, String> {
    first_row(out)
        .get(col)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .map(|v| v as u64)
        .ok_or_else(|| format!("unexpected answer {out:?}"))
}

fn tree(dirs: &[String]) -> String {
    let list = dirs
        .iter()
        .map(|d| format!("'{}'", d.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "with recursive t as (select e.inode, e.type from jfs_edge e where e.parent=1 and convert_from(e.name,'UTF8') in ({list}) \
         union all select e.inode, e.type from jfs_edge e join t on e.parent=t.inode)"
    )
}

/// Collects one volume. Shallow: one aggregate over the slice references. Deep: also trash and cache bytes (heavier queries).
pub fn collect_volume(
    sql: &dyn Sql,
    url: &str,
    vol: &Volume,
    deep: bool,
    now: i64,
) -> Result<BucketObs, String> {
    let used = sql.query(
        url,
        "select coalesce(sum(size),0), count(*) from jfs_chunk_ref where refs > 0",
    )?;
    let logical = num(&used, 0)?;
    let objects = num(&used, 1)?;
    let mut ob = BucketObs {
        bytes: (logical as f64 * vol.stored_ratio) as u64,
        objects,
        source: "jfs-meta".into(),
        calls: 0,
        collected_at: now,
        ..Default::default()
    };
    if deep {
        let trash = sql.query(
            url,
            &format!(
                "select coalesce(sum(n.length),0) from jfs_edge e join jfs_node n on n.inode=e.inode \
                 where e.parent in (select inode from jfs_edge where parent={TRASH_INODE}) and n.type=1"
            ),
        )?;
        ob.garbage.insert(
            "trash".into(),
            (num(&trash, 0)? as f64 * vol.stored_ratio) as u64,
        );
        if !vol.cache_dirs.is_empty() {
            let cache = sql.query(url, &format!("{} select coalesce(sum(n.length),0) from t join jfs_node n on n.inode=t.inode where n.type=1", tree(&vol.cache_dirs)))?;
            ob.garbage.insert(
                "cache".into(),
                (num(&cache, 0)? as f64 * vol.stored_ratio) as u64,
            );
        }
        ob.source = "jfs-meta+deep".into();
    }
    Ok(ob)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake(RefCell<Vec<String>>, Vec<(&'static str, &'static str)>);
    impl Sql for Fake {
        fn query(&self, _url: &str, sql: &str) -> Result<String, String> {
            self.0.borrow_mut().push(sql.to_string());
            self.1
                .iter()
                .find(|(k, _)| sql.contains(k))
                .map(|(_, v)| v.to_string())
                .ok_or_else(|| "no answer".into())
        }
    }

    fn vol(ratio: f64, cache: &[&str]) -> Volume {
        Volume {
            store: "juicefs".into(),
            meta_env: "X".into(),
            meta_pod: None,
            meta_db: None,
            bucket: "b".into(),
            trash_days: 7,
            stored_ratio: ratio,
            cache_dirs: cache.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn shallow_is_one_aggregate_scaled_by_the_measured_ratio() {
        let f = Fake(RefCell::default(), vec![("jfs_chunk_ref", "1000|42\n")]);
        let o = collect_volume(&f, "u", &vol(0.5, &[]), false, 77).unwrap();
        assert_eq!(
            (o.bytes, o.objects, o.collected_at, o.source.as_str()),
            (500, 42, 77, "jfs-meta")
        );
        assert_eq!(f.0.borrow().len(), 1);
        assert!(o.garbage.is_empty());
    }

    #[test]
    fn deep_adds_trash_and_cache_garbage_and_every_statement_is_a_select() {
        let f = Fake(
            RefCell::default(),
            vec![
                ("jfs_chunk_ref", "1000|42"),
                ("9223372032828243968", "200|"),
                ("with recursive", "300"),
            ],
        );
        let o = collect_volume(&f, "u", &vol(1.0, &["kache-trusted", "it's"]), true, 1).unwrap();
        assert_eq!((o.garbage["trash"], o.garbage["cache"]), (200, 300));
        assert!(
            f.0.borrow()
                .iter()
                .all(|q| q.trim_start().to_lowercase().starts_with("select")
                    || q.trim_start().starts_with("with"))
        );
        assert!(
            f.0.borrow().iter().any(|q| q.contains("'it''s'")),
            "quotes in directory names are escaped"
        );
    }

    #[test]
    fn an_unexpected_answer_is_an_error_not_a_zero() {
        let f = Fake(RefCell::default(), vec![("jfs_chunk_ref", "oops")]);
        assert!(collect_volume(&f, "u", &vol(1.0, &[]), false, 1).is_err());
    }
}
