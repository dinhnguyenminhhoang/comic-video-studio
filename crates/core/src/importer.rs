use crate::db::{get_chapter_by_id, get_series_by_id, list_pages, upsert_chapter};
use crate::models::{
    BatchImportChapterOutcome, BatchImportResult, BatchLocalChapterInput, DiscoveredLocalChapter,
    ImportChapterResult,
};
use crate::workspace::{sha256_hex, write_atomic, Workspace};
use anyhow::{anyhow, Context, Result};
use image::ImageFormat;
use sqlx::SqlitePool;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::Path;
use zip::ZipArchive;

/// Natural string comparator (`page_2.jpg` < `page_10.jpg`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();

    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ac), Some(&bc)) if ac.is_ascii_digit() && bc.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        an.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut bn = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        bn.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }

                let a_trim = an.trim_start_matches('0');
                let b_trim = bn.trim_start_matches('0');
                let ord = a_trim
                    .len()
                    .cmp(&b_trim.len())
                    .then_with(|| a_trim.cmp(b_trim))
                    .then_with(|| an.len().cmp(&bn.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(&ac), Some(&bc)) => {
                let ord = ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn is_supported_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("__macosx/") || lower.starts_with('.') {
        return false;
    }
    let file_name = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if file_name.starts_with('.') {
        return false;
    }
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
}

struct RawPageInput {
    name: String,
    bytes: Vec<u8>,
}

fn collect_inputs(source_path: &Path) -> Result<Vec<RawPageInput>> {
    if source_path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(source_path)
            .with_context(|| format!("Cannot read directory: {}", source_path.display()))?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .map(is_supported_image_name)
                    .unwrap_or(false)
            })
            .collect();

        entries.sort_by(|a, b| {
            natural_cmp(
                &a.file_name().to_string_lossy(),
                &b.file_name().to_string_lossy(),
            )
        });

        let mut pages = Vec::with_capacity(entries.len());
        for entry in entries {
            let bytes = fs::read(entry.path())?;
            pages.push(RawPageInput {
                name: entry.file_name().to_string_lossy().to_string(),
                bytes,
            });
        }
        Ok(pages)
    } else if source_path.is_file() {
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "zip" && ext != "cbz" {
            return Err(anyhow!(
                "Unsupported archive format '.{ext}'. Expected a folder, .zip, or .cbz."
            ));
        }

        let file = File::open(source_path)
            .with_context(|| format!("Cannot open archive: {}", source_path.display()))?;
        let mut archive = ZipArchive::new(file)?;
        let mut names = Vec::new();
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            if !entry.is_dir() && is_supported_image_name(entry.name()) {
                names.push((i, entry.name().to_string()));
            }
        }
        names.sort_by(|a, b| natural_cmp(&a.1, &b.1));

        let mut pages = Vec::with_capacity(names.len());
        for (idx, name) in names {
            let mut entry = archive.by_index(idx)?;
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            pages.push(RawPageInput { name, bytes });
        }
        Ok(pages)
    } else {
        Err(anyhow!("Source path does not exist: {}", source_path.display()))
    }
}

