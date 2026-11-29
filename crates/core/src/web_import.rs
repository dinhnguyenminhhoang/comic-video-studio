use crate::db::{get_chapter_by_id, get_series_by_id, list_pages, slugify, upsert_chapter, SqlitePool};
use crate::models::ImportChapterResult;
use crate::workspace::{sha256_hex, write_atomic, Workspace};
use anyhow::{anyhow, Context, Result};
use image::ImageFormat;
use reqwest::header::{ACCEPT, REFERER, USER_AGENT};
use reqwest::Client;
use std::collections::HashSet;
use std::io::Cursor;
use std::time::Duration;
use url::Url;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const IGNORED_URL_KEYWORDS: &[&str] = &[
    "logo",
    "avatar",
    "favicon",
    "/icon",
    "icons/",
    "sprite",
    "emoji",
    "gravatar",
    "banner",
    "/ads/",
    "/ad/",
    "doubleclick",
    "googlesyndication",
    "facebook.com/tr",
    "pixel",
    "loader",
    "loading",
    "spinner",
    "placeholder",
    "comment",
    "badge",
    "button",
];

pub(crate) fn build_http_client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()?)
}

/// Detects anti-bot / CAPTCHA challenge pages so we report a clear message without bypassing them.
pub fn is_antibot_challenge_html(status: u16, body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    if matches!(status, 403 | 429 | 503)
        && (lower.contains("cf-turnstile")
            || lower.contains("challenges.cloudflare.com")
            || lower.contains("just a moment...")
            || lower.contains("verify you are human")
            || lower.contains("hcaptcha")
            || lower.contains("recaptcha"))
    {
        return true;
    }
    lower.contains("cf-challenge-running") || lower.contains("enable javascript and cookies to continue")
}

fn looks_like_non_comic_asset(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return true;
    }
    let path_part = lower.split('?').next().unwrap_or(&lower);
    if path_part.ends_with(".svg") || path_part.ends_with(".ico") || path_part.ends_with(".gif") {
        return true;
    }
    IGNORED_URL_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// Extracts an HTML attribute value (case-insensitive) from a raw `<img ...>` tag string.
