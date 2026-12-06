//! Managing what is already in the workspace: progress overview, renaming and deleting.
use crate::Workspace;
use crate::db::{self, SqlitePool, slugify};
use crate::models::{Chapter, ChapterOverview, RunnerOrigin, Series, TimelineDocument};
use crate::workspace::write_atomic;
use anyhow::{Context, Result, anyhow, ensure};
use sqlx::Row;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const FINAL_VIDEO: &str = "final_1080p.mp4";
const PREVIEW_VIDEO: &str = "preview_540p.mp4";

fn existing_file(path: PathBuf) -> Option<String> {
    path.is_file().then(|| path.display().to_string())
}

/// Resolution label of the final video, read from the timeline it was rendered with.
fn final_video_label(render: &Path) -> Option<String> {
    let raw = std::fs::read(render.join("timeline.json")).ok()?;
    let doc: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let height = doc["height"].as_u64()?;
    Some(match height {
        2160 => "4K".to_string(),
        1440 => "2K".to_string(),
        h => format!("{h}p"),
    })
}

/// Every chapter of a series with how far it has got, newest first.
pub async fn series_overview(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
) -> Result<Vec<ChapterOverview>> {
    let series = db::get_series_by_id(pool, series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let lines: HashMap<String, (i64, i64)> = sqlx::query("SELECT p.chapter_id, COUNT(*) AS total, COALESCE(SUM(TRIM(t.translation) <> ''), 0) AS translated FROM text_regions t JOIN pages p ON p.id = t.page_id JOIN chapters c ON c.id = p.chapter_id WHERE c.series_id = ? AND TRIM(t.src_text) <> '' AND t.text_kind <> 'sfx' GROUP BY p.chapter_id")
        .bind(series_id)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| (r.get("chapter_id"), (r.get("total"), r.get("translated"))))
        .collect();
    let segments: HashMap<String, (i64, i64)> = sqlx::query("SELECT s.chapter_id, COUNT(*) AS total, COUNT(s.audio_file) AS voiced FROM script_segments s JOIN chapters c ON c.id = s.chapter_id WHERE c.series_id = ? GROUP BY s.chapter_id")
        .bind(series_id)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| (r.get("chapter_id"), (r.get("total"), r.get("voiced"))))
        .collect();
    let youtube_videos: HashMap<String, String> = sqlx::query("SELECT u.chapter_id, u.video_id FROM uploads u JOIN chapters c ON c.id = u.chapter_id WHERE c.series_id = ? AND u.status = 'completed' AND u.video_id IS NOT NULL AND TRIM(u.video_id) <> '' ORDER BY u.rowid ASC")
        .bind(series_id)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| (r.get("chapter_id"), r.get("video_id")))
        .collect();

    Ok(db::list_chapters_by_series(pool, series_id)
        .await?
        .into_iter()
        .map(|chapter| {
            let render = ws
                .chapter_dir(&series.slug, &slugify(&chapter.number))
                .join("render");
            let (lines_total, lines_translated) =
                lines.get(&chapter.id).copied().unwrap_or_default();
            let (segments, segments_with_audio) =
                segments.get(&chapter.id).copied().unwrap_or_default();
            let video_1080p = existing_file(render.join(FINAL_VIDEO));
            ChapterOverview {
                lines_total,
                lines_translated,
                segments,
                segments_with_audio,
                video_final_label: video_1080p
                    .as_ref()
                    .and_then(|_| final_video_label(&render)),
                video_1080p,
                video_540p: existing_file(render.join(PREVIEW_VIDEO)),
                youtube_video_id: youtube_videos.get(&chapter.id).cloned(),
                chapter,
            }
        })
        .collect())
}

/// The folder that holds a chapter's files, for "open in Explorer".
pub async fn chapter_folder(pool: &SqlitePool, ws: &Workspace, chapter_id: &str) -> Result<String> {
    let (chapter, series) = load(pool, chapter_id).await?;
    let dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    // The Explorer integration needs a file inside the folder it should show.
    Ok(dir.join("pages").display().to_string())
}

