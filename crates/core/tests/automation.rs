//! Automation tests: new-chapter triggers (list and template modes), the production queue and
//! the automation settings. Each test uses its own temporary workspace and SQLite database and a
//! local 127.0.0.1 HTTP server. No paid providers, keyring, FFmpeg, Python or network access is
//! reached: production runs only fail in preflight, before any of those.
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, RgbImage};
use pipeline_core::Workspace;
use pipeline_core::automation::{
    Automation, enqueue_run, enqueue_run_with_options, list_runs, recover_interrupted_runs,
    reset_chapter_for_fresh_rebuild,
};
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use pipeline_core::project::save_project;
use pipeline_core::trigger::{
    check_series, due_series, extract_chapter_links, format_chapter_number, get_trigger,
    save_trigger,
};
use pipeline_core::workspace::sha256_hex;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

const SERIES_NAME: &str = "My Series";
const SERIES_SLUG: &str = "my-series";

// ---------------------------------------------------------------------------------------------
// Local HTTP site
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
enum Route {
    Html(String),
    Png(Vec<u8>),
    Status(u16),
    Redirect(String),
}

/// A tiny HTTP/1.1 server on 127.0.0.1. Routes can be changed while it runs; unknown paths get 404.
#[derive(Clone, Default)]
struct Site {
    routes: Arc<Mutex<HashMap<String, Route>>>,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Site {
    /// Starts the server and returns it with its base URL, e.g. `http://127.0.0.1:53124`.
    async fn start() -> (Self, String) {
        let site = Site::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = site.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let server = server.clone();
                tokio::spawn(async move { server.serve(stream).await });
            }
        });
        (site, base)
    }

    fn set(&self, path: &str, route: Route) {
        self.routes.lock().unwrap().insert(path.to_string(), route);
    }

    fn unset(&self, path: &str) {
        self.routes.lock().unwrap().remove(path);
    }

    /// Number of requests received for exactly this path (without query string).
    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().iter().filter(|p| p.as_str() == path).count()
    }

    /// Number of requests received for any path starting with `prefix`.
    fn hits_with_prefix(&self, prefix: &str) -> usize {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.starts_with(prefix))
            .count()
    }

    async fn serve(&self, mut stream: TcpStream) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16 * 1024 {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buf).to_string();
        let target = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_string();
        let path = target.split('?').next().unwrap_or("/").to_string();
        self.hits.lock().unwrap().push(path.clone());
        let route = self.routes.lock().unwrap().get(&path).cloned();
        let (status, extra_headers, body): (&str, String, Vec<u8>) = match route {
            None => (
                "404 Not Found",
                "Content-Type: text/plain\r\n".into(),
                b"not found".to_vec(),
            ),
            Some(Route::Html(html)) => (
                "200 OK",
                "Content-Type: text/html; charset=utf-8\r\n".into(),
                html.into_bytes(),
            ),
            Some(Route::Png(bytes)) => ("200 OK", "Content-Type: image/png\r\n".into(), bytes),
            Some(Route::Status(500)) => (
                "500 Internal Server Error",
                "Content-Type: text/plain\r\n".into(),
                b"boom".to_vec(),
            ),
            Some(Route::Status(_)) => (
                "404 Not Found",
                "Content-Type: text/plain\r\n".into(),
                b"not found".to_vec(),
            ),
            Some(Route::Redirect(to)) => ("302 Found", format!("Location: {to}\r\n"), Vec::new()),
        };
        let head = format!(
            "HTTP/1.1 {status}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(&body).await;
        let _ = stream.shutdown().await;
    }
}

/// Noisy RGB PNG of `side` x `side` pixels; different seeds give different bytes.
fn noisy_png(seed: u32, side: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(12_345);
    let img: RgbImage = ImageBuffer::from_fn(side, side, |_x, _y| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        Rgb([(state >> 16) as u8, (state >> 8) as u8, state as u8])
    });
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn chapter_page_path(number: &str) -> String {
    format!("/series/{SERIES_SLUG}/chapter-{number}")
}

fn image_path(page_key: &str, k: u32) -> String {
    format!("/img/{page_key}/{k}.png")
}

/// Publishes a chapter page at `page_path` with `count` noisy images. Returns the image bytes in
/// page order.
fn publish_at(site: &Site, page_path: &str, page_key: &str, count: u32) -> Vec<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut tags = String::new();
    for k in 1..=count {
        let path = image_path(page_key, k);
        let png = noisy_png(hash_seed(page_key) * 100 + k, 256);
        site.set(&path, Route::Png(png.clone()));
        tags.push_str(&format!("<img src=\"{path}\">\n"));
        bytes.push(png);
    }
    let html = format!("<html><body><h1>Chapter</h1>\n{tags}</body></html>");
    site.set(page_path, Route::Html(html));
    bytes
}

fn hash_seed(key: &str) -> u32 {
    key.bytes()
        .fold(7u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32))
        % 10_000
}

/// Publishes a regular chapter `number` of the test series.
fn publish_chapter(site: &Site, number: u32, count: u32) -> Vec<Vec<u8>> {
    publish_at(
        site,
        &chapter_page_path(&number.to_string()),
        &format!("ch{number}"),
        count,
    )
}

/// Series page listing the given chapter numbers as links, in the given order.
fn series_page(numbers: &[u32]) -> Route {
    let mut html = String::from("<html><body><a href=\"/\">Home</a>\n");
    for n in numbers {
        html.push_str(&format!(
            "<a href=\"/series/{SERIES_SLUG}/chapter-{n}\">Chapter {n}</a>\n"
        ));
    }
    html.push_str("</body></html>");
    Route::Html(html)
}

// ---------------------------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------------------------

struct Env {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
}

impl Env {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("automation-test-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, SERIES_NAME, "ko", ReadingDirection::Rtl, "")
            .await
            .unwrap();
        assert_eq!(series.slug, SERIES_SLUG);
        Self { pool, ws, series }
    }