pub(crate) fn extract_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut search_from = 0usize;

    while let Some(rel_pos) = lower[search_from..].find(&needle) {
        let abs_pos = search_from + rel_pos;
        // Ensure attribute boundary (preceded by whitespace)
        if abs_pos > 0 {
            let prev = lower.as_bytes()[abs_pos - 1];
            if !prev.is_ascii_whitespace() {
                search_from = abs_pos + needle.len();
                continue;
            }
        }
        let val_start = abs_pos + needle.len();
        let rest = tag[val_start..].trim_start();
        if let Some(first) = rest.chars().next() {
            if first == '"' || first == '\'' {
                let inner = &rest[1..];
                if let Some(end) = inner.find(first) {
                    let val = inner[..end].trim().replace("&amp;", "&");
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
            } else {
                let end = rest
                    .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                    .unwrap_or(rest.len());
                let val = rest[..end].trim().replace("&amp;", "&");
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
        search_from = val_start;
    }
    None
}

/// Extracts candidate comic page image URLs from raw HTML in document reading order.
/// Prefers lazy-loading attributes (`data-original`, `data-src`, `data-lazy-src`, `data-cdn`) over `src`.
pub fn extract_image_urls_from_html(
    html: &str,
    base_url: &Url,
    url_filter: Option<&str>,
) -> Vec<String> {
    let filter_lower = url_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    let lower_html = html.to_ascii_lowercase();
    let mut cursor = 0usize;

    while let Some(rel_idx) = lower_html[cursor..].find("<img") {
        let start = cursor + rel_idx;
        let Some(rel_end) = lower_html[start..].find('>') else {
            break;
        };
        let end = start + rel_end + 1;
        let tag = &html[start..end];
        cursor = end;

        // Check lazy-load attributes first since comic readers often put placeholders in `src`
        let candidate = extract_attr(tag, "data-original")
            .or_else(|| extract_attr(tag, "data-src"))
            .or_else(|| extract_attr(tag, "data-lazy-src"))
            .or_else(|| extract_attr(tag, "data-cdn"))
            .or_else(|| extract_attr(tag, "data-url"))
            .or_else(|| extract_attr(tag, "src"));

        let Some(raw_url) = candidate else {
            continue;
        };
        let normalized = if raw_url.starts_with("//") {
            format!("{}:{}", base_url.scheme(), raw_url)
        } else {
            raw_url
        };
        let Ok(resolved) = base_url.join(&normalized) else {
            continue;
        };
        let abs = resolved.to_string();

        if looks_like_non_comic_asset(&abs) {
            continue;
        }
        if let Some(ref flt) = filter_lower {
            if !abs.to_ascii_lowercase().contains(flt) {
                continue;
            }
        }
        if seen.insert(abs.clone()) {
            urls.push(abs);
        }
    }

    urls
}

pub(crate) struct FetchedPage {
    pub status: u16,
    /// Address after redirects.
    pub url: Url,
    pub html: String,
}

/// Fetches a web page, rejecting anti-bot challenges. Other HTTP statuses are left to the caller.
pub(crate) async fn fetch_page(client: &Client, url: &Url) -> Result<FetchedPage> {
    let resp = client
        .get(url.clone())
        .header(USER_AGENT, BROWSER_UA)
        .header(ACCEPT, "text/html,application/xhtml+xml,*/*;q=0.8")
        .send()
        .await
        .with_context(|| format!("Không kết nối được tới {url}"))?;
    let status = resp.status().as_u16();
    let final_url = resp.url().clone();
    let html = resp
        .text()
        .await
        .with_context(|| format!("Không đọc được nội dung {url}"))?;
    if is_antibot_challenge_html(status, &html) {
        return Err(anyhow!(
            "Trang web đang bật bảo vệ chống bot / CAPTCHA (HTTP {status})."
        ));
    }
    Ok(FetchedPage {
        status,
        url: final_url,
        html,
    })
}

/// Imports a chapter directly from:
/// - A chapter webpage URL (auto-extracts comic `<img>` URLs in reading order)
/// - Multiple direct image URLs (one per line)
/// - A direct `.zip` / `.cbz` download URL
pub async fn import_chapter_from_url(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    chapter_number: &str,
    chapter_title: &str,
    raw_input: &str,
    url_filter: Option<&str>,
    min_dimension: u32,
) -> Result<ImportChapterResult> {
    let series = get_series_by_id(pool, series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {series_id}"))?;

    let lines: Vec<String> = raw_input
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if lines.is_empty() {
        return Err(anyhow!("Vui lòng nhập ít nhất 1 đường dẫn URL hợp lệ."));
    }

    let client = build_http_client()?;

    // Case 1: Direct .zip / .cbz URL
    if lines.len() == 1 {
        let lower_u = lines[0].to_ascii_lowercase();
        let path_part = lower_u.split('?').next().unwrap_or(&lower_u);
        if path_part.ends_with(".zip") || path_part.ends_with(".cbz") {
            let parsed = Url::parse(&lines[0]).context("URL không hợp lệ")?;
            let resp = client
                .get(parsed.clone())
                .header(USER_AGENT, BROWSER_UA)
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(anyhow!(
                    "Không tải được file archive (HTTP {}).",
                    resp.status().as_u16()
                ));
            }
            let bytes = resp.bytes().await?;
            let ext = if path_part.ends_with(".cbz") { "cbz" } else { "zip" };
            let tmp_archive = ws
                .cache_dir()
                .join(format!("download_{}.{ext}", uuid::Uuid::new_v4()));
            write_atomic(&tmp_archive, &bytes)?;
            let res = crate::importer::import_chapter(
                pool,
                ws,
                series_id,
                chapter_number,
                chapter_title,
                &tmp_archive,
            )
            .await;
            let _ = std::fs::remove_file(&tmp_archive);
            return res;
        }
    }

    // Case 2: Multiple direct image URLs OR single webpage URL
    let (referer_url, image_urls): (String, Vec<String>) = if lines.len() > 1 {
        let first = Url::parse(&lines[0]).context("URL đầu tiên không hợp lệ")?;
        let origin = format!("{}://{}/", first.scheme(), first.host_str().unwrap_or(""));
        (origin, lines.clone())
    } else {
        let page_url = Url::parse(&lines[0]).context("URL trang truyện không hợp lệ")?;
        let resp = client
            .get(page_url.clone())
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "text/html,application/xhtml+xml,image/*,*/*;q=0.8")
            .send()
            .await
            .with_context(|| format!("Không kết nối được tới {}", page_url))?;

        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Single direct image URL
        if status.is_success() && content_type.starts_with("image/") {
            (page_url.to_string(), vec![page_url.to_string()])
        } else {
            let html = resp.text().await.unwrap_or_default();
            if is_antibot_challenge_html(status.as_u16(), &html) {
                return Err(anyhow!(
                    "Trang web này đang bật bảo vệ chống bot / CAPTCHA (HTTP {}). Hãy tải ảnh hoặc file .zip/.cbz từ trình duyệt rồi nhập bằng tab 'Từ máy'.",
                    status.as_u16()
                ));
            }
            if !status.is_success() {
                return Err(anyhow!(
                    "Không mở được trang truyện (HTTP {}). Kiểm tra lại link hoặc quyền truy cập.",
                    status.as_u16()
                ));
            }

            let extracted = extract_image_urls_from_html(&html, &page_url, url_filter);
            if extracted.is_empty() {
                return Err(anyhow!(
                    "Không tìm thấy ảnh truyện nào trong HTML trang này (có thể trang tải ảnh động bằng JavaScript hoặc bộ lọc URL quá hẹp)."
                ));
            }
            (page_url.to_string(), extracted)
        }
    };

    let chapter = upsert_chapter(pool, &series.id, chapter_number, chapter_title).await?;
    let chapter_slug = slugify(chapter_number);
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &chapter_slug)?;

    let existing_pages = list_pages(pool, &chapter.id, ws.root()).await?;
    let mut seen_hashes: HashSet<String> = existing_pages.iter().map(|p| p.hash.clone()).collect();
    let mut next_idx: i64 = existing_pages.iter().map(|p| p.idx + 1).max().unwrap_or(0);

    let mut imported_count = 0usize;
    let mut skipped_duplicates = 0usize;
    let mut failed_downloads = 0usize;
    let min_dim = min_dimension.max(64);

    for img_url in &image_urls {
        let Ok(resp) = client
            .get(img_url)
            .header(USER_AGENT, BROWSER_UA)
            .header(REFERER, &referer_url)
            .header(ACCEPT, "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
            .send()
            .await
        else {
            failed_downloads += 1;
            continue;
        };

        if !resp.status().is_success() {
            // A 4xx image is usually a dead decoration; 429 and 5xx can succeed later.
            if resp.status().is_server_error() || resp.status().as_u16() == 429 {
                failed_downloads += 1;
            }
            continue;
        }
        let Ok(bytes) = resp.bytes().await else {
            failed_downloads += 1;
            continue;
        };
        if bytes.len() < 1024 {
            continue;
        }

        let hash = sha256_hex(&bytes);
        if seen_hashes.contains(&hash) {
            skipped_duplicates += 1;
            continue;
        }

        let Ok(decoded) = image::load_from_memory(&bytes) else {
            continue;
        };
        let width = decoded.width();
        let height = decoded.height();
        if width < min_dim || height < min_dim {
            continue;
        }

        let mut png_bytes = Cursor::new(Vec::new());
        if decoded.write_to(&mut png_bytes, ImageFormat::Png).is_err() {
            continue;
        }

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
        .bind(width as i64)
        .bind(height as i64)
        .execute(pool)
        .await?;

        seen_hashes.insert(hash);
        next_idx += 1;
        imported_count += 1;
    }

    if imported_count == 0 && skipped_duplicates == 0 {
        return Err(anyhow!(
            "Đã tìm thấy {} thẻ ảnh nhưng không tải được trang truyện hợp lệ nào (kích thước tối thiểu {}×{} px). Thử giảm ngưỡng kích thước hoặc kiểm tra bộ lọc URL.",
            image_urls.len(),
            min_dim,
            min_dim
        ));
    }

    let job_id = uuid::Uuid::new_v4().to_string();
    let batch_hash = sha256_hex(raw_input.as_bytes());
    sqlx::query(
        r#"
        INSERT INTO jobs (id, chapter_id, step, item_key, status, attempts, input_hash, output_ref, started_at, finished_at)
        VALUES (?, ?, 'import', 'web_url', 'succeeded', 1, ?, ?, datetime('now'), datetime('now'))
        "#,
    )
    .bind(&job_id)
    .bind(&chapter.id)
    .bind(&batch_hash)
    .bind(format!("url_imported:{imported_count},skipped:{skipped_duplicates}"))
    .execute(pool)
    .await?;

    let updated_chapter = get_chapter_by_id(pool, &chapter.id)
        .await?
        .unwrap_or(chapter);
    let pages = list_pages(pool, &updated_chapter.id, ws.root()).await?;

    Ok(ImportChapterResult {
        chapter: updated_chapter,
        imported_count,
        skipped_duplicates,
        failed_downloads,
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_lazy_loaded_comic_images_and_filters_ui_assets() {
        let html = r#"
            <html><body>
              <img src="/static/logo.png" />
              <img src="/loading.gif" data-original="https://cdn.example.com/ch1/001.jpg" />
              <img data-src="//cdn.example.com/ch1/002.webp" src="placeholder.png" />
              <img src="/uploads/ch1/003.png?v=1&amp;q=90" />
              <img src="/icons/avatar_user.png" />
            </body></html>
        "#;
        let base = Url::parse("https://reader.example.com/series/ch-1").unwrap();
        let urls = extract_image_urls_from_html(html, &base, None);
        assert_eq!(
            urls,
            vec![
                "https://cdn.example.com/ch1/001.jpg",
                "https://cdn.example.com/ch1/002.webp",
                "https://reader.example.com/uploads/ch1/003.png?v=1&q=90",
            ]
        );
    }

    #[test]
    fn detects_cloudflare_turnstile_challenge() {
        assert!(is_antibot_challenge_html(
            403,
            "<title>Just a moment...</title><div class='cf-turnstile'></div>"
        ));
        assert!(!is_antibot_challenge_html(200, "<html><body><img src='1.jpg'></body></html>"));
    }
}
