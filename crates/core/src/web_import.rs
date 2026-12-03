use crate::db::{
    SqlitePool, get_chapter_by_id, get_series_by_id, list_pages, slugify, upsert_chapter,
};
use crate::models::ImportChapterResult;
use crate::process_group::HideWindow;
use crate::render::resolve_ffmpeg_binaries;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use futures_util::stream::{self, StreamExt};
use image::ImageFormat;
use reqwest::Client;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, RANGE, REFERER, SET_COOKIE, USER_AGENT};
use std::collections::HashSet;
use std::io::Cursor;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use url::Url;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const TRACKER_HOSTS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "google-analytics.com",
    "googletagmanager.com",
    "mc.yandex.ru",
    "connect.facebook.net",
    "scorecardresearch.com",
    "quantserve.com",
    "adnxs.com",
    "taboola.com",
    "outbrain.com",
    "mgid.com",
    "propellerads.com",
    "exoclick.com",
];

const UI_DIR_SEGMENTS: &[&str] = &[
    "ads", "ad", "icons", "icon", "emoji", "emojis", "avatars", "avatar", "badges", "sprites",
];

const UI_FILE_TOKENS: &[&str] = &[
    "logo",
    "favicon",
    "avatar",
    "spinner",
    "loader",
    "loading",
    "placeholder",
    "blank",
    "spacer",
    "pixel",
    "gravatar",
    "emoji",
    "badge",
    "button",
    "banner",
    "sprite",
    "ad",
    "ads",
    "1x1",
];

const NON_COMIC_EXTENSIONS: &[&str] = &[
    ".svg", ".ico", ".gif", ".css", ".js", ".woff", ".woff2", ".ttf", ".eot", ".mp4", ".webm",
];

const LAZY_ATTR_PRIORITY: &[&str] = &[
    "data-original",
    "data-src",
    "data-lazy-src",
    "data-lazy",
    "data-url",
    "data-image",
    "data-img",
    "data-full-url",
    "data-page",
    "data-echo",
    "data-cfsrc",
    "data-s",
    "file",
    "data-sv1",
    "data-cdn",
    "data-sv2",
    "data-backup-src",
    "data-fallback-src",
    "src",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCandidate {
    pub url: String,
    pub fallbacks: Vec<String>,
}

pub(crate) fn build_http_client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        .pool_max_idle_per_host(8)
        .tcp_keepalive(Some(Duration::from_secs(30)))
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

fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

fn looks_like_non_comic_asset(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("blob:")
        || lower.starts_with("mailto:")
        || lower.starts_with("about:")
    {
        return true;
    }

    let Ok(parsed) = Url::parse(&lower) else {
        return true;
    };
    let host = parsed.host_str().unwrap_or("");
    let path = parsed.path();

    if NON_COMIC_EXTENSIONS.iter().any(|ext| path.ends_with(ext)) {
        return true;
    }
    if TRACKER_HOSTS.iter().any(|d| host_matches_domain(host, d)) {
        return true;
    }
    if host_matches_domain(host, "facebook.com") && path.starts_with("/tr") {
        return true;
    }

    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(filename) = segments.pop() {
        let stem = filename.rsplit_once('.').map(|(s, _)| s).unwrap_or(filename);
        let tokens: Vec<&str> = stem.split(['_', '-', '.']).filter(|t| !t.is_empty()).collect();
        if tokens.iter().any(|t| UI_FILE_TOKENS.contains(t)) {
            return true;
        }
    }
    if segments.iter().any(|seg| UI_DIR_SEGMENTS.contains(seg)) {
        return true;
    }
    false
}

/// Extracts an HTML attribute value (case-insensitive) from a raw HTML tag string.
pub(crate) fn extract_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let mut search_from = 0usize;

    while let Some(rel_pos) = lower[search_from..].find(&needle) {
        let abs_pos = search_from + rel_pos;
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

fn unescape_url_str(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .replace("&amp;", "&")
        .replace("\\/", "/")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/")
        .replace("\\u0026", "&")
        .replace("\\u003D", "=")
        .replace("\\u003d", "=")
        .replace(' ', "%20")
}

fn normalize_image_url(raw: &str, base: &Url, filter: Option<&str>) -> Option<String> {
    let cleaned = unescape_url_str(raw);
    if cleaned.is_empty() {
        return None;
    }
    let url = base.join(&cleaned).ok()?;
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

fn best_srcset_url(srcset: &str, base: &Url, filter: Option<&str>) -> Option<String> {
    let mut best: Option<(f64, String)> = None;
    for entry in srcset.split(',') {
        let parts: Vec<&str> = entry.split_whitespace().collect();
        let Some(raw) = parts.first() else {
            continue;
        };
        let Some(abs) = normalize_image_url(raw, base, filter) else {
            continue;
        };
        let score = parts
            .get(1)
            .and_then(|desc| {
                let d = desc.to_ascii_lowercase();
                if let Some(w) = d.strip_suffix('w') {
                    w.parse::<f64>().ok()
                } else if let Some(x) = d.strip_suffix('x') {
                    x.parse::<f64>().ok().map(|v| v * 1000.0)
                } else {
                    None
                }
            })
            .unwrap_or(1.0);
        if best.as_ref().is_none_or(|(b_score, _)| score > *b_score) {
            best = Some((score, abs));
        }
    }
    best.map(|(_, url)| url)
}

fn script_bodies(html: &str) -> Vec<&str> {
    static SCRIPTS: OnceLock<regex::Regex> = OnceLock::new();
    let scripts = SCRIPTS
        .get_or_init(|| regex::Regex::new(r"(?is)<script\b[^>]*>(.*?)</script\s*>").unwrap());
    scripts
        .captures_iter(html)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect()
}

/// MangaReader puts the actual ordered pages in an inline JSON config instead of img tags.
/// Read only the literal JSON; never evaluate page JavaScript or follow unlock mechanisms.
fn reader_image_candidates(
    html: &str,
    base: &Url,
    filter: Option<&str>,
) -> Option<Vec<ImageCandidate>> {
    static CALL: OnceLock<regex::Regex> = OnceLock::new();
    let call = CALL.get_or_init(|| regex::Regex::new(r"\bts_reader\s*\.\s*run\s*\(").unwrap());
    for body in script_bodies(html) {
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

            let mut server_lists: Vec<Vec<Option<String>>> = Vec::new();
            for server in &servers {
                let Some(images) = server.get("images").and_then(serde_json::Value::as_array)
                else {
                    continue;
                };
                let normalized: Vec<Option<String>> = images
                    .iter()
                    .map(|v| v.as_str().and_then(|s| normalize_image_url(s, base, filter)))
                    .collect();
                if normalized.iter().any(Option::is_some) {
                    server_lists.push(normalized);
                }
            }

            if let Some(primary) = server_lists.first() {
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for (idx, item_opt) in primary.iter().enumerate() {
                    let Some(url) = item_opt else {
                        continue;
                    };
                    if !seen.insert(url.clone()) {
                        continue;
                    }
                    let mut fallbacks = Vec::new();
                    for backup in server_lists.iter().skip(1) {
                        if backup.len() == primary.len()
                            && let Some(Some(fb)) = backup.get(idx)
                            && fb != url
                            && !fallbacks.contains(fb)
                        {
                            fallbacks.push(fb.clone());
                        }
                    }
                    out.push(ImageCandidate {
                        url: url.clone(),
                        fallbacks,
                    });
                }
                if !out.is_empty() {
                    return Some(out);
                }
            }
            // A recognized reader with no usable pages must not import covers or advertisements.
            return Some(Vec::new());
        }
    }
    None
}

fn split_top_level(expr: &str, sep: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let bytes = expr.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' && depth > 0 {
            depth -= 1;
        } else if depth == 0 && expr[i..].starts_with(sep) {
            parts.push(expr[start..i].trim().to_string());
            i += sep.len();
            start = i;
            continue;
        }
        i += 1;
    }
    parts.push(expr[start..].trim().to_string());
    parts
}

