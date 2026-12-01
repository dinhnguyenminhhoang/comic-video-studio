use crate::db::{
    SqlitePool, get_chapter_by_id, get_series_by_id, list_pages, slugify, upsert_chapter,
};
use crate::models::ImportChapterResult;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow};
use image::ImageFormat;
use reqwest::Client;
use reqwest::header::{ACCEPT, REFERER, USER_AGENT};
use std::collections::HashSet;
use std::io::Cursor;
use std::sync::OnceLock;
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
    lower.contains("cf-challenge-running")
        || lower.contains("enable javascript and cookies to continue")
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

fn normalize_image_url(raw: &str, base: &Url, filter: Option<&str>) -> Option<String> {
    let url = base.join(&raw.trim().replace("&amp;", "&")).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let url = url.to_string();
    if looks_like_non_comic_asset(&url)
        || filter.is_some_and(|filter| !url.to_ascii_lowercase().contains(filter))
    {
        return None;
    }
    Some(url)
}

/// MangaReader puts the actual ordered pages in an inline JSON config instead of img tags.
/// Read only the literal JSON; never evaluate page JavaScript or follow unlock mechanisms.
fn reader_image_urls(html: &str, base: &Url, filter: Option<&str>) -> Option<Vec<String>> {
    static SCRIPTS: OnceLock<regex::Regex> = OnceLock::new();
    static CALL: OnceLock<regex::Regex> = OnceLock::new();
    let scripts = SCRIPTS
        .get_or_init(|| regex::Regex::new(r"(?is)<script\b[^>]*>(.*?)</script\s*>").unwrap());
    let call = CALL.get_or_init(|| regex::Regex::new(r"\bts_reader\s*\.\s*run\s*\(").unwrap());
    for script in scripts.captures_iter(html) {
        let body = &script[1];
        for marker in call.find_iter(body) {
            let Some(Ok(config)) = serde_json::Deserializer::from_str(&body[marker.end()..])
                .into_iter::<serde_json::Value>()
                .next()
            else {
                continue;
            };
            let Some(sources) = config.get("sources").and_then(serde_json::Value::as_array) else {
                continue;
            };
            if config.get("protected").and_then(serde_json::Value::as_bool) == Some(true) {
                return Some(Vec::new());
            }
            let default = config
                .get("defaultSource")
                .and_then(serde_json::Value::as_str);
            let mut servers = sources.iter().collect::<Vec<_>>();
            if let Some(default) = default {
                servers.sort_by_key(|server| {
                    server.get("source").and_then(serde_json::Value::as_str) != Some(default)
                });
            }
            for server in servers {
                let Some(images) = server.get("images").and_then(serde_json::Value::as_array)
                else {
                    continue;
                };
                let mut seen = HashSet::new();
                let urls = images
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .filter_map(|raw| normalize_image_url(raw, base, filter))
                    .filter(|url| seen.insert(url.clone()))
                    .collect::<Vec<_>>();
                if !urls.is_empty() {
                    return Some(urls);
                }
            }
            // A recognized reader with no usable pages must not import covers or advertisements.
            return Some(Vec::new());
        }
    }
    None
}

/// Extracts ordered comic pages from MangaReader JSON or ordinary HTML img tags.
/// Prefers lazy-loading attributes (`data-original`, `data-src`, `data-lazy-src`, `data-cdn`) over `src`.
pub fn extract_image_urls_from_html(
    html: &str,
    base_url: &Url,
    url_filter: Option<&str>,
) -> Vec<String> {
    let filter_lower = url_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    if let Some(urls) = reader_image_urls(html, base_url, filter_lower.as_deref()) {
        return urls;
    }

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
        let Some(abs) = normalize_image_url(&raw_url, base_url, filter_lower.as_deref()) else {
            continue;
        };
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
            let ext = if path_part.ends_with(".cbz") {
                "cbz"
            } else {
                "zip"
            };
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
        let final_url = resp.url().clone();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Single direct image URL
        if status.is_success() && content_type.starts_with("image/") {
            (final_url.to_string(), vec![final_url.to_string()])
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

            let extracted = extract_image_urls_from_html(&html, &final_url, url_filter);
            if extracted.is_empty() {
                return Err(anyhow!(
                    "Không tìm thấy ảnh truyện nào trong HTML trang này (có thể trang tải ảnh động bằng JavaScript hoặc bộ lọc URL quá hẹp)."
                ));
            }
            (final_url.to_string(), extracted)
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
        assert!(!is_antibot_challenge_html(
            200,
            "<html><body><img src='1.jpg'></body></html>"
        ));
    }

    #[test]
    fn extracts_mangareader_script_images_instead_of_surrounding_thumbnails() {
        let html = r#"
            <img src="/covers/another-series.jpg">
            <div id="readerarea"></div>
            <script>
              ts_reader.run({"sources":[{"source":"Server 1","images":[
                "https:\/\/cdn.example.com\/588\/0001.webp",
                "https:\/\/cdn.example.com\/588\/0002.webp"
              ]}],"defaultSource":"Server 1","protected":false});
            </script>
        "#;
        let urls = extract_image_urls_from_html(
            html,
            &Url::parse("https://reader.example/chapter-588/").unwrap(),
            None,
        );
        assert_eq!(
            urls,
            [
                "https://cdn.example.com/588/0001.webp",
                "https://cdn.example.com/588/0002.webp"
            ]
        );
    }

    #[test]
    fn reader_uses_default_server_deduplicates_and_applies_url_filter() {
        let html = r#"<script>ts_reader . run (
          {"defaultSource":"B","sources":[
            {"source":"A","images":["/old/one.jpg"]},
            {"source":"B","images":["../pages/002.webp?x=1&amp;q=90","//cdn.example/001.webp","../pages/002.webp?x=1&amp;q=90","file:///private.jpg","javascript:alert(1)"]}
          ]}); throw new Error("this must never run");</script>"#;
        let base = Url::parse("https://reader.example/read/588/").unwrap();
        assert_eq!(
            extract_image_urls_from_html(html, &base, None),
            [
                "https://reader.example/read/pages/002.webp?x=1&q=90",
                "https://cdn.example/001.webp",
            ]
        );
        assert_eq!(
            extract_image_urls_from_html(html, &base, Some("/PAGES/")),
            ["https://reader.example/read/pages/002.webp?x=1&q=90"]
        );
        assert!(extract_image_urls_from_html(html, &base, Some("no-match")).is_empty());
    }

    #[test]
    fn empty_or_protected_reader_never_falls_back_to_covers() {
        let base = Url::parse("https://reader.example/588/").unwrap();
        for config in [
            r#"{"sources":[{"images":[]}]}"#,
            r#"{"protected":true,"sources":[{"images":["/private/001.jpg"]}]}"#,
        ] {
            let html = format!(
                r#"<img src="/covers/cover.jpg"><script>ts_reader.run({config});</script>"#
            );
            assert!(extract_image_urls_from_html(&html, &base, None).is_empty());
        }
    }

    #[test]
    fn malformed_script_does_not_break_an_ordinary_static_reader() {
        let html =
            r#"<script>ts_reader.run(dynamic_config);</script><img data-src="/pages/001.png">"#;
        assert_eq!(
            extract_image_urls_from_html(
                html,
                &Url::parse("https://reader.example/588/").unwrap(),
                None
            ),
            ["https://reader.example/pages/001.png"]
        );
    }
}
