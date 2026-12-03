//! Local-only integration coverage for YouTube publishing. No saved credentials are used.
use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    ChapterMetadataSuggestion, LogoPosition, MotionPreset, PipelineStep, ReadingDirection,
    ShortClipSpec, ShortsPlanDocument, ShortsSettings, TimelineClip, TimelineDocument,
    TimelineSegment, VideoCard,
};
use pipeline_core::shorts::{save_chapter_shorts_plan, timeline_segments_hash};
use pipeline_core::timeline::{chapter_render_dir, save_chapter_timeline};
use pipeline_core::youtube::auth::{
    ApiConfig, Credentials, SCOPE_READONLY, SCOPE_UPLOAD, SESSION_EXPIRED_MESSAGE, authorize,
    pkce_challenge, refresh_access_token,
};
use pipeline_core::youtube::upload::{
    YoutubeUploadResult, is_uploading, is_uploading_compilation, is_uploading_short,
    publish_chapter_with, publish_compilation_with, publish_short_with, publish_shorts_batch_with,
    set_compilation_thumbnail_with, set_video_thumbnail_with,
};
use pipeline_core::youtube::{
    Privacy, PublishDocument, ShortPublishDraftInput, fit_metadata,
    get_chapter_shorts_publish_state, get_compilation_publish_state, get_publish_state,
    load_compilation_publish_document, load_publish_document,
    save_chapter_shorts_publish_documents, save_compilation_publish_document,
    save_publish_document, save_short_publish_document, tags_length,
};
use serde_json::{Value, json};
use sqlx::Row;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use url::Url;

const DEADLINE: Duration = Duration::from_secs(15);
const ACCESS: &str = "ya29.fake-access-token-youtube-integration";
const REFRESH: &str = "1//fake-refresh-token-youtube-integration";
const CLIENT_ID: &str = "fake-client-id";
const CLIENT_SECRET: &str = "GOCSPX-fake-client-secret";
const VIDEO: &[u8] = b"abcdefghij";
const JPEG: &[u8] = b"\xff\xd8fake-jpeg\xff\xd9";
const CHANNEL: &str = "fixture-channel";

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(DEADLINE, future)
        .await
        .expect("local YouTube operation timed out")
}

fn credentials() -> Credentials {
    Credentials {
        client_id: CLIENT_ID.into(),
        client_secret: CLIENT_SECRET.into(),
        refresh_token: REFRESH.into(),
    }
}

// An in-memory DB keeps SQLite handles out of the temporary directory, including on panic.
struct TempWorkspace(PathBuf);

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let parent = std::env::temp_dir();
        assert!(self.0.is_absolute());
        assert_eq!(self.0.parent(), Some(parent.as_path()));
        assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("youtube-test-"));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) if std::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary YouTube workspace cleanup failed ({}): {error}",
                        self.0.display()
                    );
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

struct Fixture {
    _temp: TempWorkspace,
    pool: SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    series: String,
    chapter: String,
    render: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        bounded(async {
            let root = std::env::temp_dir().join(format!("youtube-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let temp = TempWorkspace(root.clone());
            let ws = Workspace::new(root);
            ws.ensure_initialized().unwrap();
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .acquire_timeout(Duration::from_secs(5))
                .connect("sqlite::memory:")
                .await
                .unwrap();
            sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
            let series = create_series(&pool, "Truyện thử nghiệm", "auto", ReadingDirection::Ltr, "")
                .await
                .unwrap();
            let chapter = upsert_chapter(&pool, &series.id, "42", "").await.unwrap();
            let render = chapter_render_dir(&pool, &ws, &chapter.id).await.unwrap();
            std::fs::write(render.join("final_1080p.mp4"), VIDEO).unwrap();
            let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
            let fixture = Self {
                _temp: temp,
                pool,
                ws,
                engine,
                series: series.id,
                chapter: chapter.id,
                render,
            };
            fixture.save(&document()).await;
            fixture
        }).await
    }

    async fn save(&self, doc: &PublishDocument) {
        bounded(save_publish_document(&self.pool, &self.ws, &self.chapter, doc))
            .await.unwrap();
    }

    async fn publish(&self, mock: &Mock, allow_duplicate: bool, channel: &str) -> anyhow::Result<YoutubeUploadResult> {
        bounded(publish_chapter_with(
            &self.pool, &self.ws, &self.engine, &self.chapter, allow_duplicate,
            &mock.config(), &credentials(), channel,
        )).await
    }

    async fn job(&self) -> (String, String, Option<String>, i64) {
        bounded(sqlx::query_as(
            "SELECT id, status, error, attempts FROM jobs WHERE chapter_id = ? AND item_key = 'youtube_upload' ORDER BY rowid DESC LIMIT 1",
        ).bind(&self.chapter).fetch_one(&self.pool)).await.unwrap()
    }

    async fn uploads(&self) -> Vec<sqlx::sqlite::SqliteRow> {
        bounded(sqlx::query("SELECT * FROM uploads WHERE chapter_id = ? ORDER BY rowid")
            .bind(&self.chapter).fetch_all(&self.pool)).await.unwrap()
    }
}

fn document() -> PublishDocument {
    PublishDocument {
        title: "Tiêu đề chương 42".into(),
        description: "Mô tả tiếng Việt".into(),
        tags: vec!["truyện".into(), "chương mới".into()],
        made_for_kids: Some(false),
        upload_thumbnail: false,
        ..PublishDocument::default()
    }
}

#[derive(Clone, Debug)]
struct Request {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn path(&self) -> &str { self.target.split('?').next().unwrap() }
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map(String::as_str).unwrap_or("")
    }
    fn params(&self) -> BTreeMap<String, String> {
        Url::parse(&format!("http://127.0.0.1{}", self.target)).unwrap()
            .query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
    }
    fn json(&self) -> Value { serde_json::from_slice(&self.body).unwrap() }
    fn form(&self) -> BTreeMap<String, String> {
        url::form_urlencoded::parse(&self.body)
            .map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
    }
}

struct Step {
    method: &'static str,
    path: String,
    range: Option<String>,
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    hold: Option<Arc<Notify>>,
}

impl Step {
    fn new(method: &'static str, path: &str, status: u16, body: Value) -> Self {
        Self { method, path: path.into(), range: None, status, headers: vec![], body: body.to_string(), hold: None }
    }
    fn token() -> Self { Self::new("POST", "/token", 200, json!({"access_token": ACCESS})) }
    fn start(name: &str) -> Self {
        Self::new("POST", "/upload/videos", 200, json!({}))
            .header("Location", &format!("{{base}}/session/{name}?upload_id=fixture-session-secret"))
    }
    fn chunk(name: &str, range: &str, status: u16) -> Self {
        let mut step = Self::new("PUT", &format!("/session/{name}"), status, json!({}));
        step.range = Some(range.into());
        step
    }
    fn stored(name: &str, sent: &str, stored: Option<&str>) -> Self {
        let step = Self::chunk(name, sent, 308);
        match stored { Some(value) => step.header("Range", value), None => step }
    }
    fn complete(name: &str, range: &str, status: u16, id: &str, privacy: &str) -> Self {
        let mut step = Self::chunk(name, range, status);
        step.body = json!({"id": id, "status": {"privacyStatus": privacy, "uploadStatus": "uploaded"}}).to_string();
        step
    }
    fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into())); self
    }
    fn held(mut self, notify: &Arc<Notify>) -> Self { self.hold = Some(notify.clone()); self }
}