fn unquote_js_literal(term: &str) -> Option<String> {
    let t = term.trim();
    let first = t.chars().next()?;
    if (first != '\'' && first != '"') || !t.ends_with(first) || t.len() < 2 {
        return None;
    }
    let inner = &t[1..t.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '/' => out.push('/'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '"' => out.push('"'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn eval_safe_js_string_expr(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let terms = split_top_level(trimmed, "+");
    let mut out = String::new();
    for term in terms {
        let t = term.trim();
        if let Some(lit) = unquote_js_literal(t) {
            out.push_str(&lit);
        } else if t.starts_with('(') && t.ends_with(')') {
            let inner = &t[1..t.len() - 1];
            let alts = split_top_level(inner, "||");
            let mut chosen: Option<String> = None;
            for alt in alts {
                if let Some(val) = eval_safe_js_string_expr(&alt)
                    && !val.is_empty()
                {
                    chosen = Some(val);
                    break;
                }
            }
            out.push_str(&chosen?);
        } else {
            return None;
        }
    }
    Some(out)
}

/// Tier 1B: Literal parser for inline JS page loops (e.g. `totalPages` + `imgBaseUrl` + `i + '.webp'`).
/// Never evaluates JavaScript; resolves only literal string expressions and bounded numeric ranges.
fn extract_script_page_loop_candidates(
    html: &str,
    base: &Url,
    filter: Option<&str>,
) -> Option<Vec<ImageCandidate>> {
    static TOTAL_RE: OnceLock<regex::Regex> = OnceLock::new();
    static BASE_RE: OnceLock<regex::Regex> = OnceLock::new();
    static EXT_RE: OnceLock<regex::Regex> = OnceLock::new();
    static ZERO_START_RE: OnceLock<regex::Regex> = OnceLock::new();
    static PAD_RE: OnceLock<regex::Regex> = OnceLock::new();
    static SLICE_PAD_RE: OnceLock<regex::Regex> = OnceLock::new();

    let total_re = TOTAL_RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)\b(?:totalPages|total_pages|pageCount|pages_count|img_count|maxPage|page_num|totalPage)\s*=\s*(?:parseInt\s*\(\s*['"]?(\d{1,4})['"]?\s*\)|(\d{1,4}))"#).unwrap()
    });
    let base_re = BASE_RE.get_or_init(|| {
        regex::Regex::new(r#"(?im)\b(?:imgBaseUrl|img_base_url|baseUrl|imgPrefix|img_host|pic_host|imageBase|chapter_url|cdn_url|imgBase)\s*=\s*([^;\r\n]+)"#).unwrap()
    });
    let ext_re = EXT_RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)['"]\.(webp|jpg|jpeg|png|avif)['"]"#).unwrap()
    });
    let zero_start_re = ZERO_START_RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)for\s*\(\s*(?:var|let|const)?\s*\w+\s*=\s*0\s*;\s*\w+\s*<\s*(?:totalPages|total_pages|pageCount|pages_count|img_count|maxPage|page_num|totalPage)\b"#).unwrap()
    });
    let pad_re = PAD_RE.get_or_init(|| {
        regex::Regex::new(r#"\.padStart\s*\(\s*(\d+)\s*,\s*['"]0['"]\s*\)"#).unwrap()
    });
    let slice_pad_re = SLICE_PAD_RE.get_or_init(|| {
        regex::Regex::new(r#"\(['"]0+['"]\s*\+\s*\w+\)\.slice\s*\(\s*-(\d+)\s*\)"#).unwrap()
    });

    for body in script_bodies(html) {
        let Some(total_cap) = total_re.captures(body) else {
            continue;
        };
        let total_str = total_cap.get(1).or_else(|| total_cap.get(2))?.as_str();
        let Ok(total_pages) = total_str.parse::<usize>() else {
            continue;
        };
        if !(1..=2000).contains(&total_pages) {
            continue;
        }

        let mut base_expr_val: Option<String> = None;
        for cap in base_re.captures_iter(body) {
            if let Some(val) = eval_safe_js_string_expr(&cap[1])
                && (val.starts_with("http://")
                    || val.starts_with("https://")
                    || val.starts_with("//")
                    || val.starts_with('/'))
            {
                base_expr_val = Some(val);
                break;
            }
        }
        let Some(img_base) = base_expr_val else {
            continue;
        };
        let Some(ext_cap) = ext_re.captures(body) else {
            continue;
        };
        let ext = ext_cap[1].to_ascii_lowercase();

        let zero_based = zero_start_re.is_match(body);
        let pad_width = pad_re
            .captures(body)
            .or_else(|| slice_pad_re.captures(body))
            .and_then(|c| c[1].parse::<usize>().ok())
            .filter(|&w| w <= 8)
            .unwrap_or(0);

        let range = if zero_based {
            0..total_pages
        } else {
            1..(total_pages + 1)
        };
        let mut out = Vec::with_capacity(total_pages);
        let mut seen = HashSet::new();
        for idx in range {
            let num_str = if pad_width > 0 {
                format!("{idx:0pad_width$}")
            } else {
                idx.to_string()
            };
            let raw = format!("{img_base}{num_str}.{ext}");
            if let Some(url) = normalize_image_url(&raw, base, filter)
                && seen.insert(url.clone())
            {
                out.push(ImageCandidate {
                    url,
                    fallbacks: Vec::new(),
                });
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn looks_like_image_path(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//") {
        let path_part = lower.split('?').next().unwrap_or(&lower);
        return !NON_COMIC_EXTENSIONS.iter().any(|ext| path_part.ends_with(ext));
    }
    let path_part = lower.split('?').next().unwrap_or(&lower);
    [".jpg", ".jpeg", ".png", ".webp", ".avif", ".bmp"]
        .iter()
        .any(|ext| path_part.ends_with(ext))
}

fn join_with_optional_prefix(raw: &str, prefix: Option<&str>, base: &Url, filter: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(pfx) = prefix
        && !trimmed.starts_with("http://")
        && !trimmed.starts_with("https://")
        && !trimmed.starts_with("//")
    {
        let joined = format!(
            "{}/{}",
            pfx.trim_end_matches('/'),
            trimmed.trim_start_matches('/')
        );
        if let Some(url) = normalize_image_url(&joined, base, filter) {
            return Some(url);
        }
    }
    normalize_image_url(trimmed, base, filter)
}

fn extract_js_array_items(array_text: &str) -> Vec<String> {
    if let Ok(vals) = serde_json::from_str::<Vec<serde_json::Value>>(array_text) {
        return vals
            .into_iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Object(map) => ["url", "src", "image", "img", "original", "path"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(|vv| vv.as_str()).map(String::from)),
                _ => None,
            })
            .collect();
    }
    static QUOTED: OnceLock<regex::Regex> = OnceLock::new();
    let quoted =
        QUOTED.get_or_init(|| regex::Regex::new(r#"'((?:\\.|[^'\\])*)'|"((?:\\.|[^"\\])*)""#).unwrap());
    quoted
        .find_iter(array_text)
        .filter_map(|m| unquote_js_literal(m.as_str()))
        .collect()
}

fn collect_json_reader_images(
    val: &serde_json::Value,
    base: &Url,
    filter: Option<&str>,
    out: &mut Vec<ImageCandidate>,
    seen: &mut HashSet<String>,
) {
    const IMAGE_ARRAY_KEYS: &[&str] = &[
        "images",
        "pages",
        "chapterImages",
        "chapter_images",
        "imageUrls",
        "urls",
        "files",
        "list",
        "media",
    ];
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if IMAGE_ARRAY_KEYS.contains(&k.as_str())
                    && let serde_json::Value::Array(arr) = v
                {
                    let mut batch = Vec::new();
                    for item in arr {
                        let raw_opt = match item {
                            serde_json::Value::String(s) => Some(s.as_str()),
                            serde_json::Value::Object(obj) => {
                                ["url", "src", "image", "img", "original", "path"]
                                    .iter()
                                    .find_map(|field| obj.get(*field).and_then(|x| x.as_str()))
                            }
                            _ => None,
                        };
                        if let Some(raw) = raw_opt
                            && looks_like_image_path(raw)
                            && let Some(url) = normalize_image_url(raw, base, filter)
                        {
                            batch.push(url);
                        }
                    }
                    if batch.len() >= 2 {
                        for url in batch {
                            if seen.insert(url.clone()) {
                                out.push(ImageCandidate {
                                    url,
                                    fallbacks: Vec::new(),
                                });
                            }
                        }
                    }
                }
                collect_json_reader_images(v, base, filter, out, seen);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_json_reader_images(item, base, filter, out, seen);
            }
        }
        _ => {}
    }
}

fn decode_base64_urls(encoded: &str, base: &Url, filter: Option<&str>) -> Vec<ImageCandidate> {
    let trimmed = encoded.trim();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(trimmed));
    let Ok(bytes) = decoded else {
        return Vec::new();
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Vec::new();
    };
    let trimmed_text = text.trim();
    let raw_items: Vec<String> = if trimmed_text.starts_with('[') {
        extract_js_array_items(trimmed_text)
    } else if trimmed_text.contains("$qingtiandy$") {
        trimmed_text
            .split("$qingtiandy$")
            .map(String::from)
            .collect()
    } else {
        trimmed_text
            .split(['\n', '\r', '|', ','])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let mut seen = HashSet::new();
    raw_items
        .into_iter()
        .filter(|s| looks_like_image_path(s))
        .filter_map(|s| normalize_image_url(&s, base, filter))
        .filter(|url| seen.insert(url.clone()))
        .map(|url| ImageCandidate {
            url,
            fallbacks: Vec::new(),
        })
        .collect()
}

/// Tier 1C: Inline JS array assignments, Base64-encoded image lists, `__NEXT_DATA__`, and RSC JSON payloads.
fn extract_script_array_candidates(
    html: &str,
    base: &Url,
    filter: Option<&str>,
) -> Option<Vec<ImageCandidate>> {
    static JS_ARRAY_RE: OnceLock<regex::Regex> = OnceLock::new();
    static JSON_PARSE_RE: OnceLock<regex::Regex> = OnceLock::new();
    static PREFIX_RE: OnceLock<regex::Regex> = OnceLock::new();
    static QTCMS_B64_RE: OnceLock<regex::Regex> = OnceLock::new();
    static ATOB_RE: OnceLock<regex::Regex> = OnceLock::new();
    static JSON_SCRIPT_RE: OnceLock<regex::Regex> = OnceLock::new();
    static NEXT_F_PUSH_RE: OnceLock<regex::Regex> = OnceLock::new();

    let js_array_re = JS_ARRAY_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\b(?:var|let|const|window\.)?\s*(?:chapter_preloaded_images|chapterImages|chapter_images|imgList|img_list|imageList|image_list|images|pages|picList|pic_list|lstImages|arrImages|manga_images|comic_images|chapterPages|chapter_pages|slides|imgs)\s*=\s*(\[[\s\S]*?\])\s*[;\r\n]"#).unwrap()
    });
    let json_parse_re = JSON_PARSE_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\b(?:var|let|const|window\.)?\s*(?:chapter_preloaded_images|chapterImages|chapter_images|imgList|img_list|imageList|image_list|images|pages|picList|pic_list|lstImages|arrImages|manga_images|comic_images|chapterPages|chapter_pages|slides|imgs)\s*=\s*JSON\.parse\s*\(\s*('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")\s*\)"#).unwrap()
    });
    let prefix_re = PREFIX_RE.get_or_init(|| {
        regex::Regex::new(r#"(?im)\b(?:img_host|imgHost|img_domain|cdn|base_url|chapterPath|prefix)\s*=\s*(['"][^'"]+['"])"#).unwrap()
    });
    let qtcms_re = QTCMS_B64_RE.get_or_init(|| {
        regex::Regex::new(r#"\bqTcms_S_m_murl_e\s*=\s*['"]([A-Za-z0-9+/=_-]{16,})['"]"#).unwrap()
    });
    let atob_re = ATOB_RE.get_or_init(|| {
        regex::Regex::new(r#"\batob\s*\(\s*['"]([A-Za-z0-9+/=_-]{16,})['"]\s*\)"#).unwrap()
    });
    let json_script_re = JSON_SCRIPT_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)<script\b[^>]*(?:id\s*=\s*['"]__NEXT_DATA__['"]|type\s*=\s*['"]application/json['"])[^>]*>(.*?)</script\s*>"#).unwrap()
    });
    let next_f_re = NEXT_F_PUSH_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)self\.__next_f\.push\(\s*\[\s*\d+\s*,\s*("(?:\\.|[^"\\])*")\s*\]\s*\)"#).unwrap()
    });

    for body in script_bodies(html) {
        let prefix = prefix_re
            .captures(body)
            .and_then(|c| unquote_js_literal(&c[1]))
            .filter(|p| p.starts_with("http://") || p.starts_with("https://") || p.starts_with("//"));

        for cap in json_parse_re.captures_iter(body) {
            if let Some(json_str) = unquote_js_literal(&cap[1]) {
                let items = extract_js_array_items(&json_str);
                let mut seen = HashSet::new();
                let cands: Vec<ImageCandidate> = items
                    .into_iter()
                    .filter(|s| looks_like_image_path(s))
                    .filter_map(|s| join_with_optional_prefix(&s, prefix.as_deref(), base, filter))
                    .filter(|u| seen.insert(u.clone()))
                    .map(|url| ImageCandidate {
                        url,
                        fallbacks: Vec::new(),
                    })
                    .collect();
                if cands.len() >= 2 {
                    return Some(cands);
                }
            }
        }

        for cap in js_array_re.captures_iter(body) {
            let items = extract_js_array_items(&cap[1]);
            let mut seen = HashSet::new();
            let cands: Vec<ImageCandidate> = items
                .into_iter()
                .filter(|s| looks_like_image_path(s))
                .filter_map(|s| join_with_optional_prefix(&s, prefix.as_deref(), base, filter))
                .filter(|u| seen.insert(u.clone()))
                .map(|url| ImageCandidate {
                    url,
                    fallbacks: Vec::new(),
                })
                .collect();
            if cands.len() >= 2 {
                return Some(cands);
            }
        }

        for cap in qtcms_re.captures_iter(body).chain(atob_re.captures_iter(body)) {
            let cands = decode_base64_urls(&cap[1], base, filter);
            if cands.len() >= 2 {
                return Some(cands);
            }
        }
    }

    for cap in json_script_re.captures_iter(html) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(cap[1].trim()) {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            collect_json_reader_images(&val, base, filter, &mut out, &mut seen);
            if out.len() >= 2 {
                return Some(out);
            }
        }
    }

    let mut rsc_out = Vec::new();
    let mut rsc_seen = HashSet::new();
    for cap in next_f_re.captures_iter(html) {
        if let Ok(decoded_payload) = serde_json::from_str::<String>(&cap[1]) {
            for idx in 0..decoded_payload.len() {
                if decoded_payload.as_bytes()[idx] == b'{' {
                    if let Some(Ok(val)) = serde_json::Deserializer::from_str(&decoded_payload[idx..])
                        .into_iter::<serde_json::Value>()
                        .next()
                    {
                        collect_json_reader_images(&val, base, filter, &mut rsc_out, &mut rsc_seen);
                        if rsc_out.len() >= 2 {
                            return Some(rsc_out);
                        }
                    }
                }
            }
        }
    }

    None
}

