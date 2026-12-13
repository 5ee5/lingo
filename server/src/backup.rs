//! Nightly SQLite snapshots with `VACUUM INTO`, keeping N days.

use anyhow::Context;
use chrono::{Duration, NaiveTime, Utc};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

/// Write `lingo-YYYY-MM-DD.db` into `dir` and prune old snapshots.
pub async fn run_once(db: &SqlitePool, dir: &Path, keep_days: u32) -> anyhow::Result<PathBuf> {
    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("creating {}", dir.display()))?;
    let today = Utc::now().date_naive();
    let file = dir.join(format!("lingo-{today}.db"));
    if tokio::fs::try_exists(&file).await.unwrap_or(false) {
        tokio::fs::remove_file(&file).await?;
    }
    sqlx::query("VACUUM INTO ?")
        .bind(file.to_string_lossy().to_string())
        .execute(db)
        .await?;

    let cutoff = today - Duration::days(keep_days as i64);
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        let date = name.strip_prefix("lingo-").and_then(|s| s.strip_suffix(".db"));
        if let Some(d) = date.and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            && d < cutoff
        {
            tokio::fs::remove_file(entry.path()).await?;
            tracing::info!("removed old backup {name}");
        }
    }
    Ok(file)
}

/// Run a backup every night at 03:30 UTC.
pub async fn nightly(db: SqlitePool, dir: PathBuf, keep_days: u32) {
    let at = NaiveTime::from_hms_opt(3, 30, 0).expect("valid time");
    loop {
        let now = Utc::now();
        let mut next = now.date_naive().and_time(at).and_utc();
        if next <= now {
            next += Duration::days(1);
        }
        let wait = (next - now).to_std().unwrap_or_default();
        tracing::info!("next backup at {next}");
        tokio::time::sleep(wait).await;
        match run_once(&db, &dir, keep_days).await {
            Ok(f) => tracing::info!("backup written to {}", f.display()),
            Err(e) => tracing::error!("backup failed: {e:#}"),
        }
    }
}
