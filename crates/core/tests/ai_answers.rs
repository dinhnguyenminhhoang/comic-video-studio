//! Offline acceptance tests for AI answer repair and the real chapter pipelines.
//! Only fake providers / loopback HTTP and disposable workspaces are used.

use async_trait::async_trait;
use pipeline_core::ai::providers::{InvalidOutput, generate_validated_json, parse_json_lenient};
use pipeline_core::ai::shape;
use pipeline_core::ai::{
    ChatMessage, ContentPart, LlmProvider, ModelInfo, ProviderCaps, UnifiedRequest, UnifiedResponse,
};
use pipeline_core::models::{DialogueTranslation, ProviderId, TokenUsage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use pipeline_core::Workspace;
use pipeline_core::ai::batch::generate_split;
use pipeline_core::ai::pipeline::{
    RunMode, run_generate_script_confirmed, run_translate_chapter, run_vision_scene_chapter,
};
use pipeline_core::db::{
    connect_and_migrate, create_series, list_chapter_text_regions, list_script_segments,
    upsert_chapter,
};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{AppSettings, Chapter, CustomProviderConfig, ReadingDirection, Series};
use std::path::PathBuf;
use std::sync::{Arc, Once};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// These pipelines construct HttpLlmProvider internally. Replace the credential
// builder in THIS integration-test process, before any pipeline can construct one.
// Each entry is a prefilled keyring mock: Windows Credential Manager is never used.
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
            user.starts_with("api_key:custom:ai-answers-"),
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
                // The enclosing test has its own timeout too; Drop aborts this task.
                let Ok(Ok((stream, _))) =
                    tokio::time::timeout(Duration::from_secs(15), listener.accept()).await
                else {
                    return;
                };
                bounded(async {
                    let mut stream = stream;
                    let body = read_http_request(&mut stream).await;
                    received.lock().unwrap().push(body);
                    let text = answers.pop_front().unwrap_or_else(|| "unexpected extra request".into());
                    let response = json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"completion_tokens":5}}).to_string();
                    let wire = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len());
                    stream.write_all(wire.as_bytes()).await.unwrap();
                }).await;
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
                .starts_with("ai-answers-")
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
    async fn new(mock: &MockHttp, panels: usize) -> Self {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| keyring::set_default_credential_builder(Box::new(OfflineCredentials)));
        let temp = TempWorkspace(
            std::env::temp_dir().join(format!("ai-answers-{}", uuid::Uuid::new_v4())),
        );
        let ws = Workspace::new(&temp.0);
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "AI answers", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        // A nonnumeric chapter disables the unrelated automatic story-memory request.
        let chapter = upsert_chapter(&pool, &series.id, "Extra", "AI answer fixture")
            .await
            .unwrap();
        image::RgbImage::new(32, 32)
            .save(ws.root().join("page.png"))
            .unwrap();
        sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES('page',?,0,'page.png','fixture',32,32)").bind(&chapter.id).execute(&pool).await.unwrap();
        for i in 1..=panels {
            sqlx::query("INSERT INTO panels(id,page_id,idx,bbox_json) VALUES(?,'page',?,'{\"x\":0,\"y\":0,\"w\":32,\"h\":32}')").bind(format!("p{i}")).bind(i as i64).execute(&pool).await.unwrap();
        }
        let id = format!("ai-answers-{}", uuid::Uuid::new_v4());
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

    async fn line(&self, id: &str, kind: &str, edited: bool) {
        sqlx::query("INSERT INTO text_regions(id,page_id,panel_id,polygon_json,src_text,translation,emotion,text_kind,edited,delivery_edited,reading_order) VALUES(?,'page','p1','[]',?,'Existing translation','calm',?,?,0,0)")
            .bind(id).bind(format!("Original {id}")).bind(kind).bind(edited).execute(&self.pool).await.unwrap();
    }

    async fn vision(&self) -> anyhow::Result<Vec<pipeline_core::models::ScenePanelSummary>> {
        run_vision_scene_chapter(
            &self.pool,
            &self.ws,
            &self.engine,
            &self.chapter.id,
            RunMode::All,
        )
        .await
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

    fn write_scenes(&self) {
        let dir = self
            .ws
            .ensure_chapter_dirs(&self.series.slug, "extra")
            .unwrap();
        std::fs::write(
            dir.join("ai/scenes.json"),
            serde_json::to_vec(&vec![panel_rows().remove(0)]).unwrap(),
        )
        .unwrap();
    }

    async fn close(self) {
        self.pool.close().await;
    }
}

fn assert_http_shape(request: &Value, expected_schema: &Value) {
    let schema = &request["response_format"]["json_schema"]["schema"];
    assert_eq!(schema, expected_schema, "pipeline schema fixture drifted");
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.ends_with(&shape::instructions(schema)));
    assert_shape_fields(system, schema);
}