    async fn close(self) {
        self.pool.close().await;
        assert_eq!(self.ws.root().parent(), Some(std::env::temp_dir().as_path()));
        // Windows may release SQLite WAL file handles shortly after pool.close resolves.
        for _ in 0..5 {
            if std::fs::remove_dir_all(self.ws.root()).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    fn engine(&self) -> JobEngine {
        JobEngine::new(self.pool.clone(), ResourceLimits::default())
    }

    fn list_source(&self, base: &str) -> String {
        format!("{base}/series/{SERIES_SLUG}")
    }

    /// Creates a chapter with one page row (and a real page file) that is already downloaded.
    async fn insert_existing_chapter(&self, number: &str) -> Chapter {
        let bytes = noisy_png(4242 + number.len() as u32, 256);
        let chapter = upsert_chapter(&self.pool, &self.series.id, number, "")
            .await
            .unwrap();
        let dir = self
            .ws
            .ensure_chapter_dirs(&self.series.slug, &slugify(number))
            .unwrap();
        let file = dir.join("pages").join("0001.png");
        std::fs::write(&file, &bytes).unwrap();
        let rel = file
            .strip_prefix(self.ws.root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES (?, ?, 0, ?, ?, 256, 256)")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&chapter.id)
            .bind(rel)
            .bind(sha256_hex(&bytes))
            .execute(&self.pool)
            .await
            .unwrap();
        chapter
    }

    async fn chapter(&self, number: &str) -> Option<Chapter> {
        list_chapters_by_series(&self.pool, &self.series.id)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.number == number)
    }

    async fn page_count(&self, number: &str) -> i64 {
        self.chapter(number).await.map_or(0, |c| c.page_count)
    }

    /// Page hashes of a chapter in page order.
    async fn page_hashes(&self, number: &str) -> Vec<String> {
        let chapter = self.chapter(number).await.expect("chapter exists");
        list_pages(&self.pool, &chapter.id, self.ws.root())
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.hash)
            .collect()
    }

    async fn trigger(&self) -> SeriesTrigger {
        get_trigger(&self.pool, &self.series.id)
            .await
            .unwrap()
            .expect("trigger saved")
    }

    async fn queued_trigger_runs(&self, number: &str) -> i64 {
        let Some(chapter) = self.chapter(number).await else {
            return 0;
        };
        sqlx::query_scalar("SELECT COUNT(*) FROM auto_runs WHERE chapter_id = ? AND source = 'trigger' AND status = 'queued'")
            .bind(&chapter.id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn total_runs(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM auto_runs")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn list_config(series_id: &str, source: &str) -> SeriesTriggerConfig {
    SeriesTriggerConfig {
        series_id: series_id.to_string(),
        enabled: true,
        mode: TriggerMode::List,
        source_url: source.to_string(),
        link_filter: String::new(),
        image_filter: String::new(),
        min_dimension: 100,
        min_pages: 3,
        interval_minutes: 60,
        max_per_check: 10,
        auto_produce: false,
        last_chapter: None,
    }
}

fn template_config(series_id: &str, source: &str) -> SeriesTriggerConfig {
    SeriesTriggerConfig {
        mode: TriggerMode::Template,
        ..list_config(series_id, source)
    }
}

/// Extracts `(number, url)` pairs from the links of a page.
fn links(html: &str, series_url: &str, filter: &str) -> Vec<(f64, String)> {
    let series = Url::parse(series_url).unwrap();
    extract_chapter_links(html, &series, filter)
        .into_iter()
        .map(|l| (l.number, l.url))
        .collect()
}

fn numbers(found: &[(f64, String)]) -> Vec<f64> {
    found.iter().map(|(n, _)| *n).collect()
}

// ---------------------------------------------------------------------------------------------
// A. Chapter link extraction
// ---------------------------------------------------------------------------------------------

#[test]
fn a_links_of_other_series_and_hosts_are_ignored_without_a_filter() {
    let html = r#"
        <a href="/series/my-series/chapter-1">Chapter 1</a>
        <a href="/series/other-series/chapter-2">Chapter 2</a>
        <a href="https://other.example/series/my-series/chapter-3">Chapter 3</a>
        <a href="/series/my-series/chapter-4">Chapter 4</a>
    "#;
    let found = links(html, "https://site.example/series/my-series", "");
    assert_eq!(numbers(&found), vec![1.0, 4.0]);
    assert_eq!(found[0].1, "https://site.example/series/my-series/chapter-1");
    assert_eq!(found[1].1, "https://site.example/series/my-series/chapter-4");
}

#[test]
fn a_link_filter_replaces_the_default_rule() {
    let html = r#"
        <a href="/read/abc/chuong-5">Chương 5</a>
        <a href="/truyen/abc/chapter-6">Chapter 6</a>
        <a href="https://site.example/read/abc/chuong-7">Chương 7</a>
    "#;
    let series = "https://site.example/truyen/abc";
    // With the filter only links containing "/read/" count.
    assert_eq!(numbers(&links(html, series, "/read/")), vec![5.0, 7.0]);
    // Without it, the same-host link that contains the slug counts as well.
    assert_eq!(numbers(&links(html, series, "")), vec![5.0, 6.0, 7.0]);
}

#[test]
fn a_links_inside_html_comments_and_scripts_are_ignored() {
    let html = r#"
        <!-- <a href="/s/my/chapter-8">Chapter 8</a> -->
        <script>var html = '<a href="/s/my/chapter-9">Chapter 9</a>';</script>
        <a href="/s/my/chapter-2">Chapter 2</a>
    "#;
    assert_eq!(numbers(&links(html, "https://site.example/s/my", "")), vec![2.0]);
}

#[test]
fn a_chapter_number_written_with_numeric_entities_is_read() {
    let html = r#"
        <a href="/s/my/c-12">Ch&#432;&#417;ng 12</a>
        <a href="/s/my/c-13">Ch&#x1B0;&#x1A1;ng 13</a>
    "#;
    assert_eq!(
        numbers(&links(html, "https://site.example/s/my", "")),
        vec![12.0, 13.0]
    );
}

#[test]
fn a_chapter_number_in_the_url_is_read_in_every_supported_form() {
    let html = r#"
        <a href="/s/my/chuong-12-5">Đọc</a>
        <a href="/s/my/chap-12/123456">Đọc</a>
        <a href="/s/my/view?episode_no=7">Đọc</a>
    "#;
    assert_eq!(
        numbers(&links(html, "https://site.example/s/my", "")),
        vec![7.0, 12.0, 12.5]
    );
}

#[test]
fn a_number_after_the_series_slug_is_read_from_a_bare_path_segment() {
    let html = r#"<a href="/truyen/my-series/9">Đọc</a>"#;
    assert_eq!(
        numbers(&links(html, "https://site.example/truyen/my-series", "")),
        vec![9.0]
    );
}

#[test]
fn cjk_chapter_forms_are_read() {
    let html = r#"
        <a href="/s/my/x1">第3话</a>
        <a href="/s/my/x2">4화</a>
    "#;
    assert_eq!(
        numbers(&links(html, "https://site.example/s/my", "")),
        vec![3.0, 4.0]
    );
}

#[test]
fn a_series_url_ending_in_a_numeric_id_or_html_still_matches_chapter_links() {
    let html = r#"
        <a href="/truyen/my-series/chap-3">Đọc</a>
        <a href="/truyen/my-series/chap-4.html">Đọc</a>
    "#;
    assert_eq!(
        numbers(&links(
            html,
            "https://site.example/truyen/my-series-12345.html",
            ""
        )),
        vec![3.0, 4.0]
    );
    assert_eq!(
        numbers(&links(
            html,
            "https://site.example/truyen/my-series-12345",
            ""
        )),
        vec![3.0, 4.0]
    );
}

/// Bare numeric chapter links (`/my-series/4`) under a series URL that ends in a numeric id.
/// The criterion says such series "still match chapter links without that suffix".
#[test]
fn a_bare_numeric_chapter_link_under_a_suffixed_series_url_is_read() {
    let html = r#"<a href="/truyen/my-series/4">Đọc</a>"#;
    assert_eq!(
        numbers(&links(
            html,
            "https://site.example/truyen/my-series-12345.html",
            ""
        )),
        vec![4.0]
    );
}

#[test]
fn links_are_sorted_ascending_and_the_first_link_of_a_number_wins() {
    let html = r#"
        <a href="/s/my/chapter-10">Chapter 10</a>
        <a href="/s/my/chapter-2-mirror">Chapter 2</a>
        <a href="/s/my/chapter-2">Chapter 2</a>
    "#;
    let found = links(html, "https://site.example/s/my", "");
    assert_eq!(
        found,
        vec![
            (2.0, "https://site.example/s/my/chapter-2-mirror".to_string()),
            (10.0, "https://site.example/s/my/chapter-10".to_string()),
        ]
    );
}

#[test]
fn format_chapter_number_drops_zero_decimals_only() {
    assert_eq!(format_chapter_number(12.0), "12");
    assert_eq!(format_chapter_number(12.5), "12.5");
    assert_eq!(format_chapter_number(0.25), "0.25");
    assert_eq!(format_chapter_number(100.0), "100");
}

// ---------------------------------------------------------------------------------------------
// B. Trigger settings and due schedule
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn b_save_trigger_round_trips_every_field() {
    let env = Env::new().await;
    let config = SeriesTriggerConfig {
        series_id: env.series.id.clone(),
        enabled: true,
        mode: TriggerMode::Template,
        source_url: "  https://site.example/truyen/chapter-{n}  ".into(),
        link_filter: "  /truyen/  ".into(),
        image_filter: "cdn.example".into(),
        min_dimension: 300,
        min_pages: 4,
        interval_minutes: 30,
        max_per_check: 7,
        auto_produce: false,
        last_chapter: Some(12.5),
    };
    let saved = save_trigger(&env.pool, &config).await.unwrap();
    let stored = env.trigger().await;
    for c in [&saved.config, &stored.config] {
        assert_eq!(c.series_id, env.series.id);
        assert!(c.enabled);
        assert_eq!(c.mode, TriggerMode::Template);
        assert_eq!(c.source_url, "https://site.example/truyen/chapter-{n}");
        assert_eq!(c.link_filter, "/truyen/");
        assert_eq!(c.image_filter, "cdn.example");
        assert_eq!(c.min_dimension, 300);
        assert_eq!(c.min_pages, 4);
        assert_eq!(c.interval_minutes, 30);
        assert_eq!(c.max_per_check, 7);
        assert!(!c.auto_produce);
        assert_eq!(c.last_chapter, Some(12.5));
    }
    assert!(stored.next_check_at.is_some(), "enabled trigger is scheduled");
    env.close().await;
}

#[tokio::test]
async fn b_save_trigger_rejects_invalid_settings_and_stores_nothing() {
    let env = Env::new().await;
    let sid = env.series.id.clone();
    let list_ok = list_config(&sid, "https://site.example/series/my-series");
    let template_ok = template_config(&sid, "https://site.example/truyen/chapter-{n}");

    let mut cases: Vec<(&str, SeriesTriggerConfig)> = Vec::new();
    cases.push((
        "non-http list url",
        SeriesTriggerConfig {
            source_url: "ftp://site.example/series".into(),
            ..list_ok.clone()
        },
    ));
    cases.push((
        "non-http template url",
        SeriesTriggerConfig {
            source_url: "ftp://site.example/chapter-{n}".into(),
            ..template_ok.clone()
        },
    ));
    cases.push((
        "template without {n}",
        SeriesTriggerConfig {
            source_url: "https://site.example/chapter-1".into(),
            ..template_ok.clone()
        },
    ));
    cases.push((
        "interval below 5 minutes",
        SeriesTriggerConfig {
            interval_minutes: 4,
            ..list_ok.clone()
        },
    ));
    cases.push((
        "max_per_check 0",
        SeriesTriggerConfig {
            max_per_check: 0,
            ..list_ok.clone()
        },
    ));
    cases.push((
        "max_per_check 11",
        SeriesTriggerConfig {
            max_per_check: 11,
            ..list_ok.clone()
        },
    ));
    cases.push((
        "negative last_chapter",
        SeriesTriggerConfig {
            last_chapter: Some(-1.0),
            ..list_ok.clone()
        },
    ));
    cases.push((
        "unknown series",
        SeriesTriggerConfig {
            series_id: "no-such-series".into(),
            ..list_ok.clone()
        },
    ));

    for (name, config) in &cases {
        assert!(
            save_trigger(&env.pool, config).await.is_err(),
            "{name} must be rejected"
        );
    }
    assert!(
        get_trigger(&env.pool, &sid).await.unwrap().is_none(),
        "no trigger row may be written by a rejected save"
    );
    assert!(get_trigger(&env.pool, "no-such-series").await.unwrap().is_none());
    env.close().await;
}

#[tokio::test]
async fn b_enabled_trigger_is_due_at_once_and_disabled_is_not() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    publish_chapter(&site, 1, 3);
    site.set("/series/my-series", series_page(&[1]));
    let enabled_id = env.series.id.clone();
    save_trigger(&env.pool, &list_config(&enabled_id, &env.list_source(&base)))
        .await
        .unwrap();

    let other = create_series(&env.pool, "Disabled One", "ko", ReadingDirection::Rtl, "")
        .await
        .unwrap();
    save_trigger(
        &env.pool,
        &SeriesTriggerConfig {
            enabled: false,
            ..list_config(&other.id, "https://site.example/series/disabled-one")
        },
    )
    .await
    .unwrap();

    let due = due_series(&env.pool).await.unwrap();
    assert!(due.contains(&enabled_id), "enabled trigger is due right away");
    assert!(!due.contains(&other.id), "disabled trigger is never due");

    // After a check the next check is an interval away, so the series is no longer due.
    let result = check_series(&env.pool, &env.ws, &enabled_id).await.unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    let due = due_series(&env.pool).await.unwrap();
    assert!(!due.contains(&enabled_id), "checked trigger waits for its interval");
    let next = env.trigger().await.next_check_at.unwrap();
    assert!(next >= env.trigger().await.last_checked_at.unwrap() + 60 * 60 - 2);
    env.close().await;
}

// ---------------------------------------------------------------------------------------------
// C. check_series, list mode
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn c1_first_check_records_latest_chapter_and_imports_nothing() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=5 {
        publish_chapter(&site, n, 3);
    }
    site.set("/series/my-series", series_page(&[5, 1, 3, 2, 4]));
    save_trigger(
        &env.pool,
        &list_config(&env.series.id, &env.list_source(&base)),
    )
    .await
    .unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.imported.is_empty());
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(env.trigger().await.config.last_chapter, Some(5.0));
    assert!(env.chapter("5").await.is_none());
    assert_eq!(site.hits_with_prefix("/img/"), 0, "no page image is downloaded");
    assert_eq!(env.total_runs().await, 0);
    env.close().await;
}

#[tokio::test]
async fn c2_later_check_imports_only_newer_chapters_in_order_up_to_the_limit() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=5 {
        publish_chapter(&site, n, 3);
    }
    site.set("/series/my-series", series_page(&[1, 2, 3, 4, 5]));
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.auto_produce = true;
    config.max_per_check = 2;
    save_trigger(&env.pool, &config).await.unwrap();
    check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(env.trigger().await.config.last_chapter, Some(5.0));