async fn load(pool: &SqlitePool, chapter_id: &str) -> Result<(Chapter, Series)> {
    let chapter = db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let series = db::get_series_by_id(pool, &chapter.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    Ok((chapter, series))
}

/// Refuses to change a chapter that something is working on right now (in this process or CLI).
async fn ensure_idle(pool: &SqlitePool, ws: &Workspace, chapter_id: &str) -> Result<()> {
    ensure!(
        !ws.is_chapter_locked_cross_process(chapter_id),
        "Chương đang được xử lý bên tiến trình khác (App hoặc Chat CLI). Chờ xong rồi thử lại."
    );
    let busy: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM auto_runs WHERE chapter_id = ? AND status IN ('queued', 'running')) + (SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND status = 'running')")
        .bind(chapter_id)
        .bind(chapter_id)
        .fetch_one(pool)
        .await?;
    ensure!(
        busy == 0,
        "Chương đang được xử lý hoặc đang chờ trong hàng đợi. Hủy hoặc chờ xong rồi thử lại."
    );
    let merging: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM compilations WHERE status = 'merging' AND instr(chapter_ids_json, ?) > 0",
    )
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;
    ensure!(
        merging == 0,
        "Chương đang được ghép video. Chờ ghép xong rồi thử lại."
    );
    Ok(())
}

/// A folder name that is safe to join below the workspace.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

/// Names of the chapter folders that a chapter's files live in.
async fn chapter_folder_names(pool: &SqlitePool, chapter: &Chapter) -> Result<BTreeSet<String>> {
    let files: Vec<String> = sqlx::query_scalar("SELECT file FROM pages WHERE chapter_id = ? UNION SELECT audio_file FROM script_segments WHERE chapter_id = ? AND audio_file IS NOT NULL")
        .bind(&chapter.id)
        .bind(&chapter.id)
        .fetch_all(pool)
        .await?;
    let mut names: BTreeSet<String> = files
        .iter()
        .filter_map(|file| {
            let parts: Vec<&str> = file.split(['/', '\\']).collect();
            match parts.as_slice() {
                ["series", _, "chapters", name, ..] => Some(name.to_string()),
                _ => None,
            }
        })
        .collect();
    // `slugify` is random for numbers without Latin letters or digits; skip those.
    if chapter.number.chars().any(|c| c.is_ascii_alphanumeric()) {
        names.insert(slugify(&chapter.number));
    }
    names.retain(|name| plain_name(name));
    Ok(names)
}

fn remove_folder(path: &Path, warnings: &mut Vec<String>) {
    if path.exists()
        && let Err(error) = std::fs::remove_dir_all(path)
    {
        warnings.push(format!(
            "Đã xóa khỏi thư viện nhưng chưa xóa hết file ở {}: {error}",
            path.display()
        ));
    }
}

/// Permanently removes a chapter with its pages, text, script, audio and videos.
/// Returns warnings about files that could not be removed.
pub async fn delete_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<Vec<String>> {
    let (chapter, series) = load(pool, chapter_id).await?;
    ensure_idle(pool, ws, chapter_id).await?;
    let mut folders = chapter_folder_names(pool, &chapter).await?;
    // Never remove a folder that another chapter also uses.
    for other in db::list_chapters_by_series(pool, &series.id).await? {
        if other.id != chapter.id {
            for name in chapter_folder_names(pool, &other).await? {
                folders.remove(&name);
            }
        }
    }
    sqlx::query("DELETE FROM chapters WHERE id = ?")
        .bind(chapter_id)
        .execute(pool)
        .await?;
    let mut warnings = Vec::new();
    if plain_name(&series.slug) {
        for name in folders {
            remove_folder(&ws.chapter_dir(&series.slug, &name), &mut warnings);
        }
    }
    Ok(warnings)
}

