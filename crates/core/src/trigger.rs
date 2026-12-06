//! Scheduled discovery and download of new chapters for a series.
use crate::Workspace;
use crate::automation::{SOURCE_TRIGGER, insert_run};
use crate::compilation::{self, SeriesGrouping};
use crate::db::{self, SqlitePool, get_setting, set_setting, slugify};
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

const TRIGGER_SOURCES_PREFIX: &str = "trigger_sources:";

fn trigger_sources_key(series_id: &str) -> String {
    format!("{TRIGGER_SOURCES_PREFIX}{series_id}")
}

pub fn source_display_name(src: &TriggerSource) -> String {
    let label = src.label.trim();
    if !label.is_empty() {
        return label.to_string();
    }
    let sample = src.source_url.trim().replace(NUMBER_PLACEHOLDER, "1");
    if let Ok(parsed) = Url::parse(&sample)
        && let Some(host) = parsed.host_str()
    {
        return host.trim_start_matches("www.").to_string();
    }
    src.source_url.trim().chars().take(36).collect()
}

/// Expands multi-line URLs and falls back to legacy single-URL fields when `sources` is empty.
pub fn normalized_sources(config: &SeriesTriggerConfig) -> Vec<TriggerSource> {
    let raw_list: Vec<TriggerSource> = if config.sources.is_empty() {
        if config.source_url.trim().is_empty() {
            Vec::new()
        } else {
            vec![TriggerSource {
                enabled: true,
                label: String::new(),
                mode: config.mode,
                source_url: config.source_url.clone(),
                link_filter: config.link_filter.clone(),
                image_filter: config.image_filter.clone(),
            }]
        }
    } else {
        config.sources.clone()
    };

    let mut out = Vec::new();
    let mut seen_urls = std::collections::HashSet::new();
    for item in raw_list {
        let lines: Vec<&str> = item
            .source_url
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        for (idx, line) in lines.iter().enumerate() {
            let mode = if line.contains(NUMBER_PLACEHOLDER) {
                TriggerMode::Template
            } else if item.mode == TriggerMode::Template && lines.len() > 1 {
                TriggerMode::List
            } else {
                item.mode
            };
            let dedup_key = format!("{}:{}", mode.as_str(), line.to_lowercase());
            if !seen_urls.insert(dedup_key) {
                continue;
            }
            let label = if lines.len() == 1 {
                item.label.trim().to_string()
            } else if item.label.trim().is_empty() {
                String::new()
            } else {
                format!("{} #{}", item.label.trim(), idx + 1)
            };
            out.push(TriggerSource {
                enabled: item.enabled,
                label,
                mode,
                source_url: (*line).to_string(),
                link_filter: item.link_filter.trim().to_string(),
                image_filter: item.image_filter.trim().to_string(),
            });
        }
    }
    out
}

pub fn enabled_sources(config: &SeriesTriggerConfig) -> Vec<TriggerSource> {
    normalized_sources(config)
        .into_iter()
        .filter(|s| s.enabled && !s.source_url.trim().is_empty())
        .collect()
}

fn trigger_from_row(row: &SqliteRow, stored_sources: Option<Vec<TriggerSource>>) -> SeriesTrigger {
    let mode = TriggerMode::from_db(&row.get::<String, _>("mode"));
    let source_url: String = row.get("source_url");
    let link_filter: String = row.get("link_filter");
    let image_filter: String = row.get("image_filter");
    let sources = stored_sources.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if source_url.trim().is_empty() {
            Vec::new()
        } else {
            vec![TriggerSource {
                enabled: true,
                label: String::new(),
                mode,
                source_url: source_url.clone(),
                link_filter: link_filter.clone(),
                image_filter: image_filter.clone(),
            }]
        }
    });
    SeriesTrigger {
        config: SeriesTriggerConfig {
            series_id: row.get("series_id"),
            enabled: row.get::<i64, _>("enabled") != 0,
            mode,
            source_url,
            link_filter,
            image_filter,
            sources,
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
    let Some(row) = row else {
        return Ok(None);
    };
    let stored_sources = get_setting(pool, &trigger_sources_key(series_id))
        .await?
        .and_then(|raw| serde_json::from_str::<Vec<TriggerSource>>(&raw).ok());
    Ok(Some(trigger_from_row(&row, stored_sources)))
}

fn validate_single_source(src: &TriggerSource, idx: usize) -> Result<()> {
    let url_raw = src.source_url.trim();
    let tag = format!("Nguồn #{} ({})", idx + 1, source_display_name(src));
    ensure!(!url_raw.is_empty(), "{tag}: chưa nhập đường dẫn.");
    ensure!(
        !url_raw.contains(char::is_whitespace),
        "{tag}: đường dẫn không được chứa khoảng trắng."
    );
    let sample = match src.mode {
        TriggerMode::Template => {
            ensure!(
                url_raw.contains(NUMBER_PLACEHOLDER),
                "{tag}: mẫu link phải chứa {{n}} ở vị trí số chương."
            );
            url_raw.replace(NUMBER_PLACEHOLDER, "1")
        }
        TriggerMode::List => url_raw.to_string(),
    };
    let url = Url::parse(&sample).with_context(|| format!("{tag}: đường dẫn không hợp lệ."))?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "{tag}: đường dẫn phải bắt đầu bằng http:// hoặc https://."
    );
    Ok(())
}