fn candidate_from_tag(tag: &str, base: &Url, filter: Option<&str>) -> Option<ImageCandidate> {
    static ONERROR_RE: OnceLock<regex::Regex> = OnceLock::new();
    let onerror_re = ONERROR_RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)this\.src\s*=\s*['"]([^'"]+)['"]"#).unwrap()
    });

    let mut urls: Vec<String> = Vec::new();
    for attr in LAZY_ATTR_PRIORITY {
        if let Some(raw) = extract_attr(tag, attr)
            && let Some(abs) = normalize_image_url(&raw, base, filter)
            && !urls.contains(&abs)
        {
            urls.push(abs);
        }
    }
    for attr in ["data-srcset", "srcset"] {
        if let Some(srcset) = extract_attr(tag, attr)
            && let Some(abs) = best_srcset_url(&srcset, base, filter)
            && !urls.contains(&abs)
        {
            urls.push(abs);
        }
    }
    if let Some(onerror) = extract_attr(tag, "onerror")
        && let Some(cap) = onerror_re.captures(&onerror)
        && let Some(abs) = normalize_image_url(&cap[1], base, filter)
        && !urls.contains(&abs)
    {
        urls.push(abs);
    }

    let mut iter = urls.into_iter();
    let url = iter.next()?;
    let fallbacks = iter.collect();
    Some(ImageCandidate { url, fallbacks })
}

