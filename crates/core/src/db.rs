use crate::models::{Chapter, JobRecord, JobStatus, Page, ReadingDirection, Series};
use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
pub use sqlx::SqlitePool;
use sqlx::Row;
use std::path::Path;

pub async fn connect_and_migrate(db_path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let options = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    sqlx::migrate!("../../migrations").run(&pool).await?;

    Ok(pool)
}

/// On startup, recover any jobs left in `running` before an unexpected crash or shutdown.
pub async fn recover_interrupted_jobs(pool: &SqlitePool) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE jobs SET status = 'queued', started_at = NULL WHERE status = 'running'",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("series-{}", &uuid::Uuid::new_v4().to_string()[..8])
    } else {
        trimmed
    }
}

pub async fn create_series(
    pool: &SqlitePool,
    name: &str,
    source_lang: &str,
    reading_dir: ReadingDirection,
    style_prompt: &str,
) -> Result<Series> {
    let id = uuid::Uuid::new_v4().to_string();
    let base_slug = slugify(name);
    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM series WHERE slug = ?")
            .bind(&base_slug)
            .fetch_optional(pool)
            .await?;
    let slug = if existing.is_some() {
        format!("{base_slug}-{}", &id[..6])
    } else {
        base_slug
    };

    sqlx::query(
        r#"
        INSERT INTO series (id, slug, name, source_lang, reading_dir, style_prompt)
        VALUES (?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&slug)
    .bind(name.trim())
    .bind(source_lang)
    .bind(reading_dir.as_str())
    .bind(style_prompt)
    .execute(pool)
    .await?;

    get_series_by_id(pool, &id)
        .await?
        .context("Created series not found")
}

pub async fn list_series(pool: &SqlitePool) -> Result<Vec<Series>> {
    let rows = sqlx::query(
        r#"
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, created_at, updated_at
        FROM series
        ORDER BY updated_at DESC, name ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| Series {
            id: r.get("id"),
            slug: r.get("slug"),
            name: r.get("name"),
            source_lang: r.get("source_lang"),
            reading_dir: ReadingDirection::from_db(r.get::<String, _>("reading_dir").as_str()),
            style_prompt: r.get("style_prompt"),
            glossary_json: r.get("glossary_json"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        })
        .collect())
}

pub async fn get_series_by_id(pool: &SqlitePool, id: &str) -> Result<Option<Series>> {
    let row = sqlx::query(
        r#"
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, created_at, updated_at
        FROM series WHERE id = ?
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| Series {
        id: r.get("id"),
        slug: r.get("slug"),
        name: r.get("name"),
        source_lang: r.get("source_lang"),
        reading_dir: ReadingDirection::from_db(r.get::<String, _>("reading_dir").as_str()),
        style_prompt: r.get("style_prompt"),
        glossary_json: r.get("glossary_json"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }))
}

pub async fn get_series_by_slug(pool: &SqlitePool, slug: &str) -> Result<Option<Series>> {
    let row = sqlx::query(
        r#"
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, created_at, updated_at
        FROM series WHERE slug = ?
        "#,
    )
    .bind(slug)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| Series {
        id: r.get("id"),
        slug: r.get("slug"),
        name: r.get("name"),
        source_lang: r.get("source_lang"),
        reading_dir: ReadingDirection::from_db(r.get::<String, _>("reading_dir").as_str()),
        style_prompt: r.get("style_prompt"),
        glossary_json: r.get("glossary_json"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }))
}

pub async fn update_series_config(
    pool: &SqlitePool,
    series_id: &str,
    source_lang: &str,
    reading_dir: ReadingDirection,
    style_prompt: &str,
) -> Result<Series> {
    sqlx::query(
        r#"
        UPDATE series
        SET source_lang = ?, reading_dir = ?, style_prompt = ?, updated_at = datetime('now')
        WHERE id = ?
        "#,
    )
    .bind(source_lang)
    .bind(reading_dir.as_str())
    .bind(style_prompt)
    .bind(series_id)
    .execute(pool)
    .await?;

    get_series_by_id(pool, series_id)
        .await?
        .context("Series not found")
}

