//! Offline tests for 100% character identity recognition, cumulative personality preservation,
//! alias unification, validation gates, and post-translation reconciliation.
use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{
    RunMode, reconcile_chapter_characters, run_generate_script_confirmed, run_translate_chapter,
    run_vision_scene_chapter,
};
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use pipeline_core::story_memory::*;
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
            user.starts_with("api_key:custom:char-consistency-"),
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
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("character consistency test exceeded 20 seconds")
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
                    tokio::time::timeout(Duration::from_secs(20), listener.accept()).await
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
        assert!(data.len() < 2_000_000);
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&data[..end]);
            let length = header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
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
        assert!(count > 0);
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
                .starts_with("char-consistency-")
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
    _temp: TempWorkspace,
}

impl Fixture {
    async fn new() -> Self {
        let temp = TempWorkspace(
            std::env::temp_dir().join(format!("char-consistency-{}", uuid::Uuid::new_v4())),
        );
        let ws = Workspace::new(&temp.0);
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Đại quản gia", "zh", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        Self {
            pool,
            ws,
            series,
            _temp: temp,
        }
    }

    async fn chapter(&self, number: &str) -> Chapter {
        upsert_chapter(&self.pool, &self.series.id, number, "")
            .await
            .unwrap()
    }

    async fn save(&self, chapter: &Chapter, doc: &MemoryDocument) {
        let rev = get_revision(&self.pool, &self.series.id).await.unwrap();
        save_memory(&self.pool, &chapter.id, doc, rev)
            .await
            .unwrap();
    }

    async fn page_with_panel(&self, chapter: &Chapter, page_id: &str, panel_id: &str) {
        image::RgbImage::new(32, 32)
            .save(self.ws.root().join("page.png"))
            .unwrap();
        sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES(?,?,0,'page.png','fixture',32,32)")
            .bind(page_id)
            .bind(&chapter.id)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO panels(id,page_id,idx,bbox_json) VALUES(?,?,0,'{\"x\":0,\"y\":0,\"w\":32,\"h\":32}')")
            .bind(panel_id)
            .bind(page_id)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn setup_mock_engine(&self, mock: &MockHttp) -> JobEngine {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| keyring::set_default_credential_builder(Box::new(OfflineCredentials)));
        let id = format!("char-consistency-{}", uuid::Uuid::new_v4());
        let mut settings = AppSettings::default();
        settings.provider_base_urls.clear();
        settings.custom_providers = vec![CustomProviderConfig {
            id: id.clone(),
            name: "Offline".into(),
            base_url: mock.base.clone(),
        }];
        for profile in settings.task_profiles.values_mut() {
            profile.provider = ProviderId::Custom;
            profile.custom_provider_id = Some(id.clone());
            profile.model = "offline-model".into();
        }
        settings.api_concurrency = 1;
        pipeline_core::settings::save_settings(&self.pool, &settings)
            .await
            .unwrap();
        JobEngine::new(self.pool.clone(), ResourceLimits::with_api_concurrency(1))
    }

    async fn close(self) {
        self.pool.close().await;
    }
}

fn mem_doc(label: &str, chars: Vec<MemoryCharacter>) -> MemoryDocument {
    MemoryDocument {
        summary: format!("Tóm tắt {label}"),
        rolling_summary: format!("Mạch truyện {label}"),
        characters: chars,
        ..Default::default()
    }
}