/// Imports a comic chapter from a folder, `.zip`, or `.cbz` archive:
/// - Natural-sorts image files (JPG/PNG/WebP)
/// - Normalizes to PNG under `series/<slug>/chapters/<number>/pages/0001.png`
/// - Computes SHA-256 hash and skips duplicate pages already imported for the chapter
/// - Records `pages` rows and a completed `import` job in SQLite
pub async fn import_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    chapter_number: &str,
    chapter_title: &str,
    source_path: &Path,
) -> Result<ImportChapterResult> {
    let series = get_series_by_id(pool, series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {series_id}"))?;

    let raw_inputs = collect_inputs(source_path)?;
    if raw_inputs.is_empty() {
        return Err(anyhow!(
            "No supported images (JPG/PNG/WebP) found in {}",
            source_path.display()
        ));
    }

    let chapter = upsert_chapter(pool, &series.id, chapter_number, chapter_title).await?;
    let chapter_slug = crate::db::slugify(chapter_number);
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &chapter_slug)?;

    // Copy archive into source/ for traceability without modifying original
    if source_path.is_file() {
        if let Some(fname) = source_path.file_name() {
            let dest = chapter_dir.join("source").join(fname);
            if !dest.exists() {
                let _ = fs::copy(source_path, dest);
            }
        }
    }

    let existing_pages = list_pages(pool, &chapter.id, ws.root()).await?;
    let mut seen_hashes: HashSet<String> = existing_pages.iter().map(|p| p.hash.clone()).collect();
    let mut next_idx: i64 = existing_pages.iter().map(|p| p.idx + 1).max().unwrap_or(0);

    let mut imported_count = 0usize;
    let mut skipped_duplicates = 0usize;

    for raw in raw_inputs {
        let hash = sha256_hex(&raw.bytes);
        if seen_hashes.contains(&hash) {
            skipped_duplicates += 1;
            continue;
        }

        let decoded = image::load_from_memory(&raw.bytes)
            .with_context(|| format!("Failed to decode image '{}'", raw.name))?;
        let width = decoded.width() as i64;
        let height = decoded.height() as i64;

        let mut png_bytes = Cursor::new(Vec::new());
        decoded
            .write_to(&mut png_bytes, ImageFormat::Png)
            .with_context(|| format!("Failed to encode '{}' as PNG", raw.name))?;

        let file_name = format!("{:04}.png", next_idx + 1);
        let abs_page_path = chapter_dir.join("pages").join(&file_name);
        write_atomic(&abs_page_path, png_bytes.get_ref())?;

        let rel_path = abs_page_path
            .strip_prefix(ws.root())
            .unwrap_or(&abs_page_path)
            .to_string_lossy()
            .replace('\\', "/");

        let page_id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO pages (id, chapter_id, idx, file, hash, width, height)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&page_id)
        .bind(&chapter.id)
        .bind(next_idx)
        .bind(&rel_path)
        .bind(&hash)
        .bind(width)
        .bind(height)
        .execute(pool)
        .await?;

        seen_hashes.insert(hash);
        next_idx += 1;
        imported_count += 1;
    }

    let job_id = uuid::Uuid::new_v4().to_string();
    let batch_hash = sha256_hex(source_path.to_string_lossy().as_bytes());
    sqlx::query(
        r#"
        INSERT INTO jobs (id, chapter_id, step, item_key, status, attempts, input_hash, output_ref, started_at, finished_at)
        VALUES (?, ?, 'import', 'chapter', 'succeeded', 1, ?, ?, datetime('now'), datetime('now'))
        "#,
    )
    .bind(&job_id)
    .bind(&chapter.id)
    .bind(&batch_hash)
    .bind(format!("imported:{imported_count},skipped:{skipped_duplicates}"))
    .execute(pool)
    .await?;

    if imported_count > 0 {
        let _ = crate::image_ops::apply_series_auto_crop(pool, ws, &series.id, &chapter.id).await;
    }

    let updated_chapter = get_chapter_by_id(pool, &chapter.id)
        .await?
        .unwrap_or(chapter);
    let pages = list_pages(pool, &updated_chapter.id, ws.root()).await?;

    Ok(ImportChapterResult {
        chapter: updated_chapter,
        imported_count,
        skipped_duplicates,
        failed_downloads: 0,
        pages,
    })
}

fn count_images_in_source(source_path: &Path) -> usize {
    if source_path.is_dir() {
        fs::read_dir(source_path)
            .ok()
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.path().is_file())
                    .filter(|e| {
                        e.file_name()
                            .to_str()
                            .map(is_supported_image_name)
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0)
    } else if source_path.is_file() {
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "zip" && ext != "cbz" {
            return 0;
        }
        let Ok(file) = File::open(source_path) else {
            return 0;
        };
        let Ok(mut archive) = ZipArchive::new(file) else {
            return 0;
        };
        let mut count = 0usize;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i)
                && !entry.is_dir()
                && is_supported_image_name(entry.name())
            {
                count += 1;
            }
        }
        count
    } else {
        0
    }
}

