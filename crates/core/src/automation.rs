//! End-to-end production of a chapter from the saved project settings, and its persistent queue.
use crate::Workspace;
use crate::ai::pipeline::{
    RunMode, run_vision_translate_chapter,
};
use crate::compilation::{self, Compilation, Readiness};
use crate::db::{self, SqlitePool};
use crate::gdrive::{
    get_google_drive_status, upload_chapter_render_to_drive, upload_chapter_shorts_to_drive,
};
use crate::image_ops::{
    detect_page_text_ocr, inpaint_page_clean, page_artifact_paths, resolve_worker_python,
    split_page_panels,
};
use crate::job::{ChapterOperationGuard, JobEngine, ResourceKind};
use crate::models::*;
use crate::render::{detect_ffmpeg_capabilities, render_chapter_video};
use crate::secrets::{get_provider_api_key, redact_secrets};
use crate::settings::load_settings;
use crate::timeline::{
    build_chapter_timeline, load_chapter_timeline, save_chapter_timeline, validate_timeline_sources,
};
use crate::tts::synthesize_segment_tts;
use anyhow::{Context, Result, anyhow, ensure};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub const SOURCE_QUICK: &str = "quick";
pub const SOURCE_TRIGGER: &str = "trigger";

const IDLE_WAIT: Duration = Duration::from_secs(5);
const SCHEDULER_TICK: Duration = Duration::from_secs(30);
const INPAINT_TILE: u32 = 1024;
/// Run steps after the story memory of a chapter is written (`produce_chapter` sets "script"
/// only once `run_vision_translate_chapter` has returned). With `overlap_chapters`, the next
/// chapter of the series may start while a run is in one of these.
const AFTER_MEMORY_STEPS: &str =
    "'script', 'tts', 'timeline', 'render', 'shorts', 'upload', 'youtube'";

/// Returns true when an error string represents a normal Agent Handoff pause rather than a crash.
pub fn is_handoff_pending_error(err: Option<&str>) -> bool {
    err.is_some_and(|e| e.contains("Agent handoff pending:"))
}

/// SQL condition: the series of `series_id` has no running chapter (or active Agent Handoff
/// session waiting between rounds) that blocks a queued one.
/// Without overlap nothing may be running. With `overlap_chapters` (project automation
/// settings), a running chapter that has finished its AI steps and has a current story memory
/// does not block, and at most one chapter is in that later phase, so two run at most.
fn series_free(series_id: &str, candidate_number: &str) -> String {
    let overlap = format!(
        "COALESCE((SELECT json_extract(project_settings_json, '$.automation.overlap_chapters') FROM series WHERE id = {series_id}), 0) = 1"
    );
    let active_busy = "(busy.status = 'running' OR (busy.runner = 'agent' AND busy.status = 'failed' AND COALESCE(busy.error, '') LIKE '%Agent handoff pending:%'))";
    format!(
        "NOT EXISTS (
           SELECT 1 FROM auto_runs busy JOIN chapters bc ON bc.id = busy.chapter_id
           WHERE {active_busy} AND bc.series_id = {series_id}
             AND NOT ({overlap} AND busy.status = 'running' AND busy.step IN ({AFTER_MEMORY_STEPS})
                      AND EXISTS (SELECT 1 FROM story_memories m WHERE m.chapter_id = busy.chapter_id AND m.stale = 0)
                      AND bc.number GLOB '[0-9]*' AND {candidate_number} GLOB '[0-9]*'
                      AND CAST(bc.number AS REAL) < CAST({candidate_number} AS REAL))
         )
         AND (SELECT COUNT(*) FROM auto_runs busy JOIN chapters bc ON bc.id = busy.chapter_id
              WHERE {active_busy} AND bc.series_id = {series_id}) < CASE WHEN {overlap} THEN 2 ELSE 1 END"
    )
}
const AGENT_RUN_INTERRUPTED: &str =
    "Lần chạy bằng agent bị ngắt giữa chừng. Chạy lại `pipeline-cli produce` để làm tiếp.";
/// `settings` key prefix, followed by a run ID, that marks a run made by `produce_chapter_now`.
/// Retained alongside `auto_runs.runner = 'agent'` for compatibility with older rows.
const AGENT_RUN_KEY: &str = "agent_run:";

const SELECT_RUNS: &str = "SELECT r.id, r.chapter_id, r.source, r.runner, r.status, r.step, r.detail, r.fresh_rebuild, r.error, r.warnings_json, r.video_path, r.created_at, r.started_at, r.finished_at, c.number AS chapter_number, s.id AS series_id, s.name AS series_name FROM auto_runs r JOIN chapters c ON c.id = r.chapter_id JOIN series s ON s.id = c.series_id";

fn run_from_row(row: &SqliteRow) -> AutoRun {
    AutoRun {
        id: row.get("id"),
        chapter_id: row.get("chapter_id"),
        chapter_number: row.get("chapter_number"),
        series_id: row.get("series_id"),
        series_name: row.get("series_name"),
        source: row.get("source"),
        runner: RunnerOrigin::from_db(&row.get::<String, _>("runner")),
        status: JobStatus::from_db(&row.get::<String, _>("status")),
        step: row.get("step"),
        detail: row.get("detail"),
        fresh_rebuild: row.get::<i64, _>("fresh_rebuild") != 0,
        error: row.get("error"),
        warnings: serde_json::from_str(&row.get::<String, _>("warnings_json")).unwrap_or_default(),
        video_path: row.get("video_path"),
        created_at: row.get("created_at"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
    }
}

/// Newest first.
pub async fn list_runs(pool: &SqlitePool, limit: u32) -> Result<Vec<AutoRun>> {
    let rows = sqlx::query(&format!("{SELECT_RUNS} ORDER BY r.rowid DESC LIMIT ?"))
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(run_from_row).collect())
}

/// Adds a chapter to the production queue. A chapter that is already queued or running keeps
/// its single run; confirming an overwrite is applied to it while it is still queued.
pub async fn enqueue_run(
    pool: &SqlitePool,
    chapter_id: &str,
    source: &str,
    confirm_overwrite: bool,
) -> Result<AutoRun> {
    enqueue_run_with_options(pool, chapter_id, source, confirm_overwrite, false).await
}

/// Same as `enqueue_run`, with optional `fresh_rebuild` to reset derived chapter data before running.
pub async fn enqueue_run_with_options(
    pool: &SqlitePool,
    chapter_id: &str,
    source: &str,
    confirm_overwrite: bool,
    fresh_rebuild: bool,
) -> Result<AutoRun> {
    db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let confirm_overwrite = confirm_overwrite || fresh_rebuild;
    insert_run_with_options(
        &mut *pool.acquire().await?,
        chapter_id,
        source,
        confirm_overwrite,
        fresh_rebuild,
    )
    .await?;
    if confirm_overwrite || fresh_rebuild {
        sqlx::query(
            "UPDATE auto_runs SET confirm_overwrite = MAX(confirm_overwrite, ?), fresh_rebuild = MAX(fresh_rebuild, ?) WHERE chapter_id = ? AND status = 'queued'",
        )
        .bind(confirm_overwrite)
        .bind(fresh_rebuild)
        .bind(chapter_id)
        .execute(pool)
        .await?;
    }
    // Newest rather than "active": the queue may already have finished it.
    let row = sqlx::query(&format!(
        "{SELECT_RUNS} WHERE r.chapter_id = ? ORDER BY r.rowid DESC LIMIT 1"
    ))
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;
    Ok(run_from_row(&row))
}

/// Does nothing when the chapter already has a queued or running run.
pub(crate) async fn insert_run(
    conn: &mut SqliteConnection,
    chapter_id: &str,
    source: &str,
    confirm_overwrite: bool,
) -> Result<()> {
    insert_run_with_options(conn, chapter_id, source, confirm_overwrite, false).await
}

pub(crate) async fn insert_run_with_options(
    conn: &mut SqliteConnection,
    chapter_id: &str,
    source: &str,
    confirm_overwrite: bool,
    fresh_rebuild: bool,
) -> Result<()> {
    if source == SOURCE_TRIGGER {
        let handoff_active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM auto_runs
             WHERE chapter_id = ? AND runner = 'agent'
               AND (status = 'running' OR (status = 'failed' AND COALESCE(error, '') LIKE '%Agent handoff pending:%'))",
        )
        .bind(chapter_id)
        .fetch_one(&mut *conn)
        .await?;
        if handoff_active > 0 {
            return Ok(());
        }
    }
    sqlx::query("INSERT OR IGNORE INTO auto_runs (id, chapter_id, source, runner, confirm_overwrite, fresh_rebuild) VALUES (?, ?, ?, 'app', ?, ?)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(chapter_id)
        .bind(source)
        .bind(confirm_overwrite)
        .bind(fresh_rebuild)
        .execute(conn)
        .await?;
    Ok(())
}

/// Puts app runs interrupted by closing the app back in the queue; finished steps are not redone.
/// Live CLI/Agent runs are left untouched while an agent process holds `agent_processes.lock`;
/// only dead agent runs (when no CLI process is active) are marked failed so `pipeline-cli produce` can resume them.
pub async fn recover_interrupted_runs(pool: &SqlitePool, ws: &Workspace) -> Result<u64> {
    if !ws.has_active_agent_process() {
        recover_interrupted_agent_runs(pool).await?;
    }
    let result = sqlx::query(
        "UPDATE auto_runs SET status = 'queued', started_at = NULL WHERE runner = 'app' AND status = 'running'",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Marks agent runs left `running` by a process that stopped as failed, so that
/// `produce_chapter_now` can continue them. Only for when no agent process is running.
pub async fn recover_interrupted_agent_runs(pool: &SqlitePool) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE auto_runs SET status = 'failed', error = ?, finished_at = datetime('now')
         WHERE status = 'running'
           AND (runner = 'agent' OR EXISTS (SELECT 1 FROM settings s WHERE s.key = ? || auto_runs.id))",
    )
    .bind(AGENT_RUN_INTERRUPTED)
    .bind(AGENT_RUN_KEY)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Records where a run is, and stops it between two units of work once cancelled.
struct Progress<'a> {
    pool: &'a SqlitePool,
    run_id: &'a str,
    cancel: &'a CancellationToken,
    warnings: Vec<String>,
}

