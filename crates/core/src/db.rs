use crate::models::{
    AudioMode, Chapter, ChapterCostSummary, CharacterProfile, CharacterRecord, JobRecord,
    JobStatus, NewScriptSegment, Page, PanelBbox, PanelRecord, ProviderId, ReadingDirection,
    RunnerOrigin, SceneDialogue, ScriptSegmentRecord, Series, TextRegionRecord,
};
use anyhow::{Context, Result};
use sqlx::Row;
pub use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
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
        .busy_timeout(std::time::Duration::from_secs(60))
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(24)
        .connect_with(options)
        .await?;

    // Embedded schema includes chapter-scoped story memory and its source invalidation.
    sqlx::migrate!("../../migrations").run(&pool).await?;

    Ok(pool)
}

/// Leaf jobs have no standalone runner after restart. Mark interrupted attempts cancelled
/// strictly for the specified runner origin so App startup never cancels live CLI/Agent jobs.
pub async fn recover_interrupted_jobs_for(pool: &SqlitePool, runner: RunnerOrigin) -> Result<u64> {
    let message = match runner {
        RunnerOrigin::App => {
            "Ứng dụng đã dừng khi tác vụ chưa xong. Chạy tiếp chương hoặc mở bước tương ứng để làm phần thiếu."
        }
        RunnerOrigin::Agent => {
            "Tiến trình CLI/Agent trước đó đã dừng khi tác vụ chưa xong. Chạy lại lệnh produce để làm phần thiếu."
        }
    };
    let result = sqlx::query(
        "UPDATE jobs SET status = 'cancelled', error = ?, finished_at = datetime('now') WHERE runner = ? AND status IN ('running', 'queued')",
    )
    .bind(message)
    .bind(runner.as_str())
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Convenience wrapper recovering interrupted desktop-app jobs.
pub async fn recover_interrupted_jobs(pool: &SqlitePool) -> Result<u64> {
    recover_interrupted_jobs_for(pool, RunnerOrigin::App).await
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
    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM series WHERE slug = ?")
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
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, audio_mode, project_settings_json, created_at, updated_at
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
            audio_mode: AudioMode::from_db(&r.get::<String, _>("audio_mode")),
            project_settings: serde_json::from_str(&r.get::<String, _>("project_settings_json"))
                .unwrap_or_default(),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        })
        .collect())
}

pub async fn get_series_by_id(pool: &SqlitePool, id: &str) -> Result<Option<Series>> {
    let row = sqlx::query(
        r#"
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, audio_mode, project_settings_json, created_at, updated_at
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
        audio_mode: AudioMode::from_db(&r.get::<String, _>("audio_mode")),
        project_settings: serde_json::from_str(&r.get::<String, _>("project_settings_json"))
            .unwrap_or_default(),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }))
}

pub async fn get_series_by_slug(pool: &SqlitePool, slug: &str) -> Result<Option<Series>> {
    let row = sqlx::query(
        r#"
        SELECT id, slug, name, source_lang, reading_dir, style_prompt, glossary_json, audio_mode, project_settings_json, created_at, updated_at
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
        audio_mode: AudioMode::from_db(&r.get::<String, _>("audio_mode")),
        project_settings: serde_json::from_str(&r.get::<String, _>("project_settings_json"))
            .unwrap_or_default(),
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
            sqlx::query("UPDATE chapters SET title = ?, updated_at = datetime('now') WHERE id = ?")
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
        SELECT c.id, c.series_id, c.number, c.title, c.status, c.summary, c.audio_mode, c.script_audio_mode, c.story_revision, c.script_story_revision, c.target_minutes,
               c.created_at, c.updated_at,
               (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.id) AS page_count,
               EXISTS(SELECT 1 FROM uploads u WHERE u.chapter_id = c.id AND u.status = 'completed' AND u.video_id IS NOT NULL AND TRIM(u.video_id) <> '') AS youtube_uploaded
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
        audio_mode: r
            .get::<Option<String>, _>("audio_mode")
            .map(|m| AudioMode::from_db(&m)),
        script_audio_mode: AudioMode::from_db(&r.get::<String, _>("script_audio_mode")),
        story_revision: r.get("story_revision"),
        script_story_revision: r.get("script_story_revision"),
        page_count: r.get("page_count"),
        target_minutes: r
            .get::<Option<f64>, _>("target_minutes")
            .map(|v| v as f32),
        youtube_uploaded: r.get::<i64, _>("youtube_uploaded") != 0,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }))
}

fn chapter_sort_number(number: &str) -> Option<f64> {
    crate::story_memory::chapter_number(number)
        .or_else(|| crate::trigger::chapter_value(number))
        .filter(|n| n.is_finite() && *n >= 0.0)
}

pub async fn list_chapters_by_series(pool: &SqlitePool, series_id: &str) -> Result<Vec<Chapter>> {
    let rows = sqlx::query(
        r#"
        SELECT c.id, c.series_id, c.number, c.title, c.status, c.summary, c.audio_mode, c.script_audio_mode, c.story_revision, c.script_story_revision, c.target_minutes,
               c.created_at, c.updated_at,
               (SELECT COUNT(*) FROM pages p WHERE p.chapter_id = c.id) AS page_count,
               EXISTS(SELECT 1 FROM uploads u WHERE u.chapter_id = c.id AND u.status = 'completed' AND u.video_id IS NOT NULL AND TRIM(u.video_id) <> '') AS youtube_uploaded
        FROM chapters c
        WHERE c.series_id = ?
        ORDER BY c.created_at DESC, c.rowid DESC
        "#,
    )
    .bind(series_id)
    .fetch_all(pool)
    .await?;

    let mut chapters: Vec<Chapter> = rows
        .into_iter()
        .map(|r| Chapter {
            id: r.get("id"),
            series_id: r.get("series_id"),
            number: r.get("number"),
            title: r.get("title"),
            status: r.get("status"),
            summary: r.get("summary"),
            audio_mode: r
                .get::<Option<String>, _>("audio_mode")
                .map(|m| AudioMode::from_db(&m)),
            script_audio_mode: AudioMode::from_db(&r.get::<String, _>("script_audio_mode")),
            story_revision: r.get("story_revision"),
            script_story_revision: r.get("script_story_revision"),
            page_count: r.get("page_count"),
            target_minutes: r
                .get::<Option<f64>, _>("target_minutes")
                .map(|v| v as f32),
            youtube_uploaded: r.get::<i64, _>("youtube_uploaded") != 0,
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        })
        .collect();

    // Default order: newest / highest numeric chapter first (e.g. 591 -> 590 -> ... -> 1),
    // keeping non-numeric special chapters after numbered chapters.
    chapters.sort_by(|a, b| match (chapter_sort_number(&a.number), chapter_sort_number(&b.number)) {
        (Some(na), Some(nb)) => nb
            .total_cmp(&na)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.number.cmp(&a.number))
            .then_with(|| b.id.cmp(&a.id)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b
            .created_at
            .cmp(&a.created_at)
            .then_with(|| a.number.cmp(&b.number))
            .then_with(|| a.id.cmp(&b.id)),
    });

    Ok(chapters)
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

pub async fn list_jobs(
    pool: &SqlitePool,
    chapter_id: Option<&str>,
    runner: Option<RunnerOrigin>,
) -> Result<Vec<JobRecord>> {
    let runner_str = runner.map(|r| r.as_str());
    let rows = sqlx::query(
        r#"
        SELECT j.*, s.name AS series_name, c.number AS chapter_number
        FROM jobs j
        LEFT JOIN chapters c ON c.id = j.chapter_id
        LEFT JOIN series s ON s.id = c.series_id
        WHERE (? IS NULL OR j.chapter_id = ?)
          AND (? IS NULL OR j.runner = ?)
        ORDER BY j.rowid DESC
        LIMIT 200
        "#,
    )
    .bind(chapter_id)
    .bind(chapter_id)
    .bind(runner_str)
    .bind(runner_str)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| JobRecord {
            id: r.get("id"),
            chapter_id: r.get("chapter_id"),
            series_name: r.get("series_name"),
            chapter_number: r.get("chapter_number"),
            step: r.get("step"),
            item_key: r.get("item_key"),
            runner: RunnerOrigin::from_db(r.get::<String, _>("runner").as_str()),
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

pub async fn get_page_by_id(
    pool: &SqlitePool,
    page_id: &str,
    workspace_root: &Path,
) -> Result<Option<Page>> {
    let row = sqlx::query(
        r#"
        SELECT id, chapter_id, idx, file, hash, width, height
        FROM pages
        WHERE id = ?
        "#,
    )
    .bind(page_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| {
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
    }))
}

pub async fn list_panels(pool: &SqlitePool, page_id: &str) -> Result<Vec<PanelRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, page_id, idx, bbox_json, locked
        FROM panels
        WHERE page_id = ?
        ORDER BY idx ASC
        "#,
    )
    .bind(page_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let bbox_raw: String = r.get("bbox_json");
            let bbox: PanelBbox = serde_json::from_str(&bbox_raw).unwrap_or(PanelBbox {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            });
            let locked_int: i64 = r.get("locked");
            PanelRecord {
                id: r.get("id"),
                page_id: r.get("page_id"),
                idx: r.get("idx"),
                bbox,
                locked: locked_int != 0,
            }
        })
        .collect())
}