    for n in 6..=9 {
        publish_chapter(&site, n, 3);
    }
    site.set("/series/my-series", series_page(&[9, 6, 8, 7, 5, 4, 3, 2, 1]));
    let first = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(first.error.is_none(), "{:?}", first.error);
    assert_eq!(first.imported, vec!["6", "7"]);
    assert_eq!(env.trigger().await.config.last_chapter, Some(7.0));
    assert!(env.chapter("8").await.is_none(), "chapter beyond the limit is not imported");
    assert_eq!(env.page_count("6").await, 3);
    assert_eq!(env.page_count("7").await, 3);
    assert_eq!(env.queued_trigger_runs("6").await, 1, "one queued run per chapter");
    assert_eq!(env.queued_trigger_runs("7").await, 1, "one queued run per chapter");

    let second = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(second.imported, vec!["8", "9"]);
    assert_eq!(env.trigger().await.config.last_chapter, Some(9.0));
    assert_eq!(env.queued_trigger_runs("8").await, 1);
    assert_eq!(env.queued_trigger_runs("9").await, 1);
    assert_eq!(env.total_runs().await, 4);
    env.close().await;
}

#[tokio::test]
async fn c2_without_auto_produce_nothing_is_queued() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=3 {
        publish_chapter(&site, n, 3);
    }
    site.set("/series/my-series", series_page(&[1, 2, 3]));
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.auto_produce = false;
    config.last_chapter = Some(1.0);
    save_trigger(&env.pool, &config).await.unwrap();
    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(result.imported, vec!["2", "3"]);
    assert!(result.error.is_none());
    assert_eq!(env.total_runs().await, 0, "auto_produce=false queues nothing");
    env.close().await;
}