pub(crate) fn validate_config(config: &SeriesTriggerConfig) -> Result<()> {
    let all_sources = normalized_sources(config);
    ensure!(
        !all_sources.is_empty(),
        "Hãy nhập ít nhất một đường dẫn nguồn truyện hoặc web Reup."
    );
    ensure!(
        all_sources.len() <= 30,
        "Tối đa 30 nguồn theo dõi cho mỗi bộ truyện."
    );
    let mut enabled_count = 0usize;
    for (idx, src) in all_sources.iter().enumerate() {
        validate_single_source(src, idx)?;
        if src.enabled {
            enabled_count += 1;
        }
    }
    ensure!(
        enabled_count > 0,
        "Hãy bật ít nhất một nguồn theo dõi trong danh sách."
    );
    ensure!(
        (MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&config.interval_minutes),
        "Chu kỳ kiểm tra phải từ {MIN_INTERVAL_MINUTES} phút đến 7 ngày."
    );
    ensure!(
        (1..=20).contains(&config.max_per_check),
        "Số chương tải mỗi lần phải từ 1 đến 20."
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
    let sources = normalized_sources(config);
    let primary = sources
        .iter()
        .find(|s| s.enabled)
        .or_else(|| sources.first())
        .context("Thiếu nguồn theo dõi.")?;
    let next_check = config.enabled.then(unix_now);
    sqlx::query("INSERT INTO series_triggers (series_id, enabled, mode, source_url, link_filter, image_filter, min_dimension, min_pages, interval_minutes, max_per_check, auto_produce, last_chapter, next_check_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(series_id) DO UPDATE SET enabled = excluded.enabled, mode = excluded.mode, source_url = excluded.source_url, link_filter = excluded.link_filter, image_filter = excluded.image_filter, min_dimension = excluded.min_dimension, min_pages = excluded.min_pages, interval_minutes = excluded.interval_minutes, max_per_check = excluded.max_per_check, auto_produce = excluded.auto_produce, last_chapter = excluded.last_chapter, next_check_at = excluded.next_check_at, last_error = NULL")
        .bind(&config.series_id)
        .bind(config.enabled)
        .bind(primary.mode.as_str())
        .bind(primary.source_url.trim())
        .bind(primary.link_filter.trim())
        .bind(primary.image_filter.trim())
        .bind(config.min_dimension)
        .bind(config.min_pages)
        .bind(config.interval_minutes)
        .bind(config.max_per_check)
        .bind(config.auto_produce)
        .bind(config.last_chapter)
        .bind(next_check)
        .execute(pool)
        .await?;
    set_setting(
        pool,
        &trigger_sources_key(&config.series_id),
        &serde_json::to_string(&sources)?,
    )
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
    sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(trigger_sources_key(series_id))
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

fn source_image_filter<'a>(src: &'a TriggerSource, config: &'a SeriesTriggerConfig) -> Option<&'a str> {
    if !src.image_filter.trim().is_empty() {
        Some(src.image_filter.trim())
    } else if !config.image_filter.trim().is_empty() {
        Some(config.image_filter.trim())
    } else {
        None
    }
}

/// Downloads one new chapter completely from a specific URL, or leaves no trace of it.
async fn download_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    config: &SeriesTriggerConfig,
    img_filter: Option<&str>,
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
        img_filter,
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

/// Tries each mirror/reup candidate URL in priority order until one downloads cleanly.
async fn download_chapter_with_fallback(
    pool: &SqlitePool,
    ws: &Workspace,
    config: &SeriesTriggerConfig,
    number: &str,
    candidates: &[(TriggerSource, String)],
) -> Result<(String, String)> {
    let mut errors = Vec::new();
    for (src, url) in candidates {
        let name = source_display_name(src);
        match download_chapter(
            pool,
            ws,
            config,
            source_image_filter(src, config),
            number,
            url,
        )
        .await
        {
            Ok(chapter_id) => return Ok((chapter_id, name)),
            Err(err) => errors.push(format!("{name}: {err:#}")),
        }
    }
    bail!("{}", errors.join(" | "))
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
    src: &TriggerSource,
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
    let images =
        extract_image_urls_from_html(&page.html, &page.url, source_image_filter(src, config));
    Ok(images.len() >= config.min_pages as usize)
}

struct MultiSourceScan {
    /// Keyed by `(number * 100).round() as i64` -> `(chapter_number, candidate_urls_in_priority_order)`.
    chapters: BTreeMap<i64, (f64, Vec<(TriggerSource, String)>)>,
    latest_seen: Option<f64>,
    responding_sources: usize,
    total_sources: usize,
    failed_notes: Vec<String>,
}

/// Scans all enabled List & Template sources, aggregating every available chapter across mirrors.
async fn scan_all_sources(
    pool: &SqlitePool,
    client: &Client,
    config: &SeriesTriggerConfig,
    mark: Option<f64>,
    start_hint: Option<f64>,
    end_hint: Option<f64>,
    max_needed: usize,
) -> Result<MultiSourceScan> {
    let sources = enabled_sources(config);
    ensure!(
        !sources.is_empty(),
        "Chưa có nguồn theo dõi nào đang bật. Vào Cài đặt bộ truyện → Tự động để bật ít nhất 1 nguồn."
    );
    let total_sources = sources.len();
    let list_sources: Vec<TriggerSource> = sources
        .iter()
        .filter(|s| s.mode == TriggerMode::List)
        .cloned()
        .collect();
    let template_sources: Vec<TriggerSource> = sources
        .iter()
        .filter(|s| s.mode == TriggerMode::Template)
        .cloned()
        .collect();

    let mut chapters: BTreeMap<i64, (f64, Vec<(TriggerSource, String)>)> = BTreeMap::new();
    let mut latest_seen: Option<f64> = None;
    let mut responding_sources = 0usize;
    let mut failed_notes = Vec::new();

    // 1. Sweep all List sources (main site + reup TOC pages).
    for src in &list_sources {
        let name = source_display_name(src);
        let parsed = match Url::parse(src.source_url.trim()) {
            Ok(u) => u,
            Err(e) => {
                failed_notes.push(format!("{name}: URL lỗi ({e})"));
                continue;
            }
        };
        let page = match fetch_page(client, &parsed).await {
            Ok(p) => p,
            Err(e) => {
                failed_notes.push(format!("{name}: không kết nối được ({e})"));
                continue;
            }
        };
        if !(200..300).contains(&page.status) {
            failed_notes.push(format!("{name}: HTTP {}", page.status));
            continue;
        }
        let links = extract_chapter_links(&page.html, &page.url, &src.link_filter);
        if links.is_empty() {
            failed_notes.push(format!("{name}: không tìm thấy link chương"));
            continue;
        }
        responding_sources += 1;
        if let Some(last_num) = links.last().map(|l| l.number) {
            latest_seen = Some(latest_seen.map_or(last_num, |cur| cur.max(last_num)));
        }
        for link in links {
            let key = (link.number * 100.0).round() as i64;
            let entry = chapters
                .entry(key)
                .or_insert_with(|| (link.number, Vec::new()));
            if !entry.1.iter().any(|(_, u)| u == &link.url) {
                entry.1.push((src.clone(), link.url));
            }
        }
    }

    // Attach template fallback URLs onto chapters already discovered by List sources.
    if !template_sources.is_empty() {
        for (num, candidates) in chapters.values_mut() {
            let num_str = format_chapter_number(*num);
            for tsrc in &template_sources {
                let built = tsrc.source_url.replace(NUMBER_PLACEHOLDER, &num_str);
                if Url::parse(&built).is_ok() && !candidates.iter().any(|(_, u)| u == &built) {
                    candidates.push((tsrc.clone(), built));
                }
            }
        }
    }

    // 2. Probe sequential new chapters on Template sources (when no List source had enough new chapters,
    //    or when Template sources may be ahead of List mirrors).
    if !template_sources.is_empty() {
        if list_sources.is_empty() && mark.is_none() && start_hint.is_none() {
            bail!(
                "Kiểu Mẫu link cần nhập “Chỉ lấy chương sau số” (nhập 0 để bắt đầu từ chương 1)."
            );
        }
        let mut next = match mark {
            Some(m) => m.floor() + 1.0,
            None => start_hint.map_or(1.0, f64::ceil),
        };
        next = next.max(start_hint.map_or(0.0, f64::ceil));

        let mut probed_new = 0usize;
        let mut any_template_responded = false;
        while probed_new < max_needed && end_hint.is_none_or(|e| next <= e + EPSILON) {
            let key = (next * 100.0).round() as i64;
            if chapters.contains_key(&key) {
                probed_new += 1;
                next += 1.0;
                continue;
            }
            let number_str = format_chapter_number(next);
            if has_pages(pool, &config.series_id, &number_str).await? {
                chapters.insert(key, (next, Vec::new()));
                latest_seen = Some(latest_seen.map_or(next, |cur| cur.max(next)));
                probed_new += 1;
                next += 1.0;
                continue;
            }

            let mut found_for_num = Vec::new();
            for tsrc in &template_sources {
                let name = source_display_name(tsrc);
                let raw_url = tsrc.source_url.replace(NUMBER_PLACEHOLDER, &number_str);
                let Ok(url) = Url::parse(&raw_url) else {
                    continue;
                };
                match template_chapter_exists(client, tsrc, config, &url).await {
                    Ok(true) => {
                        any_template_responded = true;
                        found_for_num.push((tsrc.clone(), url.to_string()));
                    }
                    Ok(false) => {
                        any_template_responded = true;
                    }
                    Err(e) => {
                        let note = format!("{name}: {e}");
                        if !failed_notes.iter().any(|n| n.starts_with(&format!("{name}:"))) {
                            failed_notes.push(note);
                        }
                    }
                }
            }

            if found_for_num.is_empty() {
                break;
            }
            latest_seen = Some(latest_seen.map_or(next, |cur| cur.max(next)));
            chapters.insert(key, (next, found_for_num));
            probed_new += 1;
            next += 1.0;
        }
        if any_template_responded {
            responding_sources += 1;
        }
    }

    if responding_sources == 0 && chapters.is_empty() {
        let detail = if failed_notes.is_empty() {
            "Không nguồn nào phản hồi.".to_string()
        } else {
            failed_notes.join(" · ")
        };
        bail!(
            "Tất cả {total_sources} nguồn cấu hình đều không lấy được danh sách chương ({detail}). Kiểm tra lại link hoặc thêm web Reup khác."
        );
    }

    Ok(MultiSourceScan {
        chapters,
        latest_seen,
        responding_sources,
        total_sources,
        failed_notes,
    })
}

/// A chapter that belongs to the next group; empty `candidates` means it is already in the library.
struct Candidate {
    number: f64,
    candidates: Vec<(TriggerSource, String)>,
}

/// The next chapters of a grouped series across all configured mirrors.
async fn next_group(
    pool: &SqlitePool,
    client: &Client,
    config: &SeriesTriggerConfig,
    grouping: &SeriesGrouping,
) -> Result<(Vec<Candidate>, bool, MultiSourceScan)> {
    let size = grouping.group_size as usize;
    let (start, end) = (grouping.range_start, grouping.range_end);
    let mark = config.last_chapter;
    let wanted = |n: f64| {
        mark.is_none_or(|m| n > m + EPSILON)
            && start.is_none_or(|s| n >= s - EPSILON)
            && end.is_none_or(|e| n <= e + EPSILON)
    };
    let scan = scan_all_sources(pool, client, config, mark, start, end, size).await?;
    let reached_end = end.is_some_and(|e| {
        scan.latest_seen.is_some_and(|lat| lat >= e - EPSILON)
            || scan.chapters.values().any(|(n, _)| *n >= e - EPSILON)
    });

    let mut group = Vec::new();
    for (num, candidates) in scan.chapters.values() {
        if !wanted(*num) {
            continue;
        }
        if group.len() >= size {
            break;
        }
        let local = has_pages(pool, &config.series_id, &format_chapter_number(*num)).await?;
        group.push(Candidate {
            number: *num,
            candidates: if local { Vec::new() } else { candidates.clone() },
        });
    }
    Ok((group, reached_end, scan))
}

fn format_scan_tail(scan: &MultiSourceScan, used_sources: &[String]) -> String {
    let mut parts = Vec::new();
    if !used_sources.is_empty() {
        let mut uniq = Vec::new();
        for s in used_sources {
            if !uniq.contains(s) {
                uniq.push(s.clone());
            }
        }
        parts.push(format!("nguồn: {}", uniq.join(", ")));
    }
    if scan.total_sources > 1 {
        if !scan.failed_notes.is_empty() {
            parts.push(format!(
                "{}/{} nguồn phản hồi, đã tự bỏ qua {} nguồn lỗi/khóa",
                scan.responding_sources,
                scan.total_sources,
                scan.failed_notes.len()
            ));
        } else {
            parts.push(format!(
                "{}/{} nguồn phản hồi",
                scan.responding_sources, scan.total_sources
            ));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(" · "))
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
    let (group, reached_end, scan) = next_group(pool, &client, config, grouping).await?;
    let Some(last) = group.last().map(|c| c.number) else {
        let tail = format_scan_tail(&scan, &[]);
        return Ok(match grouping.range_end {
            Some(end) if reached_end => {
                format!("Đã gộp xong tới chương {}{tail}.", format_chapter_number(end))
            }
            _ => format!("Chưa có chương mới{tail}."),
        });
    };
    let size = grouping.group_size as usize;
    if group.len() < size && !reached_end && !grouping.merge_partial {
        let tail = format_scan_tail(&scan, &[]);
        return Ok(format!(
            "Chờ đủ {size} chương để gộp (hiện có {}){tail}.",
            group.len()
        ));
    }
    let mut chapters = Vec::with_capacity(group.len());
    let mut used_sources = Vec::new();
    for candidate in &group {
        let number = format_chapter_number(candidate.number);
        if !candidate.candidates.is_empty() {
            if !imported.is_empty() {
                tokio::time::sleep(DOWNLOAD_PAUSE).await;
            }
            let (_cid, winner_name) = download_chapter_with_fallback(
                pool,
                ws,
                config,
                &number,
                &candidate.candidates,
            )
            .await
            .map_err(|error| {
                anyhow!(
                    "Chương {number} tải chưa được trên mọi nguồn Reup, sẽ thử lại ở lần kiểm tra sau: {error:#}"
                )
            })?;
            set_pending(pool, &config.series_id, None).await?;
            imported.push(number.clone());
            used_sources.push(winner_name);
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
    let tail = format_scan_tail(&scan, &used_sources);
    Ok(format!(
        "Đã xếp hàng dựng video gộp chương {}–{}{tail}.",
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
    let scan = scan_all_sources(pool, &client, config, mark, None, None, limit).await?;

    let Some(mark) = mark else {
        if let Some(latest) = scan.latest_seen {
            mark_seen(&mut *pool.acquire().await?, &config.series_id, latest).await?;
            let tail = format_scan_tail(&scan, &[]);
            return Ok(format!(
                "Đã ghi nhận chương mới nhất là {}{tail}. Từ lần sau chỉ lấy chương mới hơn.",
                format_chapter_number(latest)
            ));
        }
        return Ok("Chưa phát hiện chương nào trên các nguồn đã cấu hình.".into());
    };

    mark_seen(&mut *pool.acquire().await?, &config.series_id, mark).await?;
    let mut used_sources = Vec::new();
    let mut skipped_download_errors = Vec::new();

    for (num, candidates) in scan.chapters.values() {
        if *num <= mark + EPSILON {
            continue;
        }
        let number = format_chapter_number(*num);
        if has_pages(pool, &config.series_id, &number).await? {
            mark_seen(&mut *pool.acquire().await?, &config.series_id, *num).await?;
            continue;
        }
        if candidates.is_empty() {
            continue;
        }
        if imported.len() >= limit {
            break;
        }
        if !imported.is_empty() {
            tokio::time::sleep(DOWNLOAD_PAUSE).await;
        }
        match download_chapter_with_fallback(pool, ws, config, &number, candidates).await {
            Ok((chapter_id, winner_name)) => {
                accept_chapter(pool, config, &chapter_id, *num).await?;
                imported.push(number);
                used_sources.push(winner_name);
            }
            Err(err) => {
                // Stop advancing `last_chapter` past an un-downloadable gap so next check retries it
                // across mirrors, while preserving chapters already imported earlier in this check.
                skipped_download_errors.push(format!(
                    "Chương {number} chưa tải được trên các nguồn ({err:#})"
                ));
                break;
            }
        }
    }

    if !skipped_download_errors.is_empty() && imported.is_empty() {
        bail!(
            "{} — sẽ tự thử lại ở chu kỳ sau (hoặc thêm web Reup khác).",
            skipped_download_errors.join("; ")
        );
    }

    let tail = format_scan_tail(&scan, &used_sources);
    let warn_suffix = if skipped_download_errors.is_empty() {
        String::new()
    } else {
        format!(" · Lưu ý: {}", skipped_download_errors.join("; "))
    };
    Ok(if imported.is_empty() {
        format!("Chưa có chương mới{tail}.")
    } else {
        format!("Đã tải chương {}{tail}{warn_suffix}.", imported.join(", "))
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
