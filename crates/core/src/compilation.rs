//! Videos made of several chapters. Each chapter is produced by the normal queue; once all of
//! them have a 1080p video, they are joined. A series can also be worked through group by
//! group from its new-chapter check.
use crate::Workspace;
use crate::automation::{SOURCE_QUICK, SOURCE_TRIGGER, insert_run};
use crate::db::{self, SqlitePool, slugify};
use crate::models::{
    Chapter, JobStatus, PipelineStep, SeriesTrigger, SeriesTriggerConfig, TimelineDocument,
    VideoCard,
};
use crate::video_merge::MergePart;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use std::path::{Path, PathBuf};

pub const MAX_GROUP_SIZE: u32 = 100;
/// Automatic retries of a stopped group before it waits for the user.
const MAX_AUTO_RETRIES: i64 = 3;
/// Passes on its own when the day changes, so it does not count as a retry.
const DAILY_BUDGET_MARKER: &str = "Daily API budget exceeded";
const EPSILON: f64 = 0.0001;

/// How a series' new-chapter check groups chapters into videos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesGrouping {
    pub series_id: String,
    /// Chapters per video. 1 keeps one video per chapter.
    pub group_size: u32,
    /// First chapter to work on. Empty: the first one the site lists.
    pub range_start: Option<f64>,
    /// Last chapter to work on. Empty: keep following new chapters.
    pub range_end: Option<f64>,
    /// Make a shorter video from the newest chapters instead of waiting for a full group.
    pub merge_partial: bool,
}

impl SeriesGrouping {
    pub fn single(series_id: &str) -> Self {
        Self {
            series_id: series_id.to_string(),
            group_size: 1,
            range_start: None,
            range_end: None,
            merge_partial: false,
        }
    }