struct Mock {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    steps: Arc<Mutex<VecDeque<Step>>>,
    errors: Arc<Mutex<Vec<String>>>,
    server: JoinHandle<()>,
}

impl Mock {
    async fn new(steps: Vec<Step>) -> Self {
        let listener = bounded(TcpListener::bind("127.0.0.1:0")).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let pending = Arc::new(Mutex::new(VecDeque::from(steps)));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let (seen, script, problems, origin) = (requests.clone(), pending.clone(), errors.clone(), base.clone());
        let server = tokio::spawn(async move {
            // Aborting this task also drops the JoinSet and aborts held connections.
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let (seen, script, problems, origin) = (seen.clone(), script.clone(), problems.clone(), origin.clone());
                        connections.spawn(async move {
                            let outcome = tokio::time::timeout(DEADLINE, serve(stream, seen, script, problems.clone(), origin)).await;
                            match outcome {
                                Ok(Ok(())) => {},
                                Ok(Err(error)) => problems.lock().unwrap().push(error.to_string()),
                                Err(_) => problems.lock().unwrap().push("mock connection timed out".into()),
                            }
                        });
                    }
                    Some(result) = connections.join_next(), if !connections.is_empty() => {
                        if let Err(error) = result { problems.lock().unwrap().push(error.to_string()); }
                    }
                }
            }
        });
        Self { base, requests, steps: pending, errors, server }
    }
    fn config(&self) -> ApiConfig {
        ApiConfig {
            auth_url: format!("{}/consent", self.base),
            token_url: format!("{}/token", self.base),
            api_url: format!("{}/api", self.base),
            upload_url: format!("{}/upload", self.base),
            chunk_size: 4,
            retry_delay: Duration::from_millis(1),
        }
    }
    fn push(&self, steps: Vec<Step>) { self.steps.lock().unwrap().extend(steps); }
    fn seen(&self) -> Vec<Request> { self.requests.lock().unwrap().clone() }
    fn assert_done(&self) {
        let errors = self.errors.lock().unwrap().clone();
        assert!(errors.is_empty(), "mock errors: {errors:?}");
        assert_eq!(self.steps.lock().unwrap().len(), 0, "HTTP script was not consumed");
    }
    async fn wait_requests(&self, count: usize) {
        bounded(async {
            while self.requests.lock().unwrap().len() < count {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }).await;
    }
}

impl Drop for Mock { fn drop(&mut self) { self.server.abort(); } }

async fn read_request(stream: &mut TcpStream) -> anyhow::Result<Request> {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let header_end = loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") { break end + 4; }
        anyhow::ensure!(data.len() < 64 * 1024, "oversized mock HTTP header");
        let count = stream.read(&mut buffer).await?;
        anyhow::ensure!(count > 0, "EOF in mock HTTP headers");
        data.extend_from_slice(&buffer[..count]);
    };
    let head = std::str::from_utf8(&data[..header_end])?;
    let mut lines = head.lines();
    let mut first = lines.next().unwrap().split_whitespace();
    let method = first.next().unwrap().to_string();
    let target = first.next().unwrap().to_string();
    let headers: BTreeMap<String, String> = lines.filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string())).collect();
    anyhow::ensure!(!headers.contains_key("transfer-encoding"), "mock expects Content-Length");
    let length = headers.get("content-length").map(|n| n.parse::<usize>()).transpose()?.unwrap_or(0);
    while data.len() < header_end + length {
        let count = stream.read(&mut buffer).await?;
        anyhow::ensure!(count > 0, "EOF before the full Content-Length body");
        data.extend_from_slice(&buffer[..count]);
    }
    Ok(Request { method, target, headers, body: data[header_end..header_end + length].to_vec() })
}

async fn serve(
    mut stream: TcpStream,
    seen: Arc<Mutex<Vec<Request>>>,
    script: Arc<Mutex<VecDeque<Step>>>,
    errors: Arc<Mutex<Vec<String>>>,
    base: String,
) -> anyhow::Result<()> {
    let request = read_request(&mut stream).await?;
    // Pop the step before publishing the observation used by cancellation/concurrency tests.
    let step = script.lock().unwrap().pop_front();
    seen.lock().unwrap().push(request.clone());
    let step = step.unwrap_or_else(|| {
        errors.lock().unwrap().push(format!("unexpected request: {} {}", request.method, request.target));
        Step::new("?", "?", 400, json!({"error": "unexpected mock request"}))
    });
    let expected_range = step.range.as_deref().unwrap_or("");
    if request.method != step.method || request.path() != step.path || request.header("content-range") != expected_range {
        errors.lock().unwrap().push(format!(
            "expected {} {} {:?}, received {} {} {:?}", step.method, step.path, expected_range,
            request.method, request.path(), request.header("content-range"),
        ));
    }
    if let Some(hold) = &step.hold { hold.notified().await; }
    let mut response = format!("HTTP/1.1 {} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", step.status, step.body.len());
    for (key, value) in step.headers { response.push_str(&format!("{key}: {}\r\n", value.replace("{base}", &base))); }
    response.push_str("\r\n");
    response.push_str(&step.body);
    // A cancelled upload can close the connection while its response is held.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
    Ok(())
}

fn normal_transfer(session: &str, video: &str, privacy: &str) -> Vec<Step> {
    vec![
        Step::stored(session, "bytes 0-3/10", Some("bytes=0-3")),
        Step::stored(session, "bytes 4-7/10", Some("bytes=0-7")),
        Step::complete(session, "bytes 8-9/10", 201, video, privacy),
    ]
}

fn successful_upload(session: &str, video: &str, privacy: &str) -> Vec<Step> {
    let mut steps = vec![Step::token(), Step::start(session)];
    steps.extend(normal_transfer(session, video, privacy));
    steps
}

async fn assert_completed(f: &Fixture, id: &str, privacy: &str) {
    let uploads = f.uploads().await;
    let row = uploads.last().unwrap();
    assert_eq!(row.get::<String, _>("status"), "completed");
    assert_eq!(row.get::<String, _>("video_id"), id);
    assert_eq!(row.get::<String, _>("privacy"), privacy);
    assert_eq!(row.get::<i64, _>("bytes_sent"), VIDEO.len() as i64);
    assert_eq!(row.get::<i64, _>("total_bytes"), VIDEO.len() as i64);
    assert!(row.get::<Option<String>, _>("session_uri").is_none());
    let (_, status, error, attempts) = f.job().await;
    assert_eq!(status, "succeeded");
    assert_eq!(error, None);
    assert_eq!(attempts, 1);
    assert!(!is_uploading(&f.chapter));
}

