use crate::db::{SqlitePool, get_chapter_by_id, get_series_by_id};
use crate::image_ops::{page_artifact_paths, resolve_worker_python};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{PanelBbox, PipelineStep, WorkerEvent, WorkerRequest};
use crate::story::load_story_material;
use crate::timeline::chapter_render_dir;
use crate::worker::WorkerClient;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailSource {
    pub id: String,
    pub label: String,
    pub image_abs_path: String,
    pub width: u32,
    pub height: u32,
    pub bbox: Option<PanelBbox>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailVariant {
    pub id: String,
    pub label: String,
    pub abs_path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailSet {
    pub title: String,
    pub badge: String,
    pub source_ids: Vec<String>,
    pub variants: Vec<ThumbnailVariant>,
    pub selected_variant: String,
    pub primary_abs_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThumbnailEditor {
    pub title: String,
    pub badge: String,
    pub sources: Vec<ThumbnailSource>,
    pub generated: Option<ThumbnailSet>,
}

fn read_set(render_dir: &Path) -> Option<ThumbnailSet> {
    let raw = std::fs::read(render_dir.join("thumbnails/manifest.json")).ok()?;
    let mut set: ThumbnailSet = serde_json::from_slice(&raw).ok()?;
    // Chapter/series renames move the render directory. Rebase only our own UUID output folders.
    for variant in &mut set.variants {
        let original = Path::new(&variant.abs_path);
        let version = original.parent()?.file_name()?.to_str()?;
        uuid::Uuid::parse_str(version).ok()?;
        let file_name = format!("thumbnail_{}.jpg", variant.id);
        if original.file_name()?.to_str()? != file_name {
            return None;
        }
        variant.abs_path = render_dir
            .join("thumbnails")
            .join(version)
            .join(file_name)
            .display()
            .to_string();
    }
    set.primary_abs_path = render_dir.join("thumbnail.jpg").display().to_string();
    validate_set(&set, render_dir).ok()?;
    Some(set)
}

fn validate_set(set: &ThumbnailSet, render_dir: &Path) -> Result<()> {
    ensure!(
        !set.source_ids.is_empty() && set.source_ids.len() <= 3,
        "Bộ thumbnail cần từ 1 đến 3 ảnh nguồn."
    );
    ensure!(set.variants.len() == 3, "Bộ thumbnail cần đủ 3 phương án.");
    let root = render_dir.join("thumbnails").canonicalize()?;
    let mut ids = std::collections::HashSet::new();
    for variant in &set.variants {
        ensure!(
            matches!(variant.id.as_str(), "triptych" | "hero" | "duel") && ids.insert(&variant.id),
            "Phương án thumbnail không hợp lệ."
        );
        let path = Path::new(&variant.abs_path).canonicalize()?;
        ensure!(
            path.starts_with(&root),
            "Ảnh thumbnail nằm ngoài thư mục xuất."
        );
        let size = std::fs::metadata(&path)?.len();
        ensure!(
            size > 0 && size < 2_000_000 && size == variant.bytes,
            "Thumbnail vượt mục tiêu dung lượng 2 MB."
        );
        ensure!(
            image::image_dimensions(&path)? == (3840, 2160)
                && (variant.width, variant.height) == (3840, 2160),
            "Thumbnail cần có kích thước 3840×2160."
        );
    }
    ensure!(
        ids.contains(&set.selected_variant),
        "Chưa chọn thumbnail chính hợp lệ."
    );
    Ok(())
}

pub async fn get_chapter_thumbnails(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<ThumbnailEditor> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let story = load_story_material(pool, ws, chapter_id).await?;
    let mut sources = Vec::new();
    for page in &story.pages {
        let paths = page_artifact_paths(ws, page);
        let image = if paths.clean_path.is_file() {
            paths.clean_path
        } else {
            paths.original_path
        };
        if !image.is_file() {
            continue;
        }
        let panels: Vec<_> = story
            .panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .collect();
        if panels.is_empty() {
            sources.push(ThumbnailSource {
                id: page.id.clone(),
                label: format!("Trang {}", page.idx + 1),
                image_abs_path: image.display().to_string(),
                width: page.width as u32,
                height: page.height as u32,
                bbox: None,
            });
        } else {
            for panel in panels {
                sources.push(ThumbnailSource {
                    id: panel.id.clone(),
                    label: format!("Trang {} · Khung {}", page.idx + 1, panel.idx + 1),
                    image_abs_path: image.display().to_string(),
                    width: page.width as u32,
                    height: page.height as u32,
                    bbox: Some(panel.bbox.clone()),
                });
            }
        }
    }
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let saved = read_set(&render_dir);
    let title = saved
        .as_ref()
        .map(|s| s.title.clone())
        .unwrap_or(series.name.chars().take(120).collect());
    let badge = saved
        .as_ref()
        .map(|s| s.badge.clone())
        .unwrap_or_else(|| format!("CHƯƠNG {}", chapter.number));
    let generated = saved.filter(|set| {
        set.source_ids
            .iter()
            .all(|id| sources.iter().any(|s| &s.id == id))
    });
    Ok(ThumbnailEditor {
        title,
        badge,
        sources,
        generated,
    })
}

pub async fn generate_chapter_thumbnails(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    title: &str,
    badge: &str,
    source_ids: &[String],
) -> Result<ThumbnailSet> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let badge = badge.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(
        !title.is_empty() && title.chars().count() <= 120,
        "Tiêu đề thumbnail cần từ 1–120 ký tự."
    );
    ensure!(
        badge.chars().count() <= 45,
        "Dòng phụ thumbnail tối đa 45 ký tự."
    );
    let editor = get_chapter_thumbnails(pool, ws, chapter_id).await?;
    ensure!(
        !editor.sources.is_empty(),
        "Chương chưa có ảnh truyện hợp lệ để tạo thumbnail."
    );
    ensure!(
        source_ids.len() <= 3
            && source_ids
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == source_ids.len(),
        "Chọn tối đa 3 khung khác nhau."
    );
    ensure!(
        source_ids
            .iter()
            .all(|id| editor.sources.iter().any(|s| &s.id == id)),
        "Khung đã chọn không thuộc nội dung được giữ lại của chương."
    );
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let version_dir = render_dir
        .join("thumbnails")
        .join(uuid::Uuid::new_v4().to_string());
    let python = resolve_worker_python()?;
    // Keep automatic scoring bounded for very long chapters, sampling across the entire chapter.
    let candidates: Vec<_> = if source_ids.is_empty() && editor.sources.len() > 300 {
        (0..300)
            .map(|i| editor.sources[i * editor.sources.len() / 300].clone())
            .collect()
    } else if !source_ids.is_empty() {
        editor
            .sources
            .iter()
            .filter(|s| source_ids.contains(&s.id))
            .cloned()
            .collect()
    } else {
        editor.sources.clone()
    };
    let params = serde_json::json!({"title": title, "badge": badge, "source_ids": source_ids, "sources": candidates, "output_dir": version_dir});
    let job = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::PublishYoutube,
            "youtube_thumbnails",
            &sha256_hex(params.to_string().as_bytes()),
        )
        .await?;
    let output = engine
        .execute_job(
            &job,
            chapter_id,
            PipelineStep::PublishYoutube,
            "youtube_thumbnails",
            ResourceKind::Cpu,
            |_| async {
                let work: Result<String> = async {
                    let mut worker = tokio::time::timeout(
                        Duration::from_secs(30),
                        WorkerClient::spawn(&python, &["-m", "comic_worker"]),
                    )
                    .await
                    .context("Khởi động worker thumbnail quá thời gian chờ.")??;
                    let response = tokio::time::timeout(
                        Duration::from_secs(180),
                        worker.call(WorkerRequest {
                            id: uuid::Uuid::new_v4().to_string(),
                            method: "compose_thumbnails".into(),
                            params: params.clone(),
                        }),
                    )
                    .await;
                    let _ = worker.shutdown().await;
                    let event = response.context("Tạo thumbnail quá thời gian chờ.")??;
                    let data = match event {
                        WorkerEvent::Result { ok: true, data, .. } => data,
                        WorkerEvent::Error { msg, .. } => return Err(anyhow!(msg)),
                        other => return Err(anyhow!("Phản hồi thumbnail không hợp lệ: {other:?}")),
                    };
                    let set = ThumbnailSet {
                        title: title.clone(),
                        badge: badge.clone(),
                        source_ids: serde_json::from_value(data["source_ids"].clone())?,
                        variants: serde_json::from_value(data["variants"].clone())?,
                        selected_variant: "triptych".into(),
                        primary_abs_path: render_dir.join("thumbnail.jpg").display().to_string(),
                    };
                    ensure!(
                        set.source_ids
                            .iter()
                            .all(|id| editor.sources.iter().any(|s| &s.id == id)),
                        "Worker trả ảnh nguồn không thuộc chương."
                    );
                    validate_set(&set, &render_dir)?;
                    save_selection(&render_dir, &set)?;
                    Ok(serde_json::to_string(&set)?)
                }
                .await;
                work.map_err(|error| JobError::Permanent(error.to_string()))
            },
        )
        .await
        .map_err(|error| anyhow!(error.to_string()))?;
    Ok(serde_json::from_str(&output)?)
}

fn save_selection(render_dir: &Path, set: &ThumbnailSet) -> Result<()> {
    validate_set(set, render_dir)?;
    let selected = set
        .variants
        .iter()
        .find(|v| v.id == set.selected_variant)
        .context("Không tìm thấy thumbnail đã chọn.")?;
    write_atomic(
        &render_dir.join("thumbnail.jpg"),
        &std::fs::read(&selected.abs_path)?,
    )?;
    write_atomic(
        &render_dir.join("thumbnails/manifest.json"),
        &serde_json::to_vec_pretty(set)?,
    )
}

pub async fn select_chapter_thumbnail(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    variant_id: &str,
) -> Result<ThumbnailSet> {
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let mut set =
        read_set(&render_dir).context("Chưa có bộ thumbnail hợp lệ. Hãy tạo ảnh trước.")?;
    ensure!(
        set.variants.iter().any(|v| v.id == variant_id),
        "Phương án thumbnail không hợp lệ."
    );
    set.selected_variant = variant_id.to_string();
    save_selection(&render_dir, &set)?;
    Ok(set)
}

pub async fn ensure_chapter_thumbnails(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<()> {
    let editor = get_chapter_thumbnails(pool, ws, chapter_id).await?;
    if let Some(set) = editor.generated {
        if !PathBuf::from(&set.primary_abs_path).is_file() {
            let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
            save_selection(&render_dir, &set)?;
        }
        return Ok(());
    }
    generate_chapter_thumbnails(
        pool,
        ws,
        engine,
        chapter_id,
        &editor.title,
        &editor.badge,
        &[],
    )
    .await?;
    Ok(())
}
