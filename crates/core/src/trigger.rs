//! Scheduled discovery and download of new chapters for a series.
use crate::Workspace;
use crate::automation::{SOURCE_TRIGGER, insert_run};
use crate::compilation::{self, SeriesGrouping};
use crate::db::{self, SqlitePool, slugify};
use crate::models::*;
use crate::secrets::redact_secrets;
use crate::web_import::{
    build_http_client, extract_attr, extract_image_urls_from_html, fetch_page,
    import_chapter_from_url,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use regex::Regex;
use reqwest::Client;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const NUMBER_PLACEHOLDER: &str = "{n}";
const MIN_INTERVAL_MINUTES: u32 = 5;
const MAX_INTERVAL_MINUTES: u32 = 7 * 24 * 60;
/// Chapter numbers are compared with this tolerance (they have at most two decimals).
const EPSILON: f64 = 0.0001;
const DOWNLOAD_PAUSE: Duration = Duration::from_millis(1500);

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("built-in pattern must compile")
}

static ANCHOR: LazyLock<Regex> = LazyLock::new(|| regex(r"(?is)(<a\s[^>]*>)(.*?)</a>"));
static HIDDEN_HTML: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?is)<!--.*?-->|<script\b.*?</script>|<style\b.*?</style>"));
static TAG: LazyLock<Regex> = LazyLock::new(|| regex(r"<[^>]*>"));
static ENTITY: LazyLock<Regex> = LazyLock::new(|| regex(r"&#(x[0-9a-fA-F]+|[0-9]+);"));
static TEXT_NUMBER: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        regex(
            r"(?i)\b(?:chapter|chapitre|chương|chuong|chap|episode|ep|ch)\.?\s*#?\s*(\d{1,5}(?:\.\d{1,2})?)",
        ),
        regex(r"第\s*(\d{1,5}(?:\.\d{1,2})?)\s*[话話章回]"),
        regex(r"(\d{1,5}(?:\.\d{1,2})?)\s*[화話话]"),
    ]
});
static QUERY_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)[?&](?:chapter|chap|chapter_no|episode_no|ep)=(\d{1,5}(?:\.\d{1,2})?)(?:&|$)")
});
/// `chapter-12`, `chap_12.5`, `chuong-12-5` (a single digit after a dash is a decimal part).
static PATH_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)(?:^|[/_.-])(?:chapter|chapitre|chuong|chap|episode|ep|ch)[/_-]?(\d{1,5})(?:(?:\.(\d{1,2})|[_-](\d))(?:$|[/_.-])|$|[^0-9])",
    )
});
static BARE_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(\d{1,5}(?:\.\d{1,2})?)(?:\.html?)?/?$"));
/// File extension and numeric database ID that chapter links often drop.
static SLUG_SUFFIX: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)(?:[.-]\d{3,})?(?:\.html?)?$"));
static FIRST_NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"\d+(?:\.\d+)?"));

#[derive(Debug, Clone, PartialEq)]
pub struct ChapterLink {
    pub number: f64,
    pub url: String,
}