fn extract_html_tags_candidates(
    html: &str,
    base: &Url,
    filter: Option<&str>,
) -> Vec<ImageCandidate> {
    static DATA_IMAGES_RE: OnceLock<regex::Regex> = OnceLock::new();
    static PICTURE_RE: OnceLock<regex::Regex> = OnceLock::new();
    static TAG_RE: OnceLock<regex::Regex> = OnceLock::new();

    let data_images_re = DATA_IMAGES_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\b(?:data-images|data-pages)\s*=\s*(?:'(\[[^']*?\])'|"(\[[^"]*?\])")"#).unwrap()
    });
    for cap in data_images_re.captures_iter(html) {
        let Some(raw_arr) = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()) else {
            continue;
        };
        let items = extract_js_array_items(&raw_arr.replace("&quot;", "\"").replace("&amp;", "&"));
        let mut seen = HashSet::new();
        let cands: Vec<ImageCandidate> = items
            .into_iter()
            .filter_map(|s| normalize_image_url(&s, base, filter))
            .filter(|u| seen.insert(u.clone()))
            .map(|url| ImageCandidate {
                url,
                fallbacks: Vec::new(),
            })
            .collect();
        if cands.len() >= 2 {
            return cands;
        }
    }

    // Handle `<picture>...</picture>` blocks as single candidates so `<source>` and `<img>` don't duplicate.
    let picture_re = PICTURE_RE.get_or_init(|| {
        regex::Regex::new(r"(?is)<picture\b[^>]*>(.*?)</picture\s*>").unwrap()
    });
    let tag_re = TAG_RE.get_or_init(|| {
        regex::Regex::new(r"(?is)<(?:img|amp-img|source)\b[^>]*>").unwrap()
    });

    let mut cleaned_html = html.to_string();
    let mut picture_cands: Vec<(usize, ImageCandidate)> = Vec::new();
    for m in picture_re.find_iter(html) {
        let block = m.as_str();
        let mut urls = Vec::new();
        for t in tag_re.find_iter(block) {
            if let Some(c) = candidate_from_tag(t.as_str(), base, filter) {
                if !urls.contains(&c.url) {
                    urls.push(c.url);
                }
                for fb in c.fallbacks {
                    if !urls.contains(&fb) {
                        urls.push(fb);
                    }
                }
            }
        }
        if !urls.is_empty() {
            let mut iter = urls.into_iter();
            let url = iter.next().unwrap();
            let fallbacks = iter.collect();
            picture_cands.push((m.start(), ImageCandidate { url, fallbacks }));
            cleaned_html.replace_range(m.start()..m.end(), &" ".repeat(m.end() - m.start()));
        }
    }

    let mut indexed: Vec<(usize, ImageCandidate)> = picture_cands;
    for m in tag_re.find_iter(&cleaned_html) {
        let tag = m.as_str();
        if tag.to_ascii_lowercase().starts_with("<source") {
            continue;
        }
        if let Some(cand) = candidate_from_tag(tag, base, filter) {
            indexed.push((m.start(), cand));
        }
    }
    indexed.sort_by_key(|(pos, _)| *pos);

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, cand) in indexed {
        if seen.insert(cand.url.clone()) {
            out.push(cand);
        }
    }
    out
}

