use crate::db::{
    get_page_by_id, list_panels, replace_unedited_text_regions, replace_unlocked_panels, SqlitePool,
};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    Page, PageCleanInfo, PanelBbox, PanelRecord, PipelineStep, ReadingDirection, TextRegionRecord,
    WorkerEvent, WorkerRequest,
};
use crate::workspace::{sha256_hex, write_atomic, Workspace};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use serde_json::json;
use std::path::{Path, PathBuf};

pub struct PageArtifactPaths {
    pub chapter_dir: PathBuf,
    pub original_path: PathBuf,
    pub clean_path: PathBuf,
    pub auto_mask_path: PathBuf,
    pub user_mask_path: PathBuf,
    pub panels_json_path: PathBuf,
    pub ocr_json_path: PathBuf,
}

pub fn page_artifact_paths(ws: &Workspace, page: &Page) -> PageArtifactPaths {
    let original_path = ws.root().join(&page.file);
    let chapter_dir = original_path
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| ws.root())
        .to_path_buf();
    let file_name = original_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("0001.png");
    let stem = original_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("0001");

    PageArtifactPaths {
        clean_path: chapter_dir.join("clean").join(file_name),
        auto_mask_path: chapter_dir.join("masks").join(format!("{stem}_auto.png")),
        user_mask_path: chapter_dir.join("masks").join(format!("{stem}_user.png")),
        panels_json_path: chapter_dir.join("ai").join(format!("panels_{stem}.json")),
        ocr_json_path: chapter_dir
            .join("ai")
            .join(format!("text_regions_{stem}.json")),
        chapter_dir,
        original_path,
    }
}

/// Resolves the local Python 3.11 worker executable path in dev or packaged mode.
pub fn resolve_worker_python() -> Result<PathBuf> {
    if let Ok(custom) = std::env::var("COMIC_WORKER_PYTHON") {
        if !custom.trim().is_empty() {
            let p = PathBuf::from(custom);
            anyhow::ensure!(p.is_file(),"COMIC_WORKER_PYTHON không trỏ đến file Python có thật: {}",p.display());
            return Ok(p.canonicalize()?);
        }
    }
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe() { if let Some(parent) = exe.parent() { roots.extend(parent.ancestors().take(8).map(Path::to_path_buf)); } }
    if let Ok(cwd) = std::env::current_dir() { roots.extend(cwd.ancestors().take(8).map(Path::to_path_buf)); }
    // Locally built installers may reuse the SDK already installed in the source checkout.
    // On another machine this path is absent and the explicit runtime override is required.
    roots.extend(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().take(3).map(Path::to_path_buf));
    for root in roots {
        for relative in ["worker/.venv/Scripts/python.exe","worker/.venv/bin/python","resources/worker/.venv/Scripts/python.exe"] {
            let candidate = root.join(relative);
            if candidate.is_file() { return Ok(candidate.canonicalize()?); }
        }
    }

    Err(anyhow!(
        "Python worker venv not found. Run `uv sync --project worker --extra dev --python 3.11` or set COMIC_WORKER_PYTHON."
    ))
}

pub async fn get_page_clean_info(
    pool: &SqlitePool,
    ws: &Workspace,
    page_id: &str,
) -> Result<PageCleanInfo> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Page not found: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);

    Ok(PageCleanInfo {
        page_id: page.id,
        original_abs_path: paths.original_path.display().to_string(),
        clean_abs_path: paths
            .clean_path
            .exists()
            .then(|| paths.clean_path.display().to_string()),
        auto_mask_abs_path: paths
            .auto_mask_path
            .exists()
            .then(|| paths.auto_mask_path.display().to_string()),
        user_mask_abs_path: paths
            .user_mask_path
            .exists()
            .then(|| paths.user_mask_path.display().to_string()),
    })
}

/// Decodes a base64 PNG (or `data:image/png;base64,...`) painted on the canvas and writes it atomically.
pub async fn save_user_mask_png(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    page_id: &str,
    base64_png: &str,
) -> Result<PageCleanInfo> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Page not found: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);

    let stripped = base64_png
        .split_once(",")
        .map(|(_, b64)| b64)
        .unwrap_or(base64_png)
        .trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(stripped)
        .context("Invalid base64 PNG mask payload")?;

    write_atomic(&paths.user_mask_path, &bytes)?;
    let _ = engine
        .mark_downstream_stale(&page.chapter_id, PipelineStep::Inpaint)
        .await;

    get_page_clean_info(pool, ws, &page.id).await
}