pub fn format_chapter_number(number: f64) -> String {
    let text = format!("{number:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn decode_entities(text: &str) -> String {
    ENTITY
        .replace_all(text, |c: &regex::Captures| {
            let code = &c[1];
            let value = match code.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => code.parse().ok(),
            };
            value
                .and_then(char::from_u32)
                .map(String::from)
                .unwrap_or_default()
        })
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn number_from_link(text: &str, url: &Url, series_url: &Url) -> Option<f64> {
    let parse = |value: &str| value.parse::<f64>().ok();
    if let Some(found) = TEXT_NUMBER.iter().find_map(|re| re.captures(text)) {
        return parse(&found[1]);
    }
    if let Some(query) = url.query()
        && let Some(found) = QUERY_NUMBER.captures(&format!("?{query}"))
    {
        return parse(&found[1]);
    }
    if let Some(found) = PATH_NUMBER.captures_iter(url.path()).last() {
        return match found.get(2).or_else(|| found.get(3)) {
            Some(decimal) => parse(&format!("{}.{}", &found[1], decimal.as_str())),
            None => parse(&found[1]),
        };
    }
    // `/series-name/12` has no keyword; accept it only directly below the series page.
    // Chapter paths often drop the series page's ID and extension, as the slug match allows.
    let base = series_url.path().trim_end_matches('/');
    let short = SLUG_SUFFIX.replace(base, "");
    let rest = [base, short.as_ref()]
        .into_iter()
        .find_map(|prefix| url.path().strip_prefix(prefix)?.strip_prefix('/'))?;
    BARE_NUMBER.captures(rest).and_then(|c| parse(&c[1]))
}

/// Chapter links of one series found on its page, ordered by chapter number.
///
/// Reader sites link to other series in side bars, so a link counts only when it contains
/// `link_filter`, or (without a filter) is on the same host and contains the series slug.
pub fn extract_chapter_links(html: &str, series_url: &Url, link_filter: &str) -> Vec<ChapterLink> {
    let filter = link_filter.trim().to_lowercase();
    let slug = series_url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|s| !s.is_empty()))
        .map(|last| SLUG_SUFFIX.replace(&last.to_lowercase(), "").into_owned())
        .unwrap_or_default();
    let visible = HIDDEN_HTML.replace_all(html, " ");
    let mut found = BTreeMap::new();

    for anchor in ANCHOR.captures_iter(&visible) {
        let Some(href) = extract_attr(&anchor[1], "href") else {
            continue;
        };
        let Ok(mut url) = series_url.join(&href) else {
            continue;
        };
        url.set_fragment(None);
        if !matches!(url.scheme(), "http" | "https") || url == *series_url {
            continue;
        }
        let lower = url.as_str().to_lowercase();
        let belongs = if filter.is_empty() {
            !slug.is_empty() && url.host_str() == series_url.host_str() && lower.contains(&slug)
        } else {
            lower.contains(&filter)
        };
        if !belongs {
            continue;
        }
        let text = decode_entities(&TAG.replace_all(&anchor[2], " "));
        let Some(number) = number_from_link(&text, &url, series_url) else {
            continue;
        };
        // Keyed in hundredths so that the first link of each chapter wins.
        found
            .entry((number * 100.0).round() as i64)
            .or_insert_with(|| ChapterLink {
                number,
                url: url.to_string(),
            });
    }
    found.into_values().collect()
}