fn infer_chapter_number_from_name(name: &str, fallback_idx: usize) -> String {
    static KEYWORD_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static NUM_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();

    let stem = name
        .strip_suffix(".zip")
        .or_else(|| name.strip_suffix(".ZIP"))
        .or_else(|| name.strip_suffix(".cbz"))
        .or_else(|| name.strip_suffix(".CBZ"))
        .unwrap_or(name)
        .trim();

    let kw = KEYWORD_RE.get_or_init(|| {
        regex::Regex::new(r"(?i)(?:chapter|chương|chuong|chap|episode|ep|ch)[._\-\s#]*(\d{1,5}(?:\.\d{1,2})?)")
            .unwrap()
    });
    if let Some(cap) = kw.captures(stem) {
        let raw = &cap[1];
        if let Ok(v) = raw.parse::<f64>() {
            return crate::trigger::format_chapter_number(v);
        }
        return raw.to_string();
    }

    let num_re = NUM_RE.get_or_init(|| regex::Regex::new(r"\d{1,5}(?:\.\d{1,2})?").unwrap());
    if let Some(m) = num_re.find_iter(stem).last()
        && let Ok(v) = m.as_str().parse::<f64>()
    {
        return crate::trigger::format_chapter_number(v);
    }

    (fallback_idx + 1).to_string()
}

/// Scans a parent folder containing multiple chapter subfolders or `.zip`/`.cbz` archives.
pub fn discover_local_batch_chapters(parent_dir: &Path) -> Result<Vec<DiscoveredLocalChapter>> {
    anyhow::ensure!(
        parent_dir.is_dir(),
        "Đường dẫn không phải là thư mục: {}",
        parent_dir.display()
    );
    let mut entries: Vec<_> = fs::read_dir(parent_dir)
        .with_context(|| format!("Không đọc được thư mục {}", parent_dir.display()))?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by(|a, b| {
        natural_cmp(
            &a.file_name().to_string_lossy(),
            &b.file_name().to_string_lossy(),
        )
    });

    let mut out = Vec::new();
    for entry in entries {
        let p = entry.path();
        let image_count = count_images_in_source(&p);
        if image_count == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let number = infer_chapter_number_from_name(&name, out.len());
        out.push(DiscoveredLocalChapter {
            number,
            name,
            path: p.display().to_string(),
            image_count,
        });
    }
    anyhow::ensure!(
        !out.is_empty(),
        "Không tìm thấy thư mục con hoặc file .zip/.cbz chứa ảnh nào trong thư mục đã chọn."
    );
    Ok(out)
}

pub async fn batch_import_local_chapters(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    items: &[BatchLocalChapterInput],
) -> Result<BatchImportResult> {
    anyhow::ensure!(!items.is_empty(), "Chưa chọn chương nào để nhập hàng loạt.");
    let mut outcomes = Vec::with_capacity(items.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    for item in items {
        let num = item.number.trim();
        if num.is_empty() {
            failed += 1;
            outcomes.push(BatchImportChapterOutcome {
                number: "(trống)".into(),
                ok: false,
                page_count: 0,
                error: Some("Chưa nhập số chương.".into()),
            });
            continue;
        }
        match import_chapter(pool, ws, series_id, num, "", Path::new(&item.path)).await {
            Ok(res) => {
                succeeded += 1;
                outcomes.push(BatchImportChapterOutcome {
                    number: res.chapter.number,
                    ok: true,
                    page_count: res.pages.len(),
                    error: None,
                });
            }
            Err(err) => {
                failed += 1;
                outcomes.push(BatchImportChapterOutcome {
                    number: num.to_string(),
                    ok: false,
                    page_count: 0,
                    error: Some(format!("{err:#}")),
                });
            }
        }
    }

    Ok(BatchImportResult {
        succeeded,
        failed,
        items: outcomes,
    })
}