#[tokio::test]
async fn c3_existing_chapter_with_pages_is_not_downloaded_and_gets_no_run() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 6..=8 {
        publish_chapter(&site, n, 3);
    }
    site.set("/series/my-series", series_page(&[6, 7, 8]));
    env.insert_existing_chapter("7").await;
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.auto_produce = true;
    config.last_chapter = Some(5.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.imported, vec!["6", "8"]);
    assert_eq!(site.hits(&chapter_page_path("7")), 0, "chapter 7 is not fetched");
    assert_eq!(site.hits_with_prefix("/img/ch7/"), 0, "chapter 7 images are not fetched");
    assert_eq!(env.page_count("7").await, 1, "existing pages are untouched");
    assert_eq!(env.queued_trigger_runs("7").await, 0, "existing chapter gets no run");
    assert_eq!(env.queued_trigger_runs("6").await, 1);
    assert_eq!(env.queued_trigger_runs("8").await, 1);
    assert_eq!(env.trigger().await.config.last_chapter, Some(8.0));
    env.close().await;
}

#[tokio::test]
async fn c4_image_server_error_removes_the_chapter_and_the_next_check_recovers_it() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=5 {
        publish_chapter(&site, n, 3);
    }
    let ch6 = publish_chapter(&site, 6, 3);
    publish_chapter(&site, 7, 3);
    site.set("/series/my-series", series_page(&[1, 2, 3, 4, 5, 6, 7]));
    site.set(&image_path("ch6", 2), Route::Status(500));
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.auto_produce = true;
    config.last_chapter = Some(5.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let failed = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .expect("check_series reports fetch problems in its result, not as Err");
    assert!(failed.imported.is_empty());
    let error = failed.error.expect("the failure is in the result");
    assert!(error.contains("Chương 6"), "error names the chapter: {error}");

    assert!(env.chapter("6").await.is_none(), "chapter row removed");
    assert!(env.chapter("7").await.is_none(), "later chapters are not imported");
    let chapter_pages = env.ws.chapter_dir(SERIES_SLUG, "6").join("pages");
    let leftover = std::fs::read_dir(&chapter_pages)
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(leftover, 0, "page files of the failed chapter are removed");
    let trig = env.trigger().await;
    assert_eq!(trig.config.last_chapter, Some(5.0), "high-water mark does not advance");
    assert!(trig.last_error.as_deref().unwrap_or("").contains("Chương 6"));
    assert_eq!(env.total_runs().await, 0);

    // The server recovers; the next check imports chapter 6 completely and in order.
    site.set(&image_path("ch6", 2), Route::Png(ch6[1].clone()));
    let recovered = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(recovered.error.is_none(), "{:?}", recovered.error);
    assert_eq!(recovered.imported, vec!["6", "7"]);
    let trig = env.trigger().await;
    assert_eq!(trig.last_error, None);
    assert_eq!(trig.config.last_chapter, Some(7.0));
    let expected: Vec<String> = ch6.iter().map(|b| sha256_hex(b)).collect();
    assert_eq!(env.page_hashes("6").await, expected, "all pages, in order");
    assert_eq!(env.queued_trigger_runs("6").await, 1);
    env.close().await;
}

