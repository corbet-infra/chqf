//! S3 listing through OpenDAL: the reconciliation truth for buckets that have no cheaper one. Bounded by a call budget.

use opendal::Operator;

use crate::model::BucketObs;

/// Objects per ListObjectsV2 request.
pub const PAGE: u64 = 1000;

/// Lists `op` recursively and sums sizes, stopping after `max_calls` pages (the call budget); `partial` is true when it stopped early.
pub async fn list_sum(
    op: &Operator,
    max_calls: u64,
    now: i64,
) -> Result<(BucketObs, bool), String> {
    use futures_util::TryStreamExt;
    let mut lister = op
        .lister_with("/")
        .recursive(true)
        .await
        .map_err(|e| e.to_string())?;
    let (mut bytes, mut objects) = (0u64, 0u64);
    let mut partial = false;
    while let Some(entry) = lister.try_next().await.map_err(|e| e.to_string())? {
        if objects / PAGE >= max_calls {
            partial = true;
            break;
        }
        if entry.metadata().is_dir() {
            continue;
        }
        bytes += entry.metadata().content_length();
        objects += 1;
    }
    Ok((
        BucketObs {
            bytes,
            objects,
            source: "s3-list".into(),
            calls: objects.div_ceil(PAGE),
            collected_at: now,
            ..Default::default()
        },
        partial,
    ))
}

/// The OpenDAL operator for one bucket. Credentials come from the environment (`CSRM_<NAME>_ACCESS_KEY` / `_SECRET_KEY`): never from the catalogue.
pub fn operator(bucket: &str, p: &crate::config::Provider, cred: &str) -> Result<Operator, String> {
    use opendal::services::S3;
    let var = |suffix: &str| {
        std::env::var(format!(
            "CSRM_{}_{}",
            cred.to_uppercase().replace('-', "_"),
            suffix
        ))
        .map_err(|_| {
            format!(
                "CSRM_{}_{} is not set",
                cred.to_uppercase().replace('-', "_"),
                suffix
            )
        })
    };
    let mut b = S3::default()
        .bucket(bucket)
        .access_key_id(&var("ACCESS_KEY")?)
        .secret_access_key(&var("SECRET_KEY")?);
    if let Some(e) = &p.endpoint {
        b = b.endpoint(e);
    }
    b = b.region(p.region.as_deref().unwrap_or("us-east-1"));
    Ok(Operator::new(b).map_err(|e| e.to_string())?.finish())
}