pub async fn upsert_chapter(
    pool: &SqlitePool,
    series_id: &str,
    number: &str,
    title: &str,
) -> Result<Chapter> {
    let existing: Option<(String,)> =
        sqlx::query_as("SELECT id FROM chapters WHERE series_id = ? AND number = ?")
            .bind(series_id)
            .bind(number.trim())
            .fetch_optional(pool)
            .await?;

    let chapter_id = if let Some((id,)) = existing {
        if !title.trim().is_empty() {
            sqlx::query(
                "UPDATE chapters SET title = ?, updated_at = datetime('now') WHERE id = ?",
            )
            .bind(title.trim())
            .bind(&id)
            .execute(pool)
            .await?;
        }
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO chapters (id, series_id, number, title, status)
            VALUES (?, ?, ?, ?, 'imported')
            "#,
        )
        .bind(&id)
        .bind(series_id)
        .bind(number.trim())
        .bind(title.trim())
        .execute(pool)
        .await?;
        id
    };

    get_chapter_by_id(pool, &chapter_id)
        .await?
        .context("Upserted chapter not found")
}

pub async fn get_chapter_by_id(pool: &SqlitePool, chapter_id: &str) -> Result<Option<Chapter>> {
    let row = sqlx::query(
        r#"
        SELECT c.id, c.series_id, c.number, c.title, c.status, c.summary,
               c.created_at, c.updated_at,
               (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.id) AS page_count
        FROM chapters c
        WHERE c.id = ?
        "#,
    )
    .bind(chapter_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| Chapter {
        id: r.get("id"),
        series_id: r.get("series_id"),
        number: r.get("number"),
        title: r.get("title"),
        status: r.get("status"),
        summary: r.get("summary"),
        page_count: r.get("page_count"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }))
}

pub async fn list_chapters_by_series(pool: &SqlitePool, series_id: &str) -> Result<Vec<Chapter>> {
    let rows = sqlx::query(
        r#"
        SELECT c.id, c.series_id, c.number, c.title, c.status, c.summary,
               c.created_at, c.updated_at,
               (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.id) AS page_count
        FROM chapters c
        WHERE c.series_id = ?
        ORDER BY c.created_at DESC
        "#,
    )
    .bind(series_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| Chapter {
            id: r.get("id"),
            series_id: r.get("series_id"),
            number: r.get("number"),
            title: r.get("title"),
            status: r.get("status"),
            summary: r.get("summary"),
            page_count: r.get("page_count"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        })
        .collect())
}

pub async fn list_pages(
    pool: &SqlitePool,
    chapter_id: &str,
    workspace_root: &Path,
) -> Result<Vec<Page>> {
    let rows = sqlx::query(
        r#"
        SELECT id, chapter_id, idx, file, hash, width, height
        FROM pages
        WHERE chapter_id = ?
        ORDER BY idx ASC
        "#,
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let rel: String = r.get("file");
            let abs = workspace_root.join(&rel).display().to_string();
            Page {
                id: r.get("id"),
                chapter_id: r.get("chapter_id"),
                idx: r.get("idx"),
                file: rel,
                abs_path: abs,
                hash: r.get("hash"),
                width: r.get("width"),
                height: r.get("height"),
            }
        })
        .collect())
}

