//! Offline integration tests for Vietnamese text quality checks, OCR noise filtering,
//! and keeping Step 7 Script aligned with refined/edited translations rather than stale Step 5 drafts.

use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{RunMode, run_generate_script_confirmed, run_translate_chapter};
use pipeline_core::db::{connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{AppSettings, Chapter, CustomProviderConfig, ProviderId, ReadingDirection, Series};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct OfflineCredentials;

impl keyring::credential::CredentialBuilderApi for OfflineCredentials {
    fn build(
        &self,
        _: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<keyring::credential::Credential>> {
        assert_eq!(service, "com.comicvideo.studio");
        assert!(
            user.starts_with("api_key:custom:vi-quality-"),
            "unexpected credential lookup: {user}"
        );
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

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(15), future)
        .await
        .expect("offline AI test exceeded 15 seconds")
}

struct MockHttp {
    base: String,
    requests: Arc<Mutex<Vec<Value>>>,
    server: tokio::task::JoinHandle<()>,
}

impl MockHttp {
    async fn start(answers: Vec<String>) -> Self {
        let listener = bounded(TcpListener::bind("127.0.0.1:0")).await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let server = tokio::spawn(async move {
            let mut answers: VecDeque<_> = answers.into();
            loop {
                let Ok(Ok((stream, _))) =
                    tokio::time::timeout(Duration::from_secs(15), listener.accept()).await
                else {
                    return;
                };
                bounded(async {
                    let mut stream = stream;
                    let body = read_http_request(&mut stream).await;
                    received.lock().unwrap().push(body);
                    let text = answers
                        .pop_front()
                        .unwrap_or_else(|| "unexpected extra request".into());
                    let response = json!({
                        "choices": [{"message": {"content": text}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 4, "completion_tokens": 5}
                    })
                    .to_string();
                    let wire = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                        response.len()
                    );
                    stream.write_all(wire.as_bytes()).await.unwrap();
                })
                .await;
            }
        });
        Self {
            base,
            requests,
            server,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockHttp {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Value {
    let mut data = Vec::new();
    let mut buffer = [0_u8; 8192];
    let (start, length) = loop {
        let count = stream.read(&mut buffer).await.unwrap();
        assert!(count > 0, "mock connection closed before headers");
        data.extend_from_slice(&buffer[..count]);
        assert!(data.len() < 2_000_000, "unbounded mock HTTP request");
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&data[..end]);
            assert!(
                header.starts_with("POST /v1/chat/completions "),
                "unexpected mock route: {header}"
            );
            let length = header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse::<usize>()
                .unwrap();
            assert!(length < 2_000_000);
            break (end + 4, length);
        }
    };
    while data.len() < start + length {
        let count = stream.read(&mut buffer).await.unwrap();
        assert!(count > 0, "mock connection closed before body");
        data.extend_from_slice(&buffer[..count]);
    }
    serde_json::from_slice(&data[start..start + length]).unwrap()
}

struct TempWorkspace(PathBuf);
impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let (Ok(path), Ok(parent)) = (self.0.canonicalize(), std::env::temp_dir().canonicalize())
        else {
            return;
        };
        if path.parent() == Some(parent.as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("vi-quality-")
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

struct Fixture {
    pool: sqlx::SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    series: Series,
    chapter: Chapter,
    _temp: TempWorkspace,
}

impl Fixture {
    async fn new(mock: &MockHttp) -> Self {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| keyring::set_default_credential_builder(Box::new(OfflineCredentials)));
        let temp = TempWorkspace(
            std::env::temp_dir().join(format!("vi-quality-{}", uuid::Uuid::new_v4())),
        );
        let ws = Workspace::new(&temp.0);
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Đại quản gia", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "Extra", "Vietnamese quality fixture")
            .await
            .unwrap();
        image::RgbImage::new(32, 32)
            .save(ws.root().join("page.png"))
            .unwrap();
        sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES('page',?,0,'page.png','fixture',32,32)")
            .bind(&chapter.id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO panels(id,page_id,idx,bbox_json) VALUES('p1','page',0,'{\"x\":0,\"y\":0,\"w\":32,\"h\":32}')")
            .execute(&pool)
            .await
            .unwrap();
        let id = format!("vi-quality-{}", uuid::Uuid::new_v4());
        let mut settings = AppSettings::default();
        settings.provider_base_urls.clear();
        settings.custom_providers = vec![CustomProviderConfig {
            id: id.clone(),
            name: "Offline test".into(),
            base_url: mock.base.clone(),
        }];
        for profile in settings.task_profiles.values_mut() {
            profile.provider = ProviderId::Custom;
            profile.custom_provider_id = Some(id.clone());
            profile.model = "offline-model".into();
        }
        settings.api_concurrency = 1;
        pipeline_core::settings::save_settings(&pool, &settings)
            .await
            .unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::with_api_concurrency(1));
        Self {
            pool,
            ws,
            engine,
            series,
            chapter,
            _temp: temp,
        }
    }

    async fn add_character(&self, id: &str, name: &str) {
        sqlx::query("INSERT INTO characters(id,series_id,name) VALUES(?,?,?)")
            .bind(id)
            .bind(&self.series.id)
            .bind(name)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn add_region(
        &self,
        id: &str,
        src_text: &str,
        translation: &str,
        speaker_id: Option<&str>,
        text_kind: &str,
        edited: bool,
    ) {
        sqlx::query(
            "INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation,speaker_id,emotion,text_kind,edited,delivery_edited,reading_order) VALUES(?,'page','p1','[]',?,?,?,'hồi hộp',?,?,0,0)",
        )
        .bind(id)
        .bind(src_text)
        .bind(translation)
        .bind(speaker_id)
        .bind(text_kind)
        .bind(edited)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    fn write_scenes(&self, scenes: Value) {
        let dir = self
            .ws
            .ensure_chapter_dirs(&self.series.slug, "extra")
            .unwrap();
        std::fs::write(
            dir.join("ai/scenes.json"),
            serde_json::to_vec(&scenes).unwrap(),
        )
        .unwrap();
    }

    async fn translate(&self) -> anyhow::Result<Vec<pipeline_core::models::TextRegionRecord>> {
        run_translate_chapter(
            &self.pool,
            &self.ws,
            &self.engine,
            &self.chapter.id,
            RunMode::All,
        )
        .await
    }

    async fn script(&self) -> anyhow::Result<Vec<pipeline_core::models::ScriptSegmentRecord>> {
        run_generate_script_confirmed(
            &self.pool,
            &self.ws,
            &self.engine,
            &self.chapter.id,
            1.0,
            RunMode::All,
            false,
        )
        .await
    }

    async fn close(self) {
        self.pool.close().await;
    }
}

#[tokio::test]
async fn script_rejects_unaccented_vietnamese_and_retries_successfully() {
    bounded(async {
        let bad = json!({
            "chapter_summary": "Cổ Tam Thông lao vào chiến đấu.",
            "segments": [{
                "text": "Thang ranh con gao len rang tao deo so may dau roi lao thang vao tam ngam.",
                "panel_ids": ["p1"],
                "emotion": "hồi hộp"
            }]
        });
        let good = json!({
            "chapter_summary": "Cổ Tam Thông lao vào chiến đấu.",
            "segments": [{
                "text": "Thằng ranh con gào lên rằng tao không sợ mày đâu rồi lao thẳng vào tầm ngắm.",
                "panel_ids": ["p1"],
                "emotion": "hồi hộp"
            }]
        });
        let mock = MockHttp::start(vec![bad.to_string(), good.to_string()]).await;
        let fixture = Fixture::new(&mock).await;
        fixture.write_scenes(json!([{
            "panel_id": "p1",
            "scene_summary": "Cổ Tam Thông lao lên phản công.",
            "characters": ["Cổ Tam Thông"],
            "emotion": "hồi hộp",
            "dialogues": [],
            "is_story": true,
            "skip_reason": ""
        }]));

        let rows = fixture.script().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].text,
            "Thằng ranh con gào lên rằng tao không sợ mày đâu rồi lao thẳng vào tầm ngắm."
        );
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let correction = requests[1]["messages"][3]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(
            correction.contains("mất dấu") || correction.contains("thiếu dấu"),
            "{correction}"
        );
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn script_rejects_multi_tone_glued_typo_and_retries_cleanly() {
    bounded(async {
        let bad = json!({
            "chapter_summary": "Trận chiến nổ ra dữ dội.",
            "segments": [{
                "text": "U là trời, vừa mớiịnh chuồn thì đòn kiếm khí đã giáng xuống.",
                "panel_ids": ["p1"],
                "emotion": "hồi hộp"
            }]
        });
        let good = json!({
            "chapter_summary": "Trận chiến nổ ra dữ dội.",
            "segments": [{
                "text": "U là trời, vừa mới định chuồn thì đòn kiếm khí đã giáng xuống.",
                "panel_ids": ["p1"],
                "emotion": "hồi hộp"
            }]
        });
        let mock = MockHttp::start(vec![bad.to_string(), good.to_string()]).await;
        let fixture = Fixture::new(&mock).await;
        fixture.write_scenes(json!([{
            "panel_id": "p1",
            "scene_summary": "Kiếm khí giáng xuống bất ngờ.",
            "characters": ["Thượng Quan Phi Vân"],
            "emotion": "hồi hộp",
            "dialogues": [],
            "is_story": true,
            "skip_reason": ""
        }]));

        let rows = fixture.script().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].text,
            "U là trời, vừa mới định chuồn thì đòn kiếm khí đã giáng xuống."
        );
        assert_eq!(mock.requests().len(), 2);
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn script_payload_strips_vision_draft_dialogues_raw_src_and_noise_and_resolves_speaker() {
    bounded(async {
        let answer = json!({
            "chapter_summary": "Thượng Quan Khinh Yên cầu xin Trác Phàm cứu con.",
            "segments": [{
                "text": "Thượng Quan Khinh Yên hoảng hốt van xin Trác Phàm buông cây kiếm ra để cứu con trai.",
                "panel_ids": ["p1"],
                "emotion": "hồi hộp"
            }]
        });
        let mock = MockHttp::start(vec![answer.to_string()]).await;
        let fixture = Fixture::new(&mock).await;
        fixture
            .add_character("ai-khinh-yen", "Thượng Quan Khinh Yên")
            .await;
        // Real refined/edited line: should appear with resolved speaker name and WITHOUT raw English src.
        fixture
            .add_region(
                "r-real",
                "JUST GIVE UP THE DEAD SWORD.",
                "Bỏ cây kiếm đó đi!",
                Some("ai-khinh-yen"),
                "dialogue",
                false,
            )
            .await;
        // OCR noise & scanlation promo: must be filtered out completely.
        fixture
            .add_region("r-zero", "0", "", None, "sfx", false)
            .await;
        fixture
            .add_region(
                "r-promo",
                "READ FIRST AT MANHUAPLUS.COM",
                "READ FIRST AT MANHUAPLUS.COM",
                None,
                "sfx",
                false,
            )
            .await;
        // Step 5 Vision scene still has an old wrong draft "Xung Thiên Kiếm" in dialogues: must be stripped!
        fixture.write_scenes(json!([{
            "panel_id": "p1",
            "scene_summary": "Thượng Quan Khinh Yên cầu xin Trác Phàm.",
            "characters": ["Thượng Quan Khinh Yên"],
            "emotion": "hồi hộp",
            "dialogues": [{
                "region_id": "r-real",
                "speaker": "Thượng Quan Khinh Yên",
                "text_original": "JUST GIVE UP THE DEAD SWORD.",
                "text_vi": "Hãy buông Xung Thiên Kiếm ra đi!",
                "emotion": "hoảng hốt",
                "text_kind": "dialogue"
            }],
            "is_story": true,
            "skip_reason": ""
        }]));

        let rows = fixture.script().await.unwrap();
        assert_eq!(rows.len(), 1);
        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        let prompt_text = requests[0]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(
            !prompt_text.contains("Xung Thiên Kiếm"),
            "stale Vision draft leaked into Step 7: {prompt_text}"
        );
        assert!(
            !prompt_text.contains("JUST GIVE UP THE DEAD SWORD"),
            "raw English src leaked into Step 7 when translation existed: {prompt_text}"
        );
        assert!(
            !prompt_text.contains("MANHUAPLUS.COM"),
            "scanlation promo leaked into Step 7: {prompt_text}"
        );
        assert!(
            !prompt_text.contains("ai-khinh-yen"),
            "raw speaker_id hash leaked instead of resolved name: {prompt_text}"
        );
        assert!(prompt_text.contains("Bỏ cây kiếm đó đi!"));
        assert!(prompt_text.contains("\"speaker\":\"Thượng Quan Khinh Yên\""));
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn translate_skips_ocr_noise_and_rejects_unaccented_translation() {
    bounded(async {
        let bad = json!({
            "translations": [{
                "region_id": "r-real",
                "translation": "Ta khong so nguoi dau thang ranh con nay",
                "speaker": "Cổ Tam Thông",
                "emotion": "giận",
                "text_kind": "dialogue"
            }]
        });
        let good = json!({
            "translations": [{
                "region_id": "r-real",
                "translation": "Ta không sợ ngươi đâu!",
                "speaker": "Cổ Tam Thông",
                "emotion": "giận",
                "text_kind": "dialogue"
            }]
        });
        let mock = MockHttp::start(vec![bad.to_string(), good.to_string()]).await;
        let fixture = Fixture::new(&mock).await;
        fixture
            .add_region("r-real", "I'M NOT AFRAID OF YOU!", "", None, "dialogue", false)
            .await;
        fixture
            .add_region("r-zero", "0", "", None, "dialogue", false)
            .await;
        fixture
            .add_region(
                "r-discord",
                "JOIN OUR DISCORD https://discord.gg/324gBMj",
                "",
                None,
                "dialogue",
                false,
            )
            .await;

        let updated = fixture.translate().await.unwrap();
        let real = updated.iter().find(|r| r.id == "r-real").unwrap();
        assert_eq!(real.translation, "Ta không sợ ngươi đâu!");
        let zero = updated.iter().find(|r| r.id == "r-zero").unwrap();
        assert_eq!(zero.translation, "");
        let discord = updated.iter().find(|r| r.id == "r-discord").unwrap();
        assert_eq!(discord.translation, "");

        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let first_prompt = requests[0]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(first_prompt.contains("r-real"));
        // Verify r-zero and r-discord were excluded from `items` (note: nearby_dialogues still inspects page).
        assert!(!first_prompt.contains("\"region_id\":\"r-zero\",\"src_text\""));
        assert!(!first_prompt.contains("\"region_id\":\"r-discord\",\"src_text\""));
        fixture.close().await;
    })
    .await;
}
