//! Clean-library acceptance checks: loopback AI/TTS, no real credentials or paid requests.
use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{
    RunMode, run_translate_chapter, run_vision_scene_chapter, run_vision_translate_chapter,
};
use pipeline_core::automation::Automation;
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;

struct Credentials;
impl keyring::credential::CredentialBuilderApi for Credentials {
    fn build(
        &self,
        _: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<keyring::credential::Credential>> {
        assert_eq!(service, "com.comicvideo.studio");
        assert!(user.starts_with("api_key:custom:workflow-audit-"));
        let credential = keyring::mock::MockCredential::default();
        keyring::credential::CredentialApi::set_password(&credential, "offline-placeholder")?;
        Ok(Box::new(credential))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn persistence(&self) -> keyring::credential::CredentialPersistence {
        keyring::credential::CredentialPersistence::EntryOnly
    }
}

fn text_of(request: &Value) -> String {
    let message = &request["messages"].as_array().unwrap().last().unwrap()["content"];
    if let Some(text) = message.as_str() {
        return text.into();
    }
    message
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn wav() -> Vec<u8> {
    let rate = 24_000_u32;
    let samples = rate / 2;
    let data_size = samples * 2;
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + data_size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(16_u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_size.to_le_bytes());
    for n in 0..samples {
        let value =
            ((n as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 1500.0) as i16;
        bytes.extend(value.to_le_bytes());
    }
    bytes
}

struct Mock {
    base: String,
    calls: Arc<Mutex<Vec<String>>>,
    first_vision: Arc<Notify>,
    server: tokio::task::JoinHandle<()>,
}
impl Mock {
    async fn new(hold_first_vision: bool) -> Self {
        Self::scenario(hold_first_vision, None).await
    }
    async fn scenario(hold_first_vision: bool, partial: Option<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let first_vision = Arc::new(Notify::new());
        let ready = first_vision.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut data = Vec::new();
                let mut buffer = [0_u8; 8192];
                let (start, length) = loop {
                    let count = stream.read(&mut buffer).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    data.extend_from_slice(&buffer[..count]);
                    assert!(data.len() < 2_000_000);
                    if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&data[..end]);
                        let length = header
                            .lines()
                            .filter_map(|l| l.split_once(':'))
                            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                            .unwrap()
                            .1
                            .trim()
                            .parse::<usize>()
                            .unwrap();
                        break (end + 4, length);
                    }
                };
                while data.len() < start + length {
                    let count = stream.read(&mut buffer).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    data.extend_from_slice(&buffer[..count]);
                }
                let request: Value = serde_json::from_slice(&data[start..start + length]).unwrap();
                let props = &request["response_format"]["json_schema"]["schema"]["properties"];
                let category = if request.get("input").is_some() {
                    "tts"
                } else if props.get("panels").is_some() {
                    "vision"
                } else if props.get("translations").is_some() {
                    "translate"
                } else if props.get("rolling_summary").is_some() {
                    "memory"
                } else {
                    "script"
                };
                let first = recorded.lock().unwrap().is_empty();
                recorded.lock().unwrap().push(category.to_string());
                if category == "vision" {
                    ready.notify_one();
                    if hold_first_vision && first {
                        std::future::pending::<()>().await;
                    }
                }
                let (body, content_type) = if category == "tts" {
                    (wav(), "audio/wav")
                } else {
                    let text = text_of(&request);
                    let mut output = match category {
                        "vision" => {
                            let ids = regex::Regex::new(r"panel_id: ([^\s]+)")
                                .unwrap()
                                .captures_iter(&text)
                                .map(|c| c[1].to_string())
                                .collect::<Vec<_>>();
                            assert!(!ids.is_empty(), "No panel IDs in fixture request");
                            json!({"panels":ids.iter().map(|id|json!({"panel_id":id,"scene_summary":format!("Diễn biến {id}"),"characters":["Người kiểm thử"],"emotion":"trung tính","is_story":true,"skip_reason":"","dialogues":[{"region_id":null,"speaker":"Người kiểm thử","text_original":format!("Hello {id}"),"text_vi":"Xin chào","emotion":"trung tính","text_kind":"dialogue"}]})).collect::<Vec<_>>()})
                        }
                        "translate" => {
                            let payload: Value =
                                serde_json::from_str(&text[text.find('{').unwrap()..]).unwrap();
                            json!({"translations":payload["items"].as_array().unwrap().iter().map(|r|json!({"region_id":r["region_id"],"translation":"Bản dịch kiểm thử","speaker":"Người kiểm thử mới","emotion":"trung tính","text_kind":"dialogue"})).collect::<Vec<_>>()})
                        }
                        "memory" => {
                            serde_json::to_value(pipeline_core::story_memory::MemoryDocument {
                                summary: "Tóm tắt chương kiểm thử.".into(),
                                rolling_summary: "Mạch truyện kiểm thử từ đầu đến đây.".into(),
                                ..Default::default()
                            })
                            .unwrap()
                        }
                        _ => {
                            let panel_line = text
                                .split("Danh sách panel_id của phần này theo thứ tự đọc: ")
                                .nth(1)
                                .or_else(|| {
                                    text.split("Panel IDs of this part in reading order: ")
                                        .nth(1)
                                })
                                .unwrap()
                                .lines()
                                .next()
                                .unwrap();
                            let ids: Value = serde_json::from_str(panel_line).unwrap();
                            json!({"chapter_summary":"Tóm tắt cảnh kiểm thử.","segments":[{"text":format!("Đây là lời kể kiểm thử cho {}.",ids[0].as_str().unwrap()),"panel_ids":ids,"emotion":"trung tính"}]})
                        }
                    };
                    if partial == Some(category) {
                        let sequence = recorded
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|c| c.as_str() == category)
                            .count();
                        if sequence <= 2 {
                            let field = if category == "vision" {
                                "panels"
                            } else {
                                "translations"
                            };
                            let items = output[field].as_array_mut().unwrap();
                            if sequence == 1 {
                                items.truncate(1);
                            } else {
                                items.clear();
                            }
                        }
                    }
                    (json!({"choices":[{"message":{"content":output.to_string()},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":10}}).to_string().into_bytes(),"application/json")
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if stream.write_all(header.as_bytes()).await.is_ok() {
                    let _ = stream.write_all(&body).await;
                }
            }
        });
        Self {
            base,
            calls,
            first_vision,
            server,
        }
    }
    fn count(&self, category: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.as_str() == category)
            .count()
    }
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Fixture {
    ws: Workspace,
    pool: SqlitePool,
    chapter: Chapter,
    engine: JobEngine,
}
impl Fixture {
    async fn new(server: &Mock, pages: usize, number: &str) -> Self {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| keyring::set_default_credential_builder(Box::new(Credentials)));
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("workflow-audit-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Workflow audit", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, number, "").await.unwrap();
        for n in 0..pages {
            let file = format!("page-{n}.png");
            image::RgbImage::new(32, 32)
                .save(ws.root().join(&file))
                .unwrap();
            sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES(?,?,?,?,?,32,32)").bind(format!("page-{n}")).bind(&chapter.id).bind(n as i64).bind(&file).bind(format!("hash-{n}")).execute(&pool).await.unwrap();
        }
        let id = format!("workflow-audit-{}", uuid::Uuid::new_v4());
        let mut settings = AppSettings::default();
        settings.api_concurrency = 1;
        settings.custom_providers.push(CustomProviderConfig {
            id: id.clone(),
            name: "Offline fixture".into(),
            base_url: server.base.clone(),
        });
        for task in ["vision_scene", "translate", "script", "tts"] {
            settings.task_profiles.insert(
                task.into(),
                TaskProfile {
                    provider: ProviderId::Custom,
                    custom_provider_id: Some(id.clone()),
                    model: "fixture".into(),
                    temperature: 0.1,
                },
            );
        }
        pipeline_core::settings::save_settings(&pool, &settings)
            .await
            .unwrap();
        let mut project = series.project_settings.clone();
        project.automation.split_panels = false;
        project.automation.clean_text = false;
        project.automation.upload_drive = false;
        project.automation.burn_subtitles = false;
        project.tts.backend = TtsBackend::Custom;
        project.tts.voice = "alloy".into();
        project.tts.model = "fixture".into();
        project.tts.speed = 1.0;
        sqlx::query("UPDATE series SET project_settings_json=? WHERE id=?")
            .bind(serde_json::to_string(&project).unwrap())
            .bind(&series.id)
            .execute(&pool)
            .await
            .unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::with_api_concurrency(1));
        Self {
            ws,
            pool,
            chapter,
            engine,
        }
    }
    async fn close(self) {
        self.pool.close().await;
        let path = self.ws.root().canonicalize().unwrap();
        assert_eq!(
            path.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("workflow-audit-")
        );
        for _ in 0..20 {
            if std::fs::remove_dir_all(&path).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

#[tokio::test]
async fn learned_characters_do_not_repeat_vision_or_translation_but_manual_changes_do() {
    let server = Mock::new(false).await;
    let f = Fixture::new(&server, 1, "Extra").await;
    for _ in 0..2 {
        tokio::time::timeout(
            Duration::from_secs(10),
            run_vision_scene_chapter(
                &f.pool,
                &f.ws,
                &f.engine,
                &f.chapter.id,
                RunMode::MissingOnly,
            ),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert_eq!(
        server.count("vision"),
        1,
        "AI-discovered names must not invalidate their own Vision cache"
    );
    for _ in 0..2 {
        tokio::time::timeout(
            Duration::from_secs(10),
            run_translate_chapter(
                &f.pool,
                &f.ws,
                &f.engine,
                &f.chapter.id,
                RunMode::MissingOnly,
            ),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert_eq!(
        server.count("translate"),
        1,
        "translation-discovered names must not invalidate their own cache"
    );
    let mut character = list_characters(&f.pool, &f.chapter.series_id)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Người kiểm thử")
        .unwrap();
    character.profile.personality = "Thận trọng".into();
    pipeline_core::project::save_character_profile(&f.pool, &character.id, &character.profile)
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        run_vision_scene_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        server.count("vision"),
        2,
        "an explicit user profile change is a real input change"
    );
    f.close().await;
}

#[tokio::test]
async fn combined_missing_only_is_a_noop_after_all_pages_succeeded() {
    let server = Mock::new(false).await;
    let f = Fixture::new(&server, 2, "Extra").await;
    for _ in 0..2 {
        tokio::time::timeout(
            Duration::from_secs(10),
            run_vision_translate_chapter(
                &f.pool,
                &f.ws,
                &f.engine,
                &f.chapter.id,
                RunMode::MissingOnly,
            ),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert_eq!(server.count("vision"), 1, "two small pages share one request and resume makes no extra call");
    assert_eq!(server.count("translate"), 1);
    f.close().await;
}

#[tokio::test]
async fn cancelling_a_chapter_stops_before_sending_the_next_page() {
    if pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffmpeg_path
        .is_none()
    {
        eprintln!("FFmpeg unavailable; cannot exercise automatic preflight");
        return;
    }
    let server = Mock::new(true).await;
    let f = Fixture::new(&server, 2, "0").await;
    let automation = Automation::new(f.pool.clone(), f.ws.clone(), f.engine.clone());
    let run = automation.start_run(&f.chapter.id, false).await.unwrap();
    let runner = automation.clone();
    let running = tokio::spawn(async move { runner.run_next().await });
    tokio::time::timeout(Duration::from_secs(10), server.first_vision.notified())
        .await
        .unwrap();
    automation.cancel_run(&run.id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(server.count("vision"), 1);
    let vision_jobs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE chapter_id=? AND step='vision_scene'")
            .bind(&f.chapter.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(vision_jobs, 1, "Stop must not enqueue remaining pages");
    let status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id=?")
        .bind(&run.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "cancelled");
    assert!(!f.engine.chapter_is_busy(&f.chapter.id));
    f.close().await;
}

#[tokio::test]
async fn a_fresh_library_reaches_a_real_video_with_mocked_ai_and_speech() {
    if pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffmpeg_path
        .is_none()
    {
        eprintln!("FFmpeg unavailable; real render acceptance skipped");
        return;
    }
    let server = Mock::new(false).await;
    let f = Fixture::new(&server, 2, "0").await;
    let automation = Automation::new(f.pool.clone(), f.ws.clone(), f.engine.clone());
    let run = automation.start_run(&f.chapter.id, false).await.unwrap();
    tokio::time::timeout(Duration::from_secs(120), automation.run_next())
        .await
        .unwrap()
        .unwrap();
    let (status, error, video): (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT status,error,video_path FROM auto_runs WHERE id=?")
            .bind(&run.id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(status, "succeeded", "{error:?}");
    let video = video.unwrap();
    assert!(std::path::Path::new(&video).is_file());
    let probe = pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffprobe_path
        .expect("FFprobe must accompany FFmpeg");
    let mut command = std::process::Command::new(probe);
    pipeline_core::process_group::HideWindow::hide_window(&mut command);
    let output = command
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=codec_type",
            "-of",
            "json",
            &video,
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let media: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        media["streams"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["codec_type"] == "video")
    );
    assert!(
        media["streams"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["codec_type"] == "audio")
    );
    assert!(
        media["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
            > 0.0
    );
    let coverage = pipeline_core::timeline::chapter_coverage(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    assert!(coverage.unnarrated_pages.is_empty());
    assert_eq!(coverage.segments_without_audio, 0);
    assert!(!coverage.timeline_outdated);
    assert_eq!(server.count("vision"), 1);
    assert_eq!(server.count("translate"), 1);
    assert_eq!(server.count("memory"), 1);
    assert_eq!(server.count("script"), 1);
    assert_eq!(server.count("tts"), 1, "one narration batch can cover both pages");
    f.close().await;
}

#[tokio::test]
async fn two_series_complete_the_background_queue_with_separate_videos() {
    if pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffmpeg_path
        .is_none()
    {
        return;
    }
    let server = Mock::new(false).await;
    let f = Fixture::new(&server, 1, "0").await;
    let first = get_series_by_id(&f.pool, &f.chapter.series_id).await.unwrap().unwrap();
    let second = create_series(&f.pool, "Second workflow series", "en", ReadingDirection::Ltr, "").await.unwrap();
    sqlx::query("UPDATE series SET project_settings_json=? WHERE id=?")
        .bind(serde_json::to_string(&first.project_settings).unwrap()).bind(&second.id).execute(&f.pool).await.unwrap();
    let chapter = upsert_chapter(&f.pool, &second.id, "0", "").await.unwrap();
    image::RgbImage::new(32, 32).save(f.ws.root().join("second-series.png")).unwrap();
    sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES('second-page',?,0,'second-series.png','second-hash',32,32)")
        .bind(&chapter.id).execute(&f.pool).await.unwrap();
    let auto = Automation::new(f.pool.clone(), f.ws.clone(), JobEngine::new(f.pool.clone(), ResourceLimits::with_api_concurrency(2)));
    let one = auto.start_run(&f.chapter.id, false).await.unwrap();
    let two = auto.start_run(&chapter.id, false).await.unwrap();
    let runner = auto.clone();
    let queue = tokio::spawn(async move { runner.run_queue_forever().await });
    let completed = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let runs = pipeline_core::automation::list_runs(&f.pool, 10).await.unwrap();
            assert!(runs.iter().all(|r| r.error.is_none()), "{runs:?}");
            if runs.len() == 2 && runs.iter().all(|r| r.status == JobStatus::Succeeded) { break runs; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("both series must reach their own video");
    queue.abort();
    let _ = queue.await;
    let video_one = completed.iter().find(|r| r.id == one.id).unwrap().video_path.as_ref().unwrap();
    let video_two = completed.iter().find(|r| r.id == two.id).unwrap().video_path.as_ref().unwrap();
    assert_ne!(video_one, video_two);
    for run in &completed {
        assert!(std::fs::metadata(run.video_path.as_ref().unwrap()).unwrap().len() > 0);
        let coverage = pipeline_core::timeline::chapter_coverage(&f.pool, &f.ws, &run.chapter_id).await.unwrap();
        assert!(coverage.unnarrated_pages.is_empty());
        assert_eq!(coverage.segments_without_audio, 0);
        assert!(!coverage.timeline_outdated);
    }
    assert_eq!(server.count("vision"), 2);
    assert_eq!(server.count("translate"), 2);
    assert_eq!(server.count("memory"), 2);
    assert_eq!(server.count("tts"), 2);
    f.close().await;
}

#[tokio::test]
async fn concurrent_equal_speech_uses_one_cache_writer_and_one_provider_call() {
    if pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffmpeg_path
        .is_none()
    {
        return;
    }
    let server = Mock::new(false).await;
    let f = Fixture::new(&server, 1, "0").await;
    for (idx, id) in ["speech-a", "speech-b"].into_iter().enumerate() {
        sqlx::query("INSERT INTO script_segments(id,chapter_id,idx,text) VALUES(?,?,?,'Lời kể trùng nhau.')").bind(id).bind(&f.chapter.id).bind(idx as i64).execute(&f.pool).await.unwrap();
    }
    let series = get_series_by_id(&f.pool, &f.chapter.series_id)
        .await
        .unwrap()
        .unwrap();
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::with_api_concurrency(2));
    let one = pipeline_core::tts::synthesize_segment_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        "speech-a",
        &series.project_settings.tts,
    );
    let two = pipeline_core::tts::synthesize_segment_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        "speech-b",
        &series.project_settings.tts,
    );
    let (one, two) =
        tokio::time::timeout(Duration::from_secs(15), async { tokio::join!(one, two) })
            .await
            .unwrap();
    assert!(one.unwrap().audio_file.is_some());
    assert!(two.unwrap().audio_file.is_some());
    assert_eq!(server.count("tts"), 1);
    f.close().await;
}

#[tokio::test]
async fn partial_vision_keeps_good_panels_but_never_caches_the_page_as_complete() {
    let server = Mock::scenario(false, Some("vision")).await;
    let f = Fixture::new(&server, 1, "Extra").await;
    let panels = (0..2)
        .map(|n| PanelRecord {
            id: format!("panel-{n}"),
            page_id: "page-0".into(),
            idx: n,
            bbox: PanelBbox {
                x: (n * 16) as i32,
                y: 0,
                w: 16,
                h: 32,
            },
            locked: false,
        })
        .collect::<Vec<_>>();
    save_page_panels(&f.pool, "page-0", &panels).await.unwrap();
    let first = tokio::time::timeout(
        Duration::from_secs(10),
        run_vision_scene_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap();
    assert!(first.is_err());
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .len(),
        1
    );
    let status:String=sqlx::query_scalar("SELECT status FROM jobs WHERE chapter_id=? AND step='vision_scene' ORDER BY rowid DESC LIMIT 1").bind(&f.chapter.id).fetch_one(&f.pool).await.unwrap();
    assert_eq!(status, "failed");
    let resumed = tokio::time::timeout(
        Duration::from_secs(10),
        run_vision_scene_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resumed.len(), 2);
    assert_eq!(server.count("vision"), 3);
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .len(),
        2
    );
    f.close().await;
}

#[tokio::test]
async fn partial_translation_saves_good_lines_and_retry_reaches_the_missing_line() {
    let server = Mock::scenario(false, Some("translate")).await;
    let f = Fixture::new(&server, 1, "Extra").await;
    tokio::time::timeout(
        Duration::from_secs(10),
        run_vision_scene_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    sqlx::query("INSERT INTO text_regions(id,page_id,polygon_json,src_text,translation) VALUES('extra-line','page-0','[]','Another line','')").execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE text_regions SET translation=''")
        .execute(&f.pool)
        .await
        .unwrap();
    let first = tokio::time::timeout(
        Duration::from_secs(10),
        run_translate_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap();
    assert!(first.is_err());
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    assert_eq!(rows.iter().filter(|r| !r.translation.is_empty()).count(), 1);
    let status:String=sqlx::query_scalar("SELECT status FROM jobs WHERE chapter_id=? AND step='translate' ORDER BY rowid DESC LIMIT 1").bind(&f.chapter.id).fetch_one(&f.pool).await.unwrap();
    assert_eq!(status, "failed");
    let resumed = tokio::time::timeout(
        Duration::from_secs(10),
        run_translate_chapter(
            &f.pool,
            &f.ws,
            &f.engine,
            &f.chapter.id,
            RunMode::MissingOnly,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resumed.len(), 2);
    assert!(resumed.iter().all(|r| !r.translation.is_empty()));
    assert_eq!(server.count("translate"), 3);
    f.close().await;
}