fn reader_container_slices(html: &str) -> Vec<&str> {
    static CONTAINER_START_RE: OnceLock<regex::Regex> = OnceLock::new();
    let start_re = CONTAINER_START_RE.get_or_init(|| {
        regex::Regex::new(r#"(?is)<(div|section|main)\b[^>]*(?:id|class)\s*=\s*['"][^'"]*(?:readerarea|reading-content|reading-detail|chapter-content|chapter_content|page-chapter|container-chapter-reader|comicpages|comic-pages|chapter-images|manga-reader|list-image|vung-doc|chapter_img|viewer-container|read-content)[^'"]*['"][^>]*>"#).unwrap()
    });
    let lower = html.to_ascii_lowercase();
    let mut slices = Vec::new();
    for m in start_re.find_iter(html) {
        let Some(caps) = start_re.captures(m.as_str()) else {
            continue;
        };
        let tag_name = caps[1].to_ascii_lowercase();
        let open_pat = format!("<{tag_name}");
        let close_pat = format!("</{tag_name}");
        let mut depth = 1i32;
        let mut pos = m.end();
        let mut found_end = html.len();
        while pos < lower.len() {
            let next_open = lower[pos..].find(&open_pat).map(|i| pos + i);
            let next_close = lower[pos..].find(&close_pat).map(|i| pos + i);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    let after = lower.as_bytes().get(o + open_pat.len()).copied().unwrap_or(b' ');
                    if after.is_ascii_whitespace() || after == b'>' {
                        depth += 1;
                    }
                    pos = o + open_pat.len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    pos = c + close_pat.len();
                    if depth <= 0 {
                        found_end = pos;
                        break;
                    }
                }
                _ => break,
            }
        }
        slices.push(&html[m.start()..found_end]);
    }
    slices
}

/// Extracts ordered comic image candidates (primary + per-page fallback URLs) from HTML / inline scripts.
pub fn extract_image_candidates_from_html(
    html: &str,
    base_url: &Url,
    url_filter: Option<&str>,
) -> Vec<ImageCandidate> {
    let filter_lower = url_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let filter = filter_lower.as_deref();

    if let Some(cands) = reader_image_candidates(html, base_url, filter) {
        return cands;
    }
    if let Some(cands) = extract_script_page_loop_candidates(html, base_url, filter) {
        return cands;
    }
    if let Some(cands) = extract_script_array_candidates(html, base_url, filter) {
        return cands;
    }

    for reader_slice in reader_container_slices(html) {
        let reader_cands = extract_html_tags_candidates(reader_slice, base_url, filter);
        if reader_cands.len() >= 2 {
            return reader_cands;
        }
    }

    static CHROME_RE: OnceLock<regex::Regex> = OnceLock::new();
    let chrome_re = CHROME_RE.get_or_init(|| {
        regex::Regex::new(r"(?is)<(?:header|footer|nav|aside)\b[^>]*>.*?</(?:header|footer|nav|aside)\s*>").unwrap()
    });
    let stripped = chrome_re.replace_all(html, " ");
    let stripped_cands = extract_html_tags_candidates(&stripped, base_url, filter);
    if stripped_cands.len() >= 2 {
        return stripped_cands;
    }

    extract_html_tags_candidates(html, base_url, filter)
}

/// Extracts ordered comic page URLs from reader JSON, inline JS loaders/arrays, or HTML img tags.
pub fn extract_image_urls_from_html(
    html: &str,
    base_url: &Url,
    url_filter: Option<&str>,
) -> Vec<String> {
    extract_image_candidates_from_html(html, base_url, url_filter)
        .into_iter()
        .map(|c| c.url)
        .collect()
}

pub(crate) struct FetchedPage {
    pub status: u16,
    /// Address after redirects.
    pub url: Url,
    pub html: String,
    #[allow(dead_code)]
    pub cookies: Option<String>,
}

fn extract_cookie_header(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let pairs: Vec<String> = headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|raw| raw.split(';').next())
        .map(str::trim)
        .filter(|pair| pair.contains('='))
        .map(String::from)
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