#[tokio::test]
async fn old_returning_character_10_plus_chapters_ago_is_never_dropped() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    f.save(
        &c1,
        &mem_doc(
            "ch1",
            vec![MemoryCharacter {
                name: "Độc Cô Chiến Thiên".into(),
                aliases: vec!["Độc Cô lão tổ".into(), "Dugu Zhantian".into()],
                faction: "Độc Cô gia".into(),
                status: "Ẩn cư".into(),
                personality: "Bá đạo, trọng tình nghĩa, không khuất phục cường quyền".into(),
                speech_style: "Hùng hồn, cổ phong, tự xưng lão phu".into(),
                appearance: "Lão giả râu tóc bạc phơ, mặc trường bào xám".into(),
            }],
        ),
    )
    .await;

    for n in 2..=12 {
        let c = f.chapter(&n.to_string()).await;
        let chars = vec![
            MemoryCharacter {
                name: "Trác Phàm".into(),
                personality: "Mưu mô".into(),
                ..Default::default()
            },
            MemoryCharacter {
                name: format!("Nhân vật phụ {n}A"),
                ..Default::default()
            },
            MemoryCharacter {
                name: format!("Nhân vật phụ {n}B"),
                ..Default::default()
            },
        ];
        f.save(&c, &mem_doc(&format!("ch{n}"), chars)).await;
    }

    let c20 = f.chapter("20").await;
    f.save(
        &c20,
        &mem_doc(
            "ch20",
            vec![MemoryCharacter {
                name: "Hư Không Tà Đế".into(),
                ..Default::default()
            }],
        ),
    )
    .await;

    let c13 = f.chapter("13").await;

    // 1. Empty hints: Độc Cô Chiến Thiên MUST still appear in retrieve_context & prompt_context
    let ctx_empty = prompt_context(&f.pool, &f.series, &c13.id, "")
        .await
        .unwrap()
        .to_string();
    assert!(ctx_empty.contains("Độc Cô Chiến Thiên"), "{ctx_empty}");
    assert!(ctx_empty.contains("Bá đạo, trọng tình nghĩa"), "{ctx_empty}");
    assert!(ctx_empty.contains("Hùng hồn, cổ phong"), "{ctx_empty}");
    assert!(ctx_empty.contains("Lão giả râu tóc bạc phơ"), "{ctx_empty}");
    assert!(!ctx_empty.contains("Hư Không Tà Đế"));

    // 2. Hints mentioning ONLY another character ("Trác Phàm"): Độc Cô Chiến Thiên MUST NOT be dropped!
    let ctx_other = prompt_context(&f.pool, &f.series, &c13.id, "Trác Phàm xuất hiện")
        .await
        .unwrap()
        .to_string();
    assert!(ctx_other.contains("Độc Cô Chiến Thiên"), "{ctx_other}");
    assert!(!ctx_other.contains("Hư Không Tà Đế"));

    // 3. English OCR alias hint ("Dugu Zhantian"): promotes directly into Tier 1 story_memory.characters
    let mem_english = retrieve_context(&f.pool, &f.series.id, &c13.id, "Dugu Zhantian attacks")
        .await
        .unwrap();
    let tier1_names: Vec<&str> = mem_english["characters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(
        tier1_names.contains(&"Độc Cô Chiến Thiên"),
        "expected Tier 1 promotion via English alias, got {tier1_names:?}"
    );
    f.close().await;
}

#[tokio::test]
async fn cumulative_personality_and_speech_style_fold_nondestructively() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    f.save(
        &c1,
        &mem_doc(
            "ch1",
            vec![MemoryCharacter {
                name: "Trác Phàm".into(),
                aliases: vec!["Ma Hoàng".into()],
                faction: "Lạc gia".into(),
                status: "Quản gia".into(),
                personality: "Tàn nhẫn, mưu mô thâm sâu, ngoài lạnh trong nóng".into(),
                speech_style: "Lạnh lẽo, sắc bén, hay mỉa mai".into(),
                appearance: "Thanh niên tóc đen dài, mắt sắc lạnh".into(),
            }],
        ),
    )
    .await;

    let c2 = f.chapter("2").await;
    f.save(
        &c2,
        &mem_doc(
            "ch2",
            vec![MemoryCharacter {
                name: "Trác Phàm".into(),
                aliases: vec![],
                faction: "Lạc gia".into(),
                status: "Cảnh giác cao độ".into(),
                personality: "Cảnh giác, quyết đoán".into(),
                speech_style: "Ngắn gọn, dứt khoát".into(),
                appearance: "Mặc áo giáp rách".into(),
            }],
        ),
    )
    .await;

    let c3 = f.chapter("3").await;
    let ctx = prompt_context(&f.pool, &f.series, &c3.id, "Trác Phàm nói")
        .await
        .unwrap();
    let raw = ctx.to_string();
    assert!(raw.contains("Tàn nhẫn, mưu mô thâm sâu, ngoài lạnh trong nóng"), "{raw}");
    assert!(raw.contains("Cảnh giác, quyết đoán"), "{raw}");
    assert!(raw.contains("Lạnh lẽo, sắc bén, hay mỉa mai"), "{raw}");
    assert!(raw.contains("Ngắn gọn, dứt khoát"), "{raw}");
    assert!(raw.contains("Thanh niên tóc đen dài, mắt sắc lạnh"), "{raw}");
    assert!(raw.contains("Mặc áo giáp rách"), "{raw}");

    let profile = ctx["characters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Trác Phàm")
        .unwrap();
    let p_str = profile["personality"].as_str().unwrap();
    let s_str = profile["speech_style"].as_str().unwrap();
    assert!(p_str.contains("Tàn nhẫn, mưu mô thâm sâu"), "{p_str}");
    assert!(p_str.contains("Cảnh giác, quyết đoán"), "{p_str}");
    assert!(s_str.contains("Lạnh lẽo, sắc bén"), "{s_str}");
    assert!(s_str.contains("Ngắn gọn, dứt khoát"), "{s_str}");
    assert_eq!(profile["faction"], "Lạc gia");
    assert_eq!(profile["status"], "Cảnh giác cao độ");
    f.close().await;
}