/// Replaces unlocked panels with freshly detected panels while preserving user-locked panels.
pub async fn replace_unlocked_panels(
    pool: &SqlitePool,
    page_id: &str,
    detected: &[PanelBbox],
) -> Result<Vec<PanelRecord>> {
    let locked_existing: Vec<PanelRecord> = list_panels(pool, page_id)
        .await?
        .into_iter()
        .filter(|p| p.locked)
        .collect();

    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM panels WHERE page_id = ? AND locked = 0")
        .bind(page_id)
        .execute(&mut *tx)
        .await?;

    if locked_existing.is_empty() {
        for (i, bbox) in detected.iter().enumerate() {
            let id = uuid::Uuid::new_v4().to_string();
            let bbox_json = serde_json::to_string(bbox)?;
            sqlx::query(
                "INSERT INTO panels (id, page_id, idx, bbox_json, locked) VALUES (?, ?, ?, ?, 0)",
            )
            .bind(&id)
            .bind(page_id)
            .bind(i as i64)
            .bind(&bbox_json)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    list_panels(pool, page_id).await
}

pub async fn save_page_panels(
    pool: &SqlitePool,
    page_id: &str,
    panels: &[PanelRecord],
) -> Result<Vec<PanelRecord>> {
    let mut tx = pool.begin().await?;
    // Keep existing IDs and their dialogue/exclusion references when moving or locking panels.
    let existing: Vec<String> = sqlx::query_scalar("SELECT id FROM panels WHERE page_id = ?")
        .bind(page_id)
        .fetch_all(&mut *tx)
        .await?;
    for id in existing
        .iter()
        .filter(|id| !panels.iter().any(|p| &p.id == *id))
    {
        sqlx::query("DELETE FROM panels WHERE id = ? AND page_id = ?")
            .bind(id)
            .bind(page_id)
            .execute(&mut *tx)
            .await?;
    }

    for (i, panel) in panels.iter().enumerate() {
        let id = if panel.id.trim().is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            panel.id.clone()
        };
        let bbox_json = serde_json::to_string(&panel.bbox)?;
        let saved = sqlx::query(
            "INSERT INTO panels (id, page_id, idx, bbox_json, locked) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET idx = excluded.idx, bbox_json = excluded.bbox_json, locked = excluded.locked WHERE panels.page_id = excluded.page_id",
        )
        .bind(&id)
        .bind(page_id)
        .bind(i as i64)
        .bind(&bbox_json)
        .bind(if panel.locked { 1i64 } else { 0i64 })
        .execute(&mut *tx)
        .await?;
        anyhow::ensure!(
            saved.rows_affected() == 1,
            "Khung không thuộc trang đang chỉnh sửa."
        );
    }
    tx.commit().await?;
    list_panels(pool, page_id).await
}

pub async fn list_text_regions(pool: &SqlitePool, page_id: &str) -> Result<Vec<TextRegionRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, page_id, panel_id, polygon_json, src_text, confidence, translation, speaker_id, emotion, text_kind, reading_order, delivery_edited, edited
        FROM text_regions
        WHERE page_id = ?
        ORDER BY rowid ASC
        "#,
    )
    .bind(page_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let poly_raw: String = r.get("polygon_json");
            let polygon: Vec<[i32; 2]> = serde_json::from_str(&poly_raw).unwrap_or_default();
            let edited_int: i64 = r.get("edited");
            TextRegionRecord {
                id: r.get("id"),
                page_id: r.get("page_id"),
                panel_id: r.get("panel_id"),
                polygon,
                src_text: r.get("src_text"),
                confidence: r.get("confidence"),
                translation: r.get("translation"),
                speaker_id: r.get("speaker_id"),
                emotion: r.get("emotion"),
                text_kind: r.get("text_kind"),
                reading_order: r.get("reading_order"),
                delivery_edited: r.get::<i64, _>("delivery_edited") != 0,
                edited: edited_int != 0,
            }
        })
        .collect())
}

pub async fn replace_unedited_text_regions(
    pool: &SqlitePool,
    page_id: &str,
    regions: &[(Option<String>, Vec<[i32; 2]>, String, f64)],
) -> Result<Vec<TextRegionRecord>> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM text_regions WHERE page_id = ? AND edited = 0 AND delivery_edited = 0",
    )
    .bind(page_id)
    .execute(&mut *tx)
    .await?;

    for (panel_id, polygon, src_text, confidence) in regions {
        let id = uuid::Uuid::new_v4().to_string();
        let poly_json = serde_json::to_string(polygon)?;
        sqlx::query(
            r#"
            INSERT INTO text_regions (id, page_id, panel_id, polygon_json, src_text, confidence, edited)
            VALUES (?, ?, ?, ?, ?, ?, 0)
            "#,
        )
        .bind(&id)
        .bind(page_id)
        .bind(panel_id)
        .bind(&poly_json)
        .bind(src_text)
        .bind(confidence)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    list_text_regions(pool, page_id).await
}