#[tokio::test]
async fn c5_fewer_pages_than_min_pages_is_treated_as_a_failure() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=5 {
        publish_chapter(&site, n, 3);
    }
    publish_chapter(&site, 6, 2);
    publish_chapter(&site, 7, 3);
    site.set("/series/my-series", series_page(&[5, 6, 7]));
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.auto_produce = true;
    config.min_pages = 3;
    config.last_chapter = Some(5.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.imported.is_empty());
    let error = result.error.expect("too few pages is an error");
    assert!(error.contains("2 trang"), "{error}");
    assert!(env.chapter("6").await.is_none(), "partial chapter is removed");
    assert!(env.chapter("7").await.is_none());
    let trig = env.trigger().await;
    assert_eq!(trig.config.last_chapter, Some(5.0));
    assert!(trig.last_error.is_some());
    assert_eq!(env.total_runs().await, 0);
    env.close().await;
}

#[tokio::test]
async fn c6_an_image_answering_404_does_not_block_the_import() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    let ch6 = publish_chapter(&site, 6, 4);
    site.set("/series/my-series", series_page(&[6]));
    site.unset(&image_path("ch6", 2));
    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.min_pages = 3;
    config.last_chapter = Some(5.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.imported, vec!["6"]);
    assert_eq!(env.trigger().await.config.last_chapter, Some(6.0));
    let expected: Vec<String> = [0usize, 2, 3].iter().map(|&i| sha256_hex(&ch6[i])).collect();
    assert_eq!(env.page_hashes("6").await, expected, "the 404 image is skipped, the rest in order");
    env.close().await;
}

#[tokio::test]
async fn c7_interrupted_download_is_discarded_and_downloaded_again() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    let ch6 = publish_chapter(&site, 6, 3);
    site.set("/series/my-series", series_page(&[5, 6]));

    let mut config = list_config(&env.series.id, &env.list_source(&base));
    config.last_chapter = Some(5.0);
    save_trigger(&env.pool, &config).await.unwrap();

    // Leftover of an interrupted download: one partial page and only the 'import' job.
    let partial = noisy_png(999, 256);
    let partial_chapter = env.insert_existing_chapter("6").await;
    let partial_hash = sha256_hex(&partial);
    let partial_file = env.ws.chapter_dir(SERIES_SLUG, "6").join("pages").join("0001.png");
    std::fs::write(&partial_file, &partial).unwrap();
    sqlx::query("UPDATE pages SET hash = ? WHERE chapter_id = ?")
        .bind(&partial_hash)
        .bind(&partial_chapter.id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO jobs (id, chapter_id, step, item_key, status, attempts, input_hash) VALUES (?, ?, 'import', 'web_url', 'succeeded', 1, 'x')")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&partial_chapter.id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE series_triggers SET pending_chapter = '6' WHERE series_id = ?")
        .bind(&env.series.id)
        .execute(&env.pool)
        .await
        .unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.imported, vec!["6"]);
    let hashes = env.page_hashes("6").await;
    assert!(!hashes.contains(&partial_hash), "the partial page is gone");
    assert_eq!(
        hashes,
        ch6.iter().map(|b| sha256_hex(b)).collect::<Vec<_>>(),
        "the chapter is downloaded again in full"
    );
    let trig = env.trigger().await;
    assert_eq!(trig.config.last_chapter, Some(6.0));
    let pending: Option<String> =
        sqlx::query_scalar("SELECT pending_chapter FROM series_triggers WHERE series_id = ?")
            .bind(&env.series.id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(pending, None, "no download is left pending");
    env.close().await;
}

// ---------------------------------------------------------------------------------------------
// D. check_series, template mode
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn d_template_mode_stops_without_error_at_a_404() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=3 {
        publish_at(&site, &format!("/truyen/chapter-{n}"), &format!("t{n}"), 3);
    }
    let source = format!("{base}/truyen/chapter-{{n}}");
    let mut config = template_config(&env.series.id, &source);
    config.last_chapter = Some(0.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(result.imported, vec!["1", "2", "3"]);
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(env.trigger().await.config.last_chapter, Some(3.0));
    assert_eq!(site.hits("/truyen/chapter-4"), 1, "chapter 4 was probed once");
    assert!(env.chapter("4").await.is_none());
    env.close().await;
}

#[tokio::test]
async fn d_template_mode_stops_without_error_at_a_redirect_to_another_path() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=2 {
        publish_at(&site, &format!("/truyen/chapter-{n}"), &format!("t{n}"), 3);
    }
    site.set("/truyen/chapter-3", Route::Redirect("/truyen/".into()));
    site.set("/truyen/", Route::Html("<html>home</html>".into()));
    let source = format!("{base}/truyen/chapter-{{n}}");
    let mut config = template_config(&env.series.id, &source);
    config.last_chapter = Some(0.0);
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(result.imported, vec!["1", "2"]);
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(env.trigger().await.config.last_chapter, Some(2.0));
    assert!(env.chapter("3").await.is_none());
    assert_eq!(site.hits_with_prefix("/img/t3/"), 0, "no images of the redirected chapter");
    env.close().await;
}

#[tokio::test]
async fn d_template_mode_stops_without_error_at_a_page_with_too_few_images() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    for n in 1..=2 {
        publish_at(&site, &format!("/truyen/chapter-{n}"), &format!("t{n}"), 3);
    }
    publish_at(&site, "/truyen/chapter-3", "t3", 1);
    let source = format!("{base}/truyen/chapter-{{n}}");
    let mut config = template_config(&env.series.id, &source);
    config.last_chapter = Some(0.0);
    config.min_pages = 3;
    save_trigger(&env.pool, &config).await.unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert_eq!(result.imported, vec!["1", "2"]);
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(env.trigger().await.config.last_chapter, Some(2.0));
    assert!(env.chapter("3").await.is_none());
    assert_eq!(site.hits_with_prefix("/img/t3/"), 0);
    env.close().await;
}

