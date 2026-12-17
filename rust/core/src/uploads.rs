//! Upload tools for the apps (the website's upload page has the same):
//! storage left before sending, an exact-copy check before a single byte
//! goes up, your recent uploads with Retry for failed ones, and the edit
//! fields (trim, turn, keep camera info).

use crate::{CoreError, NyxCore, on_rt};
use reqwest::Method;
use serde_json::{Value, json};

/// Storage: used, the limit (None = none) and the largest single upload.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct UploadQuota {
    pub used_bytes: i64,
    pub quota_bytes: Option<i64>,
    pub max_upload_bytes: i64,
    /// The server's own wording ("1.2 GB of 10 GB used").
    pub line: String,
}

/// One of your uploads from the last day.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct UploadJob {
    pub id: String,
    pub filename: String,
    pub size_bytes: i64,
    /// queued | processing | done | error
    pub status: String,
    pub stage: String,
    pub detail: String,
    pub media_id: Option<i64>,
    pub title: Option<String>,
    /// Failed, and its file is still kept (a day): Retry works.
    pub can_retry: bool,
}

/// A post that is this exact file already.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct UploadDuplicate {
    pub media_id: i64,
    pub title: String,
    pub thumb_url: String,
    /// Yours (else someone else's public post).
    pub own: bool,
}

/// Trim / turn as typed in the form, checked. `error` says what's wrong.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct UploadEdits {
    pub trim_start: Option<f64>,
    pub trim_end: Option<f64>,
    /// 0, 90, 180 or 270 (clockwise).
    pub rotate: i32,
    pub error: Option<String>,
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn i(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).or_else(|| x.as_str().and_then(|t| t.parse().ok()))).unwrap_or(0)
}

/// Files bigger than this aren't hashed on the phone (it would take long
/// and run the battery down); the server still checks after upload.
const HASH_LIMIT: u64 = 512 * 1024 * 1024;
/// One file's whole check (hash + ask) gives up after this.
const PRECHECK_SECS: u64 = 15;