pub async fn update_text_region(
    pool: &SqlitePool,
    region_id: &str,
    src_text: &str,
    translation: Option<&str>,
) -> Result<TextRegionRecord> {
    if let Some(tr) = translation {
        sqlx::query(
            "UPDATE text_regions SET src_text = ?, translation = ?, edited = 1 WHERE id = ?",
        )
        .bind(src_text)
        .bind(tr)
        .bind(region_id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("UPDATE text_regions SET src_text = ?, edited = 1 WHERE id = ?")
            .bind(src_text)
            .bind(region_id)
            .execute(pool)
            .await?;
    }

    let r = sqlx::query(
        r#"
        SELECT id, page_id, panel_id, polygon_json, src_text, confidence, translation, speaker_id, emotion, text_kind, reading_order, delivery_edited, edited
        FROM text_regions WHERE id = ?
        "#,
    )
    .bind(region_id)
    .fetch_one(pool)
    .await?;

    let poly_raw: String = r.get("polygon_json");
    Ok(TextRegionRecord {
        id: r.get("id"),
        page_id: r.get("page_id"),
        panel_id: r.get("panel_id"),
        polygon: serde_json::from_str(&poly_raw).unwrap_or_default(),
        src_text: r.get("src_text"),
        confidence: r.get("confidence"),
        translation: r.get("translation"),
        speaker_id: r.get("speaker_id"),
        emotion: r.get("emotion"),
        text_kind: r.get("text_kind"),
        reading_order: r.get("reading_order"),
        delivery_edited: r.get::<i64, _>("delivery_edited") != 0,
        edited: r.get::<i64, _>("edited") != 0,
    })
}

pub async fn delete_text_region(pool: &SqlitePool, region_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM text_regions WHERE id = ?")
        .bind(region_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn merge_text_regions(
    pool: &SqlitePool,
    page_id: &str,
    region_ids: &[String],
) -> Result<Vec<TextRegionRecord>> {
    if region_ids.len() < 2 {
        return list_text_regions(pool, page_id).await;
    }

    let all = list_text_regions(pool, page_id).await?;
    let selected: Vec<&TextRegionRecord> = all
        .iter()
        .filter(|r| region_ids.iter().any(|id| id == &r.id))
        .collect();
    if selected.len() < 2 {
        return Ok(all);
    }

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut texts = Vec::new();
    let mut conf_sum = 0.0;

    for r in &selected {
        for pt in &r.polygon {
            min_x = min_x.min(pt[0]);
            min_y = min_y.min(pt[1]);
            max_x = max_x.max(pt[0]);
            max_y = max_y.max(pt[1]);
        }
        if !r.src_text.trim().is_empty() {
            texts.push(r.src_text.trim().to_string());
        }
        conf_sum += r.confidence;
    }

    let merged_poly = if min_x <= max_x && min_y <= max_y {
        vec![
            [min_x, min_y],
            [max_x, min_y],
            [max_x, max_y],
            [min_x, max_y],
        ]
    } else {
        vec![]
    };
    let merged_text = texts.join(" ");
    let avg_conf = conf_sum / selected.len() as f64;
    let keep_id = &selected[0].id;

    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE text_regions SET polygon_json = ?, src_text = ?, confidence = ?, edited = 1 WHERE id = ?",
    )
    .bind(serde_json::to_string(&merged_poly)?)
    .bind(&merged_text)
    .bind(avg_conf)
    .bind(keep_id)
    .execute(&mut *tx)
    .await?;

    for other in &selected[1..] {
        sqlx::query("DELETE FROM text_regions WHERE id = ?")
            .bind(&other.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    list_text_regions(pool, page_id).await
}

// --- Phase 3: Characters, Glossary, Script Segments & API Costs ---

pub async fn list_characters(pool: &SqlitePool, series_id: &str) -> Result<Vec<CharacterRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, series_id, name, aliases_json, description, ref_panel_ids_json, profile_json, created_at
        FROM characters
        WHERE series_id = ?
        ORDER BY name ASC
        "#,
    )
    .bind(series_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let aliases_raw: String = r.get("aliases_json");
            let ref_raw: String = r.get("ref_panel_ids_json");
            CharacterRecord {
                id: r.get("id"),
                series_id: r.get("series_id"),
                name: r.get("name"),
                aliases: serde_json::from_str(&aliases_raw).unwrap_or_default(),
                description: r.get("description"),
                profile: serde_json::from_str(&r.get::<String, _>("profile_json"))
                    .unwrap_or_default(),
                ref_panel_ids: serde_json::from_str(&ref_raw).unwrap_or_default(),
                created_at: r.get("created_at"),
            }
        })
        .collect())
}

pub async fn upsert_character(
    pool: &SqlitePool,
    id: Option<&str>,
    series_id: &str,
    name: &str,
    aliases: &[String],
    description: &str,
    ref_panel_ids: &[String],
) -> Result<CharacterRecord> {
    upsert_character_with_profile(
        pool,
        id,
        series_id,
        name,
        aliases,
        description,
        ref_panel_ids,
        None,
    )
    .await
}

pub async fn upsert_character_with_profile(
    pool: &SqlitePool,
    id: Option<&str>,
    series_id: &str,
    name: &str,
    aliases: &[String],
    description: &str,
    ref_panel_ids: &[String],
    profile: Option<&CharacterProfile>,
) -> Result<CharacterRecord> {
    anyhow::ensure!(!name.trim().is_empty(), "Tên nhân vật không được để trống.");
    if let Some(profile) = profile {
        crate::project::validate_character_profile(pool, series_id, id, profile).await?;
    }
    let aliases_json = serde_json::to_string(aliases)?;
    let refs_json = serde_json::to_string(ref_panel_ids)?;
    let profile_json = profile.map(serde_json::to_string).transpose()?;
    let mut tx = pool.begin().await?;
    let char_id = match id {
        Some(existing) if !existing.trim().is_empty() => {
            let changed = sqlx::query(
                r#"
                UPDATE characters
                SET name = ?, aliases_json = ?, description = ?, ref_panel_ids_json = ?, profile_json = COALESCE(?, profile_json)
                WHERE id = ? AND series_id = ?
                "#,
            )
            .bind(name.trim())
            .bind(&aliases_json)
            .bind(description.trim())
            .bind(&refs_json)
            .bind(&profile_json)
            .bind(existing)
            .bind(series_id)
            .execute(&mut *tx)
            .await?;
            anyhow::ensure!(
                changed.rows_affected() == 1,
                "Không tìm thấy nhân vật trong bộ truyện."
            );
            existing.to_string()
        }
        _ => {
            let new_id = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                r#"
                INSERT INTO characters (id, series_id, name, aliases_json, description, ref_panel_ids_json, profile_json)
                VALUES (?, ?, ?, ?, ?, ?, COALESCE(?, '{}'))
                "#,
            )
            .bind(&new_id)
            .bind(series_id)
            .bind(name.trim())
            .bind(&aliases_json)
            .bind(description.trim())
            .bind(&refs_json)
            .bind(&profile_json)
            .execute(&mut *tx)
            .await?;
            new_id
        }
    };

    sqlx::query("UPDATE script_segments SET audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE chapter_id IN (SELECT id FROM chapters WHERE series_id = ?)")
        .bind(series_id).execute(&mut *tx).await?;
    sqlx::query("UPDATE jobs SET status = 'stale' WHERE chapter_id IN (SELECT id FROM chapters WHERE series_id = ?) AND status = 'succeeded' AND step IN ('tts', 'timeline_render', 'publish_youtube')")
        .bind(series_id).execute(&mut *tx).await?;
    tx.commit().await?;
    let r = sqlx::query(
        "SELECT id, series_id, name, aliases_json, description, ref_panel_ids_json, profile_json, created_at FROM characters WHERE id = ?",
    )
    .bind(&char_id)
    .fetch_one(pool)
    .await?;

    Ok(CharacterRecord {
        id: r.get("id"),
        series_id: r.get("series_id"),
        name: r.get("name"),
        aliases: serde_json::from_str(&r.get::<String, _>("aliases_json")).unwrap_or_default(),
        description: r.get("description"),
        profile: serde_json::from_str(&r.get::<String, _>("profile_json")).unwrap_or_default(),
        ref_panel_ids: serde_json::from_str(&r.get::<String, _>("ref_panel_ids_json"))
            .unwrap_or_default(),
        created_at: r.get("created_at"),
    })
}