#[tokio::test]
async fn d_template_mode_without_start_point_reports_an_error() {
    let env = Env::new().await;
    let (site, base) = Site::start().await;
    publish_at(&site, "/truyen/chapter-1", "t1", 3);
    let source = format!("{base}/truyen/chapter-{{n}}");
    save_trigger(&env.pool, &template_config(&env.series.id, &source))
        .await
        .unwrap();

    let result = check_series(&env.pool, &env.ws, &env.series.id)
        .await
        .unwrap();
    assert!(result.imported.is_empty());
    let error = result.error.expect("template mode needs a start point");
    assert!(error.contains("Chỉ lấy chương sau số"), "{error}");
    assert!(env.trigger().await.last_error.is_some());
    assert!(env.chapter("1").await.is_none());
    assert_eq!(site.hits_with_prefix("/img/t1/"), 0);
    env.close().await;
}

// ---------------------------------------------------------------------------------------------
// E. Production queue
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn e_enqueueing_a_chapter_twice_keeps_one_run() {
    let env = Env::new().await;
    let chapter = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    let first = enqueue_run(&env.pool, &chapter.id, "quick", false)
        .await
        .unwrap();
    let second = enqueue_run(&env.pool, &chapter.id, "quick", false)
        .await
        .unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(first.status, JobStatus::Queued);
    assert_eq!(env.total_runs().await, 1);
    env.close().await;
}