/// Fetches a web page with transient retries, rejecting anti-bot challenges.
pub(crate) async fn fetch_page(client: &Client, url: &Url) -> Result<FetchedPage> {
    let backoffs = [0u64, 400, 1200];
    let mut last_err: Option<anyhow::Error> = None;
    for (attempt, &delay_ms) in backoffs.iter().enumerate() {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        let resp = match client
            .get(url.clone())
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "text/html,application/xhtml+xml,*/*;q=0.8")
            .header(ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(anyhow!("Không kết nối được tới {url}: {e}"));
                continue;
            }
        };
        let status = resp.status().as_u16();
        let final_url = resp.url().clone();
        let cookies = extract_cookie_header(resp.headers());
        let html = match resp.text().await {
            Ok(t) => t,
            Err(e) => {
                last_err = Some(anyhow!("Không đọc được nội dung {url}: {e}"));
                continue;
            }
        };
        if is_antibot_challenge_html(status, &html) {
            return Err(anyhow!(
                "Trang web đang bật bảo vệ chống bot / CAPTCHA (HTTP {status})."
            ));
        }
        if (status == 429 || status >= 500) && attempt + 1 < backoffs.len() {
            last_err = Some(anyhow!("Trang web trả HTTP {status}"));
            continue;
        }
        return Ok(FetchedPage {
            status,
            url: final_url,
            html,
            cookies,
        });
    }
    Err(last_err.unwrap_or_else(|| anyhow!("Không kết nối được tới {url}")))
}

enum SingleUrlAttempt {
    Success(Vec<u8>),
    TryNextReferer,
    TransientFailure,
    DeadUrl,
}

fn is_html_bytes(bytes: &[u8]) -> bool {
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(64)])
        .trim_start()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype") || prefix.starts_with("<html")
}

async fn resume_with_range(
    client: &Client,
    url: &str,
    referer: Option<&str>,
    cookies: Option<&str>,
    buf: &mut Vec<u8>,
    total: u64,
) -> bool {
    let max_steps = (total.div_ceil(65_536)).clamp(8, 256) * 3;
    let mut steps = 0u64;
    while (buf.len() as u64) < total && steps < max_steps {
        steps += 1;
        let start = buf.len() as u64;
        let end = (start + 65_536 - 1).min(total - 1);
        let mut req = client
            .get(url)
            .header(USER_AGENT, BROWSER_UA)
            .header(ACCEPT, "image/webp,image/png,image/jpeg,image/*;q=0.8,*/*;q=0.5")
            .header(ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7")
            .header(RANGE, format!("bytes={start}-{end}"));
        if let Some(r) = referer {
            req = req.header(REFERER, r);
        }
        if let Some(c) = cookies {
            req = req.header(COOKIE, c);
        }
        let Ok(mut resp) = req.send().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let status = resp.status().as_u16();
        if status == 206 {
            let mut added = 0usize;
            while let Ok(Some(chunk)) = resp.chunk().await {
                let remaining = (total as usize).saturating_sub(buf.len());
                if remaining == 0 {
                    break;
                }
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                added += take;
            }
            if added == 0 {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        } else if status == 200 {
            let mut full = Vec::with_capacity(total as usize);
            while let Ok(Some(chunk)) = resp.chunk().await {
                full.extend_from_slice(&chunk);
            }
            if full.len() as u64 >= total {
                *buf = full;
                return true;
            }
        } else {
            break;
        }
    }
    (buf.len() as u64) >= total
}

async fn attempt_download_single_url(
    client: &Client,
    url: &str,
    referer: Option<&str>,
    cookies: Option<&str>,
) -> SingleUrlAttempt {
    let mut req = client
        .get(url)
        .header(USER_AGENT, BROWSER_UA)
        .header(ACCEPT, "image/webp,image/png,image/jpeg,image/*;q=0.8,*/*;q=0.5")
        .header(ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7");
    if let Some(r) = referer {
        req = req.header(REFERER, r);
    }
    if let Some(c) = cookies {
        req = req.header(COOKIE, c);
    }
    let Ok(mut resp) = req.send().await else {
        return SingleUrlAttempt::TransientFailure;
    };
    let status = resp.status().as_u16();
    if matches!(status, 400 | 401 | 403) {
        return SingleUrlAttempt::TryNextReferer;
    }
    if status == 429 || status >= 500 {
        return SingleUrlAttempt::TransientFailure;
    }
    if !resp.status().is_success() {
        return SingleUrlAttempt::DeadUrl;
    }

    let expected_len = resp.content_length();
    let mut buf = expected_len
        .map(|n| Vec::with_capacity((n as usize).min(16 * 1024 * 1024)))
        .unwrap_or_default();
    let mut stream_err = false;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => buf.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(_) => {
                stream_err = true;
                break;
            }
        }
    }

    if let Some(total) = expected_len
        && (buf.len() as u64) < total
    {
        if !resume_with_range(client, url, referer, cookies, &mut buf, total).await {
            return SingleUrlAttempt::TransientFailure;
        }
    } else if stream_err && buf.is_empty() {
        return SingleUrlAttempt::TransientFailure;
    }

    if buf.len() < 64 || is_html_bytes(&buf) {
        return SingleUrlAttempt::DeadUrl;
    }
    SingleUrlAttempt::Success(buf)
}

fn build_referer_chain(referer_url: &str, image_url: &str) -> Vec<Option<String>> {
    let mut chain: Vec<Option<String>> = vec![Some(referer_url.to_string())];
    if let Ok(parsed) = Url::parse(referer_url)
        && let Some(host) = parsed.host_str()
    {
        let origin = format!("{}://{}/", parsed.scheme(), host);
        if origin != referer_url {
            chain.push(Some(origin));
        }
    }
    chain.push(None);
    if let Ok(img_parsed) = Url::parse(image_url)
        && let Some(img_host) = img_parsed.host_str()
    {
        let img_origin = format!("{}://{}/", img_parsed.scheme(), img_host);
        if !chain.contains(&Some(img_origin.clone())) {
            chain.push(Some(img_origin));
        }
    }
    chain
}

fn same_registrable_host(a: &Url, b: &Url) -> bool {
    let Some(ha) = a.host_str() else {
        return false;
    };
    let Some(hb) = b.host_str() else {
        return false;
    };
    if ha == hb {
        return true;
    }
    let tail2 = |h: &str| {
        let parts: Vec<&str> = h.split('.').collect();
        if parts.len() >= 2 {
            parts[parts.len() - 2..].join(".")
        } else {
            h.to_string()
        }
    };
    tail2(ha) == tail2(hb)
}

async fn download_image_bytes_resilient(
    client: &Client,
    cand: &ImageCandidate,
    referer_url: &str,
    page_cookies: Option<&str>,
) -> std::result::Result<Vec<u8>, bool> {
    let page_parsed = Url::parse(referer_url).ok();
    let mut urls = vec![cand.url.as_str()];
    for fb in &cand.fallbacks {
        urls.push(fb.as_str());
    }
    let mut had_transient = false;

    for url in urls {
        let cookies = page_cookies.filter(|_| {
            page_parsed
                .as_ref()
                .zip(Url::parse(url).ok().as_ref())
                .is_some_and(|(a, b)| same_registrable_host(a, b))
        });
        let referers = build_referer_chain(referer_url, url);

        'referer_loop: for referer in referers {
            for (attempt, delay_ms) in [0u64, 300, 900, 2000].into_iter().enumerate() {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                match attempt_download_single_url(client, url, referer.as_deref(), cookies).await {
                    SingleUrlAttempt::Success(bytes) => return Ok(bytes),
                    SingleUrlAttempt::TryNextReferer => continue 'referer_loop,
                    SingleUrlAttempt::DeadUrl => break 'referer_loop,
                    SingleUrlAttempt::TransientFailure => {
                        had_transient = true;
                        if attempt == 3 {
                            break;
                        }
                    }
                }
            }
        }
    }

    Err(had_transient)
}