/// SHA-256 of a file, read in 1 MB pieces.
async fn sha256_file(path: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;
    let mut f = tokio::fs::File::open(path).await.ok()?;
    if f.metadata().await.ok()?.len() > HASH_LIMIT {
        return None;
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Checks typed trim points ("1:15", "75") and a turn.
#[uniffi::export]
pub fn upload_edits(trim_start: String, trim_end: String, rotate: i32) -> UploadEdits {
    let start = nyxframe_forms::parse_clock(&trim_start);
    let end = nyxframe_forms::parse_clock(&trim_end);
    let rotate = match rotate.rem_euclid(360) {
        r @ (90 | 180 | 270) => r,
        _ => 0,
    };
    let error = if !trim_start.trim().is_empty() && start.is_none() {
        Some("Start time should look like 1:15 or 75.".to_string())
    } else if !trim_end.trim().is_empty() && end.is_none() {
        Some("End time should look like 2:30 or 150.".to_string())
    } else if let (Some(a), Some(b)) = (start, end) {
        (b <= a + 0.5).then(|| "The end has to be after the start.".to_string())
    } else {
        None
    };
    UploadEdits { trim_start: start.filter(|s| *s > 0.0), trim_end: end, rotate, error }
}

/// "This upload uses 1.4 GB (8.6 GB left)" for files of `bytes` in total,
/// or a warning when it doesn't fit. Empty when there's no limit.
#[uniffi::export]
pub fn upload_quota_line(quota: UploadQuota, bytes: i64) -> String {
    let gb = |b: i64| {
        let g = b as f64 / 1_073_741_824.0;
        if g >= 10.0 { format!("{g:.0} GB") } else if g >= 1.0 { format!("{g:.1} GB") } else { format!("{:.0} MB", (b as f64 / 1_048_576.0).max(1.0)) }
    };
    match quota.quota_bytes {
        Some(q) if q > 0 => {
            let left = q - quota.used_bytes;
            if bytes > left {
                format!("This upload needs {} but you have {} left.", gb(bytes), gb(left.max(0)))
            } else {
                format!("This upload uses {} ({} left after).", gb(bytes), gb(left - bytes))
            }
        }
        _ => String::new(),
    }
}

#[uniffi::export]
impl NyxCore {
    /// Your storage use and limit.
    pub async fn upload_quota(&self) -> Result<UploadQuota, CoreError> {
        let c = self.inner.clone();
        on_rt(async move {
            let v = c.send(Method::GET, "/api/me/upload-quota", None).await?;
            Ok(UploadQuota { used_bytes: i(&v, "used"), quota_bytes: v.get("quota").and_then(Value::as_i64), max_upload_bytes: i(&v, "max_upload"), line: s(&v, "line") })
        })
        .await
    }

    /// Your uploads of the last day, newest first.
    pub async fn upload_jobs(&self) -> Result<Vec<UploadJob>, CoreError> {
        let c = self.inner.clone();
        on_rt(async move {
            let v = c.send(Method::GET, "/api/media/upload/jobs", None).await?;
            Ok(v.get("jobs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(100)
                .map(|j| UploadJob {
                    id: s(j, "id"),
                    filename: s(j, "filename"),
                    size_bytes: i(j, "size"),
                    status: s(j, "status"),
                    stage: s(j, "stage"),
                    detail: s(j, "detail"),
                    media_id: j.get("media_id").and_then(Value::as_i64),
                    title: j.get("title").and_then(Value::as_str).map(str::to_string).filter(|t| !t.is_empty()),
                    can_retry: j.get("can_retry").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect())
        })
        .await
    }

    /// Process a failed upload again (its file is kept for a day).
    pub async fn retry_upload_job(&self, job_id: String) -> Result<(), CoreError> {
        if job_id.is_empty() || !job_id.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(CoreError::Server { status_code: 404, message: "That upload can't be retried.".into() });
        }
        let c = self.inner.clone();
        on_rt(async move {
            c.send(Method::POST, &format!("/api/media/upload/job/{job_id}/retry"), Some(json!({}))).await?;
            Ok(())
        })
        .await
    }

    /// Posts that are this exact file already (yours first). Empty when
    /// there are none, the file is too big to hash here, or the check
    /// couldn't run (it never stops an upload).
    pub async fn upload_precheck(&self, path: String) -> Vec<UploadDuplicate> {
        let c = self.inner.clone();
        on_rt(async move {
            let hashed = tokio::time::timeout(std::time::Duration::from_secs(PRECHECK_SECS), sha256_file(&path)).await;
            let Some(sha) = hashed.ok().flatten() else { return Ok(Vec::new()) };
            let size = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
            let v = match c.send(Method::POST, "/api/media/upload/precheck", Some(json!({ "sha256": sha, "size": size }))).await {
                Ok(v) => v,
                Err(_) => return Ok(Vec::new()),
            };
            let list = |k: &str, own: bool| -> Vec<UploadDuplicate> {
                v.get(k)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(10)
                    .map(|d| UploadDuplicate { media_id: i(d, "id"), title: s(d, "title"), thumb_url: s(d, "thumb_url"), own })
                    .filter(|d| d.media_id > 0)
                    .collect()
            };
            let mut out = list("own", true);
            out.extend(list("site", false));
            Ok::<_, CoreError>(out)
        })
        .await
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_checked() {
        let e = upload_edits("1:15".into(), "2:00".into(), -90);
        assert_eq!((e.trim_start, e.trim_end, e.rotate, e.error), (Some(75.0), Some(120.0), 270, None));
        assert!(upload_edits("2:00".into(), "1:00".into(), 0).error.is_some());
        assert!(upload_edits("abc".into(), String::new(), 0).error.is_some());
        assert_eq!(upload_edits(String::new(), String::new(), 45).rotate, 0);
        assert_eq!(upload_edits("0".into(), String::new(), 0).trim_start, None);
    }

    #[test]
    fn quota_lines() {
        let q = UploadQuota { used_bytes: 1_073_741_824, quota_bytes: Some(10 * 1_073_741_824), max_upload_bytes: 0, line: String::new() };
        assert_eq!(upload_quota_line(q.clone(), 1_073_741_824), "This upload uses 1.0 GB (8.0 GB left after).");
        assert!(upload_quota_line(q.clone(), 20 * 1_073_741_824).starts_with("This upload needs 20 GB"));
        assert_eq!(upload_quota_line(UploadQuota { quota_bytes: None, ..q }, 5), "");
    }

    #[tokio::test]
    async fn hashes_files() {
        let p = std::env::temp_dir().join(format!("nyx-hash-{}", std::process::id()));
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_file(p.to_str().unwrap()).await.as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        let _ = std::fs::remove_file(&p);
    }
}