pub async fn reorder_pages(
    pool: &SqlitePool,
    chapter_id: &str,
    ordered_page_ids: &[String],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Shift indices into negative temporary space first to avoid UNIQUE(chapter_id, idx) conflicts
    for (pos, page_id) in ordered_page_ids.iter().enumerate() {
        let temp_idx = -((pos as i64) + 1);
        sqlx::query("UPDATE pages SET idx = ? WHERE id = ? AND chapter_id = ?")
            .bind(temp_idx)
            .bind(page_id)
            .bind(chapter_id)
            .execute(&mut *tx)
            .await?;
    }
    for (pos, page_id) in ordered_page_ids.iter().enumerate() {
        let final_idx = pos as i64;
        sqlx::query("UPDATE pages SET idx = ? WHERE id = ? AND chapter_id = ?")
            .bind(final_idx)
            .bind(page_id)
            .bind(chapter_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn delete_page(
    pool: &SqlitePool,
    chapter_id: &str,
    page_id: &str,
    workspace_root: &Path,
) -> Result<()> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT file FROM pages WHERE id = ? AND chapter_id = ?")
            .bind(page_id)
            .bind(chapter_id)
            .fetch_optional(pool)
            .await?;

    if let Some((rel_file,)) = row {
        let abs = workspace_root.join(&rel_file);
        if abs.exists() {
            let _ = std::fs::remove_file(&abs);
        }
    }

    sqlx::query("DELETE FROM pages WHERE id = ? AND chapter_id = ?")
        .bind(page_id)
        .bind(chapter_id)
        .execute(pool)
        .await?;

    // Re-compact indices cleanly
    let remaining: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM pages WHERE chapter_id = ? ORDER BY idx ASC")
            .bind(chapter_id)
            .fetch_all(pool)
            .await?;
    let ids: Vec<String> = remaining.into_iter().map(|(id,)| id).collect();
    reorder_pages(pool, chapter_id, &ids).await?;
    Ok(())
}

pub async fn list_jobs(pool: &SqlitePool, chapter_id: Option<&str>) -> Result<Vec<JobRecord>> {
    let rows = if let Some(cid) = chapter_id {
        sqlx::query(
            r#"
            SELECT id, chapter_id, step, item_key, status, attempts, input_hash, output_ref, error, started_at, finished_at, created_at
            FROM jobs
            WHERE chapter_id = ?
            ORDER BY created_at DESC
            LIMIT 200
            "#,
        )
        .bind(cid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            r#"
            SELECT id, chapter_id, step, item_key, status, attempts, input_hash, output_ref, error, started_at, finished_at, created_at
            FROM jobs
            ORDER BY created_at DESC
            LIMIT 200
            "#,
        )
        .fetch_all(pool)
        .await?
    };

    Ok(rows
        .into_iter()
        .map(|r| JobRecord {
            id: r.get("id"),
            chapter_id: r.get("chapter_id"),
            step: r.get("step"),
            item_key: r.get("item_key"),
            status: JobStatus::from_db(r.get::<String, _>("status").as_str()),
            attempts: r.get("attempts"),
            input_hash: r.get("input_hash"),
            output_ref: r.get("output_ref"),
            error: r.get("error"),
            started_at: r.get("started_at"),
            finished_at: r.get("finished_at"),
            created_at: r.get("created_at"),
        })
        .collect())
}

pub async fn get_daily_api_spend(pool: &SqlitePool) -> Result<f64> {
    let (total,): (f64,) = sqlx::query_as(
        "SELECT COALESCE(SUM(est_cost), 0.0) FROM api_calls WHERE date(created_at) = date('now')",
    )
    .fetch_one(pool)
    .await?;
    Ok(total)
}

pub async fn get_chapter_api_spend(pool: &SqlitePool, chapter_id: &str) -> Result<f64> {
    let (total,): (f64,) = sqlx::query_as(
        r#"
        SELECT COALESCE(SUM(a.est_cost), 0.0)
        FROM api_calls a
        INNER JOIN jobs j ON j.id = a.job_id
        WHERE j.chapter_id = ?
        "#,
    )
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;
    Ok(total)
}

pub async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(v,)| v))
}

pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO settings (key, value)
        VALUES (?, ?)
        ON CONFLICT(key) DO UPDATE SET value = excluded.value
        "#,
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}