#[tokio::test]
async fn alias_unification_and_ensure_ai_speaker_prior_memory_resolution() {
    let f = Fixture::new().await;
    let trac_pham = upsert_character(&f.pool, None, &f.series.id, "Trác Phàm", &[], "", &[])
        .await
        .unwrap();
    let c1 = f.chapter("1").await;
    f.save(
        &c1,
        &mem_doc(
            "ch1",
            vec![MemoryCharacter {
                name: "Trác Phàm".into(),
                aliases: vec![
                    "Cổ Nhất Phàm".into(),
                    "Trác quản gia".into(),
                    "Zhuo Fan".into(),
                ],
                personality: "Thâm trầm, mưu lược".into(),
                ..Default::default()
            }],
        ),
    )
    .await;

    // Chapter 2 memory saved under alias "Cổ Nhất Phàm"
    let c2 = f.chapter("2").await;
    f.save(
        &c2,
        &mem_doc(
            "ch2",
            vec![MemoryCharacter {
                name: "Cổ Nhất Phàm".into(),
                status: "Bị thương nhẹ".into(),
                ..Default::default()
            }],
        ),
    )
    .await;

    // Chapter 3 folds them into ONE character "Trác Phàm"
    let c3 = f.chapter("3").await;
    let retrieved = retrieve_context(&f.pool, &f.series.id, &c3.id, "")
        .await
        .unwrap();
    let mem_chars = retrieved["characters"].as_array().unwrap();
    assert_eq!(mem_chars.len(), 1, "expected 1 unified character, got {mem_chars:?}");
    assert_eq!(mem_chars[0]["name"], "Trác Phàm");
    assert_eq!(mem_chars[0]["status"], "Bị thương nhẹ");

    // apply_ai_translations on Chapter 2 with aliases/unaccented names resolves to Trác Phàm without duplicating
    f.page_with_panel(&c2, "p-c2", "pan-c2").await;
    for (rid, sp) in [
        ("r1", "Trác quản gia"),
        ("r2", "Zhuo Fan"),
        ("r3", "Co Nhat Pham"),
    ] {
        sqlx::query("INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation) VALUES(?,'p-c2','pan-c2','[]','src','')")
            .bind(rid)
            .execute(&f.pool)
            .await
            .unwrap();
        apply_ai_translations(
            &f.pool,
            &c2.id,
            &[DialogueTranslation {
                region_id: rid.into(),
                translation: "Được rồi.".into(),
                speaker: Some(sp.into()),
                emotion: "trung tính".into(),
                text_kind: "dialogue".into(),
            }],
        )
        .await
        .unwrap();
    }

    let regions = list_text_regions(&f.pool, "p-c2").await.unwrap();
    assert!(regions.iter().all(|r| r.speaker_id.as_deref() == Some(trac_pham.id.as_str())));
    let all_chars = list_characters(&f.pool, &f.series.id).await.unwrap();
    assert!(
        !all_chars.iter().any(|c| c.name == "Trác quản gia" || c.name == "Zhuo Fan" || c.name == "Co Nhat Pham"),
        "unexpected duplicate characters created: {all_chars:?}"
    );
    f.close().await;
}