#[tokio::test]
async fn c6_story_panels_allow_missing_or_null_advisory_fields() {
    bounded(async {
        for fields in [
            &["characters"][..],
            &["emotion"][..],
            &["skip_reason"][..],
            &["characters", "emotion", "skip_reason"][..],
        ] {
            for null in [false, true] {
                let mut row = panel_rows().remove(0);
                for field in fields {
                    if null {
                        row[*field] = Value::Null;
                    } else {
                        row.as_object_mut().unwrap().remove(*field);
                    }
                }
                let mock = MockHttp::start(vec![json!({"panels":[row]}).to_string()]).await;
                let fixture = Fixture::new(&mock, 1).await;
                let result = fixture
                    .vision()
                    .await
                    .unwrap_or_else(|e| panic!("{fields:?}, null={null}: {e:#}"));
                assert_eq!(result.len(), 1);
                assert_eq!(result[0].panel_id, "p1");
                assert_eq!(
                    result[0].dialogues[0].text_vi,
                    translation_rows()[0]["translation"]
                );
                assert!(result[0].is_story);
                if fields.contains(&"characters") {
                    assert!(result[0].characters.is_empty());
                }
                if fields.contains(&"emotion") {
                    assert!(result[0].emotion.is_empty());
                }
                assert_eq!(mock.requests().len(), 1);
                assert_http_shape(&mock.requests()[0], &vision_schema());
                fixture.close().await;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn c6_missing_is_story_is_rejected_then_corrected() {
    bounded(async {
        let good = panel_rows().remove(0);
        let mut bad = good.clone();
        bad.as_object_mut().unwrap().remove("is_story");
        let mock = MockHttp::start(vec![
            json!({"panels":[bad]}).to_string(),
            json!({"panels":[good]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 1).await;
        let result = fixture.vision().await.unwrap();
        assert_eq!(result.len(), 1);
        assert!(result[0].is_story);
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[1]["messages"].to_string().contains("is_story"));
        for req in requests {
            assert_http_shape(&req, &vision_schema());
        }
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn c6_excluded_panel_without_skip_reason_is_asked_again() {
    bounded(async {
        let mut bad = panel_rows().remove(0);
        bad["is_story"] = json!(false);
        bad.as_object_mut().unwrap().remove("skip_reason");
        let mut good = bad.clone();
        good["skip_reason"] = json!("advertisement");
        let mock = MockHttp::start(vec![
            json!({"panels":[bad]}).to_string(),
            json!({"panels":[good]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 1).await;
        let result = fixture.vision().await;
        assert_eq!(
            mock.requests().len(),
            2,
            "an excluded panel missing its reason must be requested again; result={result:?}"
        );
        let result = result.unwrap();
        assert_eq!(result[0].skip_reason, "advertisement");
        assert!(!result[0].is_story);
        fixture.close().await;
    })
    .await;
}

fn empty_translation(id: &str, kind: &str) -> Value {
    json!({"region_id":id,"translation":"  ","speaker":null,"emotion":"calm","text_kind":kind})
}

#[tokio::test]
async fn c7_empty_dialogue_translation_fails_without_erasing_existing_text() {
    bounded(async {
        let mock = MockHttp::start(vec![
            json!({"translations":[empty_translation("r1","dialogue")]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 1).await;
        fixture.line("r1", "dialogue", false).await;
        assert!(
            fixture.translate().await.is_err(),
            "blank dialogue cannot satisfy coverage"
        );
        assert_eq!(mock.requests().len(), 1);
        let rows = list_chapter_text_regions(&fixture.pool, &fixture.chapter.id)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].translation, "Existing translation");
        assert_http_shape(&mock.requests()[0], &translation_schema());
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn c7_empty_sfx_or_user_edited_translation_is_allowed() {
    bounded(async {
        for (kind, edited) in [("sfx", false), ("dialogue", true)] {
            let mock = MockHttp::start(vec![
                json!({"translations":[empty_translation("r1",kind)]}).to_string(),
            ])
            .await;
            let fixture = Fixture::new(&mock, 1).await;
            fixture.line("r1", kind, edited).await;
            let result = fixture.translate().await.unwrap();
            assert_eq!(result.len(), 1);
            assert_eq!(mock.requests().len(), 1);
            if edited {
                assert_eq!(result[0].translation, "Existing translation");
            } else {
                assert!(result[0].translation.trim().is_empty());
            }
            fixture.close().await;
        }
    })
    .await;
}

#[tokio::test]
async fn c8_invalid_answer_with_network_words_is_a_permanent_job_failure() {
    bounded(async {
        for text in [
            "timeout in a fictional dialogue",
            "HTTP 500 in a fictional dialogue",
        ] {
            let mock = MockHttp::start(vec![text.into(), text.into()]).await;
            let fixture = Fixture::new(&mock, 1).await;
            fixture.line("r1", "dialogue", false).await;
            let err = fixture.translate().await.unwrap_err();
            assert!(
                err.to_string().contains("JSON validation failed twice"),
                "{err:#}"
            );
            assert_eq!(
                mock.requests().len(),
                2,
                "no network/job retry may follow the one output correction"
            );
            let jobs: Vec<(String, i64, String)> = sqlx::query_as(
                "SELECT status,attempts,error FROM jobs WHERE chapter_id=? AND step='translate'",
            )
            .bind(&fixture.chapter.id)
            .fetch_all(&fixture.pool)
            .await
            .unwrap();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].0, "failed");
            assert_eq!(
                jobs[0].1, 1,
                "invalid output must fail permanently on job attempt 1"
            );
            assert!(jobs[0].2.contains(text));
            fixture.close().await;
        }
    })
    .await;
}

#[tokio::test]
async fn c2_script_pipeline_rejects_bare_segments_then_preserves_the_corrected_summary() {
    bounded(async {
        let segments = json!([{"text":"Narration with every word intact.","panel_ids":["p1"],"emotion":"calm"}]);
        let good = json!({"chapter_summary":"Summary must survive.","segments":segments});
        let mock = MockHttp::start(vec![segments.to_string(),good.to_string()]).await;
        let fixture = Fixture::new(&mock,1).await;
        fixture.write_scenes();
        let rows = fixture.script().await.unwrap();
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0].text,"Narration with every word intact.");
        let requests = mock.requests();
        assert_eq!(requests.len(),2);
        for req in requests { assert_http_shape(&req,&script_schema()); }
        let stored: Value = serde_json::from_slice(&std::fs::read(fixture.ws.chapter_dir(&fixture.series.slug,"extra").join("ai/script.json")).unwrap()).unwrap();
        assert_eq!(stored["chapter_summary"],"Summary must survive.");
        assert_eq!(list_script_segments(&fixture.pool,&fixture.chapter.id).await.unwrap().len(),1);
        fixture.close().await;
    }).await;
}

fn build_translation_chunk(chunk: &[String], _: &[Translations]) -> UnifiedRequest {
    let mut req = request(Some(translation_schema()));
    req.messages[0].parts[0].text = Some(serde_json::to_string(chunk).unwrap());
    req
}

fn missing_translations(chunk: &[String], output: &Translations) -> Vec<String> {
    chunk
        .iter()
        .filter(|id| !output.translations.iter().any(|row| &row.region_id == *id))
        .cloned()
        .collect()
}

#[tokio::test]
async fn c1_generate_split_accepts_bare_three_in_one_request_without_losing_lines() {
    let rows = translation_rows();
    let provider = FakeProvider::new(vec![answer(json!(rows).to_string())]);
    let ids = vec!["r1".into(), "r2".into(), "r3".into()];
    let output = bounded(generate_split(
        &provider,
        ids,
        build_translation_chunk,
        missing_translations,
    ))
    .await
    .unwrap();
    assert_eq!(provider.requests().len(), 1);
    assert_eq!(output.len(), 1);
    assert_eq!(
        serde_json::to_value(&output[0]).unwrap(),
        json!({"translations":rows})
    );
}

#[tokio::test]
async fn c3_generate_split_splits_truncation_without_repeating_the_same_chunk() {
    let rows = translation_rows();
    let mut truncated = answer("{\"translations\":[");
    truncated.finish_reason = "length".into();
    let provider = FakeProvider::new(vec![
        truncated,
        answer(json!([rows[0]]).to_string()),
        answer(json!([rows[1], rows[2]]).to_string()),
    ]);
    let ids = vec!["r1".into(), "r2".into(), "r3".into()];
    let output = bounded(generate_split(
        &provider,
        ids,
        build_translation_chunk,
        missing_translations,
    ))
    .await
    .unwrap();
    let chunks: Vec<Value> = provider
        .requests()
        .iter()
        .map(|req| serde_json::from_str(req.messages[0].parts[0].text.as_deref().unwrap()).unwrap())
        .collect();
    assert_eq!(
        chunks,
        vec![
            json!(["r1", "r2", "r3"]),
            json!(["r1"]),
            json!(["r2", "r3"])
        ]
    );
    let actual: Vec<Value> = output
        .into_iter()
        .flat_map(|o| o.translations)
        .map(|t| serde_json::to_value(t).unwrap())
        .collect();
    assert_eq!(actual, rows);
}

#[tokio::test]
async fn c1_translation_pipeline_accepts_all_wrappers_and_saves_every_line() {
    bounded(async {
        for (name, input, expected) in wrappers("translations", "region_id", &translation_rows()) {
            let mock = MockHttp::start(vec![input.to_string()]).await;
            let fixture = Fixture::new(&mock, 1).await;
            let expected = expected["translations"].as_array().unwrap();
            for row in expected {
                fixture
                    .line(row["region_id"].as_str().unwrap(), "dialogue", false)
                    .await;
            }
            let result = fixture
                .translate()
                .await
                .unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(mock.requests().len(), 1, "{name}");
            assert_eq!(result.len(), expected.len(), "{name}");
            for row in expected {
                let actual = result
                    .iter()
                    .find(|r| r.id == row["region_id"].as_str().unwrap())
                    .unwrap();
                assert_eq!(actual.translation, row["translation"], "{name}");
                assert_eq!(actual.emotion, row["emotion"], "{name}");
                assert_eq!(actual.text_kind, row["text_kind"], "{name}");
            }
            assert_http_shape(&mock.requests()[0], &translation_schema());
            fixture.close().await;
        }
    })
    .await;
}

#[tokio::test]
async fn c1_vision_pipeline_accepts_all_wrappers_and_preserves_every_panel() {
    bounded(async {
        for (name, input, expected) in wrappers("panels", "panel_id", &panel_rows()) {
            let mock = MockHttp::start(vec![input.to_string()]).await;
            let count = expected["panels"].as_array().unwrap().len();
            let fixture = Fixture::new(&mock, count).await;
            let result = fixture
                .vision()
                .await
                .unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(mock.requests().len(), 1, "{name}");
            assert_eq!(
                serde_json::to_value(result).unwrap(),
                expected["panels"],
                "{name}: panel or dialogue changed"
            );
            assert_http_shape(&mock.requests()[0], &vision_schema());
            fixture.close().await;
        }
    })
    .await;
}

#[tokio::test]
async fn c6_excluded_panel_in_partial_page_is_reasked_and_saves_the_new_reason() {
    bounded(async {
        let p1 = panel_rows().remove(0);
        let mut p2 = panel_rows().remove(1);
        p2["is_story"] = json!(false);
        p2.as_object_mut().unwrap().remove("skip_reason");
        let mut corrected = p2.clone();
        corrected["skip_reason"] = json!("advertisement");
        let mock = MockHttp::start(vec![
            json!({"panels":[p1,p2]}).to_string(),
            json!({"panels":[corrected]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 2).await;
        let result = fixture.vision().await.unwrap();
        assert_eq!(mock.requests().len(), 2);
        assert_eq!(result.len(), 2);
        assert!(result[0].is_story);
        assert!(!result[1].is_story);
        assert_eq!(result[1].skip_reason, "advertisement");
        let requests = mock.requests();
        let ids: Vec<&str> = requests[1]["messages"][1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|part| part["text"].as_str())
            .filter(|text| text.starts_with("panel_id:"))
            .collect();
        assert_eq!(
            ids.len(),
            1,
            "only the skipped panel may be requested again"
        );
        assert!(ids[0].starts_with("panel_id: p2 |"));
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn c2_named_translation_array_of_arrays_is_rejected() {
    let bad = json!({"translations":[["r1","hello",null,"calm","dialogue"]]});
    let provider = FakeProvider::new(vec![answer(bad.to_string()), answer(bad.to_string())]);
    let result = bounded(generate_validated_json::<Translations>(
        &provider,
        request(Some(translation_schema())),
    ))
    .await;
    assert!(
        result.is_err(),
        "nested arrays must not deserialize as positional object fields: {result:?}"
    );
    assert_eq!(provider.requests().len(), 2);
    assert!(
        result
            .unwrap_err()
            .downcast_ref::<InvalidOutput>()
            .is_some()
    );
}

#[tokio::test]
async fn c3_json_only_bad_second_answer_still_has_a_preview() {
    let bad = json!({"wrong":"second JSON answer preview"});
    let mut second = answer("");
    second.text = None;
    second.json = Some(bad.clone());
    let provider = FakeProvider::new(vec![answer("invalid first"), second]);
    let error = bounded(generate_validated_json::<Translations>(
        &provider,
        request(Some(translation_schema())),
    ))
    .await
    .unwrap_err();
    assert_eq!(provider.requests().len(), 2);
    let invalid = error.downcast_ref::<InvalidOutput>().unwrap();
    assert!(invalid.detail.contains("JSON validation failed twice"));
    assert!(
        invalid.detail.contains(&bad.to_string()),
        "JSON-only answer preview was lost: {}",
        invalid.detail
    );
}

#[test]
fn c2_shape_does_not_remove_unrecognized_siblings_or_fill_missing_content() {
    for input in [
        json!({"result":{"translations":translation_rows()},"other_content":"must not be dropped"}),
        json!({"r1":{"emotion":"calm"}}),
        json!({"translations":{"r1":{"region_id":"r1"}}}),
    ] {
        let fitted = shape::fit_to_schema(input.clone(), &translation_schema());
        // A keyed ID may move to region_id, but no translation/speaker/emotion may be fabricated.
        assert!(
            serde_json::from_value::<Translations>(fitted.clone()).is_err(),
            "invented a complete entry: {fitted}"
        );
        assert!(
            fitted
                .to_string()
                .contains(if input.get("other_content").is_some() {
                    "must not be dropped"
                } else {
                    "r1"
                })
        );
    }
}

#[tokio::test]
async fn c7_partial_translation_reasks_only_blank_dialogue_and_uses_the_good_second_line() {
    bounded(async {
        let mut second = translation_rows().remove(0);
        second["translation"] = json!("Recovered dialogue.");
        let mut other = translation_rows().remove(1);
        other["translation"] = json!("Other line intact.");
        let mock = MockHttp::start(vec![
            json!({"translations":[empty_translation("r1","dialogue"),other]}).to_string(),
            json!({"translations":[second]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 1).await;
        fixture.line("r1", "dialogue", false).await;
        fixture.line("r2", "narration", false).await;
        let result = fixture.translate().await.unwrap();
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let retry_text = requests[1]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        let retry_payload: Value =
            serde_json::from_str(retry_text.split_once("Dữ liệu (JSON):\n").unwrap().1).unwrap();
        assert_eq!(retry_payload["items"].as_array().unwrap().len(), 1);
        assert_eq!(retry_payload["items"][0]["region_id"], "r1");
        assert_eq!(
            result.iter().find(|r| r.id == "r1").unwrap().translation,
            "Recovered dialogue."
        );
        assert_eq!(
            result.iter().find(|r| r.id == "r2").unwrap().translation,
            "Other line intact."
        );
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn c7_partial_translation_reasks_only_empty_emotion_and_saves_both_good_lines() {
    bounded(async {
        let mut good = translation_rows().remove(0);
        good["translation"] = json!("Preserved good first line.");
        good["emotion"] = json!("happy");
        let mut corrected = translation_rows().remove(1);
        corrected["translation"] = json!("Recovered second line.");
        corrected["emotion"] = json!("sad");
        let mut bad = corrected.clone();
        bad["translation"] = json!("Uncorrected second line.");
        bad["emotion"] = json!("");
        let mock = MockHttp::start(vec![
            json!({"translations":[good.clone(),bad]}).to_string(),
            json!({"translations":[corrected.clone()]}).to_string(),
        ])
        .await;
        let fixture = Fixture::new(&mock, 1).await;
        fixture.line("r1", "dialogue", false).await;
        fixture.line("r2", "narration", false).await;
        let result = fixture.translate().await.unwrap();
        assert_eq!(result.len(), 2);
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let retry_text = requests[1]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap();
        let retry_payload: Value =
            serde_json::from_str(retry_text.split_once("Dữ liệu (JSON):\n").unwrap().1).unwrap();
        assert_eq!(retry_payload["items"].as_array().unwrap().len(), 1);
        assert_eq!(retry_payload["items"][0]["region_id"], "r2");
        let saved = list_chapter_text_regions(&fixture.pool, &fixture.chapter.id)
            .await
            .unwrap();
        assert_eq!(saved.len(), 2);
        for expected in [good, corrected] {
            let actual = saved
                .iter()
                .find(|row| row.id == expected["region_id"].as_str().unwrap())
                .unwrap();
            assert_eq!(actual.translation, expected["translation"]);
            assert_eq!(actual.emotion, expected["emotion"]);
            assert_eq!(actual.text_kind, expected["text_kind"]);
        }
        fixture.close().await;
    })
    .await;
}

#[tokio::test]
async fn c8_vision_and_script_invalid_answers_with_network_words_do_not_retry_the_job() {
    bounded(async {
        for step in ["vision_scene", "script"] {
            let text = "timeout and HTTP 500 are fictional dialogue, not transport failures";
            let mock = MockHttp::start(vec![text.into(), text.into()]).await;
            let fixture = Fixture::new(&mock, 1).await;
            fixture.write_scenes();
            let err = if step == "vision_scene" {
                fixture.vision().await.unwrap_err()
            } else {
                fixture.script().await.unwrap_err()
            };
            assert!(
                err.to_string().contains("JSON validation failed twice"),
                "{step}: {err:#}"
            );
            assert_eq!(mock.requests().len(), 2, "{step}: unexpected network retry");
            let job: (String, i64) =
                sqlx::query_as("SELECT status,attempts FROM jobs WHERE chapter_id=? AND step=?")
                    .bind(&fixture.chapter.id)
                    .bind(step)
                    .fetch_one(&fixture.pool)
                    .await
                    .unwrap();
            assert_eq!(job, ("failed".into(), 1), "{step}");
            fixture.close().await;
        }
    })
    .await;
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(15), future)
        .await
        .expect("offline AI test exceeded 15 seconds")
}

struct FakeProvider {
    answers: Mutex<VecDeque<UnifiedResponse>>,
    requests: Mutex<Vec<UnifiedRequest>>,
}

impl FakeProvider {
    fn new(answers: Vec<UnifiedResponse>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<UnifiedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl LlmProvider for FakeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::OpenAi
    }
    fn caps(&self, _: &str) -> ProviderCaps {
        ProviderCaps {
            vision: true,
            json_schema: false,
            max_images: 8,
        }
    }
    async fn list_models(&self) -> anyhow::Result<Vec<ModelInfo>> {
        Ok(Vec::new())
    }
    async fn generate(&self, request: UnifiedRequest) -> anyhow::Result<UnifiedResponse> {
        self.requests.lock().unwrap().push(request);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| anyhow::anyhow!("unexpected extra AI request"))
    }
}

fn answer(text: impl Into<String>) -> UnifiedResponse {
    UnifiedResponse {
        text: Some(text.into()),
        json: None,
        usage: TokenUsage::default(),
        finish_reason: "stop".into(),
        raw_id: None,
    }
}

fn request(schema: Option<Value>) -> UnifiedRequest {
    UnifiedRequest {
        model: "offline-model".into(),
        system: "Preserve the original system prompt.  \n".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some("Translate every requested line.".into()),
                image_path: None,
            }],
        }],
        json_schema: schema,
        temperature: Some(0.0),
        max_tokens: Some(16384),
    }
}

// Mirrors pipeline.rs's translation contract; pipeline tests below also check the live schema.
fn translation_schema() -> Value {
    json!({"type":"object", "properties":{"translations":{"type":"array", "items":{
        "type":"object", "properties":{
            "region_id":{"type":"string"}, "translation":{"type":"string"},
            "speaker":{"type":["string","null"]}, "emotion":{"type":"string","minLength":1},
            "text_kind":{"type":"string","enum":["dialogue","narration","sfx"]}},
        "required":["region_id","translation","speaker","emotion","text_kind"]}}}, "required":["translations"]})
}

fn vision_schema() -> Value {
    let mut dialogue = translation_schema()["properties"]["translations"]["items"].clone();
    let properties = dialogue["properties"].as_object_mut().unwrap();
    properties.remove("translation");
    properties.insert("region_id".into(), json!({"type":["string","null"]}));
    properties.insert("text_original".into(), json!({"type":"string"}));
    properties.insert("text_vi".into(), json!({"type":"string"}));
    dialogue["required"] = json!([
        "speaker",
        "text_original",
        "text_vi",
        "emotion",
        "text_kind"
    ]);
    json!({"type":"object","properties":{"panels":{"type":"array","items":{
        "type":"object","properties":{
            "panel_id":{"type":"string"},"scene_summary":{"type":"string"},"is_story":{"type":"boolean"},
            "skip_reason":{"type":"string"},"characters":{"type":"array","items":{"type":"string"}},
            "emotion":{"type":"string"},"dialogues":{"type":"array","items":dialogue}},
        "required":["panel_id","scene_summary","is_story","skip_reason","characters","emotion","dialogues"]}}},"required":["panels"]})
}

fn script_schema() -> Value {
    json!({"type":"object","properties":{
        "chapter_summary":{"type":"string"},"segments":{"type":"array","items":{
            "type":"object","properties":{"text":{"type":"string"},"panel_ids":{"type":"array","items":{"type":"string"}},"emotion":{"type":"string"}},
            "required":["text","panel_ids","emotion"]}}},"required":["chapter_summary","segments"]})
}

#[derive(Debug, Deserialize, Serialize)]
struct Translations {
    translations: Vec<DialogueTranslation>,
}

fn translation_rows() -> Vec<Value> {
    ["r1", "r2", "r3"].into_iter().enumerate().map(|(i,id)| json!({
        "region_id":id,"translation":format!("Dòng {}: \"giữ nguyên\"\n次の行", i+1),
        "speaker":if i==1 {Value::Null} else {json!("A")},"emotion":"calm","text_kind":(["dialogue","narration","sfx"][i])
    })).collect()
}

fn panel_rows() -> Vec<Value> {
    translation_rows().into_iter().enumerate().map(|(i,t)| json!({
        "panel_id":format!("p{}",i+1),"scene_summary":format!("Scene {}",i+1),"characters":["A"],"emotion":"calm",
        "is_story":true,"skip_reason":"","dialogues":[{"region_id":t["region_id"],"speaker":t["speaker"],
            "text_original":format!("Original {}",i+1),"text_vi":t["translation"],"emotion":"calm","text_kind":t["text_kind"]}]
    })).collect()
}

fn wrappers(key: &str, id_key: &str, rows: &[Value]) -> Vec<(&'static str, Value, Value)> {
    let full = json!({key:rows});
    let one = json!({key:[rows[0].clone()]});
    let keyed = Value::Object(
        rows.iter()
            .map(|row| {
                let mut fields = row.as_object().unwrap().clone();
                let id = fields.remove(id_key).unwrap().as_str().unwrap().to_owned();
                (id, Value::Object(fields))
            })
            .collect(),
    );
    vec![
        ("correct", full.clone(), full.clone()),
        ("bare one", json!([rows[0]]), one.clone()),
        ("bare three", json!(rows), full.clone()),
        ("answer inside array", json!([full]), full.clone()),
        ("keyed under outer key", json!({key:keyed}), full.clone()),
        ("keyed without outer key", keyed, full.clone()),
        ("single entry", rows[0].clone(), one),
        ("items wrapper", json!({"items":rows}), full.clone()),
        ("result wrapper", json!({"result":full}), full),
    ]
}

#[tokio::test]
async fn c1_translation_wrappers_preserve_every_field_in_one_request() {
    for (name, input, expected) in wrappers("translations", "region_id", &translation_rows()) {
        let provider = FakeProvider::new(vec![answer(input.to_string())]);
        let result = bounded(generate_validated_json::<Translations>(
            &provider,
            request(Some(translation_schema())),
        ))
        .await;
        assert!(result.is_ok(), "{name}: {result:?}");
        assert_eq!(provider.requests().len(), 1, "{name}");
        assert_eq!(
            serde_json::to_value(result.unwrap().0).unwrap(),
            expected,
            "{name}: content changed"
        );
    }
}

#[tokio::test]
async fn c1_vision_wrappers_preserve_every_field_in_one_request() {
    // Value is intentional here: exact equality checks the shape without duplicating the
    // private vision deserializer, which is exercised through the real pipeline below.
    for (name, input, expected) in wrappers("panels", "panel_id", &panel_rows()) {
        let provider = FakeProvider::new(vec![answer(input.to_string())]);
        let (actual, _) = bounded(generate_validated_json::<Value>(
            &provider,
            request(Some(vision_schema())),
        ))
        .await
        .unwrap();
        assert_eq!(provider.requests().len(), 1, "{name}");
        assert_eq!(actual, expected, "{name}");
    }
}

#[tokio::test]
async fn c1_nested_enum_case_and_spaces_are_normalized_without_changing_text() {
    for (key, schema, mut rows) in [
        ("translations", translation_schema(), translation_rows()),
        ("panels", vision_schema(), panel_rows()),
    ] {
        let expected = json!({key:rows});
        for (i, row) in rows.iter_mut().enumerate() {
            let item = if key == "panels" {
                &mut row["dialogues"][0]
            } else {
                row
            };
            item["text_kind"] = json!(format!("  {} \t", ["DIALOGUE", "Narration", "SFX"][i]));
        }
        let provider = FakeProvider::new(vec![answer(json!({key:rows}).to_string())]);
        let (actual, _) = bounded(generate_validated_json::<Value>(
            &provider,
            request(Some(schema)),
        ))
        .await
        .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(provider.requests().len(), 1);
    }
}

#[tokio::test]
async fn c2_ambiguous_translation_shapes_are_rejected_without_inventing_content() {
    for (name, input) in [
        ("ids", json!(["r1", "r2"])),
        ("arrays", json!([["r1", "hello", null, "calm", "dialogue"]])),
        ("id to text", json!({"r1":"hello"})),
        ("empty", json!([])),
    ] {
        assert_eq!(
            shape::fit_to_schema(input.clone(), &translation_schema()),
            input,
            "{name}: ambiguous content must stay unchanged"
        );
        let provider =
            FakeProvider::new(vec![answer(input.to_string()), answer(input.to_string())]);
        let err = bounded(generate_validated_json::<Translations>(
            &provider,
            request(Some(translation_schema())),
        ))
        .await
        .expect_err(name);
        assert!(
            err.downcast_ref::<InvalidOutput>().is_some(),
            "{name}: {err:#}"
        );
        assert_eq!(provider.requests().len(), 2, "{name}");
    }
}

#[test]
fn c5_lenient_json_prose_fences_think_and_square_bracket_preamble() {
    let object = json!({"translations":translation_rows()});
    let array = json!(translation_rows());
    for value in [object, array] {
        for raw in [
            format!("Here is the answer: {value}"),
            format!("```json\n{value}\n```"),
            format!("Some prose\n```\n{value}\n```\nDone"),
            format!("<think>internal [analysis] {{not json}}</think>\nResult: {value}"),
        ] {
            assert_eq!(parse_json_lenient(&raw).unwrap(), value, "{raw}");
        }
    }
    let expected = json!({"ok":true});
    for prefix in ["[Note: all lines follow]", "[not JSON]"] {
        assert_eq!(
            parse_json_lenient(&format!("{prefix}\n{expected}")).unwrap(),
            expected
        );
    }
}

#[test]
fn c5_numeric_square_bracket_preamble_does_not_hide_the_answer_object() {
    let expected = json!({"ok":true});
    assert_eq!(
        parse_json_lenient(&format!("[1]\n{expected}")).unwrap(),
        expected
    );
}

fn assert_shape_fields(text: &str, schema: &Value) {
    if let Some(properties) = schema["properties"].as_object() {
        for (field, property) in properties {
            assert!(
                text.contains(&format!("\"{field}\": ")),
                "shape omits {field}: {text}"
            );
            assert_shape_fields(text, property);
        }
    }
    if let Some(values) = schema["enum"].as_array() {
        for value in values {
            assert!(
                text.contains(value.as_str().unwrap()),
                "shape omits enum {value}"
            );
        }
    }
    if schema.get("items").is_some() {
        assert_shape_fields(text, &schema["items"]);
    }
}

#[tokio::test]
async fn c3_good_second_answer_replaces_bad_first_and_correction_is_actionable() {
    let schema = translation_schema();
    let bad = r#"{"translations":{"r1":"map rather than a sequence"}}"#;
    let expected = json!({"translations":translation_rows()});
    let provider = FakeProvider::new(vec![answer(bad), answer(expected.to_string())]);
    let (actual, response) = bounded(generate_validated_json::<Translations>(
        &provider,
        request(Some(schema.clone())),
    ))
    .await
    .unwrap();
    assert_eq!(serde_json::to_value(actual).unwrap(), expected);
    assert_eq!(response.text.unwrap(), expected.to_string());
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].messages.len(), requests[0].messages.len() + 2);
    let previous = &requests[1].messages[1];
    assert_eq!(previous.role, "assistant");
    assert_eq!(previous.parts[0].text.as_deref(), Some(bad));
    let correction = requests[1].messages.last().unwrap();
    assert_eq!(correction.role, "user");
    let text = correction.parts[0].text.as_deref().unwrap();
    assert!(text.contains(&shape::instructions(&schema)));
    assert_shape_fields(text, &schema);
    for forbidden in ["expected a sequence", "invalid type:", "missing field `"] {
        assert!(!text.contains(forbidden), "parser wording leaked: {text}");
    }
}

#[tokio::test]
async fn c3_json_only_first_answer_is_preserved_in_the_correction_request() {
    let bad = json!({"translations":{"r1":"all original content must survive"}});
    let mut first = answer("");
    first.text = None;
    first.json = Some(bad.clone());
    let provider = FakeProvider::new(vec![
        first,
        answer(json!({"translations":translation_rows()}).to_string()),
    ]);
    bounded(generate_validated_json::<Translations>(
        &provider,
        request(Some(translation_schema())),
    ))
    .await
    .unwrap();
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .messages
            .iter()
            .any(|message| message.role == "assistant"
                && message.parts.iter().any(|part| part
                    .text
                    .as_deref()
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .as_ref()
                    == Some(&bad))),
        "retry lost the JSON-only previous answer"
    );
}

#[tokio::test]
async fn c3_two_bad_answers_report_typed_error_and_second_answer_preview() {
    for second in [
        "timeout while writing dialogue",
        "HTTP 500 is printed on the sign",
        "not JSON 次の行",
    ] {
        let provider = FakeProvider::new(vec![answer("bad first answer"), answer(second)]);
        let err = bounded(generate_validated_json::<Translations>(
            &provider,
            request(Some(translation_schema())),
        ))
        .await
        .unwrap_err();
        assert_eq!(provider.requests().len(), 2);
        let invalid = err
            .downcast_ref::<InvalidOutput>()
            .expect("must remain a typed permanent-output error");
        assert!(!invalid.truncated);
        assert!(invalid.detail.contains("JSON validation failed twice"));
        assert!(
            invalid.detail.contains(second),
            "missing answer start: {}",
            invalid.detail
        );
    }
}

#[tokio::test]
async fn c3_truncated_first_or_second_answer_is_never_retried_unchanged() {
    for reason in ["length", "MAX_TOKENS", "model_length"] {
        for at_second in [false, true] {
            let mut truncated = answer("{\"translations\":[");
            truncated.finish_reason = reason.into();
            let mut responses = Vec::new();
            if at_second {
                responses.push(answer("invalid"));
            }
            responses.push(truncated);
            let provider = FakeProvider::new(responses);
            let err = bounded(generate_validated_json::<Translations>(
                &provider,
                request(Some(translation_schema())),
            ))
            .await
            .unwrap_err();
            assert!(
                err.downcast_ref::<InvalidOutput>().unwrap().truncated,
                "{reason}"
            );
            assert_eq!(
                provider.requests().len(),
                if at_second { 2 } else { 1 },
                "{reason}"
            );
        }
    }
}

#[tokio::test]
async fn c4_every_schema_request_ends_in_complete_shape_instructions() {
    for schema in [translation_schema(), vision_schema(), script_schema()] {
        let provider = FakeProvider::new(vec![answer("not JSON"), answer("not JSON")]);
        let _ = bounded(generate_validated_json::<Translations>(
            &provider,
            request(Some(schema.clone())),
        ))
        .await;
        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        for req in requests {
            let suffix = shape::instructions(&schema);
            assert_eq!(
                req.system,
                format!("Preserve the original system prompt.\n\n{suffix}")
            );
            assert!(req.system.ends_with(&suffix));
            assert_shape_fields(&suffix, &schema);
            assert_eq!(req.json_schema, Some(schema.clone()));
        }
    }
}

#[tokio::test]
async fn c4_request_without_schema_is_unchanged() {
    let original = request(None);
    let provider = FakeProvider::new(vec![answer(r#"{"ok":true}"#)]);
    let (actual, _) = bounded(generate_validated_json::<Value>(
        &provider,
        original.clone(),
    ))
    .await
    .unwrap();
    assert_eq!(actual, json!({"ok":true}));
    assert_eq!(provider.requests().len(), 1);
    assert_eq!(
        serde_json::to_value(&provider.requests()[0]).unwrap(),
        serde_json::to_value(original).unwrap()
    );
}

#[test]
fn c3_describe_problem_and_correction_never_repeat_serde_type_jargon() {
    let schema = translation_schema();
    for (value, error, expected) in [
        (
            json!([]),
            "invalid type: map, expected a sequence",
            "translations",
        ),
        (
            json!({"wrong":[]}),
            "missing field `translations`",
            "translations",
        ),
        (
            json!({"translations":[{}]}),
            "missing field `region_id`",
            "region_id",
        ),
        (
            json!({"translations":false}),
            "invalid type: boolean, expected a sequence",
            "",
        ),
    ] {
        let problem = shape::describe_problem(&value, Some(&schema), error);
        assert!(problem.contains(expected), "{problem}");
        let correction = shape::correction(Some(&schema), &problem);
        assert!(correction.contains(&problem));
        assert_shape_fields(&correction, &schema);
        for forbidden in ["expected a sequence", "invalid type:", "missing field `"] {
            assert!(!correction.contains(forbidden), "{correction}");
        }
    }
    let problem =
        shape::describe_problem(&json!({}), None, "invalid type: map, expected a sequence");
    let correction = shape::correction(None, &problem);
    assert!(!correction.contains("expected a sequence"));
    assert!(!correction.is_empty());
}

#[derive(Debug, Deserialize)]
struct Script {
    chapter_summary: String,
    segments: Vec<Value>,
}

#[tokio::test]
async fn c2_bare_script_segments_are_rejected_because_summary_cannot_be_invented() {
    let bare = json!([{"text":"Narration","panel_ids":["p1"],"emotion":"calm"}]);
    assert_eq!(shape::fit_to_schema(bare.clone(), &script_schema()), bare);
    let provider = FakeProvider::new(vec![answer(bare.to_string()), answer(bare.to_string())]);
    let err = bounded(generate_validated_json::<Script>(
        &provider,
        request(Some(script_schema())),
    ))
    .await
    .unwrap_err();
    assert!(err.downcast_ref::<InvalidOutput>().is_some());
    assert_eq!(provider.requests().len(), 2);
    let correct = json!({"chapter_summary":"Keep the summary","segments":bare});
    let provider = FakeProvider::new(vec![answer(correct.to_string())]);
    let (actual, _) = bounded(generate_validated_json::<Script>(
        &provider,
        request(Some(script_schema())),
    ))
    .await
    .unwrap();
    assert_eq!(actual.chapter_summary, "Keep the summary");
    assert_eq!(
        actual.segments,
        correct["segments"].as_array().unwrap().clone()
    );
}