#[tokio::test]
async fn e_confirm_flag_is_applied_to_a_queued_run() {
    let env = Env::new().await;
    let chapter = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    enqueue_run(&env.pool, &chapter.id, "quick", false)
        .await
        .unwrap();
    let flag = "SELECT confirm_overwrite FROM auto_runs WHERE chapter_id = ?";
    let before: i64 = sqlx::query_scalar(flag)
        .bind(&chapter.id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(before, 0);
    enqueue_run(&env.pool, &chapter.id, "quick", true)
        .await
        .unwrap();
    let after: i64 = sqlx::query_scalar(flag)
        .bind(&chapter.id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(after, 1);
    assert_eq!(env.total_runs().await, 1);
    env.close().await;
}

#[tokio::test]
async fn e_unknown_chapter_is_an_error_and_queues_nothing() {
    let env = Env::new().await;
    assert!(enqueue_run(&env.pool, "no-such-chapter", "quick", false)
        .await
        .is_err());
    assert_eq!(env.total_runs().await, 0);
    env.close().await;
}

#[tokio::test]
async fn e_cancel_run_cancels_a_queued_run_and_rejects_unknown_ids() {
    let env = Env::new().await;
    let chapter = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    let auto = Automation::new(env.pool.clone(), env.ws.clone(), env.engine());
    let run = auto.start_run(&chapter.id, false).await.unwrap();
    assert!(auto.cancel_run(&run.id).await.unwrap());
    let status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id = ?")
        .bind(&run.id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(status, "cancelled");
    assert!(!auto.cancel_run("no-such-run").await.unwrap());
    env.close().await;
}

#[tokio::test]
async fn e_recover_interrupted_runs_requeues_running_runs() {
    let env = Env::new().await;
    let chapter = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    let run = enqueue_run(&env.pool, &chapter.id, "quick", false)
        .await
        .unwrap();
    sqlx::query("UPDATE auto_runs SET status = 'running', started_at = datetime('now') WHERE id = ?")
        .bind(&run.id)
        .execute(&env.pool)
        .await
        .unwrap();
    assert_eq!(recover_interrupted_runs(&env.pool).await.unwrap(), 1);
    let (status, started): (String, Option<String>) =
        sqlx::query_as("SELECT status, started_at FROM auto_runs WHERE id = ?")
            .bind(&run.id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(status, "queued");
    assert_eq!(started, None);
    env.close().await;
}

#[tokio::test]
async fn e_run_next_on_an_empty_queue_returns_false() {
    let env = Env::new().await;
    let auto = Automation::new(env.pool.clone(), env.ws.clone(), env.engine());
    assert!(!auto.run_next().await.unwrap());
    env.close().await;
}

#[tokio::test]
async fn e_failed_productions_end_failed_without_jobs_and_the_queue_continues() {
    let env = Env::new().await;
    // A: no pages at all. B: pages, but no AI model is chosen in the default settings.
    let a = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    let b = env.insert_existing_chapter("2").await;
    let auto = Automation::new(env.pool.clone(), env.ws.clone(), env.engine());
    let run_a = auto.start_run(&a.id, false).await.unwrap();
    let run_b = auto.start_run(&b.id, false).await.unwrap();

    assert!(auto.run_next().await.unwrap());
    let row = |id: String| {
        let pool = env.pool.clone();
        async move {
            sqlx::query_as::<_, (String, Option<String>)>(
                "SELECT status, error FROM auto_runs WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let (status_a, error_a) = row(run_a.id.clone()).await;
    assert_eq!(status_a, "failed");
    let error_a = error_a.expect("failed run records its error");
    assert!(error_a.contains("trang"), "{error_a}");
    assert_eq!(row(run_b.id.clone()).await.0, "queued", "next run waits its turn");

    assert!(auto.run_next().await.unwrap());
    let (status_b, error_b) = row(run_b.id.clone()).await;
    assert_eq!(status_b, "failed");
    let error_b = error_b.expect("failed run records its error");
    assert!(error_b.contains("model"), "{error_b}");

    assert!(!auto.run_next().await.unwrap(), "queue is empty again");
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 0, "no jobs are created for failed preflight");
    env.close().await;
}

#[tokio::test]
async fn e_list_runs_is_newest_first_with_chapter_and_series() {
    let env = Env::new().await;
    let one = upsert_chapter(&env.pool, &env.series.id, "1", "").await.unwrap();
    let two = upsert_chapter(&env.pool, &env.series.id, "2", "").await.unwrap();
    let run1 = enqueue_run(&env.pool, &one.id, "quick", false).await.unwrap();
    let run2 = enqueue_run(&env.pool, &two.id, "trigger", false).await.unwrap();
    let runs = list_runs(&env.pool, 10).await.unwrap();
    assert_eq!(runs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec![run2.id.as_str(), run1.id.as_str()]);
    assert_eq!(runs[0].chapter_number, "2");
    assert_eq!(runs[0].series_name, SERIES_NAME);
    assert_eq!(runs[0].source, "trigger");
    assert_eq!(runs[1].chapter_number, "1");
    assert_eq!(runs[1].series_name, SERIES_NAME);
    assert_eq!(list_runs(&env.pool, 1).await.unwrap().len(), 1);
    env.close().await;
}

// ---------------------------------------------------------------------------------------------
// F. Automation settings
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn f_project_settings_without_automation_load_the_defaults() {
    let env = Env::new().await;
    let mut value = serde_json::to_value(ProjectSettings::default()).unwrap();
    value.as_object_mut().unwrap().remove("automation");
    value["genre"] = serde_json::json!("Tu tiên");
    sqlx::query("UPDATE series SET project_settings_json = ? WHERE id = ?")
        .bind(value.to_string())
        .bind(&env.series.id)
        .execute(&env.pool)
        .await
        .unwrap();

    let loaded = get_series_by_id(&env.pool, &env.series.id)
        .await
        .unwrap()
        .unwrap()
        .project_settings;
    // Proves the JSON was parsed (not replaced by defaults wholesale).
    assert_eq!(loaded.genre, "Tu tiên");
    assert_eq!(
        serde_json::to_value(&loaded.automation).unwrap(),
        serde_json::to_value(AutomationSettings::default()).unwrap()
    );
    env.close().await;
}

#[tokio::test]
async fn f_save_project_rejects_out_of_range_automation_settings() {
    let env = Env::new().await;
    let cases: Vec<(&str, Box<dyn Fn(&mut AutomationSettings)>)> = vec![
        ("target_minutes 0", Box::new(|a| a.target_minutes = 0.0)),
        ("bgm_volume 2", Box::new(|a| a.bgm_volume = 2.0)),
        ("logo_opacity 0", Box::new(|a| a.logo_opacity = 0.0)),
    ];
    for (name, change) in cases {
        let mut settings = ProjectSettings::default();
        change(&mut settings.automation);
        let result = save_project(
            &env.pool,
            &env.series.id,
            "Renamed",
            "ko",
            ReadingDirection::Rtl,
            "",
            AudioMode::Narration,
            &settings,
        )
        .await;
        assert!(result.is_err(), "{name} must be rejected");
    }
    let stored = get_series_by_id(&env.pool, &env.series.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, SERIES_NAME, "rejected save changes nothing");
    assert_eq!(
        serde_json::to_value(&stored.project_settings.automation).unwrap(),
        serde_json::to_value(AutomationSettings::default()).unwrap()
    );
    env.close().await;
}

#[tokio::test]
async fn f_save_project_persists_valid_automation_settings() {
    let env = Env::new().await;
    let mut settings = ProjectSettings::default();
    settings.automation = AutomationSettings {
        split_panels: false,
        clean_text: false,
        local_ocr: false,
        target_minutes: 7.5,
        motion: MotionPreset::ZoomIn,
        burn_subtitles: false,
        bgm_path: Some("C:/music/bgm.mp3".into()),
        bgm_volume: 0.3,
        logo_path: Some("C:/logo.png".into()),
        logo_position: LogoPosition::BottomLeft,
        logo_opacity: 0.5,
        upload_drive: false,
        ..AutomationSettings::default()
    };
    save_project(
        &env.pool,
        &env.series.id,
        SERIES_NAME,
        "ko",
        ReadingDirection::Rtl,
        "",
        AudioMode::Narration,
        &settings,
    )
    .await
    .unwrap();
    let stored = get_series_by_id(&env.pool, &env.series.id)
        .await
        .unwrap()
        .unwrap()
        .project_settings
        .automation;
    assert!(!stored.split_panels);
    assert!(!stored.clean_text);
    assert!(!stored.local_ocr);
    assert_eq!(stored.target_minutes, 7.5);
    assert_eq!(stored.motion, MotionPreset::ZoomIn);
    assert!(!stored.burn_subtitles);
    assert_eq!(stored.bgm_path.as_deref(), Some("C:/music/bgm.mp3"));
    assert_eq!(stored.bgm_volume, 0.3);
    assert_eq!(stored.logo_path.as_deref(), Some("C:/logo.png"));
    assert_eq!(stored.logo_position, LogoPosition::BottomLeft);
    assert_eq!(stored.logo_opacity, 0.5);
    assert!(!stored.upload_drive);
    env.close().await;
}

// ---------------------------------------------------------------------------------------------
// G. Fresh rebuild from scratch
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn g_fresh_rebuild_flag_persists_and_upgrades_queued_run() {
    let env = Env::new().await;
    let chapter = env.insert_existing_chapter("1").await;

    let normal = enqueue_run(&env.pool, &chapter.id, "quick", false)
        .await
        .unwrap();
    assert!(!normal.fresh_rebuild);

    let upgraded = enqueue_run_with_options(&env.pool, &chapter.id, "quick", false, true)
        .await
        .unwrap();
    assert_eq!(upgraded.id, normal.id);
    assert!(upgraded.fresh_rebuild);
    let confirm_overwrite: bool =
        sqlx::query_scalar("SELECT confirm_overwrite FROM auto_runs WHERE id = ?")
            .bind(&upgraded.id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(confirm_overwrite);
    env.close().await;
}

#[tokio::test]
async fn g_reset_chapter_for_fresh_rebuild_clears_derived_data_while_preserving_pages_and_earlier_memory()
 {
    use pipeline_core::story_memory::{MemoryCharacter, MemoryDocument, get_revision, save_memory};

    let env = Env::new().await;
    let c1 = env.insert_existing_chapter("1").await;
    let c2 = env.insert_existing_chapter("2").await;

    let rev = get_revision(&env.pool, &env.series.id).await.unwrap();
    save_memory(
        &env.pool,
        &c1.id,
        &MemoryDocument {
            summary: "Tóm tắt chương 1".into(),
            rolling_summary: "Mạch chương 1".into(),
            characters: vec![MemoryCharacter {
                name: "Trác Phàm".into(),
                personality: "Mưu mô".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        rev,
    )
    .await
    .unwrap();

    let rev = get_revision(&env.pool, &env.series.id).await.unwrap();
    save_memory(
        &env.pool,
        &c2.id,
        &MemoryDocument {
            summary: "Tóm tắt chương 2 cũ".into(),
            rolling_summary: "Mạch chương 2 cũ".into(),
            ..Default::default()
        },
        rev,
    )
    .await
    .unwrap();

    let c2_pages = list_pages(&env.pool, &c2.id, env.ws.root()).await.unwrap();
    let page_id = &c2_pages[0].id;
    let page_abs = std::path::PathBuf::from(&c2_pages[0].abs_path);
    assert!(page_abs.is_file());

    sqlx::query("INSERT INTO panels(id, page_id, idx, bbox_json, locked) VALUES('pan-c2', ?, 0, '{\"x\":0,\"y\":0,\"w\":100,\"h\":100}', 1)")
        .bind(page_id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO text_regions(id, page_id, panel_id, polygon_json, src_text, translation, edited, delivery_edited) VALUES('reg-c2', ?, 'pan-c2', '[]', 'orig', 'bản dịch cũ', 1, 1)")
        .bind(page_id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO visual_decisions(visual_id, chapter_id, page_id, panel_id, excluded, manual, reason) VALUES('pan-c2', ?, ?, 'pan-c2', 1, 1, 'manual')")
        .bind(&c2.id)
        .bind(page_id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO script_segments(id, chapter_id, idx, text, panel_ids_json, edited, audio_file) VALUES('seg-c2', ?, 0, 'Lời cũ', '[\"pan-c2\"]', 1, 'series/my-series/chapters/2/audio/seg_0001_abcd1234_aabbccddeeff.wav')")
        .bind(&c2.id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO jobs(id, chapter_id, step, item_key, status, input_hash) VALUES('job-import', ?, 'import', 'import', 'succeeded', 'h0')")
        .bind(&c2.id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO jobs(id, chapter_id, step, item_key, status, input_hash) VALUES('job-vision', ?, 'vision_scene', 'page_001_1', 'succeeded', 'h1')")
        .bind(&c2.id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO api_calls(id, job_id, provider, model, tokens_in, tokens_out, est_cost, latency_ms) VALUES('call-1', 'job-vision', 'openai', 'gpt-4o', 10, 5, 0.01, 100)")
        .execute(&env.pool)
        .await
        .unwrap();

    let c2_dir = env.ws.ensure_chapter_dirs(&env.series.slug, &slugify("2")).unwrap();
    std::fs::write(c2_dir.join("clean").join("0001.png"), b"clean").unwrap();
    std::fs::write(c2_dir.join("masks").join("0001_auto.png"), b"mask").unwrap();
    std::fs::write(c2_dir.join("ai").join("scenes.json"), b"[]").unwrap();
    std::fs::write(
        c2_dir.join("audio").join("seg_0001_abcd1234_aabbccddeeff.wav"),
        b"wav",
    )
    .unwrap();
    std::fs::write(c2_dir.join("render").join("timeline.json"), b"{}").unwrap();
    std::fs::write(c2_dir.join("render").join("final_1080p.mp4"), b"mp4").unwrap();

    let tts_cache = env.ws.cache_dir().join("tts");
    std::fs::create_dir_all(&tts_cache).unwrap();
    let c2_cached_wav = tts_cache.join("aabbccddeeff00112233.wav");
    let c1_cached_wav = tts_cache.join("11223344556677889900.wav");
    std::fs::write(&c2_cached_wav, b"c2-wav").unwrap();
    std::fs::write(&c1_cached_wav, b"c1-wav").unwrap();

    let warnings = reset_chapter_for_fresh_rebuild(&env.pool, &env.ws, &c2.id)
        .await
        .unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");

    // Preserved: Chapter 2 pages, Chapter 1 memory, Chapter 1 TTS cache, API call history, import job
    assert_eq!(list_pages(&env.pool, &c2.id, env.ws.root()).await.unwrap().len(), 1);
    assert!(page_abs.is_file());
    assert!(c1_cached_wav.is_file());
    let memories = pipeline_core::story_memory::list_memories(&env.pool, &env.series.id)
        .await
        .unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].chapter_id, c1.id);
    assert!(!memories[0].stale);
    let api_calls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_calls WHERE id = 'call-1'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(api_calls, 1);
    let import_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = 'job-import'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(import_status, "succeeded");

    // Cleared: Chapter 2 derived DB rows, non-import jobs, files, and chapter TTS cache
    let panels_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM panels WHERE page_id = ?")
        .bind(page_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let regions_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM text_regions WHERE page_id = ?")
        .bind(page_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let decisions_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM visual_decisions WHERE chapter_id = ?")
        .bind(&c2.id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!((panels_count, regions_count, decisions_count), (0, 0, 0));
    assert!(list_script_segments(&env.pool, &c2.id).await.unwrap().is_empty());
    let vision_status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = 'job-vision'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(vision_status, "cancelled");
    assert!(!c2_dir.join("clean").join("0001.png").exists());
    assert!(!c2_dir.join("masks").join("0001_auto.png").exists());
    assert!(!c2_dir.join("ai").join("scenes.json").exists());
    assert!(!c2_dir.join("audio").join("seg_0001_abcd1234_aabbccddeeff.wav").exists());
    assert!(!c2_dir.join("render").join("timeline.json").exists());
    assert!(!c2_dir.join("render").join("final_1080p.mp4").exists());
    assert!(!c2_cached_wav.exists());
    // Recreated empty working dirs ready for fresh run
    assert!(c2_dir.join("clean").is_dir());
    assert!(c2_dir.join("ai").is_dir());
    assert!(c2_dir.join("audio").is_dir());
    env.close().await;
}

#[tokio::test]
async fn g_fresh_rebuild_preflight_failure_does_not_wipe_existing_chapter_data() {
    let env = Env::new().await;
    let chapter = env.insert_existing_chapter("1").await;
    let page_id = list_pages(&env.pool, &chapter.id, env.ws.root())
        .await
        .unwrap()[0]
        .id
        .clone();
    sqlx::query("INSERT INTO panels(id, page_id, idx, bbox_json) VALUES('keep-pan', ?, 0, '{\"x\":0,\"y\":0,\"w\":50,\"h\":50}')")
        .bind(&page_id)
        .execute(&env.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO script_segments(id, chapter_id, idx, text) VALUES('keep-seg', ?, 0, 'Giữ nguyên đoạn này')")
        .bind(&chapter.id)
        .execute(&env.pool)
        .await
        .unwrap();

    let auto = Automation::new(env.pool.clone(), env.ws.clone(), env.engine());
    let run = auto
        .start_run_with_options(&chapter.id, true, true)
        .await
        .unwrap();
    assert!(run.fresh_rebuild);
    assert!(auto.run_next().await.unwrap());

    let status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id = ?")
        .bind(&run.id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");

    let panels_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM panels WHERE id = 'keep-pan'")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(panels_count, 1);
    assert_eq!(
        list_script_segments(&env.pool, &chapter.id)
            .await
            .unwrap()
            .len(),
        1
    );
    env.close().await;
}