#[tokio::test]
async fn script_receives_active_cast_dossier_with_personality_human_pronouns_and_no_raw_ids() {
    bounded(async {
        let answer = json!({
            "chapter_summary": "Trác Phàm lạnh lùng ra lệnh cho Cổ Tam Thông.",
            "segments": [{
                "text": "Trác Phàm khẽ nhếch môi cười lạnh, nhắc nhở Cổ Tam Thông không được khinh địch.",
                "panel_ids": ["pan-1"],
                "emotion": "hồi hộp"
            }]
        });
        let mock = MockHttp::start(vec![answer.to_string()]).await;
        let f = Fixture::new().await;
        let engine = f.setup_mock_engine(&mock).await;

        let tam_thong_id = "ai-cotamthong1234";
        sqlx::query("INSERT INTO characters(id,series_id,name) VALUES(?,?,?)")
            .bind(tam_thong_id)
            .bind(&f.series.id)
            .bind("Cổ Tam Thông")
            .execute(&f.pool)
            .await
            .unwrap();

        let mut tp_profile = CharacterProfile::default();
        tp_profile.vietnamese_name = "Trác Phàm".into();
        tp_profile.personality = "Mưu mô thâm sâu, lạnh lùng quyết đoán".into();
        tp_profile.speech_style = "Thâm trầm, sắc bén, hay cười khẩy".into();
        tp_profile.pronouns.push(PronounPair {
            target_id: tam_thong_id.into(),
            self_pronoun: "lão tử".into(),
            other_pronoun: "tiểu tử".into(),
        });
        let trac_pham = upsert_character_with_profile(
            &f.pool,
            None,
            &f.series.id,
            "Zhuo Fan",
            &[],
            "Thanh niên tóc đen, mắt sắc lạnh",
            &[],
            Some(&tp_profile),
        )
        .await
        .unwrap();

        let c1 = f.chapter("1").await;
        f.page_with_panel(&c1, "page-1", "pan-1").await;
        sqlx::query("INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation,speaker_id,emotion,text_kind,edited,delivery_edited,reading_order) VALUES('r1','page-1','pan-1','[]','Be careful','Cẩn thận đấy tiểu tử.',?, 'hồi hộp', 'dialogue', 1, 1, 0)")
            .bind(&trac_pham.id)
            .execute(&f.pool)
            .await
            .unwrap();
        let dir = f.ws.ensure_chapter_dirs(&f.series.slug, "1").unwrap();
        std::fs::write(
            dir.join("ai/scenes.json"),
            serde_json::to_vec(&vec![ScenePanelSummary {
                panel_id: "pan-1".into(),
                scene_summary: "Trác Phàm đứng cạnh Cổ Tam Thông.".into(),
                characters: vec!["Trác Phàm".into(), "Cổ Tam Thông".into()],
                emotion: "hồi hộp".into(),
                dialogues: vec![],
                is_story: true,
                skip_reason: String::new(),
            }])
            .unwrap(),
        )
        .unwrap();

        run_generate_script_confirmed(&f.pool, &f.ws, &engine, &c1.id, 1.0, RunMode::All, false)
            .await
            .unwrap();

        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        let prompt_text = requests[0]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(prompt_text.contains("active_cast_dossier"), "{prompt_text}");
        assert!(prompt_text.contains("Mưu mô thâm sâu, lạnh lùng quyết đoán"), "{prompt_text}");
        assert!(prompt_text.contains("Thâm trầm, sắc bén, hay cười khẩy"), "{prompt_text}");
        assert!(prompt_text.contains("\"to\":\"Cổ Tam Thông\""), "{prompt_text}");
        assert!(!prompt_text.contains(tam_thong_id), "raw ai-* ID leaked: {prompt_text}");
        assert!(!prompt_text.contains(&trac_pham.id), "raw ID leaked: {prompt_text}");
        f.close().await;
    })
    .await;
}