// Criterion 1: metadata limits count Unicode characters and UTF-8 bytes separately.
#[test]
fn fit_metadata_sanitizes_and_truncates_on_unicode_boundaries() {
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: format!("  <{}>  ", "界é🦀".repeat(50)),
        description: format!("<{}>", "🦀".repeat(1251)),
        tags: vec!["  #truyện  ".into(), "#truyện".into(), " ##new, chapter ".into(), "<>".into(), " # ".into(), "  two   words  ".into()],
    });
    assert_eq!(fitted.title, "界é🦀".repeat(50).chars().take(100).collect::<String>());
    assert!(!fitted.title.contains(['<', '>']));
    assert_eq!(fitted.description, "🦀".repeat(1250));
    assert_eq!(fitted.description.len(), 5000);
    assert_eq!(fitted.tags, ["truyện", "new chapter", "two words"]);
    let uneven = fit_metadata(ChapterMetadataSuggestion {
        title: String::new(), description: format!("{}🦀", "a".repeat(4999)), tags: vec![],
    });
    assert_eq!(uneven.description, "a".repeat(4999));
}

#[test]
fn tags_length_counts_separators_quotes_and_unicode_and_fit_caps_at_500() {
    assert_eq!(tags_length(&[]), 0);
    assert_eq!(tags_length(&["é".into(), "two words".into(), "界".into()]), 15);
    assert_eq!(tags_length(&["a b".into()]), 5);
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: String::new(), description: String::new(),
        tags: vec!["界".repeat(496), "x y".into(), "a".into(), "b".into(), "界".repeat(501)],
    });
    assert_eq!(fitted.tags, ["界".repeat(496), "a".into(), "b".into()]);
    assert_eq!(tags_length(&fitted.tags), 500);
}

// Criterion 2: drafts are local, validated, and corruption is never silently replaced.
#[tokio::test]
async fn publish_document_defaults_and_roundtrip_through_render_publish_json() {
    let f = Fixture::new().await;
    let path = f.render.join("publish.json");
    std::fs::remove_file(&path).unwrap();
    let defaults = bounded(load_publish_document(&f.pool, &f.ws, &f.chapter)).await.unwrap();
    assert_eq!(defaults.privacy, Privacy::Private);
    assert_eq!(defaults.made_for_kids, None);
    assert!(defaults.contains_synthetic_media);
    assert_eq!(defaults.title, "Truyện thử nghiệm - Chương 42");
    assert!(!path.exists(), "loading a default should not write a draft");
    let doc = PublishDocument {
        privacy: Privacy::Unlisted, made_for_kids: Some(true), contains_synthetic_media: false,
        notify_subscribers: false, upload_thumbnail: true, ..document()
    };
    f.save(&doc).await;
    assert_eq!(serde_json::from_slice::<PublishDocument>(&std::fs::read(&path).unwrap()).unwrap(), doc);
    assert_eq!(bounded(load_publish_document(&f.pool, &f.ws, &f.chapter)).await.unwrap(), doc);
    std::fs::write(f.render.join("thumbnail.jpg"), JPEG).unwrap();
    let state = bounded(get_publish_state(&f.pool, &f.ws, &f.chapter)).await.unwrap();
    assert_eq!(state.document, doc);
    assert_eq!(state.video.unwrap().size_bytes, VIDEO.len() as u64);
    assert_eq!(state.thumbnail_abs_path.as_deref(), Some(f.render.join("thumbnail.jpg").to_str().unwrap()));
    assert!(state.uploads.is_empty());
    assert!(!state.uploading);
}

#[tokio::test]
async fn save_rejects_invalid_drafts_without_overwriting_the_previous_document() {
    let f = Fixture::new().await;
    let original = std::fs::read(f.render.join("publish.json")).unwrap();
    let mut cases = Vec::new();
    let mut doc = document(); doc.title = "界".repeat(101); cases.push(("long title", doc));
    let mut doc = document(); doc.description = "🦀".repeat(1251); cases.push(("long description", doc));
    let mut doc = document(); doc.tags = vec!["a".repeat(501)]; cases.push(("long tags", doc));
    let mut doc = document(); doc.tags = vec!["a".repeat(498), "b".into()];
    doc.tags.push("c".into()); cases.push(("tag separators", doc));
    let mut doc = document(); doc.tags = vec![format!("{} b", "a".repeat(497))]; cases.push(("tag quotes", doc));
    for (label, field) in [("title brackets", 0), ("description brackets", 1), ("tag brackets", 2)] {
        for bracket in ["<", ">"] {
            let mut doc = document();
            match field { 0 => doc.title.push_str(bracket), 1 => doc.description.push_str(bracket), _ => doc.tags.push(bracket.into()) }
            cases.push((label, doc));
        }
    }
    let mut doc = document(); doc.tags = vec!["one,two".into()]; cases.push(("comma tag", doc));
    let mut doc = document(); doc.tags = vec!["  ".into()]; cases.push(("empty tag", doc));
    for category in ["", "24a", "-1", "２４"] {
        let mut doc = document(); doc.category_id = category.into(); cases.push(("non-numeric category", doc));
    }
    for (label, doc) in cases {
        assert!(bounded(save_publish_document(&f.pool, &f.ws, &f.chapter, &doc)).await.is_err(), "accepted {label}");
        assert_eq!(std::fs::read(f.render.join("publish.json")).unwrap(), original, "overwrote draft for {label}");
    }
    let boundary = PublishDocument { title: "界".repeat(100), description: "🦀".repeat(1250), tags: vec!["a".repeat(500)], ..document() };
    f.save(&boundary).await;
}

#[tokio::test]
async fn corrupted_publish_json_errors_and_is_preserved_byte_for_byte() {
    let f = Fixture::new().await;
    let raw = b"{\"title\": broken-json";
    std::fs::write(f.render.join("publish.json"), raw).unwrap();
    let error = bounded(load_publish_document(&f.pool, &f.ws, &f.chapter)).await.unwrap_err();
    assert!(format!("{error:#}").contains("publish.json"));
    assert_eq!(std::fs::read(f.render.join("publish.json")).unwrap(), raw);
}