async fn decode_image_with_fallback(bytes: &[u8]) -> Option<image::DynamicImage> {
    if let Ok(img) = image::load_from_memory(bytes) {
        return Some(img);
    }
    let ffmpeg = resolve_ffmpeg_binaries().0?;
    let mut child = Command::new(ffmpeg)
        .hide_window()
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(bytes).await;
    }
    let output = child.wait_with_output().await.ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    image::load_from_memory(&output.stdout).ok()
}

pub(crate) fn is_valid_comic_dimensions(width: u32, height: u32, min_dim: u32) -> bool {
    if width >= min_dim && height >= min_dim {
        return true;
    }
    // Horizontal or vertical webtoon slices (e.g. 960x180)
    let slice_long = min_dim.max(450);
    (width >= slice_long && height >= 120) || (height >= slice_long && width >= 120)
}

/// Imports a chapter directly from:
/// - A chapter webpage URL (auto-extracts comic pages from reader JSON, JS loaders/arrays, or HTML)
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
    let (referer_url, page_cookies, candidates): (String, Option<String>, Vec<ImageCandidate>) =
        if lines.len() > 1 {
            let first = Url::parse(&lines[0]).context("URL đầu tiên không hợp lệ")?;
            let origin = format!("{}://{}/", first.scheme(), first.host_str().unwrap_or(""));
            let cands = lines
                .iter()
                .map(|u| ImageCandidate {
                    url: u.clone(),
                    fallbacks: Vec::new(),
                })
                .collect();
            (origin, None, cands)
        } else {
            let page_url = Url::parse(&lines[0]).context("URL trang truyện không hợp lệ")?;
            let mut resp_opt = None;
            let mut last_err = None;
            for delay_ms in [0u64, 400, 1200] {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                match client
                    .get(page_url.clone())
                    .header(USER_AGENT, BROWSER_UA)
                    .header(ACCEPT, "text/html,application/xhtml+xml,image/*,*/*;q=0.8")
                    .header(ACCEPT_LANGUAGE, "vi-VN,vi;q=0.9,en-US;q=0.8,en;q=0.7")
                    .send()
                    .await
                {
                    Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                        last_err = Some(anyhow!("HTTP {}", r.status().as_u16()));
                    }
                    Ok(r) => {
                        resp_opt = Some(r);
                        break;
                    }
                    Err(e) => {
                        last_err = Some(anyhow!("Không kết nối được tới {page_url}: {e}"));
                    }
                }
            }
            let resp = resp_opt
                .ok_or_else(|| last_err.unwrap_or_else(|| anyhow!("Không kết nối được tới {page_url}")))?;

            let status = resp.status();
            let final_url = resp.url().clone();
            let cookies = extract_cookie_header(resp.headers());
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();

            if status.is_success() && content_type.starts_with("image/") {
                (
                    final_url.to_string(),
                    cookies,
                    vec![ImageCandidate {
                        url: final_url.to_string(),
                        fallbacks: Vec::new(),
                    }],
                )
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

                let extracted = extract_image_candidates_from_html(&html, &final_url, url_filter);
                if extracted.is_empty() {
                    return Err(anyhow!(
                        "Không tìm thấy ảnh truyện nào trong HTML trang này (có thể trang tải ảnh động bằng JavaScript hoặc bộ lọc URL quá hẹp)."
                    ));
                }
                (final_url.to_string(), cookies, extracted)
            }
        };

    let chapter = upsert_chapter(pool, &series.id, chapter_number, chapter_title).await?;
    let chapter_slug = slugify(chapter_number);
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &chapter_slug)?;

    let existing_pages = list_pages(pool, &chapter.id, ws.root()).await?;
    let mut seen_hashes: HashSet<String> = existing_pages.iter().map(|p| p.hash.clone()).collect();
    let mut next_idx: i64 = existing_pages.iter().map(|p| p.idx + 1).max().unwrap_or(0);

    let min_dim = min_dimension.max(64);
    let total_candidates = candidates.len();

    enum FetchedCandidate {
        Decoded {
            hash: String,
            width: u32,
            height: u32,
            png_bytes: Vec<u8>,
        },
        SkippedSmallOrInvalid,
        FailedTransient,
    }

    let mut results = stream::iter(candidates.into_iter().map(|cand| {
        let client = &client;
        let referer_url = referer_url.as_str();
        let cookies = page_cookies.as_deref();
        async move {
            let bytes = match download_image_bytes_resilient(client, &cand, referer_url, cookies).await {
                Ok(b) => b,
                Err(transient) => {
                    return if transient {
                        FetchedCandidate::FailedTransient
                    } else {
                        FetchedCandidate::SkippedSmallOrInvalid
                    };
                }
            };
            let hash = sha256_hex(&bytes);
            let Some(decoded) = decode_image_with_fallback(&bytes).await else {
                return FetchedCandidate::SkippedSmallOrInvalid;
            };
            let width = decoded.width();
            let height = decoded.height();
            if !is_valid_comic_dimensions(width, height, min_dim) {
                return FetchedCandidate::SkippedSmallOrInvalid;
            }
            let mut png_bytes = Cursor::new(Vec::new());
            if decoded.write_to(&mut png_bytes, ImageFormat::Png).is_err() {
                return FetchedCandidate::SkippedSmallOrInvalid;
            }
            FetchedCandidate::Decoded {
                hash,
                width,
                height,
                png_bytes: png_bytes.into_inner(),
            }
        }
    }))
    .buffered(6);

    let mut imported_count = 0usize;
    let mut skipped_duplicates = 0usize;
    let mut failed_downloads = 0usize;

    while let Some(item) = results.next().await {
        match item {
            FetchedCandidate::FailedTransient => failed_downloads += 1,
            FetchedCandidate::SkippedSmallOrInvalid => {}
            FetchedCandidate::Decoded {
                hash,
                width,
                height,
                png_bytes,
            } => {
                if seen_hashes.contains(&hash) {
                    skipped_duplicates += 1;
                    continue;
                }
                let file_name = format!("{:04}.png", next_idx + 1);
                let abs_page_path = chapter_dir.join("pages").join(&file_name);
                write_atomic(&abs_page_path, &png_bytes)?;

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
        }
    }

    if imported_count == 0 && skipped_duplicates == 0 {
        return Err(anyhow!(
            "Đã tìm thấy {} thẻ ảnh nhưng không tải được trang truyện hợp lệ nào (kích thước tối thiểu {}×{} px). Thử giảm ngưỡng kích thước hoặc kiểm tra bộ lọc URL.",
            total_candidates,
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

    #[test]
    fn extracts_inline_js_page_loop_like_wmanhua() {
        let html = r#"
            <html><body>
              <img src="/resource/favicon.ico" />
              <div id="comicPages">
                <img class="lazy" data-src="/resource/image/loading.svg" src="/resource/image/loading.svg" />
              </div>
              <script>
                var totalPages = parseInt('148');
                var imgBaseUrl = 'https://image4.wmanhua.com/mh/f4476ef7bdef479fbb3fca9211c65e4f/' + ('c0e7d3a3-8714-442e-b8b7-aef93a27dbf5' || '第559话') + '/';
                var pagesContainer = document.getElementById('comicPages');
                if (totalPages > 0 && pagesContainer) {
                    for (var i = 1; i <= totalPages; i++) {
                        img.setAttribute('data-src', imgBaseUrl + i + '.webp');
                    }
                }
              </script>
            </body></html>
        "#;
        let base = Url::parse("https://www.wmanhua.com/chapter/2403-1027237.html").unwrap();
        let urls = extract_image_urls_from_html(html, &base, None);
        assert_eq!(urls.len(), 148);
        assert_eq!(
            urls[0],
            "https://image4.wmanhua.com/mh/f4476ef7bdef479fbb3fca9211c65e4f/c0e7d3a3-8714-442e-b8b7-aef93a27dbf5/1.webp"
        );
        assert_eq!(
            urls[147],
            "https://image4.wmanhua.com/mh/f4476ef7bdef479fbb3fca9211c65e4f/c0e7d3a3-8714-442e-b8b7-aef93a27dbf5/148.webp"
        );
    }

    #[test]
    fn extracts_js_arrays_base64_next_data_and_rsc_payloads() {
        let base = Url::parse("https://comic.example/ch-10/").unwrap();

        let js_arr = r#"<script>var img_host = "https://cdn.comic.example/ch10"; var chapterImages = ["001.jpg", "002.webp"];</script>"#;
        assert_eq!(
            extract_image_urls_from_html(js_arr, &base, None),
            [
                "https://cdn.comic.example/ch10/001.jpg",
                "https://cdn.comic.example/ch10/002.webp"
            ]
        );

        let b64_payload = base64::engine::general_purpose::STANDARD
            .encode("https://cdn.example/p1.jpg$qingtiandy$https://cdn.example/p2.jpg");
        let qtcms = format!(r#"<script>var qTcms_S_m_murl_e = "{b64_payload}";</script>"#);
        assert_eq!(
            extract_image_urls_from_html(&qtcms, &base, None),
            ["https://cdn.example/p1.jpg", "https://cdn.example/p2.jpg"]
        );

        let next_data = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"chapter":{"images":["https://img.example/a.webp","https://img.example/b.webp"]}}}}</script>"#;
        assert_eq!(
            extract_image_urls_from_html(next_data, &base, None),
            ["https://img.example/a.webp", "https://img.example/b.webp"]
        );

        let rsc = r#"<script>self.__next_f.push([1,"{\"chapterImages\":[\"https://rsc.example/1.png\",\"https://rsc.example/2.png\"]}"])</script>"#;
        assert_eq!(
            extract_image_urls_from_html(rsc, &base, None),
            ["https://rsc.example/1.png", "https://rsc.example/2.png"]
        );
    }

    #[test]
    fn skips_placeholders_prefers_reader_container_keeps_srcset_and_avoids_false_asset_blocks() {
        let html = r#"
            <html><body>
              <div class="sidebar"><img src="/covers/other1.jpg"><img src="/covers/other2.jpg"></div>
              <div class="reading-content">
                <img data-original="/loading.svg" data-src="https://pixelmanga.com/avatar-king/001.webp" data-sv2="https://backup.example/001.webp" onerror="this.src='https://err.example/001.webp'" />
                <picture>
                  <source srcset="https://cdn.example/002-small.webp 400w, https://cdn.example/002-hd.webp 1200w" />
                  <img src="https://cdn.example/002.jpg" />
                </picture>
                <amp-img src="https://cdn.example/003.png"></amp-img>
              </div>
            </body></html>
        "#;
        let base = Url::parse("https://pixelmanga.com/read/1/").unwrap();
        let cands = extract_image_candidates_from_html(html, &base, None);
        assert_eq!(cands.len(), 3);
        assert_eq!(cands[0].url, "https://pixelmanga.com/avatar-king/001.webp");
        assert_eq!(
            cands[0].fallbacks,
            vec![
                "https://backup.example/001.webp",
                "https://err.example/001.webp"
            ]
        );
        assert_eq!(cands[1].url, "https://cdn.example/002-hd.webp");
        assert_eq!(cands[1].fallbacks, vec!["https://cdn.example/002.jpg"]);
        assert_eq!(cands[2].url, "https://cdn.example/003.png");
    }

    #[test]
    fn accepts_horizontal_webtoon_slices_and_rejects_banner_strips() {
        assert!(is_valid_comic_dimensions(960, 180, 250));
        assert!(is_valid_comic_dimensions(180, 960, 250));
        assert!(!is_valid_comic_dimensions(728, 90, 250));
        assert!(!is_valid_comic_dimensions(200, 200, 250));
        assert!(is_valid_comic_dimensions(300, 300, 250));
    }
}