#[tokio::test]
async fn validation_gates_catch_generic_labels_and_raw_ids_on_script_and_vision() {
    bounded(async {
        // 1. Script validator rejects generic "thằng nhóc tóc xanh" and raw IDs, retrying cleanly
        let script_generic = json!({
            "chapter_summary": "Trận chiến bắt đầu.",
            "segments": [{
                "text": "Thằng nhóc tóc xanh lao vào tấn công trực diện khiến ai nấy đều sững sờ.",
                "panel_ids": ["pan-1"],
                "emotion": "hồi hộp"
            }]
        });
        let script_raw_id = json!({
            "chapter_summary": "Trận chiến bắt đầu.",
            "segments": [{
                "text": "Nhân vật ai-1234567890abcdef lao vào tấn công trực diện khiến ai nấy đều sững sờ.",
                "panel_ids": ["pan-1"],
                "emotion": "hồi hộp"
            }]
        });
        let script_good = json!({
            "chapter_summary": "Cổ Tam Thông lao vào tấn công.",
            "segments": [{
                "text": "Cổ Tam Thông với vẻ mặt tinh nghịch ngạo nghễ lao thẳng vào tấn công trực diện.",
                "panel_ids": ["pan-1"],
                "emotion": "hồi hộp"
            }]
        });
        let mock_script = MockHttp::start(vec![
            script_generic.to_string(),
            script_good.to_string(),
            script_raw_id.to_string(),
            script_good.to_string(),
        ])
        .await;
        let f = Fixture::new().await;
        let engine = f.setup_mock_engine(&mock_script).await;
        let c1 = f.chapter("1").await;
        f.save(
            &c1,
            &mem_doc(
                "ch1",
                vec![MemoryCharacter {
                    name: "Cổ Tam Thông".into(),
                    aliases: vec!["Tiểu Tam Tử".into()],
                    appearance: "Cậu bé tóc xanh lục, vóc dáng nhỏ nhắn".into(),
                    personality: "Tinh nghịch, hiếu chiến, kiêu ngạo nhưng trung thành".into(),
                    speech_style: "Hồn nhiên nhưng ngạo khí".into(),
                    ..Default::default()
                }],
            ),
        )
        .await;

        let c2 = f.chapter("2").await;
        f.page_with_panel(&c2, "page-2", "pan-1").await;
        let dir2 = f.ws.ensure_chapter_dirs(&f.series.slug, "2").unwrap();
        std::fs::write(
            dir2.join("ai/scenes.json"),
            serde_json::to_vec(&vec![ScenePanelSummary {
                panel_id: "pan-1".into(),
                scene_summary: "Cổ Tam Thông lao lên tấn công.".into(),
                characters: vec!["Cổ Tam Thông".into()],
                emotion: "hồi hộp".into(),
                dialogues: vec![],
                is_story: true,
                skip_reason: String::new(),
            }])
            .unwrap(),
        )
        .unwrap();

        let rows = run_generate_script_confirmed(
            &f.pool, &f.ws, &engine, &c2.id, 1.0, RunMode::All, false,
        )
        .await
        .unwrap();
        assert!(rows[0].text.contains("Cổ Tam Thông"));
        assert_eq!(mock_script.requests().len(), 2);
        let correction = mock_script.requests()[1]["messages"][3]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(correction.contains("Cổ Tam Thông"), "{correction}");

        // Second run: rejects raw ai-* ID
        let rows2 = run_generate_script_confirmed(
            &f.pool, &f.ws, &engine, &c2.id, 1.0, RunMode::All, false,
        )
        .await
        .unwrap();
        assert!(rows2[0].text.contains("Cổ Tam Thông"));
        assert_eq!(mock_script.requests().len(), 4);
        f.close().await;
    })
    .await;
}