// Criterion 3: validation must run before even requesting an access token.
#[tokio::test]
async fn upload_preconditions_reject_without_http_or_publish_jobs() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    let mut cases = Vec::new();
    let mut doc = document(); doc.title = "  ".into(); cases.push(("missing title", doc));
    let mut doc = document(); doc.made_for_kids = None; cases.push(("kids declaration", doc));
    for privacy in [Privacy::Public, Privacy::Unlisted] {
        let mut doc = document(); doc.privacy = privacy; doc.publish_at = Some("2099-01-01T00:00:00Z".into()); cases.push(("non-private schedule", doc));
    }
    for time in ["2000-01-01T00:00:00Z", "tomorrow", "2099-99-99T00:00:00Z"] {
        let mut doc = document(); doc.publish_at = Some(time.into()); cases.push(("bad schedule", doc));
    }
    for (label, doc) in cases {
        f.save(&doc).await;
        assert!(f.publish(&mock, false, CHANNEL).await.is_err(), "accepted {label}");
        assert!(!is_uploading(&f.chapter));
    }
    f.save(&document()).await;
    std::fs::remove_file(f.render.join("final_1080p.mp4")).unwrap();
    assert!(f.publish(&mock, false, CHANNEL).await.is_err());
    std::fs::write(f.render.join("final_1080p.mp4"), VIDEO).unwrap();
    let job = bounded(f.engine.enqueue_job(&f.chapter, PipelineStep::TimelineRender, "render", "fixture")).await.unwrap();
    bounded(sqlx::query("UPDATE jobs SET status = 'running' WHERE id = ?").bind(job).execute(&f.pool)).await.unwrap();
    assert!(f.publish(&mock, false, CHANNEL).await.is_err());
    assert!(mock.seen().is_empty());
    mock.assert_done();
    assert!(f.uploads().await.is_empty());
    let count: i64 = bounded(sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE item_key = 'youtube_upload'").fetch_one(&f.pool)).await.unwrap();
    assert_eq!(count, 0);
    assert!(!is_uploading(&f.chapter));
}

// Criterion 4: real HTTP serialization, chunk boundaries, durable completion and UI state.
#[tokio::test]
async fn happy_path_serializes_metadata_and_chunks_and_completes_upload_and_job() {
    let f = Fixture::new().await;
    let doc = PublishDocument {
        publish_at: Some("2099-01-01T00:00:00Z".into()), notify_subscribers: false,
        made_for_kids: Some(true), contains_synthetic_media: false, category_id: "22".into(), ..document()
    };
    f.save(&doc).await;
    let mock = Mock::new(successful_upload("happy", "video-happy", "private")).await;
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert_eq!(result.video_id, "video-happy");
    assert_eq!(result.watch_url, "https://www.youtube.com/watch?v=video-happy");
    assert_eq!(result.studio_url, "https://studio.youtube.com/video/video-happy/edit");
    assert!(!result.resumed);
    assert!(!result.thumbnail_set);
    assert!(result.warnings.is_empty());
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen[0].form()["grant_type"], "refresh_token");
    assert_eq!(seen[0].form()["refresh_token"], REFRESH);
    assert_eq!(seen[0].form()["client_id"], CLIENT_ID);
    assert_eq!(seen[0].form()["client_secret"], CLIENT_SECRET);
    let start = &seen[1];
    assert_eq!(start.params()["uploadType"], "resumable");
    assert_eq!(start.params()["part"], "snippet,status");
    assert_eq!(start.params()["notifySubscribers"], "false");
    assert_eq!(start.header("x-upload-content-length"), "10");
    assert_eq!(start.header("x-upload-content-type"), "video/mp4");
    assert_eq!(start.header("authorization"), format!("Bearer {ACCESS}"));
    let body = start.json();
    assert_eq!(body["snippet"]["title"], doc.title);
    assert_eq!(body["snippet"]["description"], doc.description);
    assert_eq!(body["snippet"]["tags"], json!(doc.tags));
    assert_eq!(body["snippet"]["categoryId"], "22");
    assert_eq!(body["status"], json!({"privacyStatus": "private", "selfDeclaredMadeForKids": true, "containsSyntheticMedia": false, "publishAt": "2099-01-01T00:00:00Z"}));
    let chunks = &seen[2..];
    assert_eq!(chunks.iter().flat_map(|r| r.body.clone()).collect::<Vec<_>>(), VIDEO);
    for chunk in chunks {
        assert_eq!(chunk.header("authorization"), format!("Bearer {ACCESS}"));
        assert_eq!(chunk.header("content-length").parse::<usize>().unwrap(), chunk.body.len());
        assert_eq!(chunk.header("content-type"), "video/mp4");
    }
    assert_completed(&f, "video-happy", "private").await;
    let state = bounded(get_publish_state(&f.pool, &f.ws, &f.chapter)).await.unwrap();
    assert_eq!(state.uploads.len(), 1);
    assert_eq!(state.uploads[0].video_id.as_deref(), Some("video-happy"));
    assert_eq!(state.uploads[0].status, "completed");
    assert!(!state.uploading);
}

#[tokio::test]
async fn incomplete_308_uses_server_offset_including_partial_storage_and_no_range() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![
        Step::token(), Step::start("partial"),
        Step::stored("partial", "bytes 0-3/10", None),
        Step::stored("partial", "bytes 0-3/10", Some("bytes=0-1")),
        Step::stored("partial", "bytes 2-5/10", Some("bytes=0-5")),
        Step::complete("partial", "bytes 6-9/10", 200, "video-partial", "private"),
    ]).await;
    f.publish(&mock, false, CHANNEL).await.unwrap();
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen[2].body, b"abcd");
    assert_eq!(seen[3].body, b"abcd");
    assert_eq!(seen[4].body, b"cdef");
    assert_eq!(seen[5].body, b"ghij");
    assert_eq!(seen[1].params()["notifySubscribers"], "true");
    assert!(seen[1].json()["status"].get("publishAt").is_none());
    assert_eq!(seen[1].json()["status"]["selfDeclaredMadeForKids"], false);
    assert_eq!(seen[1].json()["status"]["containsSyntheticMedia"], true);
    assert_completed(&f, "video-partial", "private").await;
}

// Criterion 5: transient failures require a status probe, not a blind chunk replay.
async fn transient_chunk_case(status: u16) {
    let f = Fixture::new().await;
    let failure = Step::chunk("retry", "bytes 4-7/10", status);
    let failure = if status == 429 { failure.header("Retry-After", "0") } else { failure };
    let mock = Mock::new(vec![
        Step::token(), Step::start("retry"),
        Step::stored("retry", "bytes 0-3/10", Some("bytes=0-3")),
        failure,
        // The server stored two bytes before reporting the failure.
        Step::stored("retry", "bytes */10", Some("bytes=0-5")),
        Step::complete("retry", "bytes 6-9/10", 201, "video-retry", "private"),
    ]).await;
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert_eq!(result.video_id, "video-retry");
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen[3].body, b"efgh");
    assert!(seen[4].body.is_empty());
    assert_eq!(seen[4].header("content-length"), "0");
    assert_eq!(seen[5].body, b"ghij");
    assert_completed(&f, "video-retry", "private").await;
}