/// Permanently removes a series with all its chapters, characters and files.
pub async fn delete_series(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
) -> Result<Vec<String>> {
    let series = db::get_series_by_id(pool, series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    for chapter in db::list_chapters_by_series(pool, series_id).await? {
        ensure_idle(pool, ws, &chapter.id).await?;
    }
    sqlx::query("DELETE FROM series WHERE id = ?")
        .bind(series_id)
        .execute(pool)
        .await?;
    let mut warnings = Vec::new();
    if plain_name(&series.slug) {
        remove_folder(&ws.root().join("series").join(&series.slug), &mut warnings);
    }
    Ok(warnings)
}

/// Points a stored path at the renamed chapter folder, keeping its separators.
fn retarget(path: &str, old: &str, new: &str) -> String {
    let mut result = path.replace(
        &format!("chapters\\\\{old}\\\\"),
        &format!("chapters\\\\{new}\\\\"),
    );
    for before in ['/', '\\'] {
        for after in ['/', '\\'] {
            result = result.replace(
                &format!("chapters{before}{old}{after}"),
                &format!("chapters{before}{new}{after}"),
            );
        }
    }
    result
}

fn retarget_json_file(path: &Path, old: &str, new: &str) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(path)?;
    let updated = retarget(&raw, old, new);
    if updated != raw {
        write_atomic(path, updated.as_bytes())?;
    }
    Ok(())
}

fn retarget_timeline(path: &Path, old: &str, new: &str) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let mut timeline: TimelineDocument = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    for segment in &mut timeline.segments {
        if let Some(audio) = &mut segment.audio_abs_path {
            *audio = retarget(audio, old, new);
        }
        for clip in &mut segment.clips {
            clip.image_abs_path = retarget(&clip.image_abs_path, old, new);
        }
    }
    write_atomic(path, serde_json::to_string_pretty(&timeline)?.as_bytes())
}