impl Progress<'_> {
    async fn step(&self, step: &str, detail: impl AsRef<str>) -> Result<()> {
        ensure!(!self.cancel.is_cancelled(), "Đã hủy.");
        sqlx::query("UPDATE auto_runs SET step = ?, detail = ? WHERE id = ?")
            .bind(step)
            .bind(detail.as_ref())
            .bind(self.run_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    async fn warn(&mut self, message: impl Into<String>) -> Result<()> {
        self.warnings.push(redact_secrets(&message.into()));
        sqlx::query("UPDATE auto_runs SET warnings_json = ? WHERE id = ?")
            .bind(serde_json::to_string(&self.warnings)?)
            .bind(self.run_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }
}

/// Whether an earlier job of this step finished, even if its result was later marked stale.
async fn step_was_done(
    pool: &SqlitePool,
    chapter_id: &str,
    step: PipelineStep,
    item_key: Option<&str>,
) -> Result<bool> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND step = ? AND (? IS NULL OR item_key = ?) AND status IN ('succeeded', 'stale')")
        .bind(chapter_id)
        .bind(step.as_str())
        .bind(item_key)
        .bind(item_key)
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

async fn load_chapter_and_series(pool: &SqlitePool, chapter_id: &str) -> Result<(Chapter, Series)> {
    let chapter = db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let series = db::get_series_by_id(pool, &chapter.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    Ok((chapter, series))
}

/// Fails before any paid request when a later step could not possibly run.
async fn preflight(pool: &SqlitePool, chapter: &Chapter, series: &Series) -> Result<()> {
    ensure!(chapter.page_count > 0, "Chương chưa có trang ảnh nào.");
    ensure!(
        !crate::trigger::is_downloading(pool, chapter).await?,
        "Chương chưa tải xong từ lịch theo dõi. Chờ tải xong hoặc bấm “Lưu & kiểm tra ngay” rồi chạy lại."
    );
    let project = &series.project_settings;
    crate::project::validate_automation(&project.automation)?;
    crate::project::validate_tts(&project.tts)?;

    let settings = load_settings(pool).await?;
    // With Agent Handoff no request reaches the provider, so its key is not needed.
    let handoff = crate::ai::handoff::handoff_dir()?.is_some();
    let narration = chapter.audio_mode.unwrap_or(series.audio_mode) == AudioMode::Narration;
    let mut tasks = vec!["vision_scene", "translate"];
    // Only check the standby provider if a truncated response actually needs it.
    for task in ["continuity_review", "story_memory"] {
        if settings.task_profiles.contains_key(task) {
            tasks.push(task);
        }
    }
    if narration {
        tasks.push("script");
    }
    for task in tasks {
        let profile = settings
            .task_profiles
            .get(task)
            .filter(|p| !p.model.trim().is_empty())
            .ok_or_else(|| {
                anyhow!("Chưa chọn model cho tác vụ '{task}'. Vào Cài đặt để chọn model.")
            })?;
        let connection = settings.task_connection(profile)?;
        ensure!(
            handoff
                || get_provider_api_key(connection.provider, connection.custom_provider_id)?
                    .is_some(),
            "Chưa cấu hình API key cho tác vụ '{task}'."
        );
    }
    ensure!(
        detect_ffmpeg_capabilities().await.ffmpeg_path.is_some(),
        "Không tìm thấy FFmpeg. Cài FFmpeg trước khi chạy tự động."
    );
    let automation = &project.automation;
    if automation.split_panels || automation.clean_text || project.tts.backend == TtsBackend::Local
    {
        resolve_worker_python()?;
    }
    Ok(())
}

/// Steps 2–4. Pages that already have panels, text or a cleaned image are left as they are,
/// so manual corrections survive and a resumed run does not repeat work unless `fresh_rebuild` is set.
async fn prepare_pages(
    ws: &Workspace,
    engine: &JobEngine,
    chapter: &Chapter,
    series: &Series,
    fresh_rebuild: bool,
    progress: &Progress<'_>,
) -> Result<()> {
    let pool = progress.pool;
    let automation = &series.project_settings.automation;
    let pages = db::list_pages(pool, &chapter.id, ws.root()).await?;
    let total = pages.len();
    // Changing panels or text after AI Vision would invalidate results that were already paid for.
    let analysed = !fresh_rebuild
        && (step_was_done(pool, &chapter.id, PipelineStep::VisionScene, None).await?
            || !db::list_script_segments(pool, &chapter.id)
                .await?
                .is_empty());

    if automation.split_panels && !analysed {
        use futures_util::stream::{self, StreamExt};
        let mut to_split = Vec::new();
        for (n, page) in pages.iter().enumerate() {
            if fresh_rebuild
                || (db::list_panels(pool, &page.id).await?.is_empty()
                    && !step_was_done(pool, &chapter.id, PipelineStep::PanelSplit, Some(&page.id))
                        .await?)
            {
                to_split.push((n, page.id.clone()));
            }
        }
        if !to_split.is_empty() {
            progress
                .step("panel_split", format!("Tách khung {} trang", to_split.len()))
                .await?;
            let reading_dir = series.reading_dir;
            let mut results = stream::iter(to_split.into_iter().map(|(_n, page_id)| async move {
                split_page_panels(pool, ws, engine, &page_id, reading_dir).await
            }))
            .buffer_unordered(4);
            while let Some(res) = results.next().await {
                res?;
                ensure!(!progress.cancel.is_cancelled(), "Đã hủy.");
            }
        }
    }
    if !automation.clean_text {
        return Ok(());
    }
    if !analysed {
        let lang = if automation.local_ocr {
            series.source_lang.as_str()
        } else {
            "skip"
        };
        for (n, page) in pages.iter().enumerate() {
            progress
                .step("ocr", format!("Trang {}/{total}", n + 1))
                .await?;
            if fresh_rebuild
                || (db::list_text_regions(pool, &page.id).await?.is_empty()
                    && !step_was_done(
                        pool,
                        &chapter.id,
                        PipelineStep::TextDetectOcr,
                        Some(&page.id),
                    )
                    .await?)
            {
                detect_page_text_ocr(pool, ws, engine, &page.id, lang).await?;
            }
        }
    }
    for (n, page) in pages.iter().enumerate() {
        progress
            .step("inpaint", format!("Trang {}/{total}", n + 1))
            .await?;
        let paths = page_artifact_paths(ws, page);
        if (fresh_rebuild || !paths.clean_path.exists())
            && (paths.auto_mask_path.exists() || paths.user_mask_path.exists())
        {
            inpaint_page_clean(pool, ws, engine, &page.id, false, INPAINT_TILE).await?;
        }
    }
    Ok(())
}

/// A narration script is complete when it is current and narrates every kept visual.
async fn narration_is_complete(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<bool> {
    let (chapter, series) = load_chapter_and_series(pool, chapter_id).await?;
    let mode = chapter.audio_mode.unwrap_or(series.audio_mode);
    if mode != AudioMode::Narration
        || chapter.script_audio_mode != mode
        || chapter.story_revision != chapter.script_story_revision
    {
        return Ok(false);
    }
    let segments = db::list_script_segments(pool, chapter_id).await?;
    if segments.is_empty() {
        return Ok(false);
    }
    let narrated: HashSet<&str> = segments
        .iter()
        .flat_map(|s| s.panel_ids.iter().map(String::as_str))
        .collect();
    let story = crate::story::load_story_material(pool, ws, chapter_id).await?;
    Ok(story.pages.iter().all(|page| {
        let mut panels = story
            .panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .peekable();
        if panels.peek().is_none() {
            narrated.contains(page.id.as_str())
        } else {
            panels.all(|p| narrated.contains(p.id.as_str()))
        }
    }))
}

/// Keeps a timeline that still matches the script and audio (it may hold manual edits);
/// otherwise (or when `fresh_rebuild` is set) builds a new one and applies the saved render settings.
async fn prepare_timeline(
    ws: &Workspace,
    chapter_id: &str,
    automation: &AutomationSettings,
    fresh_rebuild: bool,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let pool = progress.pool;
    if !fresh_rebuild
        && let Ok(Some(existing)) = load_chapter_timeline(pool, ws, chapter_id).await
        && validate_timeline_sources(pool, ws, &existing).await.is_ok()
    {
        return progress
            .warn("Giữ timeline đã có. Muốn áp cài đặt dựng video mới, bấm “Đồng bộ Timeline” ở Bước 9 rồi chỉnh tại đó.")
            .await;
    }
    let mut timeline = build_chapter_timeline(pool, ws, chapter_id).await?;
    let (res_w, res_h) = automation.resolution.dimensions();
    timeline.width = res_w;
    timeline.height = res_h;
    for segment in &mut timeline.segments {
        segment.motion = automation.motion;
        for clip in &mut segment.clips {
            clip.motion = automation.motion;
        }
    }
    for (path, target, label) in [
        (&automation.bgm_path, &mut timeline.bgm_path, "nhạc nền"),
        (&automation.logo_path, &mut timeline.logo_path, "logo"),
    ] {
        let Some(path) = path.as_deref().map(str::trim).filter(|p| !p.is_empty()) else {
            continue;
        };
        if Path::new(path).exists() {
            *target = Some(path.to_string());
        } else {
            progress
                .warn(format!(
                    "Không tìm thấy file {label} “{path}”, video được dựng không có {label}."
                ))
                .await?;
        }
    }
    timeline.bgm_volume = automation.bgm_volume;
    timeline.burn_subtitles = automation.burn_subtitles;
    timeline.logo_position = automation.logo_position;
    timeline.logo_opacity = automation.logo_opacity;
    for (card, label) in [
        (&mut timeline.intro, "ảnh mở đầu"),
        (&mut timeline.outro, "ảnh kết thúc"),
    ] {
        if card.enabled
            && let Some(path) = card
                .image_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
            && !Path::new(path).is_file()
        {
            progress
                .warn(format!(
                    "Không tìm thấy {label} “{path}”, sẽ dùng khung truyện mặc định."
                ))
                .await?;
            card.image_path = None;
        }
    }
    save_chapter_timeline(pool, ws, &timeline).await?;
    Ok(())
}

/// Clears all derived chapter artifacts (panels, OCR, masks/clean images, Vision/translation,
/// this chapter's story memory, script, TTS audio, timeline, thumbnails and old renders) so a
/// fresh rebuild starts cleanly from the original imported pages. Earlier chapters' memories,
/// series character profiles, glossary, and API call history are preserved.
pub async fn reset_chapter_for_fresh_rebuild(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<Vec<String>> {
    let (chapter, series) = load_chapter_and_series(pool, chapter_id).await?;
    let old_audio_files: Vec<String> = sqlx::query_scalar(
        "SELECT audio_file FROM script_segments WHERE chapter_id = ? AND audio_file IS NOT NULL",
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;
    let tts_prefixes: Vec<String> = old_audio_files
        .iter()
        .filter_map(|path| {
            let stem = Path::new(path).file_stem()?.to_str()?;
            let key12 = stem.rsplit('_').next()?;
            (key12.len() == 12 && key12.chars().all(|c| c.is_ascii_hexdigit()))
                .then(|| key12.to_string())
        })
        .collect();

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM script_segments WHERE chapter_id = ?")
        .bind(chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM visual_decisions WHERE chapter_id = ?")
        .bind(chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM text_regions WHERE page_id IN (SELECT id FROM pages WHERE chapter_id = ?)")
        .bind(chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM panels WHERE page_id IN (SELECT id FROM pages WHERE chapter_id = ?)")
        .bind(chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM story_memories WHERE chapter_id = ?")
        .bind(chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE jobs SET status = 'cancelled', error = 'Đặt lại để tạo mới toàn bộ video từ đầu.' WHERE chapter_id = ? AND status IN ('succeeded', 'stale') AND step <> 'import'",
    )
    .bind(chapter_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE chapters SET summary = '', story_revision = story_revision + 1, script_story_revision = 0, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(chapter_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut warnings = Vec::new();
    let chapter_dir = ws.chapter_dir(&series.slug, &db::slugify(&chapter.number));
    for sub in ["clean", "masks", "ai", "audio", "render/parts", "render/thumbnails", "render/shorts"] {
        let dir = chapter_dir.join(sub);
        if dir.exists()
            && let Err(error) = std::fs::remove_dir_all(&dir)
        {
            warnings.push(format!(
                "Không xóa được hết dữ liệu cũ ở {}: {error}",
                dir.display()
            ));
        }
    }
    let timeline_path = chapter_dir.join("render").join("timeline.json");
    if timeline_path.exists() {
        std::fs::remove_file(&timeline_path).with_context(|| {
            format!(
                "Không xóa được timeline cũ ở {}",
                timeline_path.display()
            )
        })?;
    }
    for file in ["final_1080p.mp4", "preview_540p.mp4", "thumbnail.jpg", "publish.json"] {
        let path = chapter_dir.join("render").join(file);
        if path.exists()
            && let Err(error) = std::fs::remove_file(&path)
        {
            warnings.push(format!(
                "Không xóa được file cũ {} (sẽ ghi đè khi dựng lại): {error}",
                path.display()
            ));
        }
    }
    ws.ensure_chapter_dirs(&series.slug, &db::slugify(&chapter.number))?;

    let tts_cache_dir = ws.cache_dir().join("tts");
    if tts_cache_dir.exists()
        && !tts_prefixes.is_empty()
        && let Ok(entries) = std::fs::read_dir(&tts_cache_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && tts_prefixes.iter().any(|p| stem.starts_with(p))
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    Ok(warnings)
}

/// Runs every remaining step of a chapter and returns the 1080p video path.
#[allow(clippy::too_many_arguments)]
async fn produce_chapter(
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    confirm_overwrite: bool,
    fresh_rebuild: bool,
    previous_step: &str,
    uploads: bool,
    progress: &mut Progress<'_>,
) -> Result<String> {
    let pool = progress.pool;
    progress.step("preflight", "Kiểm tra cấu hình").await?;
    let (mut chapter, series) = load_chapter_and_series(pool, chapter_id).await?;
    preflight(pool, &chapter, &series).await?;
    let project = &series.project_settings;

    let needs_reset = fresh_rebuild && matches!(previous_step, "" | "preflight" | "reset");
    if needs_reset {
        progress.step("reset", "Xóa dữ liệu cũ của chương").await?;
        for warning in reset_chapter_for_fresh_rebuild(pool, ws, chapter_id).await? {
            progress.warn(warning).await?;
        }
        chapter = load_chapter_and_series(pool, chapter_id).await?.0;
    }
    let run_mode = if needs_reset {
        RunMode::All
    } else {
        RunMode::MissingOnly
    };

    prepare_pages(ws, engine, &chapter, &series, needs_reset, progress).await?;

    progress.step("vision", "AI hiểu ảnh và dịch theo từng lô").await?;
    run_vision_translate_chapter(pool, ws, engine, chapter_id, run_mode).await?;

    progress.step("script", "Viết kịch bản và tạo giọng song song").await?;
    if !needs_reset && narration_is_complete(pool, ws, chapter_id).await? {
        progress.warn("Giữ kịch bản đã có.").await?;
    } else {
        let allow_stale_ai_overwrite = if confirm_overwrite || needs_reset {
            true
        } else {
            let existing_segs = db::list_script_segments(pool, chapter_id).await?;
            let audio_mode = chapter.audio_mode.unwrap_or(series.audio_mode);
            chapter.script_audio_mode == audio_mode && existing_segs.iter().all(|s| !s.edited)
        };
        crate::flow::generate_script_with_speech(
            pool,
            ws,
            engine,
            chapter_id,
            chapter
                .target_minutes
                .unwrap_or(project.automation.target_minutes),
            run_mode,
            allow_stale_ai_overwrite,
            &project.tts,
        )
        .await?;
    }

    let segments = db::list_script_segments(pool, chapter_id).await?;
    ensure!(
        !segments.is_empty(),
        "Chương chưa có đoạn kịch bản nào để tạo TTS."
    );
    for (n, segment) in segments.iter().enumerate() {
        if segment.audio_file.is_some() {
            continue;
        }
        progress
            .step("tts", format!("Đoạn {}/{}", n + 1, segments.len()))
            .await?;
        synthesize_segment_tts(pool, ws, engine, chapter_id, &segment.id, &project.tts).await?;
    }

    progress.step("timeline", "Dựng timeline").await?;
    prepare_timeline(ws, chapter_id, &project.automation, needs_reset, progress).await?;

    // In Agent Handoff mode, emit any AI `shorts_plan` request BEFORE spending minutes rendering
    // the 4K main video so `final_1080p.mp4` never has to be re-rendered on a follow-up round.
    if project.shorts.auto_generate && crate::ai::handoff::is_active() {
        if let Err(error) =
            crate::shorts::ensure_chapter_shorts_plan(pool, ws, engine, chapter_id).await
            && crate::ai::handoff::handoff_dir()
                .ok()
                .flatten()
                .is_some_and(|d| {
                    !crate::ai::handoff::pending_requests(&d)
                        .unwrap_or_default()
                        .is_empty()
                })
        {
            return Err(error);
        }
    }

    progress.step("render", "Render video 1080p").await?;
    let rendered = render_chapter_video(pool, ws, engine, chapter_id, false).await?;
    if let Some(warning) = rendered.thumbnail_warning {
        progress.warn(warning).await?;
    }
    let video = rendered.output_abs_path;
    // The video exists from here on, even if the upload below is cancelled or fails.
    sqlx::query("UPDATE auto_runs SET video_path = ? WHERE id = ?")
        .bind(&video)
        .bind(progress.run_id)
        .execute(pool)
        .await?;

    if project.shorts.auto_generate {
        progress
            .step("shorts", "Phân tích và xuất Video Short")
            .await?;
        if let Err(error) =
            crate::shorts::auto_generate_chapter_shorts(pool, ws, engine, chapter_id).await
        {
            progress
                .warn(format!(
                    "Video chính đã render nhưng tạo Video Short lỗi: {error}"
                ))
                .await?;
        }
    }

    if uploads && project.automation.upload_drive {
        let drive = get_google_drive_status(pool, ws).await?;
        if drive.enabled && drive.configured {
            if drive.auto_upload_1080p {
                progress.step("upload", "Đẩy lên Google Drive").await?;
                if let Err(error) =
                    upload_chapter_render_to_drive(pool, ws, engine, chapter_id, false, Some(&video))
                        .await
                {
                    progress
                        .warn(format!(
                            "Video đã render nhưng đẩy Google Drive lỗi: {error}"
                        ))
                        .await?;
                }
            }
            if project.shorts.auto_generate && drive.auto_upload_shorts {
                progress
                    .step("upload", "Đẩy Video Short lên Google Drive")
                    .await?;
                if let Err(error) =
                    upload_chapter_shorts_to_drive(pool, ws, engine, chapter_id, None, None).await
                {
                    progress
                        .warn(format!(
                            "Video Short đã render nhưng đẩy Google Drive lỗi: {error}"
                        ))
                        .await?;
                }
            }
        }
    }

    if uploads
        && (project.automation.upload_youtube
            || (project.shorts.auto_generate && project.automation.upload_youtube_shorts))
    {
        auto_publish_chapter_youtube(pool, ws, engine, chapter_id, &series, progress).await?;
    }

    Ok(video)
}

fn youtube_schedule_key(channel_id: &str) -> String {
    format!("youtube_last_scheduled_unix:{channel_id}")
}

fn privacy_from_str(raw: &str) -> crate::youtube::Privacy {
    match raw.trim() {
        "private" => crate::youtube::Privacy::Private,
        "unlisted" => crate::youtube::Privacy::Unlisted,
        _ => crate::youtube::Privacy::Public,
    }
}

/// Computes `(privacy, publish_at_iso, reserved_unix_ts)` for the next automated YouTube upload.
async fn reserve_next_youtube_schedule(
    pool: &SqlitePool,
    channel_id: &str,
    automation: &AutomationSettings,
) -> Result<(crate::youtube::Privacy, Option<String>, Option<i64>)> {
    match automation.youtube_schedule_mode {
        YoutubeScheduleMode::Immediate => {
            Ok((privacy_from_str(&automation.youtube_privacy), None, None))
        }
        YoutubeScheduleMode::IntervalHours => {
            let now_unix: i64 =
                sqlx::query_scalar("SELECT CAST(strftime('%s', 'now') AS INTEGER)")
                    .fetch_one(pool)
                    .await?;
            let last_unix: i64 = db::get_setting(pool, &youtube_schedule_key(channel_id))
                .await?
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0);
            let interval_secs = ((automation.youtube_schedule_interval_hours as f64) * 3600.0)
                .round()
                .max(900.0) as i64;
            let target_unix = if last_unix > now_unix {
                last_unix + interval_secs
            } else {
                now_unix + interval_secs
            };
            let iso: String = sqlx::query_scalar(
                "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', datetime(?, 'unixepoch'))",
            )
            .bind(target_unix)
            .fetch_one(pool)
            .await?;
            Ok((
                crate::youtube::Privacy::Private,
                Some(iso),
                Some(target_unix),
            ))
        }
        YoutubeScheduleMode::DailySlots => {
            let slots = crate::project::parse_daily_slots(&automation.youtube_daily_slots)?;
            if slots.is_empty() {
                return Ok((privacy_from_str(&automation.youtube_privacy), None, None));
            }
            let now_unix: i64 =
                sqlx::query_scalar("SELECT CAST(strftime('%s', 'now') AS INTEGER)")
                    .fetch_one(pool)
                    .await?;
            let last_unix: i64 = db::get_setting(pool, &youtube_schedule_key(channel_id))
                .await?
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0);
            // At least 15 minutes from now and strictly after the previously scheduled slot.
            let min_unix = (now_unix + 900).max(last_unix + 60);

            for day_offset in 0..=60i64 {
                for &(hh, mm) in &slots {
                    let time_str = format!("{hh:02}:{mm:02}:00");
                    let row: Option<(Option<i64>, Option<String>)> = sqlx::query_as(
                        "SELECT
                           CAST(strftime('%s', datetime(date('now', 'localtime', '+' || ? || ' days') || ' ' || ?, 'utc')) AS INTEGER),
                           strftime('%Y-%m-%dT%H:%M:%SZ', datetime(date('now', 'localtime', '+' || ? || ' days') || ' ' || ?, 'utc'))",
                    )
                    .bind(day_offset)
                    .bind(&time_str)
                    .bind(day_offset)
                    .bind(&time_str)
                    .fetch_optional(pool)
                    .await?;
                    if let Some((Some(slot_unix), Some(slot_iso))) = row
                        && slot_unix >= min_unix
                    {
                        return Ok((
                            crate::youtube::Privacy::Private,
                            Some(slot_iso),
                            Some(slot_unix),
                        ));
                    }
                }
            }
            Ok((privacy_from_str(&automation.youtube_privacy), None, None))
        }
    }
}

async fn commit_youtube_schedule(pool: &SqlitePool, channel_id: &str, reserved_unix: Option<i64>) {
    if let Some(ts) = reserved_unix {
        let _ = db::set_setting(pool, &youtube_schedule_key(channel_id), &ts.to_string()).await;
    }
}

async fn chapter_in_pending_compilation(
    pool: &SqlitePool,
    series_id: &str,
    chapter_id: &str,
) -> Result<bool> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT chapter_ids_json FROM compilations WHERE series_id = ? AND status IN ('waiting', 'merging')",
    )
    .bind(series_id)
    .fetch_all(pool)
    .await?;
    for (raw,) in rows {
        if let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw)
            && ids.iter().any(|id| id == chapter_id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn auto_publish_chapter_youtube(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    series: &Series,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let automation = &series.project_settings.automation;
    let yt_status = match crate::youtube::auth::get_youtube_status(pool).await {
        Ok(st) => st,
        Err(err) => {
            progress
                .warn(format!(
                    "Bỏ qua tự động đăng YouTube: không kiểm tra được trạng thái kênh ({err})."
                ))
                .await?;
            return Ok(());
        }
    };
    let Some(channel) = yt_status.channel.filter(|_| yt_status.connected) else {
        progress
            .warn("Bỏ qua tự động đăng YouTube: chưa kết nối kênh YouTube trong Cài đặt.")
            .await?;
        return Ok(());
    };

    let handoff = crate::ai::handoff::handoff_dir()?.is_some();

    // 1. Main chapter video (skip when chapter is waiting to be merged into a Compilation).
    if automation.upload_youtube {
        let in_comp = chapter_in_pending_compilation(pool, &series.id, chapter_id).await?;
        if !in_comp {
            progress
                .step("youtube", "Chuẩn bị thông tin & đăng video lên YouTube")
                .await?;
            let _ = crate::thumbnails::ensure_chapter_thumbnails(pool, ws, engine, chapter_id).await;
            let mut doc = crate::youtube::load_publish_document(pool, ws, chapter_id).await?;
            if automation.youtube_ai_metadata && !handoff {
                match crate::ai::pipeline::generate_chapter_metadata(pool, engine, chapter_id).await
                {
                    Ok(meta) => {
                        doc.title = meta.title;
                        doc.description = meta.description;
                        doc.tags = meta.tags;
                    }
                    Err(err) => {
                        progress
                            .warn(format!(
                                "Không tạo được tiêu đề/mô tả AI cho YouTube, dùng tiêu đề mặc định: {err}"
                            ))
                            .await?;
                    }
                }
            }
            let (privacy, publish_at, reserved_unix) =
                reserve_next_youtube_schedule(pool, &channel.id, automation).await?;
            doc.privacy = privacy;
            doc.publish_at = publish_at;
            doc.category_id = automation.youtube_category_id.clone();
            doc.made_for_kids = Some(automation.youtube_made_for_kids);
            doc.contains_synthetic_media = true;
            doc.notify_subscribers = automation.youtube_notify_subscribers;
            doc.upload_thumbnail = true;
            if let Some(pid) = automation
                .youtube_playlist_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                doc.playlist_id = Some(pid.to_string());
            }
            if let Err(err) = crate::youtube::save_publish_document(pool, ws, chapter_id, &doc).await
            {
                progress
                    .warn(format!("Không lưu được publish.json cho YouTube: {err}"))
                    .await?;
            } else {
                match crate::youtube::upload::publish_chapter(pool, ws, engine, chapter_id, false)
                    .await
                {
                    Ok(res) => {
                        commit_youtube_schedule(pool, &channel.id, reserved_unix).await;
                        for w in res.warnings {
                            progress.warn(format!("YouTube: {w}")).await?;
                        }
                    }
                    Err(err) => {
                        progress
                            .warn(format!("Video đã render nhưng tự động đăng YouTube lỗi: {err}"))
                            .await?;
                    }
                }
            }
        }
    }

    // 2. Generated Short clips (when enabled).
    if series.project_settings.shorts.auto_generate && automation.upload_youtube_shorts {
        if let Ok(shorts_state) =
            crate::youtube::get_chapter_shorts_publish_state(pool, ws, chapter_id).await
        {
            let mut to_publish_ids = Vec::new();
            let mut drafts = Vec::new();
            for item in shorts_state.items {
                let already_done = item
                    .uploads
                    .iter()
                    .any(|u| u.status == "completed" || u.status == "unknown");
                if item.video.is_none() || already_done {
                    continue;
                }
                let mut doc = item.document;
                let (privacy, publish_at, reserved_unix) =
                    reserve_next_youtube_schedule(pool, &channel.id, automation).await?;
                doc.privacy = privacy;
                doc.publish_at = publish_at;
                doc.category_id = automation.youtube_category_id.clone();
                doc.made_for_kids = Some(automation.youtube_made_for_kids);
                doc.contains_synthetic_media = true;
                doc.notify_subscribers = false;
                if doc.playlist_id.is_none()
                    && let Some(pid) = automation
                        .youtube_playlist_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    doc.playlist_id = Some(pid.to_string());
                }
                commit_youtube_schedule(pool, &channel.id, reserved_unix).await;
                to_publish_ids.push(item.clip_id.clone());
                drafts.push(crate::youtube::ShortPublishDraftInput {
                    clip_id: item.clip_id,
                    document: doc,
                });
            }
            if !to_publish_ids.is_empty() {
                progress
                    .step(
                        "youtube",
                        format!("Đăng {} Video Short lên YouTube", to_publish_ids.len()),
                    )
                    .await?;
                let _ = crate::youtube::save_chapter_shorts_publish_documents(
                    pool, ws, chapter_id, &drafts,
                )
                .await;
                match crate::youtube::upload::publish_shorts_batch(
                    pool,
                    ws,
                    engine,
                    chapter_id,
                    &to_publish_ids,
                    false,
                )
                .await
                {
                    Ok(batch) if batch.failed > 0 => {
                        progress
                            .warn(format!(
                                "Đăng Short YouTube: {} thành công, {} lỗi.",
                                batch.succeeded, batch.failed
                            ))
                            .await?;
                    }
                    Ok(_) => {}
                    Err(err) => {
                        progress
                            .warn(format!("Đăng hàng loạt Video Short lên YouTube lỗi: {err}"))
                            .await?;
                    }
                }
            }
        }
    }

    Ok(())
}

async fn auto_publish_compilation_youtube(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    item: &Compilation,
) -> Result<Option<String>> {
    let Some(series) = db::get_series_by_id(pool, &item.series_id).await? else {
        return Ok(None);
    };
    let automation = &series.project_settings.automation;
    if !automation.upload_youtube {
        return Ok(None);
    }
    let yt_status = crate::youtube::auth::get_youtube_status(pool).await?;
    let Some(channel) = yt_status.channel.filter(|_| yt_status.connected) else {
        return Ok(Some(
            "Đã ghép video tập gộp, nhưng bỏ qua tự động đăng YouTube do chưa kết nối kênh."
                .into(),
        ));
    };

    let _ = crate::thumbnails::ensure_compilation_thumbnails(pool, ws, engine, &item.id).await;
    let mut doc = crate::youtube::load_compilation_publish_document(pool, ws, &item.id).await?;
    let handoff = crate::ai::handoff::handoff_dir()?.is_some();
    if automation.youtube_ai_metadata && !handoff {
        if let Ok(meta) =
            crate::ai::pipeline::generate_compilation_metadata(pool, engine, &item.id).await
        {
            doc.title = meta.title;
            doc.description = meta.description;
            doc.tags = meta.tags;
        }
    }
    let (privacy, publish_at, reserved_unix) =
        reserve_next_youtube_schedule(pool, &channel.id, automation).await?;
    doc.privacy = privacy;
    doc.publish_at = publish_at;
    doc.category_id = automation.youtube_category_id.clone();
    doc.made_for_kids = Some(automation.youtube_made_for_kids);
    doc.contains_synthetic_media = true;
    doc.notify_subscribers = automation.youtube_notify_subscribers;
    doc.upload_thumbnail = true;
    if let Some(pid) = automation
        .youtube_playlist_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        doc.playlist_id = Some(pid.to_string());
    }
    crate::youtube::save_compilation_publish_document(pool, ws, &item.id, &doc).await?;
    match crate::youtube::upload::publish_compilation(pool, ws, engine, &item.id, false).await {
        Ok(res) => {
            commit_youtube_schedule(pool, &channel.id, reserved_unix).await;
            if res.warnings.is_empty() {
                Ok(None)
            } else {
                Ok(Some(format!(
                    "Đã đăng YouTube ({}) · Lưu ý: {}",
                    res.watch_url,
                    res.warnings.join("; ")
                )))
            }
        }
        Err(err) => Ok(Some(format!(
            "Đã ghép video xong, nhưng tự động đăng YouTube lỗi: {err:#}"
        ))),
    }
}

/// What `produce_chapter_now` did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AgentProduction {
    pub run_id: String,
    /// Whether an earlier agent run of the chapter was continued rather than a new one started.
    pub resumed: bool,
    pub video_path: String,
    pub warnings: Vec<String>,
}

/// Produces a chapter in this process from its saved project settings, exactly as the app's
/// queue would, for the command-line agent workflow (`pipeline-cli produce`).
///
/// The run is recorded in `auto_runs`, so the library and compilations see it, but it is never
/// queued: the app's queue cannot take it, and the app does not resume it after a crash (see
/// `recover_interrupted_runs`). Without `fresh_rebuild`, the newest run of the chapter is
/// continued from where it stopped when it is an agent run that did not succeed. Google Drive
/// uploads run only when `uploads` is set; Ctrl+C cancels the run.
pub async fn produce_chapter_now(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    confirm_overwrite: bool,
    fresh_rebuild: bool,
    uploads: bool,
) -> Result<AgentProduction> {
    db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let _operation = engine.try_begin_chapter_operation(chapter_id, "tạo video bằng agent")?;

    // (id, status, confirm_overwrite, fresh_rebuild, step, runner, made by legacy agent key)
    let mut latest: Option<(String, String, bool, bool, String, String, bool)> = sqlx::query_as(
        "SELECT r.id, r.status, r.confirm_overwrite, r.fresh_rebuild, r.step, r.runner,
                EXISTS (SELECT 1 FROM settings s WHERE s.key = ? || r.id)
         FROM auto_runs r WHERE r.chapter_id = ? ORDER BY r.rowid DESC LIMIT 1",
    )
    .bind(AGENT_RUN_KEY)
    .bind(chapter_id)
    .fetch_optional(pool)
    .await?;
    if let Some((id, status, _, _, _, runner, by_agent)) = &mut latest {
        let is_agent = *by_agent || runner == RunnerOrigin::Agent.as_str();
        match (status.as_str(), is_agent) {
            ("queued", _) => anyhow::bail!(
                "Chương đang chờ trong hàng đợi tự động của app. Hủy nó trong app trước, nếu không app sẽ gọi provider AI."
            ),
            ("running", false) => {
                anyhow::bail!("App đang tạo video cho chương này. Chờ app làm xong hoặc hủy trong app.")
            }
            ("running", true) => {
                // We already hold `_operation` (the exclusive cross-process chapter lock), so a
                // `running` agent row for this same chapter can only come from an earlier dead CLI.
                sqlx::query(
                    "UPDATE auto_runs SET status = 'failed', error = ?, finished_at = datetime('now')
                     WHERE id = ? AND status = 'running'",
                )
                .bind(AGENT_RUN_INTERRUPTED)
                .bind(&*id)
                .execute(pool)
                .await?;
                *status = "failed".to_string();
            }
            _ => {}
        }
    }

    let resume = latest.filter(|(_, status, _, _, _, runner, by_agent)| {
        let is_agent = *by_agent || runner == RunnerOrigin::Agent.as_str();
        !fresh_rebuild && is_agent && matches!(status.as_str(), "failed" | "cancelled")
    });
    let (run_id, confirm_overwrite, fresh_rebuild, previous_step) = match &resume {
        Some((id, _, confirm, fresh, step, _, _)) => {
            let confirm = *confirm || confirm_overwrite;
            let claimed = sqlx::query(
                "UPDATE auto_runs SET status = 'running', runner = 'agent', confirm_overwrite = ?, started_at = datetime('now'),
                        finished_at = NULL, error = NULL, warnings_json = '[]'
                 WHERE id = ? AND status IN ('failed', 'cancelled')",
            )
            .bind(confirm)
            .bind(id)
            .execute(pool)
            .await?;
            ensure!(
                claimed.rows_affected() > 0,
                "Lần chạy trước của chương vừa bị thay đổi. Chạy lại lệnh."
            );
            (id.clone(), confirm, *fresh, step.clone())
        }
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            let confirm = confirm_overwrite || fresh_rebuild;
            let mut tx = pool.begin().await?;
            sqlx::query(
                "INSERT INTO auto_runs (id, chapter_id, source, runner, status, confirm_overwrite, fresh_rebuild, started_at)
                 VALUES (?, ?, ?, 'agent', 'running', ?, ?, datetime('now'))",
            )
            .bind(&id)
            .bind(chapter_id)
            .bind(SOURCE_QUICK)
            .bind(confirm)
            .bind(fresh_rebuild)
            .execute(&mut *tx)
            .await?;
            sqlx::query("INSERT INTO settings (key, value) VALUES (? || ?, datetime('now'))")
                .bind(AGENT_RUN_KEY)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            (id, confirm, fresh_rebuild, String::new())
        }
    };

    let token = CancellationToken::new();
    let mut progress = Progress {
        pool,
        run_id: &run_id,
        cancel: &token,
        warnings: Vec::new(),
    };
    let result = {
        let work = produce_chapter(
            ws,
            engine,
            chapter_id,
            confirm_overwrite,
            fresh_rebuild,
            &previous_step,
            uploads,
            &mut progress,
        );
        tokio::pin!(work);
        tokio::select! {
            result = &mut work => result,
            _ = tokio::signal::ctrl_c() => {
                token.cancel();
                Err(anyhow!("Đã hủy."))
            },
        }
    };
    if token.is_cancelled() {
        // As in the app: stop the jobs still running so no further request is sent.
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM jobs WHERE chapter_id = ? AND status IN ('queued', 'running')",
        )
        .bind(chapter_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        for id in ids {
            if let Err(error) = engine.cancel_job(&id).await {
                tracing::warn!("Could not cancel job {id}: {error}");
            }
        }
    }
    let warnings = progress.warnings;
    let (status, error) = match &result {
        Ok(_) => (JobStatus::Succeeded, None),
        Err(_) if token.is_cancelled() => (JobStatus::Cancelled, None),
        Err(error) => (
            JobStatus::Failed,
            Some(redact_secrets(&format!("{error:#}"))),
        ),
    };
    sqlx::query("UPDATE auto_runs SET status = ?, error = ?, finished_at = datetime('now') WHERE id = ?")
        .bind(status.as_str())
        .bind(error)
        .bind(&run_id)
        .execute(pool)
        .await?;
    if result.is_ok() {
        // A finished run is never continued, so its mark is no longer needed.
        sqlx::query("DELETE FROM settings WHERE key = ? || ?")
            .bind(AGENT_RUN_KEY)
            .bind(&run_id)
            .execute(pool)
            .await?;
    }
    Ok(AgentProduction {
        run_id,
        resumed: resume.is_some(),
        video_path: result?,
        warnings,
    })
}

/// Owns the production queue and the new-chapter schedule. Both only advance while the app runs.
#[derive(Clone)]
pub struct Automation {
    pool: SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    wake: Arc<Notify>,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// Serialize selection/claiming, never the production itself.
    dispatch_lock: Arc<tokio::sync::Mutex<()>>,
    merge_lock: Arc<tokio::sync::Mutex<()>>,
    merge_wake: Arc<Notify>,
    /// Two checks must never download the same chapter at once.
    check_lock: Arc<tokio::sync::Mutex<()>>,
}

/// Keeps cancellation registered until the worker exits, including an aborted task.
struct ActiveProduction {
    run_id: String,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
    wake: Arc<Notify>,
    merge_wake: Arc<Notify>,
}

impl Drop for ActiveProduction {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(&self.run_id);
        self.wake.notify_one();
        self.merge_wake.notify_one();
    }
}

struct ClaimedProduction {
    run_id: String,
    chapter_id: String,
    confirm_overwrite: bool,
    fresh_rebuild: bool,
    previous_step: String,
    token: CancellationToken,
    _operation: ChapterOperationGuard,
    _active: ActiveProduction,
}

impl Automation {
    pub fn new(pool: SqlitePool, ws: Workspace, engine: JobEngine) -> Self {
        Self {
            pool,
            ws,
            engine,
            wake: Arc::new(Notify::new()),
            active: Arc::new(Mutex::new(HashMap::new())),
            dispatch_lock: Arc::new(tokio::sync::Mutex::new(())),
            merge_lock: Arc::new(tokio::sync::Mutex::new(())),
            merge_wake: Arc::new(Notify::new()),
            check_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Queues a chapter requested by the user.
    pub async fn start_run(&self, chapter_id: &str, confirm_overwrite: bool) -> Result<AutoRun> {
        self.start_run_with_options(chapter_id, confirm_overwrite, false)
            .await
    }

    /// Queues a chapter requested by the user, optionally forcing a fresh rebuild from scratch.
    pub async fn start_run_with_options(
        &self,
        chapter_id: &str,
        confirm_overwrite: bool,
        fresh_rebuild: bool,
    ) -> Result<AutoRun> {
        ensure!(
            !self.ws.is_chapter_locked_cross_process(chapter_id),
            "Chương này đang được xử lý bên Chat / CLI. Vui lòng chờ lệnh hiện tại hoàn tất."
        );
        let run = enqueue_run_with_options(
            &self.pool,
            chapter_id,
            SOURCE_QUICK,
            confirm_overwrite,
            fresh_rebuild,
        )
        .await?;
        self.wake.notify_one();
        Ok(run)
    }

    /// Cancels a queued run immediately; a running one stops at its current unit of work.
    pub async fn cancel_run(&self, run_id: &str) -> Result<bool> {
        let queued = sqlx::query("UPDATE auto_runs SET status = 'cancelled', finished_at = datetime('now') WHERE id = ? AND status = 'queued'")
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        if queued.rows_affected() > 0 {
            self.wake.notify_one();
            self.merge_wake.notify_one();
            return Ok(true);
        }
        match self.active.lock().unwrap().get(run_id) {
            Some(token) => {
                token.cancel();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Produces one eligible chapter, or advances a compilation. Other callers may work on
    /// different series concurrently; chapters within a series keep their queue order.
    pub async fn run_next(&self) -> Result<bool> {
        if self.advance_compilation().await? {
            return Ok(true);
        }
        let Some(run) = self.claim_next_production().await? else {
            return Ok(false);
        };
        self.run_claimed(run).await?;
        Ok(true)
    }

    async fn claim_next_production(&self) -> Result<Option<ClaimedProduction>> {
        let _dispatch = self.dispatch_lock.lock().await;
        // Only the head of each series can start. A busy/manual chapter must not hold up
        // unrelated series, nor let later chapters of its own series overtake it.
        let candidates: Vec<(String, String, bool, bool, String, String)> = sqlx::query_as(&format!(
            "SELECT r.id, r.chapter_id, r.confirm_overwrite, r.fresh_rebuild, r.step, c.series_id
             FROM auto_runs r JOIN chapters c ON c.id = r.chapter_id
             WHERE r.status = 'queued'
               AND {}
               AND NOT EXISTS (
                 SELECT 1 FROM auto_runs earlier JOIN chapters ec ON ec.id = earlier.chapter_id
                 WHERE earlier.status = 'queued' AND ec.series_id = c.series_id AND earlier.rowid < r.rowid
               )
             ORDER BY r.rowid",
            series_free("c.series_id", "c.number")
        ))
        .fetch_all(&self.pool)
        .await?;
        for (run_id, chapter_id, confirm_overwrite, fresh_rebuild, previous_step, _series_id) in candidates {
            let Ok(operation) = self
                .engine
                .try_begin_chapter_operation(&chapter_id, "tạo video tự động")
            else {
                continue;
            };
            // Register before claiming so cancellation cannot fall between the two.
            let token = CancellationToken::new();
            self.active
                .lock()
                .unwrap()
                .insert(run_id.clone(), token.clone());
            let active = ActiveProduction {
                run_id: run_id.clone(),
                active: self.active.clone(),
                wake: self.wake.clone(),
                merge_wake: self.merge_wake.clone(),
            };
            // `step` restarts at the first step: a re-queued run still names the step it died in,
            // which must not pass for a chapter that is already past its story memory.
            let claimed = sqlx::query(&format!(
                "UPDATE auto_runs SET status = 'running', step = 'preflight', started_at = datetime('now'), finished_at = NULL, error = NULL, warnings_json = '[]'
                 WHERE id = ? AND status = 'queued'
                   AND {}",
                series_free(
                    "(SELECT series_id FROM chapters WHERE id = auto_runs.chapter_id)",
                    "(SELECT number FROM chapters WHERE id = auto_runs.chapter_id)"
                )
            ))
            .bind(&run_id)
            .execute(&self.pool)
            .await?;
            if claimed.rows_affected() > 0 {
                return Ok(Some(ClaimedProduction {
                    run_id,
                    chapter_id,
                    confirm_overwrite,
                    fresh_rebuild,
                    previous_step,
                    token,
                    _operation: operation,
                    _active: active,
                }));
            }
        }
        Ok(None)
    }

    /// Joins the next group whose chapters are done, or records why it cannot be joined.
    async fn advance_compilation(&self) -> Result<bool> {
        let _merge = self.merge_lock.lock().await;
        let Some((item, state)) = compilation::next_actionable(&self.pool, &self.ws).await? else {
            return Ok(false);
        };
        let parts = match state {
            Readiness::Waiting => return Ok(false),
            Readiness::Blocked { error, retryable } => {
                compilation::set_blocked(&self.pool, &item.id, "waiting", &error, retryable)
                    .await?;
                return Ok(true);
            }
            Readiness::Ready(parts) => parts,
        };
        // Registered before claiming so that a cancel can never fall between the two.
        let token = CancellationToken::new();
        self.active
            .lock()
            .unwrap()
            .insert(item.id.clone(), token.clone());
        let result = async {
            if !compilation::claim(&self.pool, &item.id).await? {
                return Ok(());
            }
            let merge = async {
                // Joining a group shares the same single FFmpeg slot as chapter rendering.
                let _permit = self.engine.acquire_resource(ResourceKind::Ffmpeg).await?;
                compilation::merge(&self.pool, &self.ws, &item, &parts).await
            };
            let merged = tokio::select! {
                result = merge => result,
                _ = token.cancelled() => Err(anyhow!("Đã hủy.")),
            };
            match merged {
                Ok(()) => {
                    let mut notes = Vec::new();
                    match auto_publish_compilation_youtube(
                        &self.pool,
                        &self.ws,
                        &self.engine,
                        &item,
                    )
                    .await
                    {
                        Ok(Some(note)) => notes.push(note),
                        Err(err) => notes.push(format!(
                            "Đã ghép video xong, nhưng tự động đăng YouTube lỗi: {err:#}"
                        )),
                        Ok(None) => {}
                    }
                    if let Ok(Some(series)) = db::get_series_by_id(&self.pool, &item.series_id).await
                        && series.project_settings.automation.upload_drive
                        && let Ok(drive) = get_google_drive_status(&self.pool, &self.ws).await
                        && drive.enabled
                        && drive.configured
                        && drive.auto_upload_1080p
                        && let Err(err) = crate::gdrive::upload_compilation_to_drive(
                            &self.pool,
                            &self.ws,
                            &self.engine,
                            &item.id,
                        )
                        .await
                    {
                        notes.push(format!("Đẩy tập gộp lên Google Drive lỗi: {err:#}"));
                    }
                    if !notes.is_empty() {
                        let _ = sqlx::query("UPDATE compilations SET error = ? WHERE id = ?")
                            .bind(redact_secrets(&notes.join("\n")))
                            .bind(&item.id)
                            .execute(&self.pool)
                            .await;
                    }
                    Ok(())
                }
                Err(_) if token.is_cancelled() => {
                    sqlx::query("UPDATE compilations SET status = 'cancelled', finished_at = datetime('now') WHERE id = ? AND status = 'merging'")
                        .bind(&item.id)
                        .execute(&self.pool)
                        .await?;
                    Ok(())
                }
                Err(error) => {
                    let error = redact_secrets(&format!("Ghép video lỗi: {error:#}"));
                    compilation::set_blocked(&self.pool, &item.id, "merging", &error, true).await
                }
            }
        }
        .await;
        self.active.lock().unwrap().remove(&item.id);
        result.map(|()| true)
    }

    /// Joins chapters chosen by the user.
    pub async fn create_compilations(
        &self,
        series_id: &str,
        from: f64,
        to: f64,
        step: Option<u32>,
    ) -> Result<Vec<Compilation>> {
        let created =
            compilation::create_manual(&self.pool, &self.ws, series_id, from, to, step).await?;
        self.wake.notify_one();
        self.merge_wake.notify_one();
        Ok(created)
    }

    pub async fn retry_compilation(&self, id: &str) -> Result<()> {
        compilation::retry(&self.pool, &self.ws, id).await?;
        self.wake.notify_one();
        self.merge_wake.notify_one();
        Ok(())
    }

    /// Stops a group and the chapter productions it is waiting for.
    pub async fn cancel_compilation(&self, id: &str) -> Result<bool> {
        if compilation::mark_cancelled(&self.pool, id).await? {
            let item = compilation::get_compilation(&self.pool, id).await?;
            for chapter_id in &item.chapter_ids {
                // A chapter that another waiting group needs keeps its run.
                let shared: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM compilations WHERE status = 'waiting' AND instr(chapter_ids_json, ?) > 0")
                    .bind(chapter_id)
                    .fetch_one(&self.pool)
                    .await?;
                if shared > 0 {
                    continue;
                }
                let runs: Vec<String> = sqlx::query_scalar("SELECT id FROM auto_runs WHERE chapter_id = ? AND status IN ('queued', 'running')")
                    .bind(chapter_id)
                    .fetch_all(&self.pool)
                    .await?;
                for run in runs {
                    self.cancel_run(&run).await?;
                }
            }
            return Ok(true);
        }
        match self.active.lock().unwrap().get(id) {
            Some(token) => {
                token.cancel();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn run_claimed(&self, run: ClaimedProduction) -> Result<()> {
        let run_id = run.run_id.as_str();
        let chapter_id = run.chapter_id.as_str();
        let token = &run.token;
        let mut progress = Progress {
            pool: &self.pool,
            run_id,
            cancel: token,
            warnings: Vec::new(),
        };
        let result = {
            let work = produce_chapter(
                &self.ws,
                &self.engine,
                chapter_id,
                run.confirm_overwrite,
                run.fresh_rebuild,
                &run.previous_step,
                true,
                &mut progress,
            );
            tokio::pin!(work);
            tokio::select! {
                result = &mut work => result,
                _ = token.cancelled() => {
                    // Drop the producer after cancelling active jobs. Keeping it polled would
                    // enqueue further pages and send more requests after the user pressed Stop.
                    self.cancel_chapter_jobs(chapter_id).await;
                    Err(anyhow!("Đã hủy."))
                },
            }
        };
        let (status, error) = match result {
            Ok(_) => (JobStatus::Succeeded, None),
            Err(_) if token.is_cancelled() => (JobStatus::Cancelled, None),
            Err(error) => (
                JobStatus::Failed,
                Some(redact_secrets(&format!("{error:#}"))),
            ),
        };
        sqlx::query("UPDATE auto_runs SET status = ?, error = ?, finished_at = datetime('now') WHERE id = ?")
            .bind(status.as_str())
            .bind(error)
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn cancel_chapter_jobs(&self, chapter_id: &str) {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM jobs WHERE chapter_id = ? AND status IN ('queued', 'running')",
        )
        .bind(chapter_id)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        for id in ids {
            if let Err(error) = self.engine.cancel_job(&id).await {
                tracing::warn!("Could not cancel job {id}: {error}");
            }
        }
    }

    /// Held while library data is renamed or deleted, so that no download writes to it.
    fn pause_downloads(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        self.check_lock
            .try_lock()
            .map_err(|_| anyhow!("Ứng dụng đang tải chương mới. Chờ tải xong rồi thử lại."))
    }

    pub async fn delete_series(&self, series_id: &str) -> Result<Vec<String>> {
        let _guard = self.pause_downloads()?;
        crate::library::delete_series(&self.pool, &self.ws, series_id).await
    }

    pub async fn delete_chapter(&self, chapter_id: &str) -> Result<Vec<String>> {
        let _guard = self.pause_downloads()?;
        crate::library::delete_chapter(&self.pool, &self.ws, chapter_id).await
    }

    pub async fn update_chapter(
        &self,
        chapter_id: &str,
        number: &str,
        title: &str,
    ) -> Result<Chapter> {
        let _guard = self.pause_downloads()?;
        crate::library::update_chapter(&self.pool, &self.ws, chapter_id, number, title).await
    }

    /// Checks one series for new chapters, whether or not its schedule is enabled.
    pub async fn check_series(&self, series_id: &str) -> Result<TriggerCheckResult> {
        let _guard = self.check_lock.lock().await;
        let result = crate::trigger::check_series(&self.pool, &self.ws, series_id).await;
        // Chapters imported before a later failure are already queued.
        self.wake.notify_one();
        self.merge_wake.notify_one();
        result
    }

    /// Checks every enabled series whose next check time has passed.
    pub async fn check_due(&self) -> Result<()> {
        for series_id in crate::trigger::due_series(&self.pool).await? {
            if let Err(error) = self.check_series(&series_id).await {
                tracing::warn!("New chapter check failed for series {series_id}: {error:#}");
            }
        }
        Ok(())
    }

    /// Runs different series concurrently, with at most one automatic chapter per series.
    pub async fn run_queue_forever(&self) {
        if let Err(error) = recover_interrupted_runs(&self.pool, &self.ws).await {
            tracing::warn!("Could not recover interrupted runs: {error}");
        }
        if let Err(error) = compilation::recover_interrupted(&self.pool).await {
            tracing::warn!("Could not recover interrupted compilations: {error}");
        }
        // Joining must not block dispatching other series, even while FFmpeg is occupied.
        tokio::join!(self.run_production_queue(), self.run_compilation_queue());
    }

    async fn run_production_queue(&self) {
        let mut workers = JoinSet::new();
        loop {
            loop {
                match self.claim_next_production().await {
                    Ok(Some(run)) => {
                        let queue = self.clone();
                        workers.spawn(async move { queue.run_claimed(run).await });
                    }
                    Ok(None) => break,
                    Err(error) => {
                        tracing::error!("Automation queue error: {error:#}");
                        break;
                    }
                }
            }
            tokio::select! {
                Some(result) = workers.join_next(), if !workers.is_empty() => {
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => tracing::error!("Chapter production error: {error:#}"),
                        Err(error) => tracing::error!("Chapter worker stopped: {error}"),
                    }
                }
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(IDLE_WAIT) => {}
            }
        }
    }

    async fn run_compilation_queue(&self) {
        loop {
            match self.advance_compilation().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => tracing::error!("Compilation queue error: {error:#}"),
            }
            tokio::select! {
                _ = self.merge_wake.notified() => {}
                _ = tokio::time::sleep(IDLE_WAIT) => {}
            }
        }
    }

    pub async fn run_scheduler_forever(&self) {
        loop {
            if let Err(error) = self.check_due().await {
                tracing::warn!("Trigger scheduler error: {error:#}");
            }
            tokio::time::sleep(SCHEDULER_TICK).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        automation: Automation,
        pool: SqlitePool,
        chapters: Vec<String>,
        runs: Vec<String>,
    }

    async fn fixture(source_lang: &str, overlap: bool) -> Fixture {
        let dir = std::env::temp_dir().join(format!("overlap-test-{}", uuid::Uuid::new_v4()));
        let pool = db::connect_and_migrate(&dir.join("app.db")).await.unwrap();
        let series = db::create_series(&pool, "Truyen", source_lang, ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let mut project = ProjectSettings::default();
        project.automation.overlap_chapters = overlap;
        sqlx::query("UPDATE series SET project_settings_json = ? WHERE id = ?")
            .bind(serde_json::to_string(&project).unwrap())
            .bind(&series.id)
            .execute(&pool)
            .await
            .unwrap();
        let mut chapters = Vec::new();
        let mut runs = Vec::new();
        for number in ["1", "2", "3"] {
            let chapter_id = uuid::Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO chapters (id, series_id, number, title, status) VALUES (?, ?, ?, ?, 'imported')")
                .bind(&chapter_id)
                .bind(&series.id)
                .bind(number)
                .bind(number)
                .execute(&pool)
                .await
                .unwrap();
            let run_id = uuid::Uuid::new_v4().to_string();
            sqlx::query("INSERT INTO auto_runs (id, chapter_id, source) VALUES (?, ?, 'quick')")
                .bind(&run_id)
                .bind(&chapter_id)
                .execute(&pool)
                .await
                .unwrap();
            chapters.push(chapter_id);
            runs.push(run_id);
        }
        let engine = JobEngine::new(pool.clone(), crate::job::ResourceLimits::default());
        let automation = Automation::new(pool.clone(), Workspace::new(dir), engine);
        Fixture { automation, pool, chapters, runs }
    }

    impl Fixture {
        async fn set_run(&self, index: usize, status: &str, step: &str) {
            sqlx::query("UPDATE auto_runs SET status = ?, step = ? WHERE id = ?")
                .bind(status)
                .bind(step)
                .bind(&self.runs[index])
                .execute(&self.pool)
                .await
                .unwrap();
        }

        async fn add_memory(&self, index: usize) {
            sqlx::query("INSERT INTO story_memories (chapter_id, document_json) VALUES (?, '{}')")
                .bind(&self.chapters[index])
                .execute(&self.pool)
                .await
                .unwrap();
        }

        async fn claim(&self) -> Option<String> {
            self.automation
                .claim_next_production()
                .await
                .unwrap()
                .map(|run| run.run_id)
        }
    }

    /// The gate does not depend on the language of the pages, so both are checked.
    const LANGS: [&str; 2] = ["en", "vi"];

    #[tokio::test]
    async fn without_overlap_a_running_chapter_blocks_the_next() {
        for lang in LANGS {
            let f = fixture(lang, false).await;
            f.set_run(0, "running", "script").await;
            f.add_memory(0).await;
            assert_eq!(f.claim().await, None, "{lang}");
        }
    }

    #[tokio::test]
    async fn overlap_waits_for_the_story_memory_and_the_script_step() {
        for lang in LANGS {
            let f = fixture(lang, true).await;
            f.set_run(0, "running", "vision").await;
            f.add_memory(0).await;
            assert_eq!(f.claim().await, None, "AI steps still running ({lang})");

            f.set_run(0, "running", "script").await;
            sqlx::query("UPDATE story_memories SET stale = 1").execute(&f.pool).await.unwrap();
            assert_eq!(f.claim().await, None, "stale memory ({lang})");

            sqlx::query("DELETE FROM story_memories").execute(&f.pool).await.unwrap();
            assert_eq!(f.claim().await, None, "no memory ({lang})");
        }
    }

    #[tokio::test]
    async fn overlap_starts_the_next_chapter_once_memory_exists() {
        for lang in LANGS {
            let f = fixture(lang, true).await;
            f.set_run(0, "running", "script").await;
            f.add_memory(0).await;
            assert_eq!(f.claim().await, Some(f.runs[1].clone()), "{lang}");
            let step: String = sqlx::query_scalar("SELECT step FROM auto_runs WHERE id = ?")
                .bind(&f.runs[1])
                .fetch_one(&f.pool)
                .await
                .unwrap();
            assert_eq!(step, "preflight");

            // The new chapter is in its AI steps, so the third waits.
            assert_eq!(f.claim().await, None, "{lang}");

            // Even once it has its memory, only one earlier chapter may still be rendering.
            f.set_run(1, "running", "script").await;
            f.add_memory(1).await;
            f.set_run(0, "running", "render").await;
            assert_eq!(f.claim().await, None, "two chapters already past AI ({lang})");

            f.set_run(0, "succeeded", "upload").await;
            assert_eq!(f.claim().await, Some(f.runs[2].clone()), "{lang}");
        }
    }

    #[tokio::test]
    async fn queue_order_is_kept_within_the_series() {
        for lang in LANGS {
            let f = fixture(lang, true).await;
            assert_eq!(f.claim().await, Some(f.runs[0].clone()), "{lang}");
            // The first is in its AI steps now: nothing may overtake or join it.
            assert_eq!(f.claim().await, None, "{lang}");
        }
    }

    #[tokio::test]
    async fn overlap_blocks_earlier_chapter_from_invalidating_running_later_chapter() {
        let f = fixture("vi", true).await;
        // Simulate running chapter 3 (script) while chapter 1 is queued after it.
        f.set_run(2, "running", "script").await;
        f.add_memory(2).await;
        assert_eq!(f.claim().await, None, "earlier chapter must wait so it does not stale running later chapter");
    }

    #[tokio::test]
    async fn app_startup_preserves_live_agent_jobs_runs_and_tmp() {
        let dir = std::env::temp_dir().join(format!("agent-iso-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&dir);
        ws.ensure_initialized().unwrap();
        let pool = db::connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = db::create_series(&pool, "SeriesIso", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let ch_agent = uuid::Uuid::new_v4().to_string();
        let ch_app = uuid::Uuid::new_v4().to_string();
        for (cid, num) in [(&ch_agent, "1"), (&ch_app, "2")] {
            sqlx::query("INSERT INTO chapters (id, series_id, number, title, status) VALUES (?, ?, ?, ?, 'imported')")
                .bind(cid).bind(&series.id).bind(num).bind(num)
                .execute(&pool).await.unwrap();
        }

        // Simulate a live CLI/Agent process holding the shared process lock, writing a .tmp file,
        // and having both a running job and a running auto_run.
        let agent_lock = ws.acquire_agent_process_lock().unwrap();
        assert!(ws.has_active_agent_process());

        let fresh_tmp = ws.cache_dir().join("live_write.part.tmp");
        std::fs::write(&fresh_tmp, b"in-progress").unwrap();

        let agent_job = uuid::Uuid::new_v4().to_string();
        let app_job = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO jobs (id, chapter_id, step, item_key, runner, status, attempts, input_hash) VALUES (?, ?, 'tts', 'seg-0', 'agent', 'running', 1, 'h1')")
            .bind(&agent_job).bind(&ch_agent).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO jobs (id, chapter_id, step, item_key, runner, status, attempts, input_hash) VALUES (?, ?, 'tts', 'seg-0', 'app', 'running', 1, 'h2')")
            .bind(&app_job).bind(&ch_app).execute(&pool).await.unwrap();

        let agent_run = uuid::Uuid::new_v4().to_string();
        let app_run = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step) VALUES (?, ?, 'quick', 'agent', 'running', 'tts')")
            .bind(&agent_run).bind(&ch_agent).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step) VALUES (?, ?, 'quick', 'app', 'running', 'tts')")
            .bind(&app_run).bind(&ch_app).execute(&pool).await.unwrap();

        // Run App startup recovery sequence while CLI lock is held.
        let cleaned = ws.cleanup_stale_tmp_files().unwrap();
        assert_eq!(cleaned, 0);
        assert!(fresh_tmp.exists(), "fresh tmp file must not be deleted while CLI is active");

        let recovered_app_jobs = db::recover_interrupted_jobs_for(&pool, RunnerOrigin::App).await.unwrap();
        assert_eq!(recovered_app_jobs, 1);
        let recovered_app_runs = recover_interrupted_runs(&pool, &ws).await.unwrap();
        assert_eq!(recovered_app_runs, 1);

        let agent_job_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = ?")
            .bind(&agent_job).fetch_one(&pool).await.unwrap();
        let app_job_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = ?")
            .bind(&app_job).fetch_one(&pool).await.unwrap();
        let agent_run_status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id = ?")
            .bind(&agent_run).fetch_one(&pool).await.unwrap();
        let app_run_status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id = ?")
            .bind(&app_run).fetch_one(&pool).await.unwrap();

        assert_eq!(agent_job_status, "running", "live agent job must stay running");
        assert_eq!(agent_run_status, "running", "live agent run must stay running");
        assert_eq!(app_job_status, "cancelled", "crashed app job must be recovered");
        assert_eq!(app_run_status, "queued", "crashed app run must be re-queued");

        // Now drop the CLI process lock (simulating a dead CLI process) and verify dead agent work recovers.
        drop(agent_lock);
        assert!(!ws.has_active_agent_process());

        recover_interrupted_runs(&pool, &ws).await.unwrap();
        let recovered_agent_jobs = db::recover_interrupted_jobs_for(&pool, RunnerOrigin::Agent).await.unwrap();
        assert_eq!(recovered_agent_jobs, 1);

        let agent_job_after: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = ?")
            .bind(&agent_job).fetch_one(&pool).await.unwrap();
        let agent_run_after: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id = ?")
            .bind(&agent_run).fetch_one(&pool).await.unwrap();
        assert_eq!(agent_job_after, "cancelled");
        assert_eq!(agent_run_after, "failed");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cross_process_chapter_lock_handoff_protection_and_isolated_cleanup() {
        let dir = std::env::temp_dir().join(format!("chapter-lock-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&dir);
        ws.ensure_initialized().unwrap();
        let pool = db::connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = db::create_series(&pool, "SeriesLock", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let ch0 = uuid::Uuid::new_v4().to_string();
        let ch1 = uuid::Uuid::new_v4().to_string();
        for (cid, num) in [(&ch0, "1"), (&ch1, "2")] {
            sqlx::query("INSERT INTO chapters (id, series_id, number, title, status) VALUES (?, ?, ?, ?, 'imported')")
                .bind(cid).bind(&series.id).bind(num).bind(num)
                .execute(&pool).await.unwrap();
        }

        // Two separate JobEngine instances simulating separate OS processes sharing the same workspace.
        let agent_engine = JobEngine::new(pool.clone(), crate::job::ResourceLimits::default())
            .with_runner(RunnerOrigin::Agent)
            .with_workspace(ws.clone());
        let app_engine = JobEngine::new(pool.clone(), crate::job::ResourceLimits::default())
            .with_runner(RunnerOrigin::App)
            .with_workspace(ws.clone());

        let guard0 = agent_engine.try_begin_chapter_operation(&ch0, "agent produce").unwrap();
        assert!(
            app_engine.try_begin_chapter_operation(&ch0, "app edit").is_err(),
            "same chapter must be blocked across engines via OS lock"
        );
        let guard1 = app_engine
            .try_begin_chapter_operation(&ch1, "app edit")
            .expect("different chapters must run concurrently");
        drop(guard1);
        drop(guard0);

        // Handoff pause on ch0 must block App queue from overtaking with ch1 before ch0's memory exists.
        let handoff_run = uuid::Uuid::new_v4().to_string();
        let done_agent_run = uuid::Uuid::new_v4().to_string();
        let done_app_run = uuid::Uuid::new_v4().to_string();
        let queued_app_ch1 = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step, error) VALUES (?, ?, 'quick', 'agent', 'failed', 'vision', 'permanent error: Agent handoff pending: req1')")
            .bind(&handoff_run).bind(&ch0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step) VALUES (?, ?, 'quick', 'agent', 'succeeded', 'render')")
            .bind(&done_agent_run).bind(&ch0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step) VALUES (?, ?, 'quick', 'app', 'succeeded', 'render')")
            .bind(&done_app_run).bind(&ch1).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO auto_runs (id, chapter_id, source, runner, status, step) VALUES (?, ?, 'quick', 'app', 'queued', '')")
            .bind(&queued_app_ch1).bind(&ch1).execute(&pool).await.unwrap();

        let automation = Automation::new(pool.clone(), ws.clone(), app_engine);
        assert!(
            automation.claim_next_production().await.unwrap().is_none(),
            "queued app chapter in same series must wait for active agent handoff chapter"
        );

        // Bulk cleaning App history must NOT delete Agent runs; bulk cleaning Agent history must preserve Handoff pause.
        let deleted_app = crate::library::delete_finished_runs(&pool, None, Some(RunnerOrigin::App))
            .await
            .unwrap();
        assert_eq!(deleted_app, 1);

        let deleted_agent = crate::library::delete_finished_runs(&pool, None, Some(RunnerOrigin::Agent))
            .await
            .unwrap();
        assert_eq!(deleted_agent, 1);

        let remaining_handoff: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM auto_runs WHERE id = ?")
            .bind(&handoff_run).fetch_one(&pool).await.unwrap();
        assert_eq!(remaining_handoff, 1, "active handoff run must survive bulk history cleanup");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dual_log_writer_strips_ansi_redacts_and_separates_tabs() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("dual-log-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&dir);
        ws.ensure_initialized().unwrap();

        let mut app_writer = crate::logging::DualLogWriter::new(false);
        app_writer.set_log_file(crate::logging::log_file_path(&ws, RunnerOrigin::App));
        let mut agent_writer = crate::logging::DualLogWriter::new(false);
        agent_writer.set_log_file(crate::logging::log_file_path(&ws, RunnerOrigin::Agent));

        writeln!(app_writer, "\x1b[32mINFO\x1b[0m app boot key=sk-secret12345678901234567890").unwrap();
        writeln!(agent_writer, "\x1b[33mWARN\x1b[0m cli produce step=vision").unwrap();

        let app_snap = crate::logging::read_runtime_log(&ws, RunnerOrigin::App, 50).unwrap();
        let agent_snap = crate::logging::read_runtime_log(&ws, RunnerOrigin::Agent, 50).unwrap();

        assert_eq!(app_snap.lines.len(), 1);
        assert_eq!(agent_snap.lines.len(), 1);
        assert!(!app_snap.lines[0].contains('\x1b'), "ANSI codes must be stripped");
        assert!(!app_snap.lines[0].contains("sk-secret12345678901234567890"), "secrets must be redacted");
        assert!(app_snap.lines[0].contains("app boot"));
        assert!(agent_snap.lines[0].contains("cli produce step=vision"));

        // Clearing App log must leave Agent log intact.
        crate::logging::clear_runtime_log(&ws, RunnerOrigin::App).unwrap();
        let app_after = crate::logging::read_runtime_log(&ws, RunnerOrigin::App, 50).unwrap();
        let agent_after = crate::logging::read_runtime_log(&ws, RunnerOrigin::Agent, 50).unwrap();
        assert!(app_after.lines.is_empty());
        assert_eq!(agent_after.lines.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