#[tokio::test]
async fn vision_gate_and_post_translate_reconciliation_eliminate_generic_labels() {
    bounded(async {
        // Vision returns generic "Thiếu niên tóc xanh" first -> gate rejects & retries -> Vision fixes to "Cổ Tam Thông".
        let vision_bad = json!({
            "panels": [{
                "panel_id": "pan-v",
                "scene_summary": "Thiếu niên tóc xanh đang chuẩn bị tung đòn.",
                "is_story": true,
                "skip_reason": "",
                "characters": ["Thiếu niên tóc xanh"],
                "emotion": "hồi hộp",
                "dialogues": []
            }]
        });
        let vision_good = json!({
            "panels": [{
                "panel_id": "pan-v",
                "scene_summary": "Cổ Tam Thông mỉm cười tự tin chuẩn bị tung đòn.",
                "is_story": true,
                "skip_reason": "",
                "characters": ["Cổ Tam Thông"],
                "emotion": "hồi hộp",
                "dialogues": []
            }]
        });
        let mock = MockHttp::start(vec![vision_bad.to_string(), vision_good.to_string()]).await;
        let f = Fixture::new().await;
        let engine = f.setup_mock_engine(&mock).await;

        let c1 = f.chapter("1").await;
        f.save(
            &c1,
            &mem_doc(
                "ch1",
                vec![MemoryCharacter {
                    name: "Cổ Tam Thông".into(),
                    appearance: "Cậu bé tóc xanh lục, nhỏ nhắn".into(),
                    personality: "Tinh nghịch, hiếu chiến".into(),
                    ..Default::default()
                }],
            ),
        )
        .await;

        let c2 = f.chapter("2").await;
        f.page_with_panel(&c2, "page-v", "pan-v").await;
        let scenes = run_vision_scene_chapter(&f.pool, &f.ws, &engine, &c2.id, RunMode::All)
            .await
            .unwrap();
        assert_eq!(scenes[0].characters, vec!["Cổ Tam Thông"]);
        assert_eq!(mock.requests().len(), 2);

        // Now test post-Translate deterministic reconciliation on a stale generic scenes.json + text_region:
        let generic_char = upsert_character(
            &f.pool,
            None,
            &f.series.id,
            "Thiếu niên tóc xanh",
            &[],
            "",
            &[],
        )
        .await
        .unwrap();
        let canonical = list_characters(&f.pool, &f.series.id)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.name == "Cổ Tam Thông")
            .unwrap();
        sqlx::query("INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation,speaker_id,emotion,text_kind,edited,delivery_edited,reading_order) VALUES('r-gen','page-v','pan-v','[]','Watch this','Xem đây!',?,'hồi hộp','dialogue',1,0,0)")
            .bind(&generic_char.id)
            .execute(&f.pool)
            .await
            .unwrap();
        let dir2 = f.ws.ensure_chapter_dirs(&f.series.slug, "2").unwrap();
        std::fs::write(
            dir2.join("ai/scenes.json"),
            serde_json::to_vec(&vec![ScenePanelSummary {
                panel_id: "pan-v".into(),
                scene_summary: "Thiếu niên tóc xanh tung quyền.".into(),
                characters: vec!["Thiếu niên tóc xanh".into()],
                emotion: "hồi hộp".into(),
                dialogues: vec![],
                is_story: true,
                skip_reason: String::new(),
            }])
            .unwrap(),
        )
        .unwrap();

        reconcile_chapter_characters(&f.pool, &f.ws, &f.series.id, &c2.id)
            .await
            .unwrap();

        let regions = list_text_regions(&f.pool, "page-v").await.unwrap();
        assert_eq!(regions[0].speaker_id.as_deref(), Some(canonical.id.as_str()));
        let updated_scenes: Vec<ScenePanelSummary> =
            serde_json::from_str(&std::fs::read_to_string(dir2.join("ai/scenes.json")).unwrap())
                .unwrap();
        assert_eq!(updated_scenes[0].characters, vec!["Cổ Tam Thông"]);

        // Mark r-gen delivery_edited = 1 so Translate only processes the new unedited region r-t.
        sqlx::query("UPDATE text_regions SET delivery_edited = 1 WHERE id = 'r-gen'")
            .execute(&f.pool)
            .await
            .unwrap();
        let t_answer = json!({
            "translations": [{
                "region_id": "r-t",
                "translation": "Ta không lùi bước đâu!",
                "speaker": "Cổ Tam Thông",
                "emotion": "hồi hộp",
                "text_kind": "dialogue"
            }]
        });
        let mem_answer = serde_json::to_string(&mem_doc(
            "ch2",
            vec![MemoryCharacter {
                name: "Cổ Tam Thông".into(),
                appearance: "Cậu bé tóc xanh lục, nhỏ nhắn".into(),
                personality: "Tinh nghịch, hiếu chiến".into(),
                speech_style: "Hồn nhiên nhưng ngạo khí".into(),
                ..Default::default()
            }],
        ))
        .unwrap();
        let mock_t = MockHttp::start(vec![t_answer.to_string(), mem_answer]).await;
        let engine_t = f.setup_mock_engine(&mock_t).await;
        sqlx::query("INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation,speaker_id,emotion,text_kind,edited,delivery_edited,reading_order) VALUES('r-t','page-v','pan-v','[]','I will not back down!','',?,'hồi hộp','dialogue',0,0,1)")
            .bind(&canonical.id)
            .execute(&f.pool)
            .await
            .unwrap();
        let _ = run_translate_chapter(&f.pool, &f.ws, &engine_t, &c2.id, RunMode::All)
            .await
            .unwrap();
        let t_reqs = mock_t.requests();
        assert!(!t_reqs.is_empty());
        let t_prompt = t_reqs[0]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(t_prompt.contains("active_cast_dossier"), "{t_prompt}");
        assert!(t_prompt.contains("Tinh nghịch, hiếu chiến"), "{t_prompt}");

        f.close().await;
    })
    .await;
}