pub async fn delete_character(pool: &SqlitePool, character_id: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE script_segments SET audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE chapter_id IN (SELECT c.id FROM chapters c JOIN characters ch ON ch.series_id = c.series_id WHERE ch.id = ?)")
        .bind(character_id).execute(&mut *tx).await?;
    sqlx::query("UPDATE jobs SET status = 'stale' WHERE chapter_id IN (SELECT c.id FROM chapters c JOIN characters ch ON ch.series_id = c.series_id WHERE ch.id = ?) AND status = 'succeeded' AND step IN ('tts', 'timeline_render', 'publish_youtube')")
        .bind(character_id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM characters WHERE id = ?")
        .bind(character_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn update_series_glossary(
    pool: &SqlitePool,
    series_id: &str,
    glossary_json: &str,
) -> Result<Series> {
    // Validate JSON object before saving
    let _: serde_json::Value = serde_json::from_str(glossary_json)?;
    sqlx::query("UPDATE series SET glossary_json = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(glossary_json)
        .bind(series_id)
        .execute(pool)
        .await?;
    get_series_by_id(pool, series_id)
        .await?
        .context("Series not found")
}

pub async fn list_previous_chapter_summaries(
    pool: &SqlitePool,
    series_id: &str,
    current_chapter_id: &str,
    limit: i64,
) -> Result<Vec<(String, String)>> {
    let current = get_chapter_by_id(pool, current_chapter_id).await?.context("Không tìm thấy chương.")?;
    anyhow::ensure!(current.series_id == series_id, "Chương không thuộc bộ truyện.");
    let Some(number) = crate::story_memory::chapter_number(&current.number) else { return Ok(Vec::new()); };
    let rows = sqlx::query(
        r#"
        SELECT number, summary
        FROM chapters
        WHERE series_id = ? AND id != ? AND TRIM(summary) != ''
        "#,
    )
    .bind(series_id)
    .bind(current_chapter_id)
    .fetch_all(pool)
    .await?;

    let mut out: Vec<(String, String)> = rows
        .into_iter()
        .map(|r| (r.get::<String, _>("number"), r.get::<String, _>("summary")))
        .filter(|(n,_)| crate::story_memory::chapter_number(n).is_some_and(|n| n < number))
        .collect();
    out.sort_by(|a,b| crate::story_memory::chapter_number(&b.0).unwrap().total_cmp(&crate::story_memory::chapter_number(&a.0).unwrap()).then(a.0.cmp(&b.0)));
    out.truncate(limit.clamp(0, 100) as usize);
    out.reverse();
    Ok(out)
}

pub async fn set_chapter_target_minutes(
    pool: &SqlitePool,
    chapter_id: &str,
    minutes: f32,
) -> Result<()> {
    sqlx::query("UPDATE chapters SET target_minutes = ? WHERE id = ?")
        .bind(minutes)
        .bind(chapter_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn update_chapter_summary(
    pool: &SqlitePool,
    chapter_id: &str,
    summary: &str,
) -> Result<()> {
    sqlx::query("UPDATE chapters SET summary = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(summary.trim())
        .bind(chapter_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_chapter_panels(pool: &SqlitePool, chapter_id: &str) -> Result<Vec<PanelRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT pa.id, pa.page_id, pa.idx, pa.bbox_json, pa.locked
        FROM panels pa
        INNER JOIN pages pg ON pg.id = pa.page_id
        WHERE pg.chapter_id = ?
        ORDER BY pg.idx ASC, pa.idx ASC
        "#,
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let bbox_raw: String = r.get("bbox_json");
            let bbox: PanelBbox = serde_json::from_str(&bbox_raw).unwrap_or(PanelBbox {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            });
            PanelRecord {
                id: r.get("id"),
                page_id: r.get("page_id"),
                idx: r.get("idx"),
                bbox,
                locked: r.get::<i64, _>("locked") != 0,
            }
        })
        .collect())
}

pub async fn list_chapter_text_regions(
    pool: &SqlitePool,
    chapter_id: &str,
) -> Result<Vec<TextRegionRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT tr.id, tr.page_id, tr.panel_id, tr.polygon_json, tr.src_text, tr.confidence,
               tr.translation, tr.speaker_id, tr.emotion, tr.text_kind, tr.reading_order, tr.delivery_edited, tr.edited
        FROM text_regions tr
        INNER JOIN pages pg ON pg.id = tr.page_id
        LEFT JOIN panels pa ON pa.id = tr.panel_id
        WHERE pg.chapter_id = ?
        ORDER BY pg.idx ASC, pa.idx ASC, COALESCE(tr.reading_order, tr.rowid) ASC, tr.rowid ASC
        "#,
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let poly_raw: String = r.get("polygon_json");
            TextRegionRecord {
                id: r.get("id"),
                page_id: r.get("page_id"),
                panel_id: r.get("panel_id"),
                polygon: serde_json::from_str(&poly_raw).unwrap_or_default(),
                src_text: r.get("src_text"),
                confidence: r.get("confidence"),
                translation: r.get("translation"),
                speaker_id: r.get("speaker_id"),
                emotion: r.get("emotion"),
                text_kind: r.get("text_kind"),
                reading_order: r.get("reading_order"),
                delivery_edited: r.get::<i64, _>("delivery_edited") != 0,
                edited: r.get::<i64, _>("edited") != 0,
            }
        })
        .collect())
}

pub async fn list_script_segments(
    pool: &SqlitePool,
    chapter_id: &str,
) -> Result<Vec<ScriptSegmentRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, chapter_id, idx, text, panel_ids_json, edited, audio_file, duration_ms, input_hash, speaker_id, emotion, source_region_id, audio_engine, audio_voice, audio_config_json
        FROM script_segments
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
            let pids_raw: String = r.get("panel_ids_json");
            ScriptSegmentRecord {
                id: r.get("id"),
                chapter_id: r.get("chapter_id"),
                idx: r.get("idx"),
                text: r.get("text"),
                panel_ids: serde_json::from_str(&pids_raw).unwrap_or_default(),
                edited: r.get::<i64, _>("edited") != 0,
                audio_file: r.get("audio_file"),
                duration_ms: r.get("duration_ms"),
                input_hash: r.get("input_hash"),
                speaker_id: r.get("speaker_id"),
                emotion: r.get("emotion"),
                source_region_id: r.get("source_region_id"),
                audio_engine: r.get("audio_engine"),
                audio_voice: r.get("audio_voice"),
                audio_config: r
                    .get::<Option<String>, _>("audio_config_json")
                    .and_then(|raw| serde_json::from_str(&raw).ok()),
            }
        })
        .collect())
}

/// Replaces the narration of one batch of panels, keeping every other segment.
///
/// - An unedited segment is replaced when its first panel belongs to `unit_panel_ids`, or when
///   none of its panels exist any more.
/// - User-edited segments (`edited = 1`) are always kept; new rows do not repeat their panels.
/// - Segments are renumbered by the reading position of their first panel (`chapter_panel_ids`).
///
/// Rows are `(text, panel_ids, input_hash)`.
pub async fn replace_script_segments_for_panels(
    pool: &SqlitePool,
    chapter_id: &str,
    unit_panel_ids: &[String],
    chapter_panel_ids: &[String],
    rows: &[(String, Vec<String>, String)],
) -> Result<Vec<ScriptSegmentRecord>> {
    let rows = rows
        .iter()
        .map(|(text, panel_ids, input_hash)| NewScriptSegment {
            text: text.clone(),
            input_hash: input_hash.clone(),
            panel_ids: panel_ids.clone(),
            speaker_id: None,
            emotion: String::new(),
            source_region_id: None,
        })
        .collect::<Vec<_>>();
    save_generated_script(
        pool,
        chapter_id,
        unit_panel_ids,
        chapter_panel_ids,
        &rows,
        false,
    )
    .await
}