fn trigger_from_row(row: &SqliteRow) -> SeriesTrigger {
    SeriesTrigger {
        config: SeriesTriggerConfig {
            series_id: row.get("series_id"),
            enabled: row.get::<i64, _>("enabled") != 0,
            mode: TriggerMode::from_db(&row.get::<String, _>("mode")),
            source_url: row.get("source_url"),
            link_filter: row.get("link_filter"),
            image_filter: row.get("image_filter"),
            min_dimension: row.get("min_dimension"),
            min_pages: row.get("min_pages"),
            interval_minutes: row.get("interval_minutes"),
            max_per_check: row.get("max_per_check"),
            auto_produce: row.get::<i64, _>("auto_produce") != 0,
            last_chapter: row.get("last_chapter"),
        },
        last_checked_at: row.get("last_checked_at"),
        next_check_at: row.get("next_check_at"),
        last_result: row.get("last_result"),
        last_error: row.get("last_error"),
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub async fn get_trigger(pool: &SqlitePool, series_id: &str) -> Result<Option<SeriesTrigger>> {
    let row = sqlx::query("SELECT * FROM series_triggers WHERE series_id = ?")
        .bind(series_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(trigger_from_row))
}

pub(crate) fn validate_config(config: &SeriesTriggerConfig) -> Result<()> {
    let source = config.source_url.trim();
    ensure!(
        !source.contains(char::is_whitespace),
        "Chỉ nhập một đường dẫn."
    );
    let sample = match config.mode {
        TriggerMode::Template => {
            ensure!(
                source.contains(NUMBER_PLACEHOLDER),
                "Mẫu link phải chứa {{n}} ở vị trí số chương."
            );
            source.replace(NUMBER_PLACEHOLDER, "1")
        }
        TriggerMode::List => source.to_string(),
    };
    let url = Url::parse(&sample).context("Đường dẫn không hợp lệ.")?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "Đường dẫn phải bắt đầu bằng http:// hoặc https://."
    );
    ensure!(
        (MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&config.interval_minutes),
        "Chu kỳ kiểm tra phải từ {MIN_INTERVAL_MINUTES} phút đến 7 ngày."
    );
    ensure!(
        (1..=10).contains(&config.max_per_check),
        "Số chương tải mỗi lần phải từ 1 đến 10."
    );
    ensure!(
        (64..=2000).contains(&config.min_dimension),
        "Kích thước ảnh tối thiểu phải từ 64 đến 2000 px."
    );
    ensure!(
        (1..=50).contains(&config.min_pages),
        "Số trang tối thiểu phải từ 1 đến 50."
    );
    ensure!(
        config
            .last_chapter
            .is_none_or(|n| n.is_finite() && n >= 0.0),
        "Số chương bắt đầu không hợp lệ."
    );
    Ok(())
}

/// Saves the settings; an enabled trigger is checked at the next scheduler tick.
pub async fn save_trigger(
    pool: &SqlitePool,
    config: &SeriesTriggerConfig,
) -> Result<SeriesTrigger> {
    validate_config(config)?;
    db::get_series_by_id(pool, &config.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let next_check = config.enabled.then(unix_now);
    sqlx::query("INSERT INTO series_triggers (series_id, enabled, mode, source_url, link_filter, image_filter, min_dimension, min_pages, interval_minutes, max_per_check, auto_produce, last_chapter, next_check_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(series_id) DO UPDATE SET enabled = excluded.enabled, mode = excluded.mode, source_url = excluded.source_url, link_filter = excluded.link_filter, image_filter = excluded.image_filter, min_dimension = excluded.min_dimension, min_pages = excluded.min_pages, interval_minutes = excluded.interval_minutes, max_per_check = excluded.max_per_check, auto_produce = excluded.auto_produce, last_chapter = excluded.last_chapter, next_check_at = excluded.next_check_at, last_error = NULL")
        .bind(&config.series_id)
        .bind(config.enabled)
        .bind(config.mode.as_str())
        .bind(config.source_url.trim())
        .bind(config.link_filter.trim())
        .bind(config.image_filter.trim())
        .bind(config.min_dimension)
        .bind(config.min_pages)
        .bind(config.interval_minutes)
        .bind(config.max_per_check)
        .bind(config.auto_produce)
        .bind(config.last_chapter)
        .bind(next_check)
        .execute(pool)
        .await?;
    get_trigger(pool, &config.series_id)
        .await?
        .context("Không lưu được cài đặt theo dõi.")
}

/// Stops following a series. Downloaded chapters are kept.
pub async fn delete_trigger(pool: &SqlitePool, series_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM series_grouping WHERE series_id = ?")
        .bind(series_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM series_triggers WHERE series_id = ?")
        .bind(series_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Enabled series whose next check time has passed.
pub async fn due_series(pool: &SqlitePool) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT series_id FROM series_triggers WHERE enabled = 1 AND COALESCE(next_check_at, 0) <= ? ORDER BY next_check_at")
        .bind(unix_now())
        .fetch_all(pool)
        .await?)
}

pub(crate) fn chapter_value(number: &str) -> Option<f64> {
    FIRST_NUMBER.find(number)?.as_str().parse().ok()
}

/// The series' existing chapter with this number, if any; one that has pages wins.
async fn find_chapter(pool: &SqlitePool, series_id: &str, number: &str) -> Result<Option<Chapter>> {
    let wanted = number.parse::<f64>().ok();
    let slug = slugify(number);
    Ok(db::list_chapters_by_series(pool, series_id)
        .await?
        .into_iter()
        .filter(|c| {
            slugify(&c.number) == slug
                || wanted
                    .zip(chapter_value(&c.number))
                    .is_some_and(|(a, b)| (a - b).abs() < EPSILON)
        })
        .max_by_key(|c| c.page_count))
}

async fn has_pages(pool: &SqlitePool, series_id: &str, number: &str) -> Result<bool> {
    Ok(find_chapter(pool, series_id, number)
        .await?
        .is_some_and(|c| c.page_count > 0))
}

/// Removes a chapter left behind by a download that did not complete.
async fn discard_chapter(pool: &SqlitePool, ws: &Workspace, chapter_id: &str) -> Result<()> {
    for page in db::list_pages(pool, chapter_id, ws.root()).await? {
        let path = ws.root().join(&page.file);
        if path.exists() {
            std::fs::remove_file(&path)
                .with_context(|| format!("Không xóa được {}", path.display()))?;
        }
    }
    sqlx::query("DELETE FROM chapters WHERE id = ?")
        .bind(chapter_id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn set_pending(pool: &SqlitePool, series_id: &str, number: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE series_triggers SET pending_chapter = ? WHERE series_id = ?")
        .bind(number)
        .bind(series_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether the scheduled download of this chapter has not completed.
pub(crate) async fn is_downloading(pool: &SqlitePool, chapter: &Chapter) -> Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM series_triggers WHERE series_id = ? AND pending_chapter = ?",
    )
    .bind(&chapter.series_id)
    .bind(&chapter.number)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

async fn discard_interrupted_download(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
) -> Result<()> {
    let pending: Option<String> =
        sqlx::query_scalar("SELECT pending_chapter FROM series_triggers WHERE series_id = ?")
            .bind(series_id)
            .fetch_one(pool)
            .await?;
    let Some(number) = pending else {
        return Ok(());
    };
    if let Some(chapter) = find_chapter(pool, series_id, &number).await? {
        // Anything beyond the import means someone has worked on it since: leave it alone.
        let used: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND step <> 'import'",
        )
        .bind(&chapter.id)
        .fetch_one(pool)
        .await?;
        if used == 0 {
            discard_chapter(pool, ws, &chapter.id).await?;
        }
    }
    set_pending(pool, series_id, None).await
}

fn image_filter(config: &SeriesTriggerConfig) -> Option<&str> {
    Some(config.image_filter.as_str()).filter(|f| !f.is_empty())
}

/// Downloads one new chapter completely, or leaves no trace of it.
async fn download_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    config: &SeriesTriggerConfig,
    number: &str,
    url: &str,
) -> Result<String> {
    let series_id = &config.series_id;
    // Callers only get here when no chapter with this number has pages. An empty one is reused
    // under its own spelling, so that no duplicate is created.
    let empty = find_chapter(pool, series_id, number).await?;
    let number = empty.as_ref().map_or(number, |c| c.number.as_str());
    set_pending(pool, series_id, Some(number)).await?;
    let result = import_chapter_from_url(
        pool,
        ws,
        series_id,
        number,
        "",
        url,
        image_filter(config),
        config.min_dimension,
    )
    .await
    .and_then(|imported| {
        ensure!(
            imported.failed_downloads == 0,
            "{} ảnh tải lỗi.",
            imported.failed_downloads
        );
        ensure!(
            imported.pages.len() >= config.min_pages as usize,
            "Chỉ tải được {} trang (tối thiểu {}).",
            imported.pages.len(),
            config.min_pages
        );
        Ok(imported.chapter.id)
    });
    if result.is_err() {
        if let Some(chapter) = find_chapter(pool, series_id, number).await? {
            discard_chapter(pool, ws, &chapter.id).await?;
        }
        set_pending(pool, series_id, None).await?;
    }
    result
}

/// Moves the high-water mark to a chapter that is dealt with.
pub(crate) async fn mark_seen(
    conn: &mut SqliteConnection,
    series_id: &str,
    number: f64,
) -> Result<()> {
    sqlx::query(
        "UPDATE series_triggers SET last_chapter = ?, pending_chapter = NULL WHERE series_id = ?",
    )
    .bind(number)
    .bind(series_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Queues the downloaded chapter and marks it seen together: it cannot be lost in between, and
/// the queue cannot pick it up while it still counts as downloading.
async fn accept_chapter(
    pool: &SqlitePool,
    config: &SeriesTriggerConfig,
    chapter_id: &str,
    number: f64,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    if config.auto_produce {
        insert_run(&mut tx, chapter_id, SOURCE_TRIGGER, false).await?;
    }
    mark_seen(&mut tx, &config.series_id, number).await?;
    tx.commit().await?;
    Ok(())
}

/// Whether a chapter built from the URL template is published yet.
async fn template_chapter_exists(
    client: &Client,
    config: &SeriesTriggerConfig,
    url: &Url,
) -> Result<bool> {
    let path = url.path().to_lowercase();
    if path.ends_with(".zip") || path.ends_with(".cbz") {
        let status = client.get(url.clone()).send().await?.status();
        if matches!(status.as_u16(), 404 | 410) {
            return Ok(false);
        }
        ensure!(status.is_success(), "Không tải được file (HTTP {status}).");
        return Ok(true);
    }
    let page = fetch_page(client, url).await?;
    if matches!(page.status, 404 | 410) {
        return Ok(false);
    }
    ensure!(
        (200..300).contains(&page.status),
        "Không mở được trang chương (HTTP {}).",
        page.status
    );
    // Many sites redirect an unpublished chapter to the series or home page.
    if page.url.path().trim_end_matches('/') != url.path().trim_end_matches('/') {
        return Ok(false);
    }
    let images = extract_image_urls_from_html(&page.html, &page.url, image_filter(config));
    Ok(images.len() >= config.min_pages as usize)
}

/// A chapter that belongs to the next group; without a URL it is already in the library.
struct Candidate {
    number: f64,
    url: Option<String>,
}

/// The next chapters of a grouped series, and whether its chosen last chapter is reached.
async fn next_group(
    pool: &SqlitePool,
    client: &Client,
    config: &SeriesTriggerConfig,
    grouping: &SeriesGrouping,
) -> Result<(Vec<Candidate>, bool)> {
    let size = grouping.group_size as usize;
    let (start, end) = (grouping.range_start, grouping.range_end);
    let mark = config.last_chapter;
    let wanted = |n: f64| {
        mark.is_none_or(|m| n > m + EPSILON)
            && start.is_none_or(|s| n >= s - EPSILON)
            && end.is_none_or(|e| n <= e + EPSILON)
    };
    let mut group = Vec::new();
    match config.mode {
        TriggerMode::List => {
            let url = Url::parse(&config.source_url)?;
            let page = fetch_page(client, &url).await?;
            ensure!(
                (200..300).contains(&page.status),
                "Không mở được trang bộ truyện (HTTP {}).",
                page.status
            );
            let links = extract_chapter_links(&page.html, &page.url, &config.link_filter);
            ensure!(
                !links.is_empty(),
                "Không tìm thấy link chương nào. Nhập “Lọc link chương” (một đoạn chung của các link chương), hoặc dùng kiểu Mẫu link. Trang tải danh sách bằng JavaScript thì không đọc được."
            );
            let reached_end = end.is_some_and(|e| links.iter().any(|l| l.number >= e - EPSILON));
            for link in links.into_iter().filter(|l| wanted(l.number)).take(size) {
                let local =
                    has_pages(pool, &config.series_id, &format_chapter_number(link.number)).await?;
                group.push(Candidate {
                    number: link.number,
                    url: (!local).then_some(link.url),
                });
            }
            Ok((group, reached_end))
        }
        TriggerMode::Template => {
            let mut next = match mark {
                Some(mark) => mark.floor() + 1.0,
                None => start.map_or(1.0, f64::ceil),
            };
            next = next.max(start.map_or(0.0, f64::ceil));
            while group.len() < size && end.is_none_or(|e| next <= e + EPSILON) {
                let number = format_chapter_number(next);
                let url = if has_pages(pool, &config.series_id, &number).await? {
                    None
                } else {
                    let url = Url::parse(&config.source_url.replace(NUMBER_PLACEHOLDER, &number))?;
                    if !template_chapter_exists(client, config, &url)
                        .await
                        .with_context(|| format!("Không kiểm tra được chương {number}"))?
                    {
                        break;
                    }
                    Some(url.to_string())
                };
                group.push(Candidate { number: next, url });
                next += 1.0;
            }
            Ok((group, end.is_some_and(|e| next > e + EPSILON)))
        }
    }
}

/// Downloads the next group of a grouped series once the previous group's video is done.
async fn download_group(
    pool: &SqlitePool,
    ws: &Workspace,
    config: &SeriesTriggerConfig,
    grouping: &SeriesGrouping,
    imported: &mut Vec<String>,
) -> Result<String> {
    if let Some(message) = compilation::trigger_gate(pool, ws, &config.series_id).await? {
        return Ok(message);
    }
    let client = build_http_client()?;
    let (group, reached_end) = next_group(pool, &client, config, grouping).await?;
    let Some(last) = group.last().map(|c| c.number) else {
        return Ok(match grouping.range_end {
            Some(end) if reached_end => {
                format!("Đã gộp xong tới chương {}.", format_chapter_number(end))
            }
            _ => "Chưa có chương mới.".into(),
        });
    };
    let size = grouping.group_size as usize;
    if group.len() < size && !reached_end && !grouping.merge_partial {
        return Ok(format!(
            "Chờ đủ {size} chương để gộp (hiện có {}).",
            group.len()
        ));
    }
    let mut chapters = Vec::with_capacity(group.len());
    for candidate in &group {
        let number = format_chapter_number(candidate.number);
        if let Some(url) = &candidate.url {
            // Spaced out to be gentle with the site.
            if !imported.is_empty() {
                tokio::time::sleep(DOWNLOAD_PAUSE).await;
            }
            download_chapter(pool, ws, config, &number, url)
                .await
                .map_err(|error| {
                    anyhow!(
                        "Chương {number} tải chưa được, sẽ thử lại ở lần kiểm tra sau: {error:#}"
                    )
                })?;
            // Complete: a later failure in this group must not throw it away.
            set_pending(pool, &config.series_id, None).await?;
            imported.push(number.clone());
        }
        chapters.push(
            find_chapter(pool, &config.series_id, &number)
                .await?
                .with_context(|| format!("Không tìm thấy chương {number} vừa tải."))?,
        );
    }
    // Downloading takes a while: queue nothing if the user changed or stopped it meanwhile.
    let current = get_trigger(pool, &config.series_id).await?;
    let unchanged = current.is_some_and(|now| {
        now.config.last_chapter == config.last_chapter && (now.config.enabled || !config.enabled)
    });
    if !unchanged || compilation::get_grouping(pool, &config.series_id).await? != *grouping {
        return Ok("Cài đặt vừa thay đổi nên chưa xếp hàng dựng video.".into());
    }
    compilation::start_trigger_group(pool, ws, &chapters, &config.series_id, last).await?;
    Ok(format!(
        "Đã xếp hàng dựng video gộp chương {}–{}.",
        chapters[0].number,
        chapters[chapters.len() - 1].number
    ))
}

/// Appends every chapter downloaded by this check to `imported`, even when a later one fails.
async fn find_and_download(
    pool: &SqlitePool,
    ws: &Workspace,
    config: &SeriesTriggerConfig,
    imported: &mut Vec<String>,
) -> Result<String> {
    discard_interrupted_download(pool, ws, &config.series_id).await?;
    let grouping = compilation::get_grouping(pool, &config.series_id).await?;
    if grouping.is_grouped() {
        return download_group(pool, ws, config, &grouping, imported).await;
    }
    let client = build_http_client()?;
    let highest_local = db::list_chapters_by_series(pool, &config.series_id)
        .await?
        .iter()
        .filter(|c| c.page_count > 0)
        .filter_map(|c| chapter_value(&c.number))
        .reduce(f64::max);
    let mark = config.last_chapter.or(highest_local);
    let limit = config.max_per_check as usize;
    let stuck = |number: &str, error: anyhow::Error| {
        anyhow!(
            "Chương {number} tải chưa được, sẽ thử lại ở lần kiểm tra sau: {error:#} (muốn bỏ qua, đặt “Chỉ lấy chương sau số” thành {number})."
        )
    };

    match config.mode {
        TriggerMode::List => {
            let url = Url::parse(&config.source_url)?;
            let page = fetch_page(&client, &url).await?;
            ensure!(
                (200..300).contains(&page.status),
                "Không mở được trang bộ truyện (HTTP {}).",
                page.status
            );
            let links = extract_chapter_links(&page.html, &page.url, &config.link_filter);
            let Some(latest) = links.last().map(|l| l.number) else {
                bail!(
                    "Không tìm thấy link chương nào. Nhập “Lọc link chương” (một đoạn chung của các link chương), hoặc dùng kiểu Mẫu link. Trang tải danh sách bằng JavaScript thì không đọc được."
                );
            };
            let Some(mark) = mark else {
                mark_seen(&mut *pool.acquire().await?, &config.series_id, latest).await?;
                return Ok(format!(
                    "Đã ghi nhận chương mới nhất là {}. Từ lần sau chỉ lấy chương mới hơn.",
                    format_chapter_number(latest)
                ));
            };
            mark_seen(&mut *pool.acquire().await?, &config.series_id, mark).await?;
            for link in links.iter().filter(|l| l.number > mark + EPSILON) {
                let number = format_chapter_number(link.number);
                if has_pages(pool, &config.series_id, &number).await? {
                    mark_seen(&mut *pool.acquire().await?, &config.series_id, link.number).await?;
                    continue;
                }
                if imported.len() >= limit {
                    break;
                }
                let chapter_id = download_chapter(pool, ws, config, &number, &link.url)
                    .await
                    .map_err(|e| stuck(&number, e))?;
                accept_chapter(pool, config, &chapter_id, link.number).await?;
                imported.push(number);
            }
        }
        TriggerMode::Template => {
            let mark = mark.context(
                "Kiểu Mẫu link cần “Chỉ lấy chương sau số” (nhập 0 để bắt đầu từ chương 1).",
            )?;
            mark_seen(&mut *pool.acquire().await?, &config.series_id, mark).await?;
            let mut next = mark.floor() + 1.0;
            while imported.len() < limit {
                let number = format_chapter_number(next);
                if has_pages(pool, &config.series_id, &number).await? {
                    mark_seen(&mut *pool.acquire().await?, &config.series_id, next).await?;
                    next += 1.0;
                    continue;
                }
                let url = Url::parse(&config.source_url.replace(NUMBER_PLACEHOLDER, &number))?;
                if !template_chapter_exists(&client, config, &url)
                    .await
                    .map_err(|e| stuck(&number, e))?
                {
                    break;
                }
                let chapter_id = download_chapter(pool, ws, config, &number, url.as_str())
                    .await
                    .map_err(|e| stuck(&number, e))?;
                accept_chapter(pool, config, &chapter_id, next).await?;
                imported.push(number);
                next += 1.0;
            }
        }
    }
    Ok(if imported.is_empty() {
        "Chưa có chương mới.".into()
    } else {
        format!("Đã tải chương {}.", imported.join(", "))
    })
}

/// Runs one check and records its outcome. Fetch and download problems are reported in the
/// result; `Err` means the check itself could not be performed or recorded.
pub async fn check_series(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
) -> Result<TriggerCheckResult> {
    let trigger = get_trigger(pool, series_id)
        .await?
        .context("Bộ truyện chưa lưu cài đặt theo dõi chương mới.")?;
    let mut imported = Vec::new();
    let (message, error) = match find_and_download(pool, ws, &trigger.config, &mut imported).await {
        Ok(message) => (message, None),
        Err(error) => (
            if imported.is_empty() {
                "Kiểm tra lỗi.".to_string()
            } else {
                format!("Đã tải chương {}.", imported.join(", "))
            },
            Some(redact_secrets(&format!("{error:#}"))),
        ),
    };
    let now = unix_now();
    sqlx::query("UPDATE series_triggers SET last_checked_at = ?, next_check_at = CASE WHEN enabled = 1 THEN ? + interval_minutes * 60 END, last_result = ?, last_error = ? WHERE series_id = ?")
        .bind(now)
        .bind(now)
        .bind(&message)
        .bind(&error)
        .bind(series_id)
        .execute(pool)
        .await?;
    Ok(TriggerCheckResult {
        imported,
        message,
        error,
    })
}