pub async fn split_page_panels(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    page_id: &str,
    reading_dir: ReadingDirection,
) -> Result<Vec<PanelRecord>> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Page not found: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);
    let python = resolve_worker_python()?;
    let input_hash = sha256_hex(format!("{}:{}", page.hash, reading_dir.as_str()).as_bytes());
    let job_id = engine
        .enqueue_job(&page.chapter_id, PipelineStep::PanelSplit, &page.id, &input_hash)
        .await?;

    let image_str = paths.original_path.display().to_string();
    let out_str = paths.panels_json_path.display().to_string();
    let dir_str = reading_dir.as_str().to_string();

    let raw_json = engine
        .execute_job(
            &job_id,
            &page.chapter_id,
            PipelineStep::PanelSplit,
            &page.id,
            ResourceKind::Cpu,
            move |_token| {
                let python = python.clone();
                let image_str = image_str.clone();
                let out_str = out_str.clone();
                let dir_str = dir_str.clone();
                async move {
                    let evt = engine
                        .image_workers
                        .call_pooled(
                            &python,
                            &["-m", "comic_worker"],
                            "split_panels",
                            4,
                            WorkerRequest {
                                id: uuid::Uuid::new_v4().to_string(),
                                method: "split_panels".into(),
                                params: json!({
                                    "image": image_str,
                                    "reading_dir": dir_str,
                                    "out": out_str,
                                }),
                            },
                        )
                        .await
                        .map_err(|e| JobError::Retryable {
                            message: e.to_string(),
                            retry_after_secs: None,
                        })?;

                    match evt {
                        WorkerEvent::Result { ok: true, data, .. } => Ok(data.to_string()),
                        WorkerEvent::Error {
                            retryable: true,
                            msg,
                            ..
                        } => Err(JobError::Retryable {
                            message: msg,
                            retry_after_secs: None,
                        }),
                        WorkerEvent::Error { msg, .. } => Err(JobError::Permanent(msg)),
                        other => Err(JobError::Permanent(format!(
                            "Unexpected worker response: {other:?}"
                        ))),
                    }
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let parsed: serde_json::Value = serde_json::from_str(&raw_json)?;
    let detected: Vec<PanelBbox> = parsed
        .get("panels")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    Some(PanelBbox {
                        x: item.get("x")?.as_i64()? as i32,
                        y: item.get("y")?.as_i64()? as i32,
                        w: item.get("w")?.as_i64()? as i32,
                        h: item.get("h")?.as_i64()? as i32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    replace_unlocked_panels(pool, &page.id, &detected).await
}

pub async fn detect_page_text_ocr(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    page_id: &str,
    lang: &str,
) -> Result<Vec<TextRegionRecord>> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Page not found: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);
    let panels = list_panels(pool, &page.id).await?;
    let python = resolve_worker_python()?;
    let input_hash = sha256_hex(format!("{}:{}", page.hash, lang).as_bytes());
    let job_id = engine
        .enqueue_job(
            &page.chapter_id,
            PipelineStep::TextDetectOcr,
            &page.id,
            &input_hash,
        )
        .await?;

    let panels_payload: Vec<serde_json::Value> = panels
        .iter()
        .map(|p| {
            json!({
                "idx": p.idx,
                "x": p.bbox.x,
                "y": p.bbox.y,
                "w": p.bbox.w,
                "h": p.bbox.h,
            })
        })
        .collect();

    let image_str = paths.original_path.display().to_string();
    let out_str = paths.ocr_json_path.display().to_string();
    let mask_str = paths.auto_mask_path.display().to_string();
    let lang_str = lang.to_string();
    let models_str = Workspace::default_models_dir()
        .ok()
        .map(|p| p.display().to_string());

    let raw_json = engine
        .execute_job(
            &job_id,
            &page.chapter_id,
            PipelineStep::TextDetectOcr,
            &page.id,
            ResourceKind::Gpu,
            move |_token| {
                let python = python.clone();
                let image_str = image_str.clone();
                let out_str = out_str.clone();
                let mask_str = mask_str.clone();
                let lang_str = lang_str.clone();
                let panels_payload = panels_payload.clone();
                let models_str = models_str.clone();
                async move {
                    let evt = engine
                        .image_workers
                        .call_pooled(
                            &python,
                            &["-m", "comic_worker"],
                            "image_heavy",
                            1,
                            WorkerRequest {
                                id: uuid::Uuid::new_v4().to_string(),
                                method: "ocr_page".into(),
                                params: json!({
                                    "image": image_str,
                                    "out": out_str,
                                    "mask_out": mask_str,
                                    "lang": lang_str,
                                    "panels": panels_payload,
                                    "models_dir": models_str,
                                }),
                            },
                        )
                        .await
                        .map_err(|e| JobError::Retryable {
                            message: e.to_string(),
                            retry_after_secs: None,
                        })?;

                    match evt {
                        WorkerEvent::Result { ok: true, data, .. } => Ok(data.to_string()),
                        WorkerEvent::Error {
                            retryable: true,
                            msg,
                            ..
                        } => Err(JobError::Retryable {
                            message: msg,
                            retry_after_secs: None,
                        }),
                        WorkerEvent::Error { msg, .. } => Err(JobError::Permanent(msg)),
                        other => Err(JobError::Permanent(format!(
                            "Unexpected worker response: {other:?}"
                        ))),
                    }
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let parsed: serde_json::Value = serde_json::from_str(&raw_json)?;
    let mut rows = Vec::new();
    if let Some(arr) = parsed.get("regions").and_then(|v| v.as_array()) {
        for item in arr {
            let poly: Vec<[i32; 2]> = item
                .get("polygon")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let src_text = item
                .get("src_text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let conf = item
                .get("confidence")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let panel_idx = item.get("panel_idx").and_then(|v| v.as_i64());
            let panel_id = panel_idx
                .and_then(|idx| panels.iter().find(|p| p.idx == idx))
                .map(|p| p.id.clone());
            rows.push((panel_id, poly, src_text, conf));
        }
    }

    replace_unedited_text_regions(pool, &page.id, &rows).await
}

pub async fn inpaint_page_clean(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    page_id: &str,
    use_user_mask_only: bool,
    max_tile_size: u32,
) -> Result<PageCleanInfo> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Page not found: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);
    let python = resolve_worker_python()?;
    let models_dir = Workspace::default_models_dir().ok();
    let input_hash = sha256_hex(
        format!("{}:{use_user_mask_only}:{max_tile_size}", page.hash).as_bytes(),
    );
    let job_id = engine
        .enqueue_job(&page.chapter_id, PipelineStep::Inpaint, &page.id, &input_hash)
        .await?;

    let image_str = paths.original_path.display().to_string();
    let out_str = paths.clean_path.display().to_string();
    let auto_mask_str = paths
        .auto_mask_path
        .exists()
        .then(|| paths.auto_mask_path.display().to_string());
    let user_mask_str = paths
        .user_mask_path
        .exists()
        .then(|| paths.user_mask_path.display().to_string());
    let models_str = models_dir.map(|p| p.display().to_string());

    let _ = engine
        .execute_job(
            &job_id,
            &page.chapter_id,
            PipelineStep::Inpaint,
            &page.id,
            ResourceKind::Gpu,
            move |_token| {
                let python = python.clone();
                let image_str = image_str.clone();
                let out_str = out_str.clone();
                let auto_mask_str = auto_mask_str.clone();
                let user_mask_str = user_mask_str.clone();
                let models_str = models_str.clone();
                async move {
                    let evt = engine
                        .image_workers
                        .call_pooled(
                            &python,
                            &["-m", "comic_worker"],
                            "image_heavy",
                            1,
                            WorkerRequest {
                                id: uuid::Uuid::new_v4().to_string(),
                                method: "inpaint_page".into(),
                                params: json!({
                                    "image": image_str,
                                    "out": out_str,
                                    "auto_mask": auto_mask_str,
                                    "user_mask": user_mask_str,
                                    "use_user_mask_only": use_user_mask_only,
                                    "models_dir": models_str,
                                    "max_tile_size": max_tile_size,
                                }),
                            },
                        )
                        .await
                        .map_err(|e| JobError::Retryable {
                            message: e.to_string(),
                            retry_after_secs: None,
                        })?;

                    match evt {
                        WorkerEvent::Result { ok: true, data, .. } => Ok(data.to_string()),
                        WorkerEvent::Error {
                            retryable: true,
                            msg,
                            ..
                        } => Err(JobError::Retryable {
                            message: msg,
                            retry_after_secs: None,
                        }),
                        WorkerEvent::Error { msg, .. } => Err(JobError::Permanent(msg)),
                        other => Err(JobError::Permanent(format!(
                            "Unexpected worker response: {other:?}"
                        ))),
                    }
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let _ = engine
        .mark_downstream_stale(&page.chapter_id, PipelineStep::Inpaint)
        .await;

    get_page_clean_info(pool, ws, &page.id).await
}

fn page_backup_path(paths: &PageArtifactPaths, page_id: &str) -> PathBuf {
    paths
        .chapter_dir
        .join("source")
        .join("orig_pages")
        .join(format!("{page_id}.png"))
}

pub async fn has_page_original_backup(
    pool: &SqlitePool,
    ws: &Workspace,
    page_id: &str,
) -> Result<bool> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy trang: {page_id}"))?;
    let paths = page_artifact_paths(ws, &page);
    Ok(page_backup_path(&paths, &page.id).is_file())
}

async fn apply_modified_page_image(
    pool: &SqlitePool,
    ws: &Workspace,
    page: &Page,
    paths: &PageArtifactPaths,
    png_bytes: Vec<u8>,
    new_width: i64,
    new_height: i64,
    create_backup: bool,
) -> Result<()> {
    let backup = page_backup_path(paths, &page.id);
    if create_backup && !backup.is_file() && paths.original_path.is_file() {
        if let Some(parent) = backup.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&paths.original_path, &backup)?;
    }

    let new_hash = sha256_hex(&png_bytes);
    write_atomic(&paths.original_path, &png_bytes)?;

    // Clear outdated per-page artifacts derived from the old image dimensions.
    for old_artifact in [
        &paths.clean_path,
        &paths.auto_mask_path,
        &paths.user_mask_path,
        &paths.panels_json_path,
        &paths.ocr_json_path,
    ] {
        if old_artifact.is_file() {
            let _ = std::fs::remove_file(old_artifact);
        }
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM visual_decisions WHERE page_id = ?")
        .bind(&page.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM text_regions WHERE page_id = ?")
        .bind(&page.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM panels WHERE page_id = ?")
        .bind(&page.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE pages SET hash = ?, width = ?, height = ? WHERE id = ? AND chapter_id = ?")
        .bind(&new_hash)
        .bind(new_width)
        .bind(new_height)
        .bind(&page.id)
        .bind(&page.chapter_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE chapters SET story_revision = story_revision + 1, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(&page.chapter_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE jobs SET status = 'stale' WHERE chapter_id = ? AND status = 'succeeded' AND ((step IN ('panel_split', 'text_detect_ocr', 'inpaint') AND item_key = ?) OR step IN ('vision_scene', 'translate', 'script', 'tts', 'timeline_render', 'publish_youtube', 'story_memory'))",
    )
    .bind(&page.chapter_id)
    .bind(&page.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let _ = ws;
    Ok(())
}

pub async fn crop_page_keep_box(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    page_id: &str,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<()> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy trang: {page_id}"))?;
    anyhow::ensure!(page.chapter_id == chapter_id, "Trang không thuộc chương đang chọn.");
    let paths = page_artifact_paths(ws, &page);
    let src_path = paths.original_path.clone();

    let (png_bytes, out_w, out_h) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, i64, i64)> {
        let decoded = image::open(&src_path)
            .with_context(|| format!("Không đọc được ảnh trang {}", src_path.display()))?;
        let (orig_w, orig_h) = (decoded.width(), decoded.height());
        let cx = x.min(orig_w.saturating_sub(1));
        let cy = y.min(orig_h.saturating_sub(1));
        let cw = width.min(orig_w.saturating_sub(cx));
        let ch = height.min(orig_h.saturating_sub(cy));
        anyhow::ensure!(cw >= 32 && ch >= 32, "Vùng ảnh giữ lại phải tối thiểu 32×32 px.");
        let cropped = decoded.crop_imm(cx, cy, cw, ch);
        let mut buf = std::io::Cursor::new(Vec::new());
        cropped
            .write_to(&mut buf, image::ImageFormat::Png)
            .context("Không ghi được ảnh PNG sau khi cắt.")?;
        Ok((buf.into_inner(), cw as i64, ch as i64))
    })
    .await
    .map_err(|e| anyhow!(e.to_string()))??;

    apply_modified_page_image(pool, ws, &page, &paths, png_bytes, out_w, out_h, true).await
}

pub async fn cut_page_vertical_band(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    page_id: &str,
    y_start: u32,
    y_end: u32,
) -> Result<()> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy trang: {page_id}"))?;
    anyhow::ensure!(page.chapter_id == chapter_id, "Trang không thuộc chương đang chọn.");
    let paths = page_artifact_paths(ws, &page);
    let src_path = paths.original_path.clone();

    let (png_bytes, out_w, out_h) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, i64, i64)> {
        let decoded = image::open(&src_path)
            .with_context(|| format!("Không đọc được ảnh trang {}", src_path.display()))?;
        let (orig_w, orig_h) = (decoded.width(), decoded.height());
        let ys = y_start.min(orig_h);
        let ye = y_end.min(orig_h);
        anyhow::ensure!(ye > ys, "Vùng cắt bỏ không hợp lệ.");
        let top_h = ys;
        let bot_h = orig_h.saturating_sub(ye);
        let new_h = top_h + bot_h;
        anyhow::ensure!(new_h >= 32, "Phần ảnh còn lại sau khi cắt phải cao tối thiểu 32 px.");
        let rgba = decoded.to_rgba8();
        let mut canvas = image::RgbaImage::new(orig_w, new_h);
        if top_h > 0 {
            let top = image::imageops::crop_imm(&rgba, 0, 0, orig_w, top_h).to_image();
            image::imageops::replace(&mut canvas, &top, 0, 0);
        }
        if bot_h > 0 {
            let bot = image::imageops::crop_imm(&rgba, 0, ye, orig_w, bot_h).to_image();
            image::imageops::replace(&mut canvas, &bot, 0, top_h as i64);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(canvas)
            .write_to(&mut buf, image::ImageFormat::Png)
            .context("Không ghi được ảnh PNG sau khi cắt nối.")?;
        Ok((buf.into_inner(), orig_w as i64, new_h as i64))
    })
    .await
    .map_err(|e| anyhow!(e.to_string()))??;

    apply_modified_page_image(pool, ws, &page, &paths, png_bytes, out_w, out_h, true).await
}

pub async fn restore_page_original(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    page_id: &str,
) -> Result<()> {
    let page = get_page_by_id(pool, page_id, ws.root())
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy trang: {page_id}"))?;
    anyhow::ensure!(page.chapter_id == chapter_id, "Trang không thuộc chương đang chọn.");
    let paths = page_artifact_paths(ws, &page);
    let backup = page_backup_path(&paths, &page.id);
    anyhow::ensure!(backup.is_file(), "Trang này chưa có bản sao lưu gốc để khôi phục.");

    let backup_clone = backup.clone();
    let (png_bytes, out_w, out_h) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, i64, i64)> {
        let raw = std::fs::read(&backup_clone)?;
        let decoded = image::load_from_memory(&raw)
            .context("Không giải mã được ảnh gốc sao lưu.")?;
        Ok((raw, decoded.width() as i64, decoded.height() as i64))
    })
    .await
    .map_err(|e| anyhow!(e.to_string()))??;

    apply_modified_page_image(pool, ws, &page, &paths, png_bytes, out_w, out_h, false).await?;
    let _ = std::fs::remove_file(&backup);
    Ok(())
}

pub async fn batch_crop_pages_pct(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    page_ids: &[String],
    x_pct: f64,
    y_pct: f64,
    w_pct: f64,
    h_pct: f64,
) -> Result<usize> {
    anyhow::ensure!(
        w_pct > 0.01 && h_pct > 0.01,
        "Tỷ lệ vùng giữ lại quá nhỏ."
    );
    let mut count = 0usize;
    for page_id in page_ids {
        let Some(page) = get_page_by_id(pool, page_id, ws.root()).await? else {
            continue;
        };
        if page.chapter_id != chapter_id || page.width < 32 || page.height < 32 {
            continue;
        }
        let pw = page.width as f64;
        let ph = page.height as f64;
        let x = (pw * x_pct.clamp(0.0, 0.98)).round() as u32;
        let y = (ph * y_pct.clamp(0.0, 0.98)).round() as u32;
        let w = (pw * w_pct.clamp(0.02, 1.0)).round() as u32;
        let h = (ph * h_pct.clamp(0.02, 1.0)).round() as u32;
        if w >= 32 && h >= 32 {
            crop_page_keep_box(pool, ws, chapter_id, &page.id, x, y, w, h).await?;
            count += 1;
        }
    }
    Ok(count)
}

pub async fn batch_cut_pages_band_pct(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    page_ids: &[String],
    y_start_pct: f64,
    y_end_pct: f64,
) -> Result<usize> {
    let ys_pct = y_start_pct.clamp(0.0, 1.0);
    let ye_pct = y_end_pct.clamp(0.0, 1.0);
    anyhow::ensure!(ye_pct > ys_pct + 0.002, "Dải cắt bỏ không hợp lệ.");
    let mut count = 0usize;
    for page_id in page_ids {
        let Some(page) = get_page_by_id(pool, page_id, ws.root()).await? else {
            continue;
        };
        if page.chapter_id != chapter_id || page.height < 64 {
            continue;
        }
        let ph = page.height as f64;
        let ys = (ph * ys_pct).round() as u32;
        let ye = (ph * ye_pct).round() as u32;
        let remaining = (page.height as u32).saturating_sub(ye.saturating_sub(ys));
        if ye > ys && remaining >= 32 {
            cut_page_vertical_band(pool, ws, chapter_id, &page.id, ys, ye).await?;
            count += 1;
        }
    }
    Ok(count)
}

/// Applies the series' configured `AutoCropConfig` to newly imported pages of `chapter_id`.
/// Pages that already have an `orig_pages` backup are skipped so re-importing never double-crops.
pub async fn apply_series_auto_crop(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    chapter_id: &str,
) -> Result<usize> {
    let Some(series) = crate::db::get_series_by_id(pool, series_id).await? else {
        return Ok(0);
    };
    let ac = &series.project_settings.automation.auto_crop;
    if !ac.enabled {
        return Ok(0);
    }
    let pages = crate::db::list_pages(pool, chapter_id, ws.root()).await?;
    let total = pages.len();
    if total == 0 {
        return Ok(0);
    }
    let mut cropped = 0usize;
    for (idx, page) in pages.iter().enumerate() {
        let paths = page_artifact_paths(ws, page);
        if page_backup_path(&paths, &page.id).is_file() {
            continue;
        }
        let mut top_pct = ac.all_pages_top_pct.max(0.0);
        let mut bot_pct = ac.all_pages_bottom_pct.max(0.0);
        if idx == 0 {
            top_pct = top_pct.max(ac.first_page_top_pct);
        }
        if idx + 1 == total {
            bot_pct = bot_pct.max(ac.last_page_bottom_pct);
        }
        if (top_pct < 0.1 && bot_pct < 0.1) || (top_pct + bot_pct) >= 90.0 {
            continue;
        }
        let pw = page.width.max(0) as u32;
        let ph = page.height.max(0) as u32;
        if pw < 32 || ph < 64 {
            continue;
        }
        let y = ((ph as f64) * (top_pct as f64 / 100.0)).round() as u32;
        let cut_bot = ((ph as f64) * (bot_pct as f64 / 100.0)).round() as u32;
        let keep_h = ph.saturating_sub(y.saturating_add(cut_bot));
        if keep_h >= 32 && keep_h < ph {
            if crop_page_keep_box(pool, ws, chapter_id, &page.id, 0, y, pw, keep_h)
                .await
                .is_ok()
            {
                cropped += 1;
            }
        }
    }
    Ok(cropped)
}