#[tokio::test]
async fn chunk_500_queries_status_and_resumes_after_acknowledged_bytes() {
    transient_chunk_case(500).await;
}

#[tokio::test]
async fn chunk_503_queries_status_and_resumes_after_acknowledged_bytes() {
    transient_chunk_case(503).await;
}

#[tokio::test]
async fn chunk_429_honors_zero_retry_after_and_queries_status_before_resuming() {
    transient_chunk_case(429).await;
}

#[tokio::test]
async fn repeated_chunk_and_status_failures_stop_and_leave_a_resumable_row() {
    let f = Fixture::new().await;
    let mut steps = vec![Step::token(), Step::start("exhausted"), Step::chunk("exhausted", "bytes 0-3/10", 500)];
    for _ in 0..5 { steps.push(Step::chunk("exhausted", "bytes */10", 503)); }
    let mock = Mock::new(steps).await;
    let error = f.publish(&mock, false, CHANNEL).await.unwrap_err();
    assert!(error.to_string().contains("503"));
    mock.assert_done();
    assert_eq!(mock.seen().len(), 8);
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("status"), "uploading");
    assert_eq!(rows[0].get::<i64, _>("bytes_sent"), 0);
    assert_eq!(rows[0].get::<i64, _>("total_bytes"), 10);
    assert!(rows[0].get::<Option<String>, _>("session_uri").unwrap().starts_with(&mock.base));
    assert!(!rows[0].get::<String, _>("file_fingerprint").is_empty());
    assert!(!rows[0].get::<String, _>("request_hash").is_empty());
    let (_, status, error, attempts) = f.job().await;
    assert_eq!(status, "failed");
    assert!(error.unwrap().contains("503"));
    assert_eq!(attempts, 1, "the job must not retry the entire upload");
    assert!(!is_uploading(&f.chapter));
}

#[tokio::test]
async fn chunk_401_refreshes_once_and_retries_with_the_new_bearer_token() {
    let f = Fixture::new().await;
    let refreshed = "ya29.fake-refreshed-access-token";
    let mut steps = vec![
        Step::token(), Step::start("unauthorized"),
        Step::chunk("unauthorized", "bytes 0-3/10", 401),
        Step::new("POST", "/token", 200, json!({"access_token": refreshed})),
    ];
    steps.extend(normal_transfer("unauthorized", "video-renewed", "private"));
    let mock = Mock::new(steps).await;
    f.publish(&mock, false, CHANNEL).await.unwrap();
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen.iter().filter(|r| r.path() == "/token").count(), 2);
    assert_eq!(seen[2].header("authorization"), format!("Bearer {ACCESS}"));
    assert_eq!(seen[4].header("authorization"), format!("Bearer {refreshed}"));
    assert_eq!(seen[2].body, seen[4].body);
    assert_completed(&f, "video-renewed", "private").await;
}

// Create interrupted sessions through the public upload API rather than synthesizing hashes.
async fn fail_upload(f: &Fixture, mock: &Mock, finalizing: bool) {
    let mut steps = vec![
        Step::token(), Step::start("old"),
        Step::stored("old", "bytes 0-3/10", Some("bytes=0-3")),
    ];
    if finalizing {
        steps.push(Step::stored("old", "bytes 4-7/10", Some("bytes=0-7")));
        steps.push(Step::chunk("old", "bytes 8-9/10", 403));
    } else {
        steps.push(Step::chunk("old", "bytes 4-7/10", 403));
    }
    mock.push(steps);
    assert!(f.publish(mock, false, CHANNEL).await.is_err());
    mock.assert_done();
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("status"), if finalizing { "finalizing" } else { "uploading" });
    assert_eq!(f.job().await.1, "failed");
    assert!(!is_uploading(&f.chapter));
}

// Criterion 6: resuming reconciles the remote state before transmitting more video bytes.
#[tokio::test]
async fn failed_upload_resumes_same_session_and_preserves_its_upload_row() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, false).await;
    let original_id: String = f.uploads().await[0].get("id");
    let before = mock.seen().len();
    mock.push(vec![
        Step::token(), Step::stored("old", "bytes */10", Some("bytes=0-5")),
        Step::complete("old", "bytes 6-9/10", 201, "video-resumed", "private"),
    ]);
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert!(result.resumed);
    assert!(result.warnings.is_empty());
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen.len() - before, 3);
    assert!(seen[before + 1].body.is_empty());
    assert_eq!(seen[before + 2].body, b"ghij");
    assert_eq!(seen.iter().filter(|r| r.path() == "/upload/videos").count(), 1);
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("id"), original_id);
    assert_completed(&f, "video-resumed", "private").await;
}

#[tokio::test]
async fn cancelled_upload_resumes_and_a_concurrent_publish_is_refused() {
    let f = Fixture::new().await;
    let release = Arc::new(Notify::new());
    let mock = Mock::new(vec![
        Step::token(), Step::start("cancelled"),
        Step::stored("cancelled", "bytes 0-3/10", Some("bytes=0-3")),
        Step::stored("cancelled", "bytes 4-7/10", Some("bytes=0-7")).held(&release),
    ]).await;
    let control = async {
        mock.wait_requests(4).await;
        assert!(is_uploading(&f.chapter));
        let state = bounded(get_publish_state(&f.pool, &f.ws, &f.chapter)).await.unwrap();
        assert!(state.uploading);
        let before = mock.seen().len();
        let second = f.publish(&mock, false, CHANNEL).await.unwrap_err();
        assert!(second.to_string().contains("đang được tải"));
        assert_eq!(mock.seen().len(), before);
        let (job, status, _, _) = f.job().await;
        assert_eq!(status, "running");
        assert!(bounded(f.engine.cancel_job(&job)).await.unwrap());
    };
    let (first, ()) = bounded(async { tokio::join!(f.publish(&mock, false, CHANNEL), control) }).await;
    assert!(first.unwrap_err().to_string().contains("hủy"));
    assert_eq!(f.job().await.1, "cancelled");
    assert!(!is_uploading(&f.chapter));
    assert_eq!(f.uploads().await[0].get::<String, _>("status"), "uploading");
    release.notify_one();
    mock.assert_done();
    mock.push(vec![
        Step::token(), Step::stored("cancelled", "bytes */10", Some("bytes=0-7")),
        Step::complete("cancelled", "bytes 8-9/10", 201, "video-after-cancel", "private"),
    ]);
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert!(result.resumed);
    mock.assert_done();
    assert_eq!(mock.seen().iter().filter(|r| r.path() == "/upload/videos").count(), 1);
    assert_eq!(f.uploads().await.len(), 1);
    assert_completed(&f, "video-after-cancel", "private").await;
}