    pub fn is_grouped(&self) -> bool {
        self.group_size > 1
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Compilation {
    pub id: String,
    pub series_id: String,
    pub series_name: String,
    /// `quick` (made by hand) or `trigger`.
    pub source: String,
    pub chapter_ids: Vec<String>,
    pub from_number: String,
    pub to_number: String,
    /// `waiting`, `merging`, `succeeded`, `blocked` or `cancelled`.
    pub status: String,
    /// Chapters that already have their video.
    pub ready_count: usize,
    pub error: Option<String>,
    pub video_path: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    #[serde(skip)]
    retries: i64,
    #[serde(skip)]
    retryable: bool,
}

const SELECT: &str = "SELECT c.id, c.series_id, s.name AS series_name, c.source, c.chapter_ids_json, c.from_number, c.to_number, c.status, c.retries, c.retryable, c.error, c.video_path, c.created_at, c.finished_at FROM compilations c JOIN series s ON s.id = c.series_id";

fn from_row(row: &SqliteRow) -> Compilation {
    Compilation {
        id: row.get("id"),
        series_id: row.get("series_id"),
        series_name: row.get("series_name"),
        source: row.get("source"),
        chapter_ids: serde_json::from_str(&row.get::<String, _>("chapter_ids_json"))
            .unwrap_or_default(),
        from_number: row.get("from_number"),
        to_number: row.get("to_number"),
        status: row.get("status"),
        ready_count: 0,
        error: row.get("error"),
        video_path: row.get("video_path"),
        created_at: row.get("created_at"),
        finished_at: row.get("finished_at"),
        retries: row.get("retries"),
        retryable: row.get("retryable"),
    }
}

impl Compilation {
    pub fn label(&self) -> String {
        if self.from_number == self.to_number {
            format!("chương {}", self.from_number)
        } else {
            format!("chương {}–{}", self.from_number, self.to_number)
        }
    }
}

pub fn range_label(from_number: &str, to_number: &str) -> String {
    if from_number == to_number {
        format!("Chương {from_number}")
    } else {
        format!("Chương {from_number}–{to_number}")
    }
}

/// Resolves the output MP4 path of a compilation (preferring the recorded existing file).
pub async fn compilation_video_path(
    pool: &SqlitePool,
    ws: &Workspace,
    item: &Compilation,
) -> Result<PathBuf> {
    if let Some(ref p) = item.video_path
        && Path::new(p).is_file()
    {
        return Ok(PathBuf::from(p));
    }
    output_path(pool, ws, item).await
}

/// Resolves the working/artifact folder for a compilation without creating it on disk.
pub async fn compilation_dir(
    pool: &SqlitePool,
    ws: &Workspace,
    item: &Compilation,
) -> Result<PathBuf> {
    if let Some(ref p) = item.video_path
        && Path::new(p).is_file()
        && let Some(parent) = Path::new(p).parent()
    {
        return Ok(parent.to_path_buf());
    }
    let output = output_path(pool, ws, item).await?;
    output
        .parent()
        .context("Đường dẫn tập gộp không hợp lệ.")
        .map(Path::to_path_buf)
}

/// Picks an existing chapter ID for FK-scoped `jobs` rows belonging to this compilation.
pub async fn anchor_chapter_id(pool: &SqlitePool, item: &Compilation) -> Result<String> {
    for cid in &item.chapter_ids {
        if db::get_chapter_by_id(pool, cid).await?.is_some() {
            return Ok(cid.clone());
        }
    }
    let fallback: Option<String> =
        sqlx::query_scalar("SELECT id FROM chapters WHERE series_id = ? ORDER BY rowid ASC LIMIT 1")
            .bind(&item.series_id)
            .fetch_optional(pool)
            .await?;
    fallback.context("Tập gộp không còn chương nào trong hệ thống để thực hiện tác vụ.")
}

pub async fn get_compilation(pool: &SqlitePool, id: &str) -> Result<Compilation> {
    let row = sqlx::query(&format!("{SELECT} WHERE c.id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .context("Không tìm thấy tập gộp.")?;
    Ok(from_row(&row))
}

/// Newest first.
pub async fn list_compilations(pool: &SqlitePool, ws: &Workspace) -> Result<Vec<Compilation>> {
    let rows = sqlx::query(&format!("{SELECT} ORDER BY c.rowid DESC LIMIT 200"))
        .fetch_all(pool)
        .await?;
    let mut list: Vec<Compilation> = rows.iter().map(from_row).collect();
    for item in &mut list {
        if item.status == "succeeded" {
            item.ready_count = item.chapter_ids.len();
            continue;
        }
        for chapter_id in &item.chapter_ids {
            if chapter_video(pool, ws, chapter_id).await?.is_some()
                && !is_busy(pool, chapter_id).await?
            {
                item.ready_count += 1;
            }
        }
    }
    Ok(list)
}

pub async fn get_grouping(pool: &SqlitePool, series_id: &str) -> Result<SeriesGrouping> {
    let row = sqlx::query("SELECT group_size, range_start, range_end, merge_partial FROM series_grouping WHERE series_id = ?")
        .bind(series_id)
        .fetch_optional(pool)
        .await?;
    Ok(match row {
        Some(row) => SeriesGrouping {
            series_id: series_id.to_string(),
            group_size: row.get("group_size"),
            range_start: row.get("range_start"),
            range_end: row.get("range_end"),
            merge_partial: row.get("merge_partial"),
        },
        None => SeriesGrouping::single(series_id),
    })
}

fn validate_grouping(grouping: &SeriesGrouping) -> Result<()> {
    ensure!(
        (1..=MAX_GROUP_SIZE).contains(&grouping.group_size),
        "Số chương mỗi video phải từ 1 đến {MAX_GROUP_SIZE}."
    );
    ensure!(
        [grouping.range_start, grouping.range_end]
            .into_iter()
            .flatten()
            .all(|n| n.is_finite() && n >= 0.0),
        "Số chương bắt đầu/kết thúc không hợp lệ."
    );
    if let (Some(start), Some(end)) = (grouping.range_start, grouping.range_end) {
        ensure!(
            start <= end,
            "“Từ chương” phải nhỏ hơn hoặc bằng “Đến chương”."
        );
    }
    Ok(())
}

/// Saves the new-chapter check and its grouping together, so a check never sees half of it.
/// Turning grouping on, or moving its first chapter, starts again from that chapter.
pub async fn save_follow_settings(
    pool: &SqlitePool,
    config: &SeriesTriggerConfig,
    grouping: &SeriesGrouping,
) -> Result<SeriesTrigger> {
    ensure!(
        config.series_id == grouping.series_id,
        "Cài đặt gộp chương không thuộc bộ truyện này."
    );
    validate_grouping(grouping)?;
    crate::trigger::validate_config(config)?;
    db::get_series_by_id(pool, &config.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let previous = get_grouping(pool, &config.series_id).await?;
    let mut config = config.clone();
    if grouping.is_grouped() {
        config.auto_produce = true;
        let restart = !previous.is_grouped() || previous.range_start != grouping.range_start;
        config.last_chapter = if restart {
            None
        } else {
            crate::trigger::get_trigger(pool, &config.series_id)
                .await?
                .and_then(|saved| saved.config.last_chapter)
        };
    }
    sqlx::query("INSERT INTO series_grouping (series_id, group_size, range_start, range_end, merge_partial) VALUES (?, ?, ?, ?, ?) ON CONFLICT(series_id) DO UPDATE SET group_size = excluded.group_size, range_start = excluded.range_start, range_end = excluded.range_end, merge_partial = excluded.merge_partial")
        .bind(&grouping.series_id)
        .bind(grouping.group_size)
        .bind(grouping.range_start)
        .bind(grouping.range_end)
        .bind(grouping.merge_partial)
        .execute(pool)
        .await?;
    crate::trigger::save_trigger(pool, &config).await
}

/// The chapter's finished 1080p video.
async fn chapter_video(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<Option<PathBuf>> {
    let Some(chapter) = db::get_chapter_by_id(pool, chapter_id).await? else {
        return Ok(None);
    };
    let Some(series) = db::get_series_by_id(pool, &chapter.series_id).await? else {
        return Ok(None);
    };
    let path = ws
        .chapter_dir(&series.slug, &slugify(&chapter.number))
        .join("render")
        .join("final_1080p.mp4");
    Ok(std::fs::metadata(&path)
        .is_ok_and(|m| m.is_file() && m.len() > 0)
        .then_some(path))
}

/// Whether the chapter is queued, being produced or being rendered.
async fn is_busy(pool: &SqlitePool, chapter_id: &str) -> Result<bool> {
    let busy: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM auto_runs WHERE chapter_id = ? AND status IN ('queued', 'running')) + (SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND step = ? AND status = 'running')")
        .bind(chapter_id)
        .bind(chapter_id)
        .bind(PipelineStep::TimelineRender.as_str())
        .fetch_one(pool)
        .await?;
    Ok(busy > 0)
}

/// Status and error of the chapter's newest run that ended, or began, after the group was made.
async fn latest_run(
    pool: &SqlitePool,
    compilation_id: &str,
    chapter_id: &str,
) -> Result<Option<(JobStatus, Option<String>)>> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT status, error FROM auto_runs WHERE chapter_id = ? AND COALESCE(finished_at, created_at) >= (SELECT created_at FROM compilations WHERE id = ?) ORDER BY rowid DESC LIMIT 1",
    )
    .bind(chapter_id)
    .bind(compilation_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(status, error)| (JobStatus::from_db(&status), error)))
}

fn did_not_finish(run: &Option<(JobStatus, Option<String>)>) -> bool {
    matches!(run, Some((JobStatus::Failed | JobStatus::Cancelled, _)))
}

async fn without_video(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_ids: &[String],
) -> Result<Vec<String>> {
    let mut missing = Vec::new();
    for id in chapter_ids {
        if chapter_video(pool, ws, id).await?.is_none() {
            missing.push(id.clone());
        }
    }
    Ok(missing)
}

/// Records a group and queues the chapters that still need a video, in reading order.
async fn insert(
    conn: &mut SqliteConnection,
    chapters: &[Chapter],
    source: &str,
    to_produce: &[String],
) -> Result<String> {
    let (first, last) = chapters
        .first()
        .zip(chapters.last())
        .context("Tập gộp cần ít nhất một chương.")?;
    let id = uuid::Uuid::new_v4().to_string();
    let ids: Vec<&str> = chapters.iter().map(|c| c.id.as_str()).collect();
    sqlx::query("INSERT INTO compilations (id, series_id, source, chapter_ids_json, from_number, to_number) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(&id)
        .bind(&first.series_id)
        .bind(source)
        .bind(serde_json::to_string(&ids)?)
        .bind(&first.number)
        .bind(&last.number)
        .execute(&mut *conn)
        .await?;
    for chapter_id in to_produce {
        insert_run(conn, chapter_id, source, false).await?;
    }
    Ok(id)
}

/// Joins the imported chapters numbered `from`..=`to`. With `step`, makes one video per `step`
/// chapters (the last one may be shorter).
pub async fn create_manual(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    from: f64,
    to: f64,
    step: Option<u32>,
) -> Result<Vec<Compilation>> {
    ensure!(
        step.is_none_or(|s| (1..=MAX_GROUP_SIZE).contains(&s)),
        "Bước nhảy phải từ 1 đến {MAX_GROUP_SIZE}."
    );
    let chapters = chapters_in_range(pool, series_id, from, to).await?;
    let size = step.map_or(chapters.len(), |s| s as usize);
    ensure!(
        size <= MAX_GROUP_SIZE as usize,
        "Một video gộp tối đa {MAX_GROUP_SIZE} chương. Nhập bước nhảy để chia nhỏ."
    );
    for chapter in &chapters {
        ensure!(
            !crate::trigger::is_downloading(pool, chapter).await?,
            "Chương {} đang được tải. Chờ tải xong rồi gộp.",
            chapter.number
        );
    }

    let to_produce = without_video(
        pool,
        ws,
        &chapters.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
    )
    .await?;
    let mut tx = pool.begin().await?;
    let mut ids = Vec::new();
    for group in chapters.chunks(size) {
        let group_ids: Vec<&str> = group.iter().map(|c| c.id.as_str()).collect();
        let duplicate: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM compilations WHERE chapter_ids_json = ? AND status IN ('waiting', 'merging')")
            .bind(serde_json::to_string(&group_ids)?)
            .fetch_one(&mut *tx)
            .await?;
        ensure!(
            duplicate == 0,
            "Tập chương {}–{} đang được dựng.",
            group[0].number,
            group[group.len() - 1].number
        );
        let missing: Vec<String> = to_produce
            .iter()
            .filter(|id| group_ids.contains(&id.as_str()))
            .cloned()
            .collect();
        ids.push(insert(&mut tx, group, SOURCE_QUICK, &missing).await?);
    }
    tx.commit().await?;
    let mut created = Vec::new();
    for id in ids {
        created.push(get_compilation(pool, &id).await?);
    }
    Ok(created)
}

/// Joins chapters numbered `from`..=`to` right away, in this process, for the command-line
/// agent workflow (`pipeline-cli compile`). Unlike `create_manual` it never queues a chapter
/// production, which the app would make with the AI provider: every chapter must already have
/// its video. Groups are made as in `create_manual` and joined as the app's queue would.
pub async fn compile_now(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &crate::job::JobEngine,
    series_id: &str,
    from: f64,
    to: f64,
    step: Option<u32>,
) -> Result<Vec<Compilation>> {
    let chapters = chapters_in_range(pool, series_id, from, to).await?;
    let missing = without_video(
        pool,
        ws,
        &chapters.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
    )
    .await?;
    let numbers: Vec<&str> = chapters
        .iter()
        .filter(|c| missing.contains(&c.id))
        .map(|c| c.number.as_str())
        .collect();
    ensure!(
        numbers.is_empty(),
        "Các chương chưa có video 1080p: {}. Làm video từng chương trước (pipeline-cli produce).",
        numbers.join(", ")
    );

    let mut joined = Vec::new();
    for item in create_manual(pool, ws, series_id, from, to, step).await? {
        match readiness(pool, ws, &item).await? {
            Readiness::Ready(parts) => {
                ensure!(
                    claim(pool, &item.id).await?,
                    "Tập {} vừa bị hủy hoặc đang được app ghép.",
                    item.label()
                );
                let merged = async {
                    // The same single FFmpeg slot as chapter rendering.
                    let _permit = engine
                        .acquire_resource(crate::job::ResourceKind::Ffmpeg)
                        .await?;
                    merge(pool, ws, &item, &parts).await
                }
                .await;
                if let Err(error) = merged {
                    let error = crate::secrets::redact_secrets(&format!("Ghép video lỗi: {error:#}"));
                    set_blocked(pool, &item.id, "merging", &error, true).await?;
                    anyhow::bail!("{} ({}): {error}", item.label(), item.id);
                }
            }
            Readiness::Waiting => {
                // Left waiting, the app's queue would join it later on its own.
                mark_cancelled(pool, &item.id).await?;
                anyhow::bail!(
                    "Một chương của {} đang được xử lý ở nơi khác. Chờ xong rồi chạy lại.",
                    item.label()
                );
            }
            Readiness::Blocked { error, retryable } => {
                set_blocked(pool, &item.id, "waiting", &error, retryable).await?;
                anyhow::bail!("{} ({}): {error}", item.label(), item.id);
            }
        }
        joined.push(get_compilation(pool, &item.id).await?);
    }
    Ok(joined)
}

/// Imported chapters of a series numbered `from`..=`to`, in reading order.
async fn chapters_in_range(
    pool: &SqlitePool,
    series_id: &str,
    from: f64,
    to: f64,
) -> Result<Vec<Chapter>> {
    ensure!(
        from.is_finite() && to.is_finite() && from >= 0.0 && from <= to,
        "Khoảng chương không hợp lệ."
    );
    let mut chapters: Vec<(f64, Chapter)> = db::list_chapters_by_series(pool, series_id)
        .await?
        .into_iter()
        .filter(|c| c.page_count > 0)
        .filter_map(|c| Some((crate::trigger::chapter_value(&c.number)?, c)))
        .filter(|(n, _)| *n >= from - EPSILON && *n <= to + EPSILON)
        .collect();
    chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
    let chapters: Vec<Chapter> = chapters.into_iter().map(|(_, c)| c).collect();
    ensure!(
        !chapters.is_empty(),
        "Không có chương nào đã tải trong khoảng này."
    );
    Ok(chapters)
}

/// Queues a downloaded group from the new-chapter check and moves the series' progress past it,
/// in one transaction so the group can be neither lost nor made twice.
pub(crate) async fn start_trigger_group(
    pool: &SqlitePool,
    ws: &Workspace,
    chapters: &[Chapter],
    series_id: &str,
    last_number: f64,
) -> Result<()> {
    let ids: Vec<String> = chapters.iter().map(|c| c.id.clone()).collect();
    let to_produce = without_video(pool, ws, &ids).await?;
    let mut tx = pool.begin().await?;
    insert(&mut tx, chapters, SOURCE_TRIGGER, &to_produce).await?;
    crate::trigger::mark_seen(&mut tx, series_id, last_number).await?;
    tx.commit().await?;
    Ok(())
}

/// Puts a stopped, cancelled or finished group back to work. Chapters that have a video are
/// not produced again; a finished group is only joined again.
pub async fn retry(pool: &SqlitePool, ws: &Workspace, id: &str) -> Result<()> {
    restart(pool, ws, id, 0).await
}

/// `retries` is the number of automatic retries used up once this one starts.
async fn restart(pool: &SqlitePool, ws: &Workspace, id: &str, retries: i64) -> Result<()> {
    let item = get_compilation(pool, id).await?;
    ensure!(
        matches!(item.status.as_str(), "blocked" | "cancelled" | "succeeded"),
        "Tập này đang được xử lý."
    );
    for chapter_id in &item.chapter_ids {
        ensure!(
            db::get_chapter_by_id(pool, chapter_id).await?.is_some(),
            "Một chương của tập đã bị xóa. Xóa tập này và tạo lại."
        );
    }
    let mut to_produce = Vec::new();
    for chapter_id in &item.chapter_ids {
        if chapter_video(pool, ws, chapter_id).await?.is_none()
            || did_not_finish(&latest_run(pool, id, chapter_id).await?)
        {
            to_produce.push(chapter_id);
        }
    }
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE compilations SET status = 'waiting', error = NULL, finished_at = NULL, retries = ? WHERE id = ?")
        .bind(retries)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for chapter_id in to_produce {
        insert_run(&mut tx, chapter_id, &item.source, false).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Called before the new-chapter check downloads another group. `Ok(None)`: go ahead.
/// `Ok(Some(message))`: a group is still being made. `Err`: it needs the user.
pub(crate) async fn trigger_gate(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
) -> Result<Option<String>> {
    let row = sqlx::query(&format!("{SELECT} WHERE c.series_id = ? AND c.source = ? AND c.status IN ('waiting', 'merging', 'blocked') ORDER BY c.rowid LIMIT 1"))
        .bind(series_id)
        .bind(SOURCE_TRIGGER)
        .fetch_optional(pool)
        .await?;
    let Some(item) = row.as_ref().map(from_row) else {
        return Ok(None);
    };
    if item.status != "blocked" {
        return Ok(Some(format!(
            "Đang dựng tập {}. Xong sẽ tự lấy nhóm tiếp theo.",
            item.label()
        )));
    }
    let error = item.error.clone().unwrap_or_default();
    let budget = error.contains(DAILY_BUDGET_MARKER);
    if item.retryable && (budget || item.retries < MAX_AUTO_RETRIES) {
        // A budget stop is not counted against the group.
        restart(pool, ws, &item.id, item.retries + i64::from(!budget)).await?;
        return Ok(Some(format!("Đang chạy lại tập {}.", item.label())));
    }
    bail!(
        "Tập {} đang dừng: {error} Bấm “Chạy tiếp” hoặc “Hủy” ở Tiến trình tự động.",
        item.label()
    )
}

pub(crate) enum Readiness {
    Waiting,
    Blocked { error: String, retryable: bool },
    Ready(Vec<MergePart>),
}

fn legacy_card_duration_ms(card: &VideoCard, audio_dir: &Path, kind: &str) -> Option<u64> {
    if !card.is_active() {
        return Some(0);
    }
    if card.text.trim().is_empty() {
        return Some(card.pause_ms.max(1_000));
    }
    let prefix = format!("card_{kind}_");
    let newest = std::fs::read_dir(audio_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&prefix) && name.ends_with(".wav")
        })
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)?;
    let bytes = std::fs::read(newest).ok()?;
    let wav_ms = crate::tts::parse_wav_duration_ms(&bytes)?;
    Some(wav_ms.max(400) + card.pause_ms)
}

fn infer_legacy_card_timings(render_dir: &Path) -> Option<(u64, u64, u64)> {
    let raw = std::fs::read_to_string(render_dir.join("timeline.json")).ok()?;
    let timeline: TimelineDocument = serde_json::from_str(&raw).ok()?;
    if !timeline.intro.is_active() && !timeline.outro.is_active() {
        return None;
    }
    let body_ms = timeline
        .segments
        .iter()
        .map(|s| s.duration_ms + s.pause_ms)
        .sum::<u64>();
    let audio_dir = render_dir.parent()?.join("audio");
    let intro_ms = legacy_card_duration_ms(&timeline.intro, &audio_dir, "intro")?;
    let outro_ms = legacy_card_duration_ms(&timeline.outro, &audio_dir, "outro")?;
    Some((intro_ms, body_ms, outro_ms))
}

fn build_merge_part(label: String, video: PathBuf, strip_intro: bool, strip_outro: bool) -> MergePart {
    if !strip_intro && !strip_outro {
        return MergePart::full(label, video);
    }
    let Some(render_dir) = video.parent() else {
        return MergePart::full(label, video);
    };

    if let Some(meta) = crate::render::load_render_meta(render_dir) {
        let do_intro = strip_intro && meta.intro_ms > 0;
        let do_outro = strip_outro && meta.outro_ms > 0;
        if !do_intro && !do_outro {
            return MergePart::full(label, video);
        }
        let srt_start_ms = if do_intro { meta.intro_ms } else { 0 };
        let srt_end_ms = if do_outro {
            Some(meta.intro_ms + meta.body_ms)
        } else {
            None
        };

        if !meta.has_bgm && !meta.body_parts.is_empty() {
            let mut files: Vec<PathBuf> = Vec::new();
            if !do_intro
                && let Some(rel) = meta.intro_part.as_deref()
            {
                files.push(render_dir.join(rel));
            }
            for rel in &meta.body_parts {
                files.push(render_dir.join(rel));
            }
            if !do_outro
                && let Some(rel) = meta.outro_part.as_deref()
            {
                files.push(render_dir.join(rel));
            }
            if !files.is_empty()
                && files
                    .iter()
                    .all(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
            {
                return MergePart {
                    label,
                    video,
                    source_files: Some(files),
                    trim_start_ms: 0,
                    trim_end_ms: 0,
                    srt_start_ms,
                    srt_end_ms,
                    expected_untrimmed_ms: None,
                };
            }
        }

        let trim_start_ms = if do_intro {
            meta.intro_video_ms.unwrap_or(meta.intro_ms)
        } else {
            0
        };
        let trim_end_ms = if do_outro {
            meta.outro_video_ms.unwrap_or(meta.outro_ms)
        } else {
            0
        };
        return MergePart {
            label,
            video,
            source_files: None,
            trim_start_ms,
            trim_end_ms,
            srt_start_ms,
            srt_end_ms,
            expected_untrimmed_ms: None,
        };
    }

    if let Some((intro_ms, body_ms, outro_ms)) = infer_legacy_card_timings(render_dir) {
        let do_intro = strip_intro && intro_ms > 0;
        let do_outro = strip_outro && outro_ms > 0;
        if do_intro || do_outro {
            let trim_start_ms = if do_intro { intro_ms } else { 0 };
            let trim_end_ms = if do_outro { outro_ms } else { 0 };
            let srt_start_ms = trim_start_ms;
            let srt_end_ms = if do_outro {
                Some(intro_ms + body_ms)
            } else {
                None
            };
            return MergePart {
                label,
                video,
                source_files: None,
                trim_start_ms,
                trim_end_ms,
                srt_start_ms,
                srt_end_ms,
                expected_untrimmed_ms: Some(intro_ms + body_ms + outro_ms),
            };
        }
    }

    MergePart::full(label, video)
}

async fn readiness(pool: &SqlitePool, ws: &Workspace, item: &Compilation) -> Result<Readiness> {
    let mut parts = Vec::new();
    let mut waiting = false;
    let mut stopped = None;
    let total = item.chapter_ids.len();
    for (idx, chapter_id) in item.chapter_ids.iter().enumerate() {
        let Some(chapter) = db::get_chapter_by_id(pool, chapter_id).await? else {
            return Ok(Readiness::Blocked {
                error: "Một chương của tập đã bị xóa.".into(),
                retryable: false,
            });
        };
        if is_busy(pool, chapter_id).await? {
            waiting = true;
            continue;
        }
        let run = latest_run(pool, &item.id, chapter_id).await?;
        match chapter_video(pool, ws, chapter_id).await? {
            // An older video must not stand in for a production that just failed.
            Some(video) if !did_not_finish(&run) => {
                let strip_intro = total > 1 && idx > 0;
                let strip_outro = total > 1 && idx + 1 < total;
                parts.push(build_merge_part(
                    format!("Chương {}", chapter.number),
                    video,
                    strip_intro,
                    strip_outro,
                ));
            }
            _ => {
                let cancelled = matches!(run, Some((JobStatus::Cancelled, _)));
                let reason = run.and_then(|(_, error)| error).unwrap_or_else(|| {
                    if cancelled {
                        "đã bị hủy.".into()
                    } else {
                        "chưa có video 1080p.".into()
                    }
                });
                // What the user cancelled is not started again behind their back.
                if stopped
                    .as_ref()
                    .is_none_or(|(_, retryable)| cancelled && *retryable)
                {
                    stopped = Some((format!("Chương {}: {reason}", chapter.number), !cancelled));
                }
            }
        }
    }
    Ok(match stopped {
        _ if waiting => Readiness::Waiting,
        Some((error, retryable)) => Readiness::Blocked { error, retryable },
        None => Readiness::Ready(parts),
    })
}

/// The oldest waiting group that can move on: either stopped, or ready to be joined.
pub(crate) async fn next_actionable(
    pool: &SqlitePool,
    ws: &Workspace,
) -> Result<Option<(Compilation, Readiness)>> {
    let rows = sqlx::query(&format!(
        "{SELECT} WHERE c.status = 'waiting' ORDER BY c.rowid"
    ))
    .fetch_all(pool)
    .await?;
    for item in rows.iter().map(from_row) {
        match readiness(pool, ws, &item).await? {
            Readiness::Waiting => {}
            state => return Ok(Some((item, state))),
        }
    }
    Ok(None)
}

pub(crate) async fn set_blocked(
    pool: &SqlitePool,
    id: &str,
    from: &str,
    error: &str,
    retryable: bool,
) -> Result<()> {
    sqlx::query("UPDATE compilations SET status = 'blocked', error = ?, retryable = ?, finished_at = datetime('now') WHERE id = ? AND status = ?")
        .bind(error)
        .bind(retryable)
        .bind(id)
        .bind(from)
        .execute(pool)
        .await?;
    Ok(())
}

/// Takes a group for joining; `false` when it was cancelled meanwhile.
pub(crate) async fn claim(pool: &SqlitePool, id: &str) -> Result<bool> {
    let claimed = sqlx::query(
        "UPDATE compilations SET status = 'merging', error = NULL WHERE id = ? AND status = 'waiting'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(claimed.rows_affected() > 0)
}

/// Where the joined video of a group is written.
async fn output_path(pool: &SqlitePool, ws: &Workspace, item: &Compilation) -> Result<PathBuf> {
    let series = db::get_series_by_id(pool, &item.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let range = format!(
        "{}-{}",
        slugify(&item.from_number),
        slugify(&item.to_number)
    );
    let short: String = item.id.chars().take(8).collect();
    Ok(ws
        .root()
        .join("series")
        .join(&series.slug)
        .join("compilations")
        .join(format!("{range}-{short}"))
        .join(format!("{}_chap_{range}_1080p.mp4", series.slug)))
}

/// Renames `…_1080p.mp4` after the joined video's real height (e.g. `…_2160p.mp4` for 4K).
/// Keeps the original name when the height cannot be read or the rename fails.
async fn name_by_resolution(joined: &Path) -> PathBuf {
    let Some(stem) = joined
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix("_1080p.mp4"))
    else {
        return joined.to_path_buf();
    };
    let tag = crate::video_merge::quality_tag(joined, "1080p").await;
    if tag == "1080p" {
        return joined.to_path_buf();
    }
    let renamed = joined.with_file_name(format!("{stem}_{tag}.mp4"));
    match std::fs::rename(joined, &renamed) {
        Ok(()) => {
            let old_srt = joined.with_extension("srt");
            if old_srt.is_file() {
                let _ = std::fs::rename(&old_srt, renamed.with_extension("srt"));
            }
            renamed
        }
        Err(_) => joined.to_path_buf(),
    }
}

/// Reads `chapters.txt` generated by FFmpeg merge, or estimates markers from segment durations.
pub async fn compilation_time_markers(
    pool: &SqlitePool,
    ws: Option<&Workspace>,
    item: &Compilation,
) -> Option<String> {
    if item.chapter_ids.len() < 2 {
        return None;
    }
    if let Some(vp) = item.video_path.as_deref()
        && let Some(parent) = Path::new(vp).parent()
    {
        let path = parent.join("chapters.txt");
        if let Ok(raw) = std::fs::read_to_string(&path)
            && raw.lines().count() >= 2
        {
            return Some(raw.trim().to_string());
        }
    }
    if let Some(ws) = ws
        && let Ok(dir) = compilation_dir(pool, ws, item).await
    {
        let path = dir.join("chapters.txt");
        if let Ok(raw) = std::fs::read_to_string(&path)
            && raw.lines().count() >= 2
        {
            return Some(raw.trim().to_string());
        }
    }
    let mut parts = Vec::new();
    for cid in &item.chapter_ids {
        let Ok(Some(ch)) = db::get_chapter_by_id(pool, cid).await else {
            continue;
        };
        let dur: Option<i64> = sqlx::query_scalar(
            "SELECT COALESCE(SUM(COALESCE(duration_ms, 0)), 0) FROM script_segments WHERE chapter_id = ?",
        )
        .bind(cid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
        let ms = dur.unwrap_or(0).max(0) as u64;
        if ms > 0 {
            parts.push((format!("Chương {}", ch.number), ms));
        }
    }
    if parts.len() >= 2 {
        Some(crate::video_merge::time_markers(&parts).trim().to_string())
    } else {
        None
    }
}

/// Joins a claimed group and records the video.
pub(crate) async fn merge(
    pool: &SqlitePool,
    ws: &Workspace,
    item: &Compilation,
    parts: &[MergePart],
) -> Result<()> {
    let joined = output_path(pool, ws, item).await?;
    crate::video_merge::merge_videos(parts, &joined).await?;
    let output = name_by_resolution(&joined).await;
    // A join from an earlier run at another resolution would be left behind under its old name.
    if let Some(previous) = item.video_path.as_deref().map(PathBuf::from)
        && previous != output
        && previous.parent() == output.parent()
    {
        if previous.is_file() {
            let _ = std::fs::remove_file(&previous);
        }
        let prev_srt = previous.with_extension("srt");
        if prev_srt.is_file() {
            let _ = std::fs::remove_file(&prev_srt);
        }
    }
    sqlx::query("UPDATE compilations SET status = 'succeeded', video_path = ?, retries = 0, finished_at = datetime('now') WHERE id = ? AND status = 'merging'")
        .bind(output.display().to_string())
        .bind(&item.id)
        .execute(pool)
        .await?;
    // The next group of a followed series starts right away.
    if item.source == SOURCE_TRIGGER {
        sqlx::query(
            "UPDATE series_triggers SET next_check_at = 0 WHERE series_id = ? AND enabled = 1",
        )
        .bind(&item.series_id)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Groups left half-joined by closing the app are joined again.
pub async fn recover_interrupted(pool: &SqlitePool) -> Result<u64> {
    let result = sqlx::query("UPDATE compilations SET status = 'waiting' WHERE status = 'merging'")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Marks a group that is not being joined as cancelled.
pub(crate) async fn mark_cancelled(pool: &SqlitePool, id: &str) -> Result<bool> {
    let result = sqlx::query("UPDATE compilations SET status = 'cancelled', finished_at = datetime('now') WHERE id = ? AND status IN ('waiting', 'blocked')")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Removes a group that is not being worked on, with its joined video. Chapters are kept.
/// Returns a warning when the files could not be removed.
pub async fn delete(pool: &SqlitePool, ws: &Workspace, id: &str) -> Result<Option<String>> {
    ensure!(
        !crate::youtube::upload::is_uploading_compilation(id),
        "Tập gộp đang được tải lên YouTube. Hãy dừng tải trước khi xóa."
    );
    let item = get_compilation(pool, id).await?;
    let output = output_path(pool, ws, &item).await?;
    let removed = sqlx::query(
        "DELETE FROM compilations WHERE id = ? AND status NOT IN ('waiting', 'merging')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if removed.rows_affected() == 0 {
        return Err(anyhow!("Hủy tập đang xử lý trước khi xóa."));
    }
    let folder = output.parent().context("Đường dẫn không hợp lệ.")?;
    if folder.exists()
        && let Err(error) = std::fs::remove_dir_all(folder)
    {
        return Ok(Some(format!(
            "Đã xóa khỏi danh sách nhưng chưa xóa được {}: {error}",
            folder.display()
        )));
    }
    Ok(None)
}
