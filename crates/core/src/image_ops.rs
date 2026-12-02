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