async fn completed_state_case(status: u16, changed_metadata: bool) {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, true).await;
    if changed_metadata {
        let doc = PublishDocument { title: "New metadata after interruption".into(), ..document() };
        f.save(&doc).await;
    }
    let before = mock.seen().len();
    mock.push(vec![Step::token(), Step::complete("old", "bytes */10", status, "already-created", "private")]);
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert!(result.resumed);
    assert_eq!(result.video_id, "already-created");
    assert_eq!(result.warnings.is_empty(), !changed_metadata);
    if changed_metadata { assert!(result.warnings.iter().any(|w| w.contains("thông tin cũ"))); }
    mock.assert_done();
    let seen = mock.seen();
    assert_eq!(seen.len() - before, 2);
    assert!(seen[before + 1].body.is_empty(), "a complete remote session must not resend bytes");
    assert_eq!(f.uploads().await.len(), 1);
    assert_completed(&f, "already-created", "private").await;
}

#[tokio::test]
async fn resume_state_200_records_existing_video_without_resending_bytes() {
    completed_state_case(200, false).await;
}

#[tokio::test]
async fn resume_state_201_records_existing_video_and_warns_about_changed_metadata() {
    completed_state_case(201, true).await;
}

#[tokio::test]
async fn changed_metadata_abandons_incomplete_session_and_starts_a_new_one() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, false).await;
    let doc = PublishDocument { title: "Revised title".into(), ..document() };
    f.save(&doc).await;
    let mut steps = vec![
        Step::token(), Step::stored("old", "bytes */10", Some("bytes=0-3")), Step::start("revised"),
    ];
    steps.extend(normal_transfer("revised", "video-revised", "private"));
    mock.push(steps);
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert!(!result.resumed);
    mock.assert_done();
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get::<String, _>("status"), "abandoned");
    assert_eq!(rows[1].get::<String, _>("title"), doc.title);
    assert_ne!(rows[0].get::<String, _>("request_hash"), rows[1].get::<String, _>("request_hash"));
    assert_eq!(mock.seen().iter().rev().find(|r| r.path() == "/upload/videos").unwrap().json()["snippet"]["title"], doc.title);
    assert_completed(&f, "video-revised", "private").await;
}

#[tokio::test]
async fn gone_uploading_session_expires_and_starts_a_new_session() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, false).await;
    let mut steps = vec![Step::token(), Step::chunk("old", "bytes */10", 404), Step::start("replacement")];
    steps.extend(normal_transfer("replacement", "video-replacement", "private"));
    mock.push(steps);
    let result = f.publish(&mock, false, CHANNEL).await.unwrap();
    assert!(!result.resumed);
    mock.assert_done();
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get::<String, _>("status"), "expired");
    assert_completed(&f, "video-replacement", "private").await;
}

// Criterion 7: content identity, uncertain finalization, channel fencing, active claims.
#[tokio::test]
async fn duplicate_completed_file_requires_allow_duplicate_before_starting_a_session() {
    let f = Fixture::new().await;
    let mock = Mock::new(successful_upload("first", "first-video", "private")).await;
    f.publish(&mock, false, CHANNEL).await.unwrap();
    let before = mock.seen().len();
    let error = f.publish(&mock, false, CHANNEL).await.unwrap_err();
    assert!(error.to_string().contains("đã được đăng"));
    assert_eq!(mock.seen().len(), before);
    assert_eq!(f.uploads().await.len(), 1);
    mock.push(successful_upload("duplicate", "duplicate-video", "private"));
    assert!(!f.publish(&mock, true, CHANNEL).await.unwrap().resumed);
    mock.assert_done();
    assert_eq!(f.uploads().await.len(), 2);
    assert_completed(&f, "duplicate-video", "private").await;
}

#[tokio::test]
async fn gone_finalizing_session_becomes_unknown_and_blocks_until_allow_duplicate() {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, true).await;
    mock.push(vec![Step::token(), Step::chunk("old", "bytes */10", 404)]);
    assert!(f.publish(&mock, false, CHANNEL).await.is_err());
    mock.assert_done();
    assert_eq!(f.uploads().await[0].get::<String, _>("status"), "unknown");
    let before = mock.seen().len();
    assert!(f.publish(&mock, false, CHANNEL).await.is_err());
    assert_eq!(mock.seen().len(), before, "unknown outcome must not open another session");
    mock.push(successful_upload("explicit-duplicate", "new-video", "private"));
    f.publish(&mock, true, CHANNEL).await.unwrap();
    mock.assert_done();
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get::<String, _>("status"), "unknown");
    assert_completed(&f, "new-video", "private").await;
}

async fn changed_channel_case(finalizing: bool) {
    let f = Fixture::new().await;
    let mock = Mock::new(vec![]).await;
    fail_upload(&f, &mock, finalizing).await;
    let before = mock.seen().len();
    if finalizing {
        let error = f.publish(&mock, false, "other-channel").await.unwrap_err();
        assert!(error.to_string().contains("kênh khác"));
        assert_eq!(mock.seen().len(), before);
    }
    mock.push(successful_upload("other-channel", "other-channel-video", "private"));
    let result = f.publish(&mock, finalizing, "other-channel").await.unwrap();
    assert!(!result.resumed);
    mock.assert_done();
    let seen = mock.seen();
    assert!(seen[before..].iter().all(|r| r.path() != "/session/old"), "must never query another channel's session");
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get::<String, _>("status"), "abandoned");
    assert_eq!(rows[0].get::<String, _>("channel_id"), CHANNEL);
    assert_eq!(rows[1].get::<String, _>("channel_id"), "other-channel");
    assert_completed(&f, "other-channel-video", "private").await;
}

#[tokio::test]
async fn different_channel_never_reuses_an_incomplete_session() { changed_channel_case(false).await; }

#[tokio::test]
async fn different_channel_requires_allow_duplicate_when_old_session_is_finalizing() { changed_channel_case(true).await; }

#[tokio::test]
async fn rerendered_file_with_different_content_but_same_size_uploads_normally() {
    let f = Fixture::new().await;
    let mock = Mock::new(successful_upload("original", "original-video", "private")).await;
    f.publish(&mock, false, CHANNEL).await.unwrap();
    std::fs::write(f.render.join("final_1080p.mp4"), b"0123456789").unwrap();
    mock.push(successful_upload("rerender", "rerender-video", "private"));
    assert!(!f.publish(&mock, false, CHANNEL).await.unwrap().resumed);
    mock.assert_done();
    let rows = f.uploads().await;
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].get::<String, _>("file_fingerprint"), rows[1].get::<String, _>("file_fingerprint"));
    assert_eq!(rows[0].get::<String, _>("request_hash"), rows[1].get::<String, _>("request_hash"));
    let seen = mock.seen();
    let chunks = seen.iter().filter(|r| r.path() == "/session/rerender").flat_map(|r| r.body.clone()).collect::<Vec<_>>();
    assert_eq!(chunks, b"0123456789");
    assert_completed(&f, "rerender-video", "private").await;
}

