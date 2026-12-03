//! Local-only integration tests for Google Drive hierarchy (video vs shorts) and safe local cleanup.

use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, create_series, upsert_chapter};
use pipeline_core::gdrive::{
    ResolvedDriveConfig, cleanup_uploaded_local_files, list_chapter_drive_uploads,
    preview_uploaded_local_cleanup, upload_chapter_render_to_drive_with,
    upload_chapter_shorts_to_drive_with,
};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    LogoPosition, MotionPreset, ReadingDirection, ShortClipSpec, ShortsPlanDocument,
    ShortsSettings, TimelineClip, TimelineDocument, TimelineSegment, VideoCard,
};
use pipeline_core::shorts::{
    chapter_shorts_dir, load_chapter_shorts_plan, save_chapter_shorts_plan,
};
use pipeline_core::timeline::{chapter_render_dir, save_chapter_timeline};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use url::Url;

const FAKE_TOKEN: &str = "ya29.fake-gdrive-test-token";

struct TempWorkspace(PathBuf);

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return,
            }
        }
    }
}

#[derive(Default)]
struct DriveState {
    folders: HashMap<(String, String), String>,
    created_folders: Vec<(String, String, String)>,
    uploaded_files: Vec<(String, Vec<String>, usize)>,
    sessions: HashMap<String, (String, Vec<String>)>,
    next_seq: usize,
}

struct MockDriveServer {
    base: String,
    state: Arc<Mutex<DriveState>>,
    handle: JoinHandle<()>,
}

impl Drop for MockDriveServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl MockDriveServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let state = Arc::new(Mutex::new(DriveState::default()));
        let state_ref = state.clone();
        let base_ref = base.clone();

        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let st = state_ref.clone();
                let origin = base_ref.clone();
                tokio::spawn(async move {
                    let _ = handle_conn(stream, st, origin).await;
                });
            }
        });

        Self {
            base,
            state,
            handle,
        }
    }

    fn api_base(&self) -> String {
        format!("{}/drive/v3", self.base)
    }

    fn upload_base(&self) -> String {
        format!("{}/upload/drive/v3", self.base)
    }
}

async fn read_http_request(
    stream: &mut TcpStream,
) -> std::io::Result<(String, String, BTreeMap<String, String>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "eof before headers",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    Ok((method, target, headers, body))
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let mut resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    stream.write_all(resp.as_bytes()).await
}

fn parse_drive_query(q: &str) -> (String, String) {
    let mut name = String::new();
    if let Some(rest) = q.split("name = '").nth(1) {
        if let Some(end) = rest.find('\'') {
            name = rest[..end].replace("\\'", "'");
        }
    }
    let parent = if let Some(rest) = q.split("' in parents").next() {
        rest.rsplit('\'').next().unwrap_or("root").to_string()
    } else {
        "root".to_string()
    };
    (parent, name)
}