/// Atomically replaces generated rows. Explicit mode switches may discard edited rows only
/// after the caller has received confirmation; normal regeneration always preserves them.
pub async fn save_generated_script(
    pool: &SqlitePool,
    chapter_id: &str,
    unit_panel_ids: &[String],
    chapter_panel_ids: &[String],
    rows: &[NewScriptSegment],
    replace_all: bool,
) -> Result<Vec<ScriptSegmentRecord>> {
    let position = |ids: &[String]| -> Option<usize> {
        ids.iter()
            .filter_map(|id| chapter_panel_ids.iter().position(|c| c == id))
            .min()
    };

    let mut removed: Vec<String> = Vec::new();
    // (reading position, tie breaker, segment id)
    let mut ordered: Vec<(usize, usize, String)> = Vec::new();
    let mut edited_panels: Vec<String> = Vec::new();
    let mut edited_regions: Vec<String> = Vec::new();
    let mut unchanged_regions: Vec<String> = Vec::new();

    for (n, seg) in list_script_segments(pool, chapter_id)
        .await?
        .into_iter()
        .enumerate()
    {
        let anchor = position(&seg.panel_ids);
        if replace_all {
            removed.push(seg.id);
            continue;
        }
        if !seg.edited
            && seg.source_region_id.as_ref().is_some_and(|region| {
                rows.iter().any(|r| {
                    r.source_region_id.as_ref() == Some(region)
                        && r.text == seg.text
                        && r.panel_ids == seg.panel_ids
                        && r.speaker_id == seg.speaker_id
                        && r.emotion == seg.emotion
                })
            })
        {
            unchanged_regions.push(seg.source_region_id.clone().unwrap());
        } else if seg.edited {
            if let Some(region) = seg.source_region_id {
                edited_regions.push(region);
            } else {
                edited_panels.extend(seg.panel_ids.iter().cloned());
            }
        } else if anchor
            .map(|a| unit_panel_ids.contains(&chapter_panel_ids[a]))
            .unwrap_or(true)
        {
            removed.push(seg.id);
            continue;
        }
        ordered.push((anchor.unwrap_or(usize::MAX), n, seg.id));
    }

    let region_order = list_chapter_text_regions(pool, chapter_id).await?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for id in &removed {
        sqlx::query("DELETE FROM script_segments WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    // Park kept rows on negative indexes so that inserts and renumbering never collide.
    for (n, (_, _, id)) in ordered.iter().enumerate() {
        sqlx::query("UPDATE script_segments SET idx = ? WHERE id = ?")
            .bind(-(n as i64) - 1)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }

    let parked = ordered.len();
    for (n, row) in rows.iter().enumerate() {
        if row
            .source_region_id
            .as_ref()
            .is_some_and(|id| edited_regions.contains(id) || unchanged_regions.contains(id))
        {
            continue;
        }
        let panel_ids: Vec<String> = row
            .panel_ids
            .iter()
            .filter(|id| !edited_panels.contains(id))
            .cloned()
            .collect();
        if panel_ids.is_empty() {
            continue;
        }
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO script_segments (id, chapter_id, idx, text, panel_ids_json, edited, input_hash, speaker_id, emotion, source_region_id)
            VALUES (?, ?, ?, ?, ?, 0, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(chapter_id)
        .bind(-((parked + n) as i64) - 1)
        .bind(row.text.trim())
        .bind(serde_json::to_string(&panel_ids)?)
        .bind(&row.input_hash)
        .bind(&row.speaker_id)
        .bind(&row.emotion)
        .bind(&row.source_region_id)
        .execute(&mut *tx)
        .await?;
        ordered.push((position(&panel_ids).unwrap_or(usize::MAX), parked + n, id));
    }

    // For dubbing, use source dialogue order even when an edited line was kept.
    let stored: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT id, source_region_id FROM script_segments WHERE chapter_id = ?")
            .bind(chapter_id)
            .fetch_all(&mut *tx)
            .await?;
    for (_, tie, id) in &mut ordered {
        if let Some((_, Some(region))) = stored.iter().find(|(sid, _)| sid == id) {
            if let Some(pos) = region_order.iter().position(|r| &r.id == region) {
                *tie = pos;
            }
        }
    }
    ordered.sort();
    for (idx, (_, _, id)) in ordered.iter().enumerate() {
        sqlx::query("UPDATE script_segments SET idx = ? WHERE id = ?")
            .bind(idx as i64)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    list_script_segments(pool, chapter_id).await
}

/// Dialogue that AI Vision read for one panel (or one whole page when `panel_id` is `None`).
#[derive(Debug, Clone)]
pub struct VisionPanelDialogues {
    pub page_id: String,
    pub panel_id: Option<String>,
    pub dialogues: Vec<SceneDialogue>,
}

/// Persists which panel each text region of a page belongs to. Unedited AI-read lines that were
/// stored for the whole page are dropped once the page has panels, as Vision reads them again.
pub async fn assign_text_region_panels(
    pool: &SqlitePool,
    page_id: &str,
    assignments: &[(String, String)],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM text_regions WHERE page_id = ? AND panel_id IS NULL AND edited = 0 AND delivery_edited = 0 AND polygon_json = '[]'",
    )
    .bind(page_id)
    .execute(&mut *tx)
    .await?;
    for (region_id, panel_id) in assignments {
        sqlx::query("UPDATE text_regions SET panel_id = ? WHERE id = ? AND page_id = ?")
            .bind(panel_id)
            .bind(region_id)
            .bind(page_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Writes Vision dialogue into the translation table.
///
/// Source/translation are filled only where still empty and never when content was edited.
/// Delivery is inferred independently unless the user explicitly corrected it. Lines that match no
/// region are added with an empty polygon, which marks them as AI-read. Existing lines keep their
/// IDs; obsolete AI-read lines are removed unless the user corrected their content or delivery.
pub async fn apply_vision_dialogues(
    pool: &SqlitePool,
    panels: &[VisionPanelDialogues],
) -> Result<()> {
    let normalize = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for panel in panels {
        // A panel the model reported nothing for keeps what it already has.
        if panel.dialogues.is_empty() {
            continue;
        }
        let existing: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT id, src_text, delivery_edited FROM text_regions WHERE page_id = ? AND panel_id IS ?",
        )
        .bind(&panel.page_id)
        .bind(&panel.panel_id)
        .fetch_all(&mut *tx)
        .await?;

        // One region takes one line, so a second bubble given the same ID is not lost.
        let mut used: Vec<String> = Vec::new();
        let (series_id, chap_number): (String, String) = sqlx::query_as(
            "SELECT c.series_id, c.number FROM chapters c JOIN pages p ON p.chapter_id = c.id WHERE p.id = ?",
        )
        .bind(&panel.page_id)
        .fetch_one(&mut *tx)
        .await?;
        let max_chapter = crate::story_memory::chapter_number(&chap_number);
        for (order, dlg) in panel.dialogues.iter().enumerate() {
            let kind = if ["dialogue", "narration", "sfx"].contains(&dlg.text_kind.as_str()) {
                dlg.text_kind.as_str()
            } else {
                "dialogue"
            };
            let src = normalize(&dlg.text_original);
            let free = |id: &String| !used.contains(id);
            let matched = existing
                .iter()
                .find(|(id, _, _)| free(id) && dlg.region_id.as_deref() == Some(id.as_str()))
                .or_else(|| {
                    existing
                        .iter()
                        .find(|(id, text, _)| free(id) && !src.is_empty() && normalize(text) == src)
                });
            if matched.is_none() && src.is_empty() {
                continue;
            }
            let speaker = if matched.is_some_and(|(_, _, manual)| *manual != 0) {
                None
            } else {
                ensure_ai_speaker_bounded(
                    &mut tx,
                    &series_id,
                    dlg.speaker.as_deref(),
                    kind,
                    panel.panel_id.as_deref(),
                    max_chapter,
                )
                .await?
            };
            if let Some((id, _, _)) = matched {
                used.push(id.clone());
                sqlx::query(
                    r#"
                    UPDATE text_regions
                    SET src_text = CASE WHEN edited = 0 AND TRIM(src_text) = '' THEN ? ELSE src_text END,
                        translation = CASE WHEN edited = 0 AND TRIM(translation) = '' THEN ? ELSE translation END,
                        speaker_id = CASE WHEN delivery_edited = 0 THEN ? ELSE speaker_id END,
                        emotion = CASE WHEN delivery_edited = 0 THEN ? ELSE emotion END,
                        text_kind = CASE WHEN delivery_edited = 0 THEN ? ELSE text_kind END, reading_order = ?
                    WHERE id = ?
                    "#,
                )
                .bind(&dlg.text_original)
                .bind(&dlg.text_vi)
                .bind(&speaker)
                .bind(&dlg.emotion)
                .bind(kind)
                .bind(order as i64)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            } else if !src.is_empty() {
                let id = uuid::Uuid::new_v4().to_string();
                sqlx::query(
                    r#"
                    INSERT INTO text_regions (id, page_id, panel_id, polygon_json, src_text, confidence, translation, speaker_id, emotion, text_kind, reading_order, edited)
                    VALUES (?, ?, ?, '[]', ?, 0.0, ?, ?, ?, ?, ?, 0)
                    "#,
                )
                .bind(&id)
                .bind(&panel.page_id)
                .bind(&panel.panel_id)
                .bind(dlg.text_original.trim())
                .bind(dlg.text_vi.trim())
                .bind(&speaker)
                .bind(&dlg.emotion)
                .bind(kind)
                .bind(order as i64)
                .execute(&mut *tx)
                .await?;
                used.push(id);
            }
        }
        // Remove obsolete AI-read lines while keeping IDs of lines that still exist. Script
        // source references and manual corrections remain attached across Vision reruns.
        for (id, _, _) in &existing {
            if !used.contains(id) {
                sqlx::query(
                    "DELETE FROM text_regions WHERE id = ? AND edited = 0 AND delivery_edited = 0 AND polygon_json = '[]'",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Match the existing sheet first. A genuinely new, identifiable speaker gets a stable entry,
/// even if the user has not created character profiles yet. Never invent identity for unknowns.
pub(crate) async fn ensure_ai_speaker_bounded(
    conn: &mut sqlx::SqliteConnection,
    series_id: &str,
    speaker: Option<&str>,
    kind: &str,
    panel_id: Option<&str>,
    max_chapter: Option<f64>,
) -> Result<Option<String>> {
    if kind != "dialogue" {
        return Ok(None);
    }
    if let Some(speaker) = speaker {
        let redirect: Option<String> = sqlx::query_scalar("SELECT r.target_id FROM character_redirects r JOIN characters c ON c.id = r.target_id WHERE r.source_id = ? AND c.series_id = ?")
            .bind(speaker).bind(series_id).fetch_optional(&mut *conn).await?;
        if redirect.is_some() { return Ok(redirect); }
    }
    let Some(name) = speaker
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let normalized = name.to_lowercase();
    if [
        "unknown",
        "unknown speaker",
        "unidentified",
        "none",
        "null",
        "n/a",
        "chưa rõ",
        "không rõ",
        "không xác định",
        "narrator",
        "người dẫn chuyện",
        "người kể chuyện",
        "sfx",
        "nhân vật",
        "người nói",
        "quần chúng",
        "đám đông",
        "thuộc hạ",
        "nhân vật thuộc hạ",
        "kẻ địch",
        "đối thủ",
        "nhóm người",
        "người qua đường",
        "tạp binh",
        "kẻ lạ mặt",
        "người bí ẩn",
        "nam nhân",
        "nữ nhân",
        "lão giả",
        "thiếu niên",
        "thiếu nữ",
        "lính gác",
        "hộ vệ",
        "người lạ",
    ]
    .contains(&normalized.as_str())
    {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT id, name, aliases_json, profile_json FROM characters WHERE series_id = ?",
    )
    .bind(series_id)
    .fetch_all(&mut *conn)
    .await?;
    // A supplied real ID is authoritative, even when another character happens to alias it.
    if let Some(row) = rows.iter().find(|row| row.get::<String, _>("id") == name) {
        return Ok(Some(row.get("id")));
    }

    let primary: Vec<_> = rows.iter().filter(|row| {
        crate::ai::character_guard::normalize_name(row.get::<&str, _>("name")) == normalized
    }).collect();
    if primary.len() == 1 {
        return Ok(Some(primary[0].get("id")));
    }
    if primary.len() > 1 || crate::ai::character_guard::is_role_alias(&normalized) {
        return Ok(None);
    }
    let row_names = |row: &sqlx::sqlite::SqliteRow| -> Vec<String> {
        let aliases: Vec<String> =
            serde_json::from_str(&row.get::<String, _>("aliases_json")).unwrap_or_default();
        let profile: crate::models::CharacterProfile =
            serde_json::from_str(&row.get::<String, _>("profile_json")).unwrap_or_default();
        let mut all = vec![row.get::<String, _>("name")];
        if !profile.vietnamese_name.trim().is_empty() {
            all.push(profile.vietnamese_name);
        }
        all.extend(aliases);
        all
    };

    let matches = rows
        .iter()
        .filter(|row| {
            row_names(row)
                .into_iter()
                .any(|n| crate::ai::character_guard::normalize_name(&n) == normalized)
        })
        .collect::<Vec<_>>();
    if matches.len() == 1 {
        return Ok(Some(matches[0].get("id")));
    }

    let folded = crate::ai::character_guard::strip_vietnamese_diacritics(&normalized);

    if matches.is_empty() {
        // Honorific-stripped exact match (e.g. "Đại quản gia Trác Phàm" -> "Trác Phàm")
        if let Some(stripped) = crate::ai::character_guard::strip_honorific_prefix(&normalized) {
            let hon_matches = rows
                .iter()
                .filter(|row| {
                    row_names(row)
                        .into_iter()
                        .any(|n| crate::ai::character_guard::normalize_name(&n) == stripped)
                })
                .collect::<Vec<_>>();
            if hon_matches.len() == 1 {
                return Ok(Some(hon_matches[0].get("id")));
            }
        }

        // Diacritic-stripped exact match (e.g. "Co Nhat Pham" -> "Cổ Nhất Phàm")
        if folded.chars().count() >= 4 {
            let folded_matches = rows
                .iter()
                .filter(|row| {
                    row_names(row)
                        .into_iter()
                        .any(|n| crate::ai::character_guard::strip_vietnamese_diacritics(&n) == folded)
                })
                .collect::<Vec<_>>();
            if folded_matches.len() == 1 {
                return Ok(Some(folded_matches[0].get("id")));
            }
        }

        // Prior story_memories alias lookup (strictly < max_chapter when bounded; exclude stale)
        let mem_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT m.document_json, c.number FROM story_memories m JOIN chapters c ON c.id = m.chapter_id WHERE c.series_id = ? AND m.stale = 0",
        )
        .bind(series_id)
        .fetch_all(&mut *conn)
        .await?;
        let mut candidate_canonical_names = Vec::new();
        for (doc_json, chap_no) in mem_rows {
            if let Some(limit) = max_chapter {
                let Some(n) = crate::story_memory::chapter_number(&chap_no) else {
                    continue;
                };
                if n >= limit {
                    continue;
                }
            }
            let Ok(doc) = serde_json::from_str::<crate::story_memory::MemoryDocument>(&doc_json) else {
                continue;
            };
            for mc in doc.characters {
                let matched_mc = std::iter::once(mc.name.as_str())
                    .chain(mc.aliases.iter().map(String::as_str))
                    .any(|cand| {
                        let cnorm = crate::ai::character_guard::normalize_name(cand);
                        cnorm == normalized
                            || (folded.chars().count() >= 4
                                && crate::ai::character_guard::strip_vietnamese_diacritics(&cnorm)
                                    == folded)
                    });
                if matched_mc {
                    candidate_canonical_names.push(mc.name);
                }
            }
        }
        candidate_canonical_names.sort();
        candidate_canonical_names.dedup();
        if candidate_canonical_names.len() > 1 {
            return Ok(None);
        }
        if !candidate_canonical_names.is_empty() {
            let mem_db_matches = rows
                .iter()
                .filter(|row| {
                    let names = row_names(row);
                    candidate_canonical_names.iter().any(|cn| {
                        let cnn = crate::ai::character_guard::normalize_name(cn);
                        let cnf = crate::ai::character_guard::strip_vietnamese_diacritics(&cnn);
                        names.iter().any(|rn| {
                            let rnn = crate::ai::character_guard::normalize_name(rn);
                            rnn == cnn
                                || (cnf.chars().count() >= 4
                                    && crate::ai::character_guard::strip_vietnamese_diacritics(&rnn)
                                        == cnf)
                        })
                    })
                })
                .collect::<Vec<_>>();
            if mem_db_matches.len() == 1 {
                return Ok(Some(mem_db_matches[0].get("id")));
            }
        }
    }

    if matches.is_empty()
        && !crate::story_memory::is_generic_appearance_name(&name)
        && normalized.split_whitespace().count() >= 2
        && normalized.chars().count() >= 5
    {
        let suffix_matches = rows
            .iter()
            .filter(|row| {
                row_names(row).into_iter().any(|full| {
                    crate::ai::character_guard::is_valid_honorific_prefixed_alias(
                        &full,
                        &normalized,
                    )
                })
            })
            .collect::<Vec<_>>();
        if suffix_matches.len() == 1 {
            return Ok(Some(suffix_matches[0].get("id")));
        }
    }
    // Recover truncated UUIDs (e.g. LLM dropped 1-2 hex chars) by matching a unique ID prefix.
    let looks_like_hex_id = name.len() >= 12
        && name.contains('-')
        && name.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if looks_like_hex_id {
        let lower_id = name.to_ascii_lowercase();
        let prefix_matches: Vec<String> = rows
            .iter()
            .filter_map(|row| {
                let cid: String = row.get("id");
                cid.to_ascii_lowercase().starts_with(&lower_id).then_some(cid)
            })
            .collect();
        if prefix_matches.len() == 1 {
            return Ok(Some(prefix_matches[0].clone()));
        }
        return Ok(None);
    }

    // Ambiguous aliases, fabricated IDs, and unnamed generic extras must not create a character.
    if !matches.is_empty()
        || uuid::Uuid::parse_str(&name).is_ok()
        || name.starts_with("ai-")
        || name.chars().count() > 120
        || crate::story_memory::is_unnamed_generic_speaker(&name)
    {
        return Ok(None);
    }
    let id = format!(
        "ai-{}",
        crate::workspace::sha256_hex(
            serde_json::json!([series_id, normalized])
                .to_string()
                .as_bytes()
        )
    );
    sqlx::query("INSERT INTO characters (id, series_id, name, description, ref_panel_ids_json) VALUES (?, ?, ?, ?, ?) ON CONFLICT(id) DO NOTHING")
        .bind(&id).bind(series_id).bind(&name).bind("Nhân vật do AI nhận diện từ nội dung truyện.")
        .bind(serde_json::to_string(&panel_id.into_iter().collect::<Vec<_>>())?).execute(&mut *conn).await?;
    Ok(Some(id))
}

/// Save translation and inferred delivery independently of the two manual-edit locks.
pub async fn apply_ai_translations(
    pool: &SqlitePool,
    chapter_id: &str,
    items: &[crate::models::DialogueTranslation],
) -> Result<()> {
    for item in items {
        anyhow::ensure!(
            !item.emotion.trim().is_empty(),
            "AI chưa phân tích cảm xúc cho câu {}.",
            item.region_id
        );
        anyhow::ensure!(
            ["dialogue", "narration", "sfx"].contains(&item.text_kind.as_str()),
            "AI trả loại chữ không hợp lệ."
        );
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for item in items {
        let row = sqlx::query("SELECT c.series_id, c.number, tr.panel_id, tr.delivery_edited FROM text_regions tr JOIN pages p ON p.id = tr.page_id JOIN chapters c ON c.id = p.chapter_id WHERE tr.id = ? AND c.id = ?")
            .bind(&item.region_id).bind(chapter_id).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            continue;
        };
        let series_id: String = row.get("series_id");
        let chap_number: String = row.get("number");
        let max_chapter = crate::story_memory::chapter_number(&chap_number);
        let panel_id: Option<String> = row.get("panel_id");
        let speaker = if row.get::<i64, _>("delivery_edited") == 0 {
            ensure_ai_speaker_bounded(
                &mut tx,
                &series_id,
                item.speaker.as_deref(),
                &item.text_kind,
                panel_id.as_deref(),
                max_chapter,
            )
            .await?
        } else {
            None
        };
        sqlx::query("UPDATE text_regions SET translation = CASE WHEN edited = 0 THEN ? ELSE translation END, speaker_id = CASE WHEN delivery_edited = 0 THEN ? ELSE speaker_id END, emotion = CASE WHEN delivery_edited = 0 THEN ? ELSE emotion END, text_kind = CASE WHEN delivery_edited = 0 THEN ? ELSE text_kind END WHERE id = ?")
            .bind(&item.translation).bind(speaker).bind(item.emotion.trim()).bind(&item.text_kind).bind(&item.region_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn update_script_segment(
    pool: &SqlitePool,
    segment_id: &str,
    text: &str,
    panel_ids: Option<&[String]>,
    input_hash: &str,
) -> Result<ScriptSegmentRecord> {
    if let Some(pids) = panel_ids {
        let pids_json = serde_json::to_string(pids)?;
        sqlx::query(
            "UPDATE script_segments SET text = ?, panel_ids_json = ?, edited = 1, input_hash = ?, audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE id = ?",
        )
        .bind(text.trim())
        .bind(&pids_json)
        .bind(input_hash)
        .bind(segment_id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            "UPDATE script_segments SET text = ?, edited = 1, input_hash = ?, audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE id = ?",
        )
        .bind(text.trim())
        .bind(input_hash)
        .bind(segment_id)
        .execute(pool)
        .await?;
    }

    let r = sqlx::query(
        r#"
        SELECT id, chapter_id, idx, text, panel_ids_json, edited, audio_file, duration_ms, input_hash, speaker_id, emotion, source_region_id, audio_engine, audio_voice, audio_config_json
        FROM script_segments WHERE id = ?
        "#,
    )
    .bind(segment_id)
    .fetch_one(pool)
    .await?;

    Ok(ScriptSegmentRecord {
        id: r.get("id"),
        chapter_id: r.get("chapter_id"),
        idx: r.get("idx"),
        text: r.get("text"),
        panel_ids: serde_json::from_str(&r.get::<String, _>("panel_ids_json")).unwrap_or_default(),
        edited: r.get::<i64, _>("edited") != 0,
        audio_file: r.get("audio_file"),
        duration_ms: r.get("duration_ms"),
        input_hash: r.get("input_hash"),
        speaker_id: r.get("speaker_id"),
        emotion: r.get("emotion"),
        source_region_id: r.get("source_region_id"),
        audio_engine: r.get("audio_engine"),
        audio_voice: r.get("audio_voice"),
        audio_config: r
            .get::<Option<String>, _>("audio_config_json")
            .and_then(|raw| serde_json::from_str(&raw).ok()),
    })
}

pub async fn update_script_segment_audio(
    pool: &SqlitePool,
    segment_id: &str,
    audio_rel_path: &str,
    duration_ms: i64,
) -> Result<ScriptSegmentRecord> {
    update_script_segment_audio_metadata(
        pool,
        segment_id,
        audio_rel_path,
        duration_ms,
        None,
        None,
        None,
    )
    .await
}

pub async fn update_script_segment_audio_metadata(
    pool: &SqlitePool,
    segment_id: &str,
    audio_rel_path: &str,
    duration_ms: i64,
    engine: Option<&str>,
    voice: Option<&str>,
    config: Option<&crate::models::TtsConfig>,
) -> Result<ScriptSegmentRecord> {
    let config_json = config.map(serde_json::to_string).transpose()?;
    sqlx::query("UPDATE script_segments SET audio_file = ?, duration_ms = ?, audio_engine = ?, audio_voice = ?, audio_config_json = ? WHERE id = ?")
        .bind(audio_rel_path)
        .bind(duration_ms)
        .bind(engine)
        .bind(voice)
        .bind(config_json)
        .bind(segment_id)
        .execute(pool)
        .await?;

    let r = sqlx::query(
        r#"
        SELECT id, chapter_id, idx, text, panel_ids_json, edited, audio_file, duration_ms, input_hash, speaker_id, emotion, source_region_id, audio_engine, audio_voice, audio_config_json
        FROM script_segments WHERE id = ?
        "#,
    )
    .bind(segment_id)
    .fetch_one(pool)
    .await?;

    Ok(ScriptSegmentRecord {
        id: r.get("id"),
        chapter_id: r.get("chapter_id"),
        idx: r.get("idx"),
        text: r.get("text"),
        panel_ids: serde_json::from_str(&r.get::<String, _>("panel_ids_json")).unwrap_or_default(),
        edited: r.get::<i64, _>("edited") != 0,
        audio_file: r.get("audio_file"),
        duration_ms: r.get("duration_ms"),
        input_hash: r.get("input_hash"),
        speaker_id: r.get("speaker_id"),
        emotion: r.get("emotion"),
        source_region_id: r.get("source_region_id"),
        audio_engine: r.get("audio_engine"),
        audio_voice: r.get("audio_voice"),
        audio_config: r
            .get::<Option<String>, _>("audio_config_json")
            .and_then(|raw| serde_json::from_str(&raw).ok()),
    })
}

pub async fn delete_script_segment(
    pool: &SqlitePool,
    chapter_id: &str,
    segment_id: &str,
) -> Result<Vec<ScriptSegmentRecord>> {
    sqlx::query("DELETE FROM script_segments WHERE id = ? AND chapter_id = ?")
        .bind(segment_id)
        .bind(chapter_id)
        .execute(pool)
        .await?;
    let remaining = list_script_segments(pool, chapter_id).await?;
    let ids: Vec<String> = remaining.into_iter().map(|s| s.id).collect();
    reorder_script_segments(pool, chapter_id, &ids).await
}

pub async fn reorder_script_segments(
    pool: &SqlitePool,
    chapter_id: &str,
    ordered_ids: &[String],
) -> Result<Vec<ScriptSegmentRecord>> {
    let mut tx = pool.begin().await?;
    for (pos, seg_id) in ordered_ids.iter().enumerate() {
        let tmp_idx = -((pos as i64) + 1);
        sqlx::query("UPDATE script_segments SET idx = ? WHERE id = ? AND chapter_id = ?")
            .bind(tmp_idx)
            .bind(seg_id)
            .bind(chapter_id)
            .execute(&mut *tx)
            .await?;
    }
    for (pos, seg_id) in ordered_ids.iter().enumerate() {
        sqlx::query("UPDATE script_segments SET idx = ? WHERE id = ? AND chapter_id = ?")
            .bind(pos as i64)
            .bind(seg_id)
            .bind(chapter_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    list_script_segments(pool, chapter_id).await
}

#[allow(clippy::too_many_arguments)]
pub async fn record_api_call(
    pool: &SqlitePool,
    job_id: Option<&str>,
    provider: ProviderId,
    model: &str,
    prompt_version: &str,
    tokens_in: u64,
    tokens_out: u64,
    est_cost: f64,
    latency_ms: u64,
) -> Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        r#"
        INSERT INTO api_calls (id, job_id, provider, model, prompt_version, tokens_in, tokens_out, est_cost, latency_ms)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(job_id)
    .bind(provider.as_str())
    .bind(model)
    .bind(prompt_version)
    .bind(tokens_in as i64)
    .bind(tokens_out as i64)
    .bind(est_cost)
    .bind(latency_ms as i64)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_chapter_cost_summary(
    pool: &SqlitePool,
    chapter_id: &str,
) -> Result<ChapterCostSummary> {
    let row = sqlx::query(
        r#"
        SELECT COUNT(*) AS total_calls,
               COALESCE(SUM(a.tokens_in), 0) AS tokens_in,
               COALESCE(SUM(a.tokens_out), 0) AS tokens_out,
               COALESCE(SUM(a.est_cost), 0.0) AS total_cost_usd
        FROM api_calls a
        INNER JOIN jobs j ON j.id = a.job_id
        WHERE j.chapter_id = ?
        "#,
    )
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;

    Ok(ChapterCostSummary {
        chapter_id: chapter_id.to_string(),
        total_calls: row.get("total_calls"),
        tokens_in: row.get("tokens_in"),
        tokens_out: row.get("tokens_out"),
        total_cost_usd: row.get("total_cost_usd"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    #[tokio::test]
    async fn list_chapters_by_series_sorts_descending_numeric_with_identical_timestamps() {
        let dir = std::env::temp_dir().join(format!("chapter-order-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&dir);
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Test Series", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();

        // Insert in scrambled order with an identical created_at timestamp (simulating bulk import).
        let input = [
            "100", "1", "289", "10", "10.5", "2", "11", "288", "3", "101",
        ];
        for num in input {
            sqlx::query(
                "INSERT INTO chapters (id, series_id, number, title, status, created_at, updated_at) VALUES (?, ?, ?, '', 'imported', '2026-01-01 00:00:00', '2026-01-01 00:00:00')",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&series.id)
            .bind(num)
            .execute(&pool)
            .await
            .unwrap();
        }

        let listed: Vec<String> = list_chapters_by_series(&pool, &series.id)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.number)
            .collect();
        assert_eq!(
            listed,
            vec!["289", "288", "101", "100", "11", "10.5", "10", "3", "2", "1"]
        );

        let overview_numbers: Vec<String> = crate::library::series_overview(&pool, &ws, &series.id)
            .await
            .unwrap()
            .into_iter()
            .map(|o| o.chapter.number)
            .collect();
        assert_eq!(
            overview_numbers,
            vec!["289", "288", "101", "100", "11", "10.5", "10", "3", "2", "1"]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn list_chapters_by_series_places_non_numeric_specials_after_numeric_chapters() {
        let dir = std::env::temp_dir().join(format!("chapter-special-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&dir);
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Special Series", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();

        let rows = [
            ("Omake", "2026-01-02 00:00:00"),
            ("Ch. 10", "2026-01-01 00:00:00"),
            ("Prologue", "2026-01-01 00:00:00"),
            ("2", "2026-01-03 00:00:00"),
            ("1", "2026-01-04 00:00:00"),
        ];
        for (num, created_at) in rows {
            sqlx::query(
                "INSERT INTO chapters (id, series_id, number, title, status, created_at, updated_at) VALUES (?, ?, ?, '', 'imported', ?, ?)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&series.id)
            .bind(num)
            .bind(created_at)
            .bind(created_at)
            .execute(&pool)
            .await
            .unwrap();
        }

        let listed: Vec<String> = list_chapters_by_series(&pool, &series.id)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.number)
            .collect();
        assert_eq!(listed, vec!["Ch. 10", "2", "1", "Omake", "Prologue"]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