#[tokio::test]
async fn compilation_publish_default_document_save_upload_and_thumbnail() {
    let f = Fixture::new().await;
    let ch10 = upsert_chapter(&f.pool, &f.series, "10", "").await.unwrap();
    let ch12 = upsert_chapter(&f.pool, &f.series, "12", "").await.unwrap();
    sqlx::query("UPDATE chapters SET summary = ? WHERE id = ?")
        .bind("Trận chiến mở màn.")
        .bind(&ch10.id)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE chapters SET summary = ? WHERE id = ?")
        .bind("Lật ngược thế cờ.")
        .bind(&ch12.id)
        .execute(&f.pool)
        .await
        .unwrap();

    let comp_id = uuid::Uuid::new_v4().to_string();
    let chapter_ids_json = serde_json::to_string(&vec![&ch10.id, &ch12.id]).unwrap();
    sqlx::query(
        "INSERT INTO compilations (id, series_id, source, chapter_ids_json, from_number, to_number, status) VALUES (?, ?, 'quick', ?, '10', '12', 'succeeded')",
    )
    .bind(&comp_id)
    .bind(&f.series)
    .bind(&chapter_ids_json)
    .execute(&f.pool)
    .await
    .unwrap();
    let item = pipeline_core::compilation::get_compilation(&f.pool, &comp_id)
        .await
        .unwrap();
    let comp_video = pipeline_core::compilation::compilation_video_path(&f.pool, &f.ws, &item)
        .await
        .unwrap();
    std::fs::create_dir_all(comp_video.parent().unwrap()).unwrap();
    std::fs::write(&comp_video, VIDEO).unwrap();
    sqlx::query("UPDATE compilations SET video_path = ? WHERE id = ?")
        .bind(comp_video.display().to_string())
        .bind(&comp_id)
        .execute(&f.pool)
        .await
        .unwrap();
    let comp_thumb = comp_video.parent().unwrap().join("thumbnail.jpg");
    std::fs::write(&comp_thumb, JPEG).unwrap();

    let defaults = bounded(load_compilation_publish_document(&f.pool, &f.ws, &comp_id))
        .await
        .unwrap();
    assert_eq!(defaults.title, "Truyện thử nghiệm - Chương 10–12");
    assert!(defaults.description.contains("Chương 10: Trận chiến mở màn."));
    assert!(defaults.description.contains("Chương 12: Lật ngược thế cờ."));

    let initial_state = bounded(get_compilation_publish_state(&f.pool, &f.ws, &comp_id))
        .await
        .unwrap();
    assert_eq!(
        initial_state.video.as_ref().unwrap().abs_path,
        comp_video.display().to_string()
    );
    assert_eq!(
        initial_state.thumbnail_abs_path.as_deref(),
        comp_thumb.to_str()
    );

    let doc = PublishDocument {
        title: "Tập gộp Chương 10–12".into(),
        description: "Mô tả tập gộp".into(),
        tags: vec!["gộp".into()],
        made_for_kids: Some(false),
        upload_thumbnail: true,
        ..PublishDocument::default()
    };
    bounded(save_compilation_publish_document(&f.pool, &f.ws, &comp_id, &doc))
        .await
        .unwrap();

    let mut steps = successful_upload("comp1", "comp-video-1", "private");
    steps.push(Step::new("POST", "/upload/thumbnails/set", 200, json!({})));
    let mock = Mock::new(steps).await;
    let res = bounded(publish_compilation_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &comp_id,
        false,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap();
    assert_eq!(res.video_id, "comp-video-1");
    assert!(res.thumbnail_set);
    assert!(!is_uploading_compilation(&comp_id));
    mock.assert_done();

    let chapter_uploads: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM uploads")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(chapter_uploads, 0);

    let dup_err = bounded(publish_compilation_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &comp_id,
        false,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap_err();
    assert!(dup_err.to_string().contains("đã được đăng"));

    mock.push(vec![
        Step::token(),
        Step::new("POST", "/upload/thumbnails/set", 200, json!({})),
    ]);
    bounded(set_compilation_thumbnail_with(
        &f.pool,
        &f.ws,
        &comp_id,
        "comp-video-1",
        &mock.config(),
        &credentials(),
    ))
    .await
    .unwrap();
    mock.assert_done();

    let bad_thumb = bounded(set_compilation_thumbnail_with(
        &f.pool,
        &f.ws,
        &comp_id,
        "non-existent-video",
        &mock.config(),
        &credentials(),
    ))
    .await
    .unwrap_err();
    assert!(bad_thumb.to_string().contains("lịch sử đăng của tập gộp"));

    sqlx::query("UPDATE compilations SET status = 'merging' WHERE id = ?")
        .bind(&comp_id)
        .execute(&f.pool)
        .await
        .unwrap();
    let merging_err = bounded(publish_compilation_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &comp_id,
        true,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap_err();
    assert!(merging_err.to_string().contains("đang ghép video"));
}

async fn setup_chapter_with_two_shorts(f: &Fixture, render_second: bool) -> (PathBuf, Option<PathBuf>) {
    let img = f.ws.root().join("panel.png");
    std::fs::write(&img, b"fake-png").unwrap();
    let segs = vec![
        TimelineSegment {
            segment_id: "s1".into(),
            idx: 0,
            text: "Đoạn cao trào 1!".into(),
            audio_abs_path: None,
            duration_ms: 15_000,
            pause_ms: 0,
            motion: MotionPreset::Static,
            clips: vec![TimelineClip {
                panel_id: "p1".into(),
                image_abs_path: img.display().to_string(),
                bbox: None,
                duration_ms: 15_000,
                motion: MotionPreset::Static,
            }],
        },
        TimelineSegment {
            segment_id: "s2".into(),
            idx: 1,
            text: "Đoạn cao trào 2!".into(),
            audio_abs_path: None,
            duration_ms: 15_000,
            pause_ms: 0,
            motion: MotionPreset::Static,
            clips: vec![TimelineClip {
                panel_id: "p2".into(),
                image_abs_path: img.display().to_string(),
                bbox: None,
                duration_ms: 15_000,
                motion: MotionPreset::Static,
            }],
        },
    ];
    let tl = TimelineDocument {
        chapter_id: f.chapter.clone(),
        fps: 24,
        width: 1920,
        height: 1080,
        bgm_path: None,
        bgm_volume: 0.12,
        burn_subtitles: true,
        logo_path: None,
        logo_position: LogoPosition::TopRight,
        logo_opacity: 0.85,
        intro: VideoCard::default(),
        outro: VideoCard::default(),
        segments: segs,
    };
    save_chapter_timeline(&f.pool, &f.ws, &tl).await.unwrap();

    let shorts_dir = chapter_render_dir(&f.pool, &f.ws, &f.chapter)
        .await
        .unwrap()
        .join("shorts");
    std::fs::create_dir_all(&shorts_dir).unwrap();
    let short1_mp4 = shorts_dir.join("short_01.mp4");
    std::fs::write(&short1_mp4, VIDEO).unwrap();
    let short2_mp4 = if render_second {
        let p = shorts_dir.join("short_02.mp4");
        std::fs::write(&p, b"1234567890").unwrap();
        Some(p)
    } else {
        None
    };

    let plan = ShortsPlanDocument {
        chapter_id: f.chapter.clone(),
        source_timeline_hash: timeline_segments_hash(&tl),
        planner_source: "heuristic".into(),
        planner_note: None,
        settings: ShortsSettings::default(),
        clips: vec![
            ShortClipSpec {
                id: "short_01".into(),
                index: 1,
                enabled: true,
                hook_title: "Cú lật kèo cực gắt".into(),
                caption: "Cú lật kèo cực gắt #truyentranh #review".into(),
                cut_reason: "Cao trào".into(),
                start_segment_idx: 0,
                end_segment_idx: 0,
                body_duration_ms: 15_000,
                intro_override: None,
                outro_override: None,
                output_abs_path: Some(short1_mp4.display().to_string()),
                srt_abs_path: None,
                rendered_duration_ms: Some(15_000),
                rendered_at: None,
            },
            ShortClipSpec {
                id: "short_02".into(),
                index: 2,
                enabled: true,
                hook_title: "Thân phận thật sự lộ diện".into(),
                caption: "Thân phận thật sự #shorts".into(),
                cut_reason: "Cliffhanger".into(),
                start_segment_idx: 1,
                end_segment_idx: 1,
                body_duration_ms: 15_000,
                intro_override: None,
                outro_override: None,
                output_abs_path: short2_mp4.as_ref().map(|p| p.display().to_string()),
                srt_abs_path: None,
                rendered_duration_ms: short2_mp4.as_ref().map(|_| 15_000),
                rendered_at: None,
            },
        ],
    };
    save_chapter_shorts_plan(&f.pool, &f.ws, &plan).await.unwrap();
    (short1_mp4, short2_mp4)
}

#[tokio::test]
async fn short_publish_default_metadata_save_and_single_upload() {
    let f = Fixture::new().await;
    setup_chapter_with_two_shorts(&f, false).await;

    let initial = bounded(get_chapter_shorts_publish_state(&f.pool, &f.ws, &f.chapter))
        .await
        .unwrap();
    assert_eq!(initial.items.len(), 2);
    let first = &initial.items[0];
    assert!(first.document.title.contains("#shorts"));
    assert!(!first.document.upload_thumbnail);
    assert!(!first.document.notify_subscribers);
    assert!(first.video.is_some());
    assert!(initial.items[1].video.is_none());

    let mut doc = first.document.clone();
    doc.title = "Short Phần 1 Cực Căng #shorts".into();
    doc.made_for_kids = Some(false);
    bounded(save_short_publish_document(
        &f.pool,
        &f.ws,
        &f.chapter,
        "short_01",
        &doc,
    ))
    .await
    .unwrap();

    let mock = Mock::new(successful_upload("short1", "yt-short-1", "private")).await;
    let res = bounded(publish_short_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &f.chapter,
        "short_01",
        false,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap();
    assert_eq!(res.video_id, "yt-short-1");
    assert_eq!(res.watch_url, "https://www.youtube.com/shorts/yt-short-1");
    assert!(!res.thumbnail_set);
    assert!(!is_uploading_short(&f.chapter, "short_01"));
    mock.assert_done();

    let recorded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM short_uploads WHERE chapter_id = ? AND clip_id = 'short_01' AND status = 'completed'",
    )
    .bind(&f.chapter)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(recorded, 1);

    let dup_err = bounded(publish_short_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &f.chapter,
        "short_01",
        false,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap_err();
    assert!(dup_err.to_string().contains("đã được đăng"));
}

#[tokio::test]
async fn short_batch_publish_uploads_selected_clips_and_reports_partial_failures() {
    let f = Fixture::new().await;
    setup_chapter_with_two_shorts(&f, true).await;

    let initial = bounded(get_chapter_shorts_publish_state(&f.pool, &f.ws, &f.chapter))
        .await
        .unwrap();
    let drafts: Vec<ShortPublishDraftInput> = initial
        .items
        .iter()
        .map(|item| {
            let mut d = item.document.clone();
            d.made_for_kids = Some(false);
            ShortPublishDraftInput {
                clip_id: item.clip_id.clone(),
                document: d,
            }
        })
        .collect();
    bounded(save_chapter_shorts_publish_documents(
        &f.pool,
        &f.ws,
        &f.chapter,
        &drafts,
    ))
    .await
    .unwrap();

    let mut steps = successful_upload("b1", "yt-batch-1", "private");
    steps.extend(successful_upload("b2", "yt-batch-2", "private"));
    let mock = Mock::new(steps).await;
    let batch_res = bounded(publish_shorts_batch_with(
        &f.pool,
        &f.ws,
        &f.engine,
        &f.chapter,
        &["short_01".into(), "short_02".into()],
        false,
        &mock.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap();
    assert_eq!(batch_res.succeeded, 2);
    assert_eq!(batch_res.failed, 0);
    assert_eq!(batch_res.items[0].result.as_ref().unwrap().video_id, "yt-batch-1");
    assert_eq!(batch_res.items[1].result.as_ref().unwrap().video_id, "yt-batch-2");
    mock.assert_done();

    // Partial failure: short_02 missing MP4 file on disk while short_01 allows duplicate upload
    let f2 = Fixture::new().await;
    setup_chapter_with_two_shorts(&f2, false).await;
    let initial2 = bounded(get_chapter_shorts_publish_state(&f2.pool, &f2.ws, &f2.chapter))
        .await
        .unwrap();
    let drafts2: Vec<ShortPublishDraftInput> = initial2
        .items
        .iter()
        .map(|item| {
            let mut d = item.document.clone();
            d.made_for_kids = Some(false);
            ShortPublishDraftInput {
                clip_id: item.clip_id.clone(),
                document: d,
            }
        })
        .collect();
    bounded(save_chapter_shorts_publish_documents(
        &f2.pool,
        &f2.ws,
        &f2.chapter,
        &drafts2,
    ))
    .await
    .unwrap();

    let mock2 = Mock::new(successful_upload("p1", "yt-partial-1", "private")).await;
    let partial = bounded(publish_shorts_batch_with(
        &f2.pool,
        &f2.ws,
        &f2.engine,
        &f2.chapter,
        &["short_01".into(), "short_02".into()],
        false,
        &mock2.config(),
        &credentials(),
        CHANNEL,
    ))
    .await
    .unwrap();
    assert_eq!(partial.succeeded, 1);
    assert_eq!(partial.failed, 1);
    assert!(partial.items[0].ok);
    assert!(!partial.items[1].ok);
    assert!(partial.items[1].error.as_deref().unwrap().contains("Chưa có file MP4"));
    mock2.assert_done();
}