async fn handle_conn(
    mut stream: TcpStream,
    state: Arc<Mutex<DriveState>>,
    origin: String,
) -> std::io::Result<()> {
    let (method, target, _headers, body) = read_http_request(&mut stream).await?;
    let url = Url::parse(&format!("http://127.0.0.1{target}")).unwrap();
    let path = url.path();

    if method == "GET" && path == "/drive/v3/files" {
        let q = url
            .query_pairs()
            .find(|(k, _)| k == "q")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        let (parent, name) = parse_drive_query(&q);
        let payload = {
            let st = state.lock().unwrap();
            let files = if let Some(id) = st.folders.get(&(parent, name.clone())) {
                vec![json!({ "id": id, "name": name })]
            } else {
                Vec::new()
            };
            json!({ "files": files }).to_string()
        };
        write_http_response(&mut stream, 200, &[], &payload).await?;
        return Ok(());
    }

    if method == "POST" && path == "/drive/v3/files" {
        let meta: Value = serde_json::from_slice(&body).unwrap_or_default();
        let name = meta["name"].as_str().unwrap_or("").to_string();
        let parent = meta["parents"][0]
            .as_str()
            .unwrap_or("root")
            .to_string();
        let payload = {
            let mut st = state.lock().unwrap();
            let id = if let Some(existing) = st.folders.get(&(parent.clone(), name.clone())) {
                existing.clone()
            } else {
                st.next_seq += 1;
                let new_id = format!("folder_{}", st.next_seq);
                st.folders
                    .insert((parent.clone(), name.clone()), new_id.clone());
                st.created_folders
                    .push((parent, name.clone(), new_id.clone()));
                new_id
            };
            json!({ "id": id, "name": name }).to_string()
        };
        write_http_response(&mut stream, 200, &[], &payload).await?;
        return Ok(());
    }

    if method == "POST" && path == "/upload/drive/v3/files" {
        let meta: Value = serde_json::from_slice(&body).unwrap_or_default();
        let name = meta["name"].as_str().unwrap_or("file.bin").to_string();
        let parents = meta["parents"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let session_id = {
            let mut st = state.lock().unwrap();
            st.next_seq += 1;
            let sid = format!("sess_{}", st.next_seq);
            st.sessions.insert(sid.clone(), (name, parents));
            sid
        };
        let loc = format!("{origin}/upload/session/{session_id}");
        write_http_response(&mut stream, 200, &[("Location", &loc)], "{}").await?;
        return Ok(());
    }

    if method == "PUT" && path.starts_with("/upload/session/") {
        let sid = path.trim_start_matches("/upload/session/");
        let payload = {
            let mut st = state.lock().unwrap();
            let (name, parents) = st
                .sessions
                .remove(sid)
                .unwrap_or_else(|| ("unknown.bin".to_string(), Vec::new()));
            st.next_seq += 1;
            let file_id = format!("file_{}", st.next_seq);
            st.uploaded_files
                .push((name.clone(), parents, body.len()));
            json!({
                "id": file_id,
                "name": name,
                "size": body.len().to_string(),
                "webViewLink": format!("https://drive.google.com/file/d/{}/view", file_id),
            })
            .to_string()
        };
        write_http_response(&mut stream, 200, &[], &payload).await?;
        return Ok(());
    }

    write_http_response(&mut stream, 404, &[], r#"{"error":"not found"}"#).await
}

struct TestEnv {
    _temp: TempWorkspace,
    pool: SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    series_id: String,
}

impl TestEnv {
    async fn new(series_name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gdrive-sync-{}", uuid::Uuid::new_v4()));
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
        let series = create_series(&pool, series_name, "auto", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
        Self {
            _temp: temp,
            pool,
            ws,
            engine,
            series_id: series.id,
        }
    }
}

fn drive_cfg(root_folder_id: &str, delete_local: bool) -> ResolvedDriveConfig {
    ResolvedDriveConfig {
        enabled: true,
        client_id: "test-client-id".into(),
        client_secret: "test-client-secret".into(),
        refresh_token: "test-refresh-token".into(),
        folder_id: root_folder_id.into(),
        auto_upload_1080p: true,
        upload_srt: true,
        auto_upload_shorts: true,
        delete_local_after_upload: delete_local,
        source: "test".into(),
    }
}

async fn seed_timeline(pool: &SqlitePool, ws: &Workspace, chapter_id: &str) {
    let seg = |idx: i64| TimelineSegment {
        segment_id: format!("seg-{idx}"),
        idx,
        text: format!("Câu thoại {idx}"),
        audio_abs_path: None,
        duration_ms: 8_000,
        pause_ms: 0,
        motion: MotionPreset::Static,
        clips: vec![TimelineClip {
            panel_id: format!("p-{idx}"),
            image_abs_path: format!("p{idx}.png"),
            bbox: None,
            duration_ms: 8_000,
            motion: MotionPreset::Static,
        }],
    };
    save_chapter_timeline(
        pool,
        ws,
        &TimelineDocument {
            chapter_id: chapter_id.into(),
            fps: 24,
            width: 1280,
            height: 720,
            bgm_path: None,
            bgm_volume: 0.1,
            burn_subtitles: true,
            logo_path: None,
            logo_position: LogoPosition::TopRight,
            logo_opacity: 0.85,
            intro: VideoCard::default(),
            outro: VideoCard::default(),
            segments: vec![seg(0), seg(1)],
        },
    )
    .await
    .unwrap();
}

fn sample_clip(id: &str, idx: usize, mp4: &std::path::Path, srt: &std::path::Path) -> ShortClipSpec {
    ShortClipSpec {
        id: id.into(),
        index: idx,
        enabled: true,
        hook_title: format!("Hook {idx}"),
        caption: format!("Caption {idx}"),
        cut_reason: String::new(),
        start_segment_idx: 0,
        end_segment_idx: 1,
        body_duration_ms: 15_000,
        intro_override: None,
        outro_override: None,
        output_abs_path: Some(mp4.to_string_lossy().into_owned()),
        srt_abs_path: Some(srt.to_string_lossy().into_owned()),
        rendered_duration_ms: Some(15_000),
        rendered_at: None,
    }
}

#[tokio::test]
async fn drive_folder_hierarchy_splits_video_and_shorts_by_series_and_chapter_and_reuses_folders() {
    let env = TestEnv::new("Đại Quản Gia / Tập 1").await;
    let ch10 = upsert_chapter(&env.pool, &env.series_id, "10", "")
        .await
        .unwrap();
    let ch11 = upsert_chapter(&env.pool, &env.series_id, "11", "")
        .await
        .unwrap();

    // Main video + SRT for chapter 10
    let render10 = chapter_render_dir(&env.pool, &env.ws, &ch10.id)
        .await
        .unwrap();
    std::fs::write(render10.join("final_1080p.mp4"), b"main-video-10-bytes").unwrap();
    std::fs::write(render10.join("subs.srt"), b"1\n00:00:00,000 --> 00:00:01,000\nHi").unwrap();

    // Shorts for chapter 10 (2 clips + SRT) & chapter 11 (1 clip)
    let shorts10 = chapter_shorts_dir(&env.pool, &env.ws, &ch10.id)
        .await
        .unwrap();
    std::fs::create_dir_all(&shorts10).unwrap();
    let c10_1_mp4 = shorts10.join("short_01.mp4");
    let c10_1_srt = shorts10.join("short_01.srt");
    let c10_2_mp4 = shorts10.join("short_02.mp4");
    let c10_2_srt = shorts10.join("short_02.srt");
    std::fs::write(&c10_1_mp4, b"short10-1").unwrap();
    std::fs::write(&c10_1_srt, b"srt10-1").unwrap();
    std::fs::write(&c10_2_mp4, b"short10-2").unwrap();
    std::fs::write(&c10_2_srt, b"srt10-2").unwrap();
    seed_timeline(&env.pool, &env.ws, &ch10.id).await;
    save_chapter_shorts_plan(
        &env.pool,
        &env.ws,
        &ShortsPlanDocument {
            chapter_id: ch10.id.clone(),
            source_timeline_hash: "h10".into(),
            planner_source: "manual".into(),
            planner_note: None,
            settings: ShortsSettings::default(),
            clips: vec![
                sample_clip("c10_1", 1, &c10_1_mp4, &c10_1_srt),
                sample_clip("c10_2", 2, &c10_2_mp4, &c10_2_srt),
            ],
        },
    )
    .await
    .unwrap();

    let shorts11 = chapter_shorts_dir(&env.pool, &env.ws, &ch11.id)
        .await
        .unwrap();
    std::fs::create_dir_all(&shorts11).unwrap();
    let c11_1_mp4 = shorts11.join("short_01.mp4");
    let c11_1_srt = shorts11.join("short_01.srt");
    std::fs::write(&c11_1_mp4, b"short11-1").unwrap();
    std::fs::write(&c11_1_srt, b"srt11-1").unwrap();
    seed_timeline(&env.pool, &env.ws, &ch11.id).await;
    save_chapter_shorts_plan(
        &env.pool,
        &env.ws,
        &ShortsPlanDocument {
            chapter_id: ch11.id.clone(),
            source_timeline_hash: "h11".into(),
            planner_source: "manual".into(),
            planner_note: None,
            settings: ShortsSettings::default(),
            clips: vec![sample_clip("c11_1", 1, &c11_1_mp4, &c11_1_srt)],
        },
    )
    .await
    .unwrap();

    let mock = MockDriveServer::start().await;
    let client = Client::new();
    let cfg = drive_cfg("root_drive_folder", false);

    let main_res = upload_chapter_render_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch10.id,
        false,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();
    assert!(main_res.srt_file_id.is_some());
    assert!(main_res.folder_id.is_some());

    let s10_res = upload_chapter_shorts_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch10.id,
        None,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();
    assert_eq!(s10_res.succeeded, 2);
    assert_eq!(s10_res.failed, 0);

    let s11_res = upload_chapter_shorts_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch11.id,
        None,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();
    assert_eq!(s11_res.succeeded, 1);
    assert_eq!(s11_res.failed, 0);

    // Check folder hierarchy created on Drive:
    let st = mock.state.lock().unwrap();
    let sanitized_series = "Đại Quản Gia Tập 1".to_string();

    let video_root = st
        .folders
        .get(&("root_drive_folder".into(), "video".into()))
        .cloned()
        .expect("missing video folder under root");
    let video_series = st
        .folders
        .get(&(video_root, sanitized_series.clone()))
        .cloned()
        .expect("missing series under video/");
    let video_ch10 = st
        .folders
        .get(&(video_series, "Chương 10".into()))
        .cloned()
        .expect("missing Chương 10 under video/<series>/");
    assert_eq!(main_res.folder_id.as_deref(), Some(video_ch10.as_str()));

    let shorts_root = st
        .folders
        .get(&("root_drive_folder".into(), "shorts".into()))
        .cloned()
        .expect("missing shorts folder under root");
    let shorts_series = st
        .folders
        .get(&(shorts_root.clone(), sanitized_series.clone()))
        .cloned()
        .expect("missing series under shorts/");
    let shorts_ch10 = st
        .folders
        .get(&(shorts_series.clone(), "Chương 10".into()))
        .cloned()
        .expect("missing Chương 10 under shorts/<series>/");
    let shorts_ch11 = st
        .folders
        .get(&(shorts_series.clone(), "Chương 11".into()))
        .cloned()
        .expect("missing Chương 11 under shorts/<series>/");
    assert_eq!(s10_res.folder_id, shorts_ch10);
    assert_eq!(s11_res.folder_id, shorts_ch11);

    // Verify `<series>` under `shorts/` was created only once despite uploading two chapters.
    let series_creates = st
        .created_folders
        .iter()
        .filter(|(p, n, _)| p == &shorts_root && n == &sanitized_series)
        .count();
    assert_eq!(series_creates, 1);
    drop(st);

    let db_ch10 = list_chapter_drive_uploads(&env.pool, &ch10.id).await.unwrap();
    assert_eq!(db_ch10.len(), 3); // 1 main video + 2 shorts
    assert!(db_ch10.iter().any(|r| r.kind == "video" && r.drive_folder_id == video_ch10));
    assert_eq!(
        db_ch10
            .iter()
            .filter(|r| r.kind == "short" && r.drive_folder_id == shorts_ch10)
            .count(),
        2
    );
}

#[tokio::test]
async fn local_cleanup_deletes_verified_uploads_and_protects_modified_and_compiling_files() {
    let env = TestEnv::new("Bộ Truyện Cleanup").await;
    let ch1 = upsert_chapter(&env.pool, &env.series_id, "1", "")
        .await
        .unwrap();
    let ch2 = upsert_chapter(&env.pool, &env.series_id, "2", "")
        .await
        .unwrap();

    // Chapter 1: main video, 2 shorts, plus render cache dirs
    let render1 = chapter_render_dir(&env.pool, &env.ws, &ch1.id)
        .await
        .unwrap();
    let v1_mp4 = render1.join("final_1080p.mp4");
    std::fs::write(&v1_mp4, b"chapter-1-main-video-123456").unwrap();
    let cache1 = render1.join("parts").join("seg0");
    std::fs::create_dir_all(&cache1).unwrap();
    std::fs::write(cache1.join("seg.mp4"), b"cache-bytes-0123456789").unwrap();

    let shorts1 = chapter_shorts_dir(&env.pool, &env.ws, &ch1.id)
        .await
        .unwrap();
    std::fs::create_dir_all(&shorts1).unwrap();
    let s1_mp4 = shorts1.join("short_01.mp4");
    let s1_srt = shorts1.join("short_01.srt");
    let s2_mp4 = shorts1.join("short_02.mp4");
    let s2_srt = shorts1.join("short_02.srt");
    std::fs::write(&s1_mp4, b"short-1-unmodified").unwrap();
    std::fs::write(&s1_srt, b"srt-1").unwrap();
    std::fs::write(&s2_mp4, b"short-2-original").unwrap();
    std::fs::write(&s2_srt, b"srt-2").unwrap();
    seed_timeline(&env.pool, &env.ws, &ch1.id).await;
    save_chapter_shorts_plan(
        &env.pool,
        &env.ws,
        &ShortsPlanDocument {
            chapter_id: ch1.id.clone(),
            source_timeline_hash: "h1".into(),
            planner_source: "manual".into(),
            planner_note: None,
            settings: ShortsSettings::default(),
            clips: vec![
                sample_clip("s1", 1, &s1_mp4, &s1_srt),
                sample_clip("s2", 2, &s2_mp4, &s2_srt),
            ],
        },
    )
    .await
    .unwrap();

    // Chapter 2: main video not in any compilation
    let render2 = chapter_render_dir(&env.pool, &env.ws, &ch2.id)
        .await
        .unwrap();
    std::fs::create_dir_all(&render2).unwrap();
    let v2_mp4 = render2.join("final_1080p.mp4");
    std::fs::write(&v2_mp4, b"chapter-2-main-video-unmodified").unwrap();

    let mock = MockDriveServer::start().await;
    let client = Client::new();
    let cfg = drive_cfg("", false);

    upload_chapter_render_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch1.id,
        false,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();

    upload_chapter_shorts_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch1.id,
        None,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();

    upload_chapter_render_to_drive_with(
        &env.pool,
        &env.ws,
        &env.engine,
        &ch2.id,
        false,
        None,
        &cfg,
        &client,
        &mock.api_base(),
        &mock.upload_base(),
        FAKE_TOKEN,
    )
    .await
    .unwrap();

    // Modify short_02 after upload so size no longer matches recorded upload
    std::fs::write(&s2_mp4, b"short-2-modified-larger-payload-after-upload").unwrap();

    // Put Chapter 1 into a waiting compilation so final_1080p.mp4 is protected
    let chapter_ids_json = serde_json::to_string(&vec![&ch1.id, &ch2.id]).unwrap();
    sqlx::query(
        "INSERT INTO compilations (id, series_id, source, chapter_ids_json, from_number, to_number, status)
         VALUES ('comp_1', ?, 'quick', ?, '1', '2', 'waiting')",
    )
    .bind(&env.series_id)
    .bind(&chapter_ids_json)
    .execute(&env.pool)
    .await
    .unwrap();

    let preview = preview_uploaded_local_cleanup(&env.pool, &env.ws, None, true)
        .await
        .unwrap();
    assert!(preview.skipped_busy_or_changed >= 3); // ch1+ch2 compiling 1080p + modified short_02
    assert_eq!(preview.short_files, 1);
    assert_eq!(preview.video_files, 0);
    assert!(preview.cache_bytes > 0);

    let res = cleanup_uploaded_local_files(&env.pool, &env.ws, None, true, None)
        .await
        .unwrap();
    assert_eq!(res.deleted_shorts, 1);
    assert_eq!(res.deleted_videos, 0);
    // While compilation is waiting, video render cache (`parts/`) stays protected alongside `final_1080p.mp4`.
    assert_eq!(res.deleted_cache_dirs, 0);
    assert!(!s1_mp4.exists());
    assert!(!s1_srt.exists());
    assert!(render1.join("parts").exists());
    assert!(s2_mp4.exists(), "modified short must not be deleted");
    assert!(v1_mp4.exists(), "compiling 1080p must not be deleted");
    assert!(v2_mp4.exists(), "compiling 1080p must not be deleted");

    // Verify shorts_plan.json remains intact while missing output path is cleared on load
    let loaded_plan = load_chapter_shorts_plan(&env.pool, &env.ws, &ch1.id)
        .await
        .unwrap()
        .expect("shorts_plan.json should be preserved");
    assert_eq!(loaded_plan.clips.len(), 2);
    assert!(loaded_plan.clips[0].output_abs_path.is_none());
    assert!(loaded_plan.clips[1].output_abs_path.is_some());

    // Now mark compilation as succeeded and verify cleanup removes verified ch1/ch2 main videos + cache (`parts/`) while STILL keeping modified short_02
    sqlx::query("UPDATE compilations SET status = 'succeeded' WHERE id = 'comp_1'")
        .execute(&env.pool)
        .await
        .unwrap();

    let res2 = cleanup_uploaded_local_files(&env.pool, &env.ws, None, true, Some("video"))
        .await
        .unwrap();
    assert_eq!(res2.deleted_videos, 2);
    assert!(res2.deleted_cache_dirs >= 1);
    assert!(!render1.join("parts").exists());
    assert!(!v1_mp4.exists());
    assert!(!v2_mp4.exists());
    assert!(s2_mp4.exists(), "modified short must still remain untouched");

    let ch1_uploads = list_chapter_drive_uploads(&env.pool, &ch1.id).await.unwrap();
    let s1_row = ch1_uploads
        .iter()
        .find(|u| u.clip_id == "s1")
        .unwrap();
    assert!(s1_row.local_deleted_at.is_some());
    assert!(!s1_row.local_exists);
    let s2_row = ch1_uploads
        .iter()
        .find(|u| u.clip_id == "s2")
        .unwrap();
    assert!(s2_row.local_deleted_at.is_none());
    assert!(s2_row.local_exists);
    assert!(!s2_row.local_matches_uploaded);
}