async fn save_renamed_chapter(
    pool: &SqlitePool,
    chapter_id: &str,
    number: &str,
    title: &str,
    moved: Option<(&str, &str)>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE chapters SET number = ?, title = ?, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(number)
    .bind(title)
    .bind(chapter_id)
    .execute(&mut *tx)
    .await?;
    if let Some((old, new)) = moved {
        let pages: Vec<(String, String)> =
            sqlx::query_as("SELECT id, file FROM pages WHERE chapter_id = ?")
                .bind(chapter_id)
                .fetch_all(&mut *tx)
                .await?;
        for (id, file) in pages {
            sqlx::query("UPDATE pages SET file = ? WHERE id = ?")
                .bind(retarget(&file, old, new))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let audio: Vec<(String, String)> = sqlx::query_as("SELECT id, audio_file FROM script_segments WHERE chapter_id = ? AND audio_file IS NOT NULL")
            .bind(chapter_id)
            .fetch_all(&mut *tx)
            .await?;
        for (id, file) in audio {
            sqlx::query("UPDATE script_segments SET audio_file = ? WHERE id = ?")
                .bind(retarget(&file, old, new))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let videos: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, video_path FROM auto_runs WHERE chapter_id = ? AND video_path IS NOT NULL",
        )
        .bind(chapter_id)
        .fetch_all(&mut *tx)
        .await?;
        for (id, file) in videos {
            sqlx::query("UPDATE auto_runs SET video_path = ? WHERE id = ?")
                .bind(retarget(&file, old, new))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        let drive_rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, local_path, srt_local_path FROM drive_uploads WHERE chapter_id = ?",
        )
        .bind(chapter_id)
        .fetch_all(&mut *tx)
        .await?;
        for (id, local_path, srt_local_path) in drive_rows {
            sqlx::query("UPDATE drive_uploads SET local_path = ?, srt_local_path = ? WHERE id = ?")
                .bind(retarget(&local_path, old, new))
                .bind(srt_local_path.map(|p| retarget(&p, old, new)))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Changes a chapter's number and title. A new number moves the chapter folder with it, so the
/// translation, audio, timeline and videos are kept.
pub async fn update_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    number: &str,
    title: &str,
) -> Result<Chapter> {
    let (chapter, series) = load(pool, chapter_id).await?;
    let number = number.trim();
    let title = title.trim();
    ensure!(!number.is_empty(), "Số chương không được để trống.");
    let mut moved = None;
    if number != chapter.number {
        ensure_idle(pool, ws, chapter_id).await?;
        ensure!(
            number.chars().any(|c| c.is_ascii_alphanumeric()),
            "Số chương cần có ít nhất một chữ số hoặc chữ cái không dấu."
        );
        let new = slugify(number);
        let others = db::list_chapters_by_series(pool, &series.id).await?;
        ensure!(
            others
                .iter()
                .filter(|c| c.id != chapter.id)
                .all(|c| c.number != number && slugify(&c.number) != new),
            "Bộ truyện đã có chương số {number}."
        );
        let folders = chapter_folder_names(pool, &chapter).await?;
        let old = if folders.contains(&slugify(&chapter.number)) {
            slugify(&chapter.number)
        } else {
            folders.into_iter().next().unwrap_or_default()
        };
        if old != new && plain_name(&old) && plain_name(&series.slug) {
            let source = ws.chapter_dir(&series.slug, &old);
            let target = ws.chapter_dir(&series.slug, &new);
            for other in others.iter().filter(|c| c.id != chapter.id) {
                ensure!(
                    !chapter_folder_names(pool, other).await?.contains(&old),
                    "Chương {} đang dùng chung thư mục nên không đổi số được.",
                    other.number
                );
            }
            if source.exists() {
                ensure!(
                    !target.exists(),
                    "Thư mục {} đã tồn tại; chọn số chương khác.",
                    target.display()
                );
                std::fs::rename(&source, &target).map_err(|error| {
                    anyhow!(
                        "Không đổi được thư mục chương (đóng video đang phát rồi thử lại): {error}"
                    )
                })?;
            }
            moved = Some((old, new, source, target));
        }
    }
    let paths = moved
        .as_ref()
        .map(|(old, new, ..)| (old.as_str(), new.as_str()));
    if let Err(error) = save_renamed_chapter(pool, chapter_id, number, title, paths).await {
        if let Some((_, _, source, target)) = &moved
            && target.exists()
        {
            std::fs::rename(target, source).context("Không khôi phục được thư mục chương.")?;
        }
        return Err(error);
    }
    if let Some((old, new, _, target)) = &moved {
        // A timeline that cannot be rewritten is rebuilt at the render step.
        let timeline = target.join("render").join("timeline.json");
        if retarget_timeline(&timeline, old, new).is_err() {
            let _ = std::fs::remove_file(&timeline);
        }
        let _ = retarget_json_file(&target.join("render").join("shorts").join("shorts_plan.json"), old, new);
        let _ = retarget_json_file(&target.join("render").join("thumbnails").join("manifest.json"), old, new);
    }
    db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")
}

/// Deletes one rendered video; the script, audio and timeline stay, so it can be rendered again.
pub async fn delete_chapter_video(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    preview_540p: bool,
) -> Result<()> {
    let (chapter, series) = load(pool, chapter_id).await?;
    ensure_idle(pool, ws, chapter_id).await?;
    let name = if preview_540p {
        PREVIEW_VIDEO
    } else {
        FINAL_VIDEO
    };
    let path = ws
        .chapter_dir(&series.slug, &slugify(&chapter.number))
        .join("render")
        .join(name);
    ensure!(path.is_file(), "Không còn file video này.");
    std::fs::remove_file(&path).map_err(|error| {
        anyhow!("Không xóa được video (đóng video đang phát rồi thử lại): {error}")
    })?;
    sqlx::query(
        "UPDATE auto_runs SET video_path = NULL WHERE chapter_id = ? AND video_path LIKE ?",
    )
    .bind(chapter_id)
    .bind(format!("%{name}"))
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes finished entries from the production history: one run, or all finished runs for the
/// selected runner when `run_id` is `None`. Active Agent Handoff pauses are preserved on bulk clean.
/// Videos and chapter data are not touched.
pub async fn delete_finished_runs(
    pool: &SqlitePool,
    run_id: Option<&str>,
    runner: Option<RunnerOrigin>,
) -> Result<u64> {
    let runner_str = runner.map(|r| r.as_str());
    let result = sqlx::query(
        "DELETE FROM auto_runs
         WHERE status NOT IN ('queued', 'running')
           AND (? IS NULL OR id = ?)
           AND (? IS NULL OR runner = ?)
           AND (? IS NOT NULL OR NOT (runner = 'agent' AND status = 'failed' AND COALESCE(error, '') LIKE '%Agent handoff pending:%'))",
    )
    .bind(run_id)
    .bind(run_id)
    .bind(runner_str)
    .bind(runner_str)
    .bind(run_id)
    .execute(pool)
    .await?;
    ensure!(
        run_id.is_none() || result.rows_affected() > 0,
        "Lượt chạy đang chạy, đang chờ hoặc không còn tồn tại."
    );
    Ok(result.rows_affected())
}
