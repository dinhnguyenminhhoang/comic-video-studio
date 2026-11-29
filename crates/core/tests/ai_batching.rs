//! Acceptance tests for per-page AI batching (criteria 1-10 of the Codex brief).
//!
//! Uses a fake `LlmProvider` and temporary SQLite databases under `std::env::temp_dir()` only.
//! No network calls and no API keys.

use anyhow::anyhow;
use async_trait::async_trait;
use pipeline_core::PipelineStep;
use pipeline_core::ai::batch::{
    MAX_OUTPUT_TOKENS, RecordingProvider, assign_panel_coverage, assign_region_panel,
    generate_split, page_units, relative_box,
};
use pipeline_core::ai::providers::{InvalidOutput, generate_validated_json};
use pipeline_core::ai::{
    ChatMessage, ContentPart, LlmProvider, ModelInfo, ProviderCaps, UnifiedRequest, UnifiedResponse,
};
use pipeline_core::db::{
    VisionPanelDialogues, apply_vision_dialogues, assign_text_region_panels, connect_and_migrate,
    create_series, list_text_regions, replace_script_segments_for_panels,
    replace_unedited_text_regions, save_page_panels, update_script_segment, update_text_region,
    upsert_chapter,
};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    PanelBbox, PanelRecord, ProviderId, ReadingDirection, SceneDialogue, ScriptSegmentRecord,
    TextRegionRecord, TokenUsage,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Fakes and helpers
// ---------------------------------------------------------------------------

type Handler = Box<dyn Fn(usize, &UnifiedRequest) -> anyhow::Result<UnifiedResponse> + Send + Sync>;

/// Scripted provider. The handler receives the 1-based call number and the request.
struct FakeProvider {
    handler: Handler,
    calls: AtomicUsize,
    requests: Mutex<Vec<UnifiedRequest>>,
}

impl FakeProvider {
    fn new(
        handler: impl Fn(usize, &UnifiedRequest) -> anyhow::Result<UnifiedResponse>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            handler: Box::new(handler),
            calls: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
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

    fn caps(&self, _model: &str) -> ProviderCaps {
        ProviderCaps {
            vision: false,
            json_schema: true,
            max_images: 0,
        }
    }

    async fn list_models(&self) -> anyhow::Result<Vec<ModelInfo>> {
        Ok(Vec::new())
    }

    async fn generate(&self, req: UnifiedRequest) -> anyhow::Result<UnifiedResponse> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let out = (self.handler)(n, &req);
        self.requests.lock().unwrap().push(req);
        out
    }
}

#[derive(Debug, Deserialize)]
struct Ids {
    ids: Vec<u32>,
}

fn request(text: &str) -> UnifiedRequest {
    UnifiedRequest {
        model: "fake-model".into(),
        system: "system".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(text.into()),
                image_path: None,
            }],
        }],
        json_schema: None,
        temperature: None,
        max_tokens: Some(MAX_OUTPUT_TOKENS),
    }
}

fn resp(text: Option<&str>, json: Option<Value>, finish: &str) -> UnifiedResponse {
    UnifiedResponse {
        text: text.map(str::to_string),
        json,
        usage: TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
        },
        finish_reason: finish.to_string(),
        raw_id: None,
    }
}

fn json_resp(v: Value) -> UnifiedResponse {
    resp(None, Some(v), "stop")
}

/// Item ids carried by a `build_ids` request (first message, space separated).
fn ids_of(req: &UnifiedRequest) -> Vec<u32> {
    req.messages[0].parts[0]
        .text
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect()
}

fn build_ids(chunk: &[u32], _done: &[Ids]) -> UnifiedRequest {
    request(
        &chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn missing_ids(chunk: &[u32], out: &Ids) -> Vec<u32> {
    chunk
        .iter()
        .copied()
        .filter(|i| !out.ids.contains(i))
        .collect()
}

/// Answers with every id it was asked for.
fn answer_all(_: usize, req: &UnifiedRequest) -> anyhow::Result<UnifiedResponse> {
    Ok(json_resp(json!({ "ids": ids_of(req) })))
}

/// Cut off (truncated) whenever more than two items are requested; otherwise answers fully.
fn truncate_above_two(_: usize, req: &UnifiedRequest) -> anyhow::Result<UnifiedResponse> {
    let ids = ids_of(req);
    if ids.len() > 2 {
        Ok(resp(Some("{\"ids\":[1,"), None, "length"))
    } else {
        Ok(json_resp(json!({ "ids": ids })))
    }
}

/// Unparseable (not truncated) whenever more than two items are requested; otherwise answers.
fn invalid_above_two(_: usize, req: &UnifiedRequest) -> anyhow::Result<UnifiedResponse> {
    let ids = ids_of(req);
    if ids.len() > 2 {
        Ok(resp(Some("this is not json"), None, "stop"))
    } else {
        Ok(json_resp(json!({ "ids": ids })))
    }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn seg(text: &str, ids: &[&str]) -> (String, Vec<String>) {
    (text.to_string(), strs(ids))
}

fn panel(id: &str, page_id: &str, idx: i64, x: i32, y: i32, w: i32, h: i32) -> PanelRecord {
    PanelRecord {
        id: id.to_string(),
        page_id: page_id.to_string(),
        idx,
        bbox: PanelBbox { x, y, w, h },
        locked: false,
    }
}

fn dlg(region: Option<&String>, original: &str, vi: &str) -> SceneDialogue {
    SceneDialogue {
        region_id: region.cloned(),
        speaker: None,
        text_original: original.to_string(),
        text_vi: vi.to_string(),
        emotion: String::new(),
        text_kind: "dialogue".into(),
    }
}

fn find<'a>(rows: &'a [TextRegionRecord], id: &str) -> &'a TextRegionRecord {
    rows.iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("text region {id} missing"))
}

/// Temporary SQLite database under the system temp dir.
struct TestDb {
    pool: SqlitePool,
    dir: PathBuf,
}

impl TestDb {
    async fn open(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ai_batching_{name}_{}", uuid::Uuid::new_v4()));
        let pool = connect_and_migrate(&dir.join("test.sqlite"))
            .await
            .expect("migrations apply to a fresh database");
        Self { pool, dir }
    }

    async fn close(&self) {
        self.pool.close().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn seed_chapter(pool: &SqlitePool) -> String {
    let series = create_series(pool, "Batch Test", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    upsert_chapter(pool, &series.id, "1", "Chapter 1")
        .await
        .unwrap()
        .id
}

async fn add_page(pool: &SqlitePool, chapter_id: &str, idx: i64) -> String {
    let id = format!("page-{idx}-{}", uuid::Uuid::new_v4());
    sqlx::query(
        "INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES (?, ?, ?, ?, 'hash', 100, 100)",
    )
    .bind(&id)
    .bind(chapter_id)
    .bind(idx)
    .bind(format!("pages/{idx}.png"))
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Chapter with page 1 (panels p1a, p1b) and page 2 (panel p2a). Returns (chapter, p1, p2).
async fn two_page_chapter(db: &TestDb) -> (String, String, String) {
    let chapter = seed_chapter(&db.pool).await;
    let p1 = add_page(&db.pool, &chapter, 1).await;
    let p2 = add_page(&db.pool, &chapter, 2).await;
    save_page_panels(
        &db.pool,
        &p1,
        &[
            panel("p1a", &p1, 0, 0, 0, 100, 100),
            panel("p1b", &p1, 1, 100, 0, 100, 100),
        ],
    )
    .await
    .unwrap();
    save_page_panels(&db.pool, &p2, &[panel("p2a", &p2, 0, 0, 0, 100, 100)])
        .await
        .unwrap();
    (chapter, p1, p2)
}

fn row(text: &str, panels: &[&str]) -> (String, Vec<String>, String) {
    (text.to_string(), strs(panels), "hash".to_string())
}

/// Replaces the narration of `unit` in a chapter whose reading order is `order`.
async fn save_script(
    pool: &SqlitePool,
    chapter: &str,
    order: &[&str],
    unit: &[&str],
    rows: Vec<(String, Vec<String>, String)>,
) -> Vec<ScriptSegmentRecord> {
    replace_script_segments_for_panels(pool, chapter, &strs(unit), &strs(order), &rows)
        .await
        .unwrap()
}

fn view(segs: &[ScriptSegmentRecord]) -> Vec<(i64, String)> {
    segs.iter().map(|s| (s.idx, s.text.clone())).collect()
}

fn t(idx: i64, text: &str) -> (i64, String) {
    (idx, text.to_string())
}

async fn count_api_calls(pool: &SqlitePool, job_id: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM api_calls WHERE job_id = ?")
        .bind(job_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

// ---------------------------------------------------------------------------
// Criterion 1: page_units
// ---------------------------------------------------------------------------

#[test]
fn c1_twelve_item_page_with_max_six_gives_two_units_and_unique_keys() {
    let twelve: Vec<u32> = (0..12).collect();
    let five: Vec<u32> = (100..105).collect();
    let units = page_units(
        vec![(1, twelve.clone()), (2, Vec::new()), (3, five.clone())],
        6,
    );

    let keys: Vec<String> = units.iter().map(|u| u.key()).collect();
    assert_eq!(keys, vec!["page_001_1", "page_001_2", "page_003_1"]);
    let unique: HashSet<&String> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len(), "keys must be unique");

    assert_eq!(units[0].items, twelve[0..6].to_vec());
    assert_eq!(units[1].items, twelve[6..12].to_vec());
    assert_eq!(units[2].items, five);
    assert_eq!(
        units.iter().map(|u| u.parts).collect::<Vec<_>>(),
        vec![2, 2, 1]
    );
    assert_eq!(units[0].label(), "trang 1 (phần 1/2)");
    assert_eq!(units[2].label(), "trang 3");
}

#[test]
fn c1_units_never_mix_pages_and_empty_pages_are_skipped() {
    let units = page_units(
        vec![
            (4, vec![1u32, 2, 3]),
            (5, Vec::new()),
            (6, vec![7u32, 8, 9, 10]),
        ],
        2,
    );
    assert!(
        units.iter().all(|u| u.page_no != 5),
        "empty page must produce no unit"
    );
    for u in &units {
        let allowed: Vec<u32> = if u.page_no == 4 {
            vec![1, 2, 3]
        } else {
            vec![7, 8, 9, 10]
        };
        assert!(
            u.items.iter().all(|i| allowed.contains(i)),
            "unit {} mixes items from another page",
            u.key()
        );
        assert!(u.items.len() <= 2, "unit {} exceeds the maximum", u.key());
    }
    assert_eq!(
        units.iter().map(|u| u.key()).collect::<Vec<_>>(),
        vec!["page_004_1", "page_004_2", "page_006_1", "page_006_2"]
    );
}

#[test]
fn c1_zero_maximum_is_treated_as_one_item_per_unit() {
    let units = page_units(vec![(7, vec![1u32, 2, 3])], 0);
    assert_eq!(units.len(), 3);
    assert!(units.iter().all(|u| u.items.len() == 1 && u.parts == 3));
    assert_eq!(units[2].key(), "page_007_3");
}

// ---------------------------------------------------------------------------
// Criterion 2: generate_validated_json
// ---------------------------------------------------------------------------

#[tokio::test]
async fn c2_truncated_unusable_response_fails_after_one_call_with_truncated_flag() {
    for reason in ["length", "MAX_TOKENS", "max_tokens"] {
        let provider = FakeProvider::new(move |_, _| Ok(resp(Some("{\"ids\":[1,"), None, reason)));
        let err = generate_validated_json::<Ids>(&provider, request("x"))
            .await
            .expect_err("truncated output must fail");
        assert_eq!(
            provider.calls(),
            1,
            "finish_reason {reason}: must not retry"
        );
        let invalid = err
            .downcast_ref::<InvalidOutput>()
            .unwrap_or_else(|| panic!("finish_reason {reason}: error is not InvalidOutput"));
        assert!(
            invalid.truncated,
            "finish_reason {reason}: truncated must be true"
        );
    }
}

#[tokio::test]
async fn c2_truncated_response_with_wrong_shape_also_fails_after_one_call() {
    let provider = FakeProvider::new(|_, _| Ok(resp(None, Some(json!({"wrong": true})), "length")));
    let err = generate_validated_json::<Ids>(&provider, request("x"))
        .await
        .expect_err("wrong shape cut off by the limit must fail");
    assert_eq!(provider.calls(), 1);
    assert!(err.downcast_ref::<InvalidOutput>().unwrap().truncated);
}

#[tokio::test]
async fn c2_invalid_json_with_stop_is_retried_once_then_fails_not_truncated() {
    let provider = FakeProvider::new(|_, _| Ok(resp(Some("not json at all"), None, "stop")));
    let err = generate_validated_json::<Ids>(&provider, request("x"))
        .await
        .expect_err("invalid JSON twice must fail");
    assert_eq!(provider.calls(), 2, "exactly one retry");
    let requests = provider.requests();
    assert!(
        requests[1].messages.len() > requests[0].messages.len(),
        "the retry must carry the correction message"
    );
    let invalid = err
        .downcast_ref::<InvalidOutput>()
        .expect("error must be InvalidOutput");
    assert!(!invalid.truncated);
}

// ---------------------------------------------------------------------------
// Criterion 3: generate_split
// ---------------------------------------------------------------------------

#[tokio::test]
async fn c3_truncated_output_halves_items_and_keeps_first_half_first() {
    let provider = FakeProvider::new(truncate_above_two);
    let items: Vec<u32> = (1..=8).collect();
    let outputs = generate_split(&provider, items, build_ids, missing_ids)
        .await
        .expect("halving must complete the work");

    let order: Vec<Vec<u32>> = outputs.iter().map(|o| o.ids.clone()).collect();
    assert_eq!(
        order,
        vec![vec![1, 2], vec![3, 4], vec![5, 6], vec![7, 8]],
        "outputs must follow the first-half-first order"
    );
    // [1..8] fails, [1..4] fails, [1,2] ok, [3,4] ok, [5..8] fails, [5,6] ok, [7,8] ok.
    assert_eq!(provider.calls(), 7);
}

#[tokio::test]
async fn c3_invalid_output_also_halves_items_and_completes() {
    let provider = FakeProvider::new(invalid_above_two);
    let items: Vec<u32> = (1..=8).collect();
    let outputs = generate_split(&provider, items, build_ids, missing_ids)
        .await
        .expect("invalid output must be split, not fatal");

    let all: Vec<u32> = outputs.iter().flat_map(|o| o.ids.clone()).collect();
    assert_eq!(all, (1..=8).collect::<Vec<u32>>());
    // Each rejected request costs two calls (one retry inside generate_validated_json):
    // three rejected requests (8, 4 and 4 items) and four accepted ones.
    assert_eq!(provider.calls(), 10);
}

#[tokio::test]
async fn c3_items_skipped_by_a_response_are_requested_again() {
    let provider = FakeProvider::new(|n, req| {
        if n == 1 {
            Ok(json_resp(json!({ "ids": [1, 2] })))
        } else {
            answer_all(n, req)
        }
    });
    let outputs = generate_split(&provider, vec![1u32, 2, 3, 4], build_ids, missing_ids)
        .await
        .unwrap();

    assert_eq!(provider.calls(), 2);
    assert_eq!(ids_of(&provider.requests()[1]), vec![3, 4]);
    let all: Vec<u32> = outputs.iter().flat_map(|o| o.ids.clone()).collect();
    assert_eq!(all, vec![1, 2, 3, 4]);
}

#[tokio::test]
async fn c3_items_skipped_forever_are_left_out_without_looping() {
    let provider = FakeProvider::new(|_, req| {
        let ids: Vec<u32> = ids_of(req).into_iter().filter(|&i| i != 4).collect();
        Ok(json_resp(json!({ "ids": ids })))
    });
    let outputs = tokio::time::timeout(
        Duration::from_secs(5),
        generate_split(&provider, vec![1u32, 2, 3, 4], build_ids, missing_ids),
    )
    .await
    .expect("generate_split must not loop forever")
    .expect("partial output is still a success");

    assert_eq!(
        provider.calls(),
        2,
        "item 4 is asked once more, then dropped"
    );
    let all: Vec<u32> = outputs.iter().flat_map(|o| o.ids.clone()).collect();
    assert_eq!(all, vec![1, 2, 3]);
}

#[tokio::test]
async fn c3_errors_when_no_request_produced_anything() {
    let provider = FakeProvider::new(|_, _| Ok(json_resp(json!({ "ids": [] }))));
    let result = generate_split(&provider, vec![1u32, 2], build_ids, missing_ids).await;
    assert!(result.is_err(), "no usable output must be an error");
    assert_eq!(provider.calls(), 1);
}

#[tokio::test]
async fn c3_single_item_that_is_truncated_fails_with_invalid_output() {
    let provider = FakeProvider::new(|_, _| Ok(resp(Some("{\"ids\":["), None, "length")));
    let err = generate_split(&provider, vec![9u32], build_ids, missing_ids)
        .await
        .expect_err("an unsplittable item must fail");
    assert!(err.downcast_ref::<InvalidOutput>().is_some());
    assert_eq!(provider.calls(), 1);
}

#[tokio::test]
async fn c3_non_invalid_output_provider_error_is_propagated_without_splitting() {
    let provider = FakeProvider::new(|_, _| Err(anyhow!("HTTP 500 from fake provider")));
    let err = generate_split(&provider, vec![1u32, 2, 3, 4], build_ids, missing_ids)
        .await
        .expect_err("provider error must propagate");
    assert!(err.to_string().contains("HTTP 500"));
    assert!(err.downcast_ref::<InvalidOutput>().is_none());
    assert_eq!(
        provider.calls(),
        1,
        "a transport error must not be split or retried here"
    );
}

// ---------------------------------------------------------------------------
// Criterion 4: RecordingProvider
// ---------------------------------------------------------------------------

#[tokio::test]
async fn c4_every_response_is_recorded_including_one_later_rejected() {
    let db = TestDb::open("c4_rejected_then_valid").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());
    let job = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "hash")
        .await
        .unwrap();

    let provider = FakeProvider::new(|n, req| {
        if n == 1 {
            Ok(resp(Some("not json"), None, "stop"))
        } else {
            answer_all(n, req)
        }
    });
    let recording = RecordingProvider {
        inner: &provider,
        pool: &db.pool,
        job_id: &job,
        prompt_version: "v-test",
    };
    let (parsed, _) = generate_validated_json::<Ids>(&recording, request("1"))
        .await
        .expect("the retry is valid");
    assert_eq!(parsed.ids, vec![1]);
    assert_eq!(provider.calls(), 2);

    assert_eq!(
        count_api_calls(&db.pool, &job).await,
        2,
        "one row per response"
    );
    let matching: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_calls WHERE job_id = ? AND prompt_version = 'v-test' AND provider = 'openai' AND model = 'fake-model'",
    )
    .bind(&job)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        matching, 2,
        "rows carry the provider, model and prompt version"
    );
    db.close().await;
}

#[tokio::test]
async fn c4_truncated_rejected_response_is_recorded_once() {
    let db = TestDb::open("c4_truncated").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());
    let job = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "hash")
        .await
        .unwrap();

    let provider = FakeProvider::new(|_, _| Ok(resp(Some("{\"ids\":["), None, "length")));
    let recording = RecordingProvider {
        inner: &provider,
        pool: &db.pool,
        job_id: &job,
        prompt_version: "v-test",
    };
    let err = generate_validated_json::<Ids>(&recording, request("1"))
        .await
        .expect_err("truncated output must fail");
    assert!(err.downcast_ref::<InvalidOutput>().unwrap().truncated);
    assert_eq!(count_api_calls(&db.pool, &job).await, 1);
    db.close().await;
}

// ---------------------------------------------------------------------------
// Criterion 5: assign_region_panel and relative_box
// ---------------------------------------------------------------------------

#[test]
fn c5_region_goes_to_the_panel_with_the_largest_overlap() {
    let panels = vec![
        panel("A", "page", 0, 0, 0, 100, 100),
        panel("B", "page", 1, 90, 0, 100, 100),
    ];
    // Polygon (80,10)-(120,50): overlap with A is 20*40 = 800, with B is 30*40 = 1200.
    let polygon = [[80, 10], [120, 10], [120, 50], [80, 50]];
    assert_eq!(assign_region_panel(&polygon, &panels).as_deref(), Some("B"));
}

#[test]
fn c5_region_outside_every_panel_goes_to_the_nearest_panel() {
    let panels = vec![
        panel("far", "page", 0, 0, 0, 100, 100),
        panel("near", "page", 1, 400, 400, 50, 50),
    ];
    let polygon = [[500, 500], [510, 500], [510, 510], [500, 510]];
    assert_eq!(
        assign_region_panel(&polygon, &panels).as_deref(),
        Some("near")
    );
}

#[test]
fn c5_none_for_empty_polygon_or_no_panels() {
    let panels = vec![panel("A", "page", 0, 0, 0, 100, 100)];
    let empty_polygon: Vec<[i32; 2]> = Vec::new();
    assert_eq!(assign_region_panel(&empty_polygon, &panels), None);
    let polygon = [[10, 10], [20, 20]];
    assert_eq!(assign_region_panel(&polygon, &[]), None);
}

#[test]
fn c5_relative_box_scales_to_zero_thousand_and_clamps() {
    let frame = PanelBbox {
        x: 100,
        y: 200,
        w: 400,
        h: 200,
    };
    assert_eq!(
        relative_box(&[[100, 200], [500, 400]], &frame),
        Some([0, 0, 1000, 1000])
    );
    assert_eq!(
        relative_box(&[[200, 250], [300, 350]], &frame),
        Some([250, 250, 500, 750])
    );
    // Outside the frame on both sides: clamped to the 0..1000 range.
    assert_eq!(
        relative_box(&[[-100, 0], [2000, 2000]], &frame),
        Some([0, 0, 1000, 1000])
    );
    let empty: Vec<[i32; 2]> = Vec::new();
    assert_eq!(relative_box(&empty, &frame), None);
}

// ---------------------------------------------------------------------------
// Criterion 6: assign_panel_coverage
// ---------------------------------------------------------------------------

#[test]
fn c6_every_unit_panel_appears_exactly_once_in_reading_order() {
    let unit = strs(&["p1", "p2", "p3"]);
    let out = assign_panel_coverage(vec![seg("a", &["p1"]), seg("b", &["p3", "p2"])], &unit);
    assert_eq!(out, vec![seg("a", &["p1"]), seg("b", &["p2", "p3"])]);

    // A panel the model forgot joins the preceding segment, keeping reading order.
    let out = assign_panel_coverage(vec![seg("a", &["p1"]), seg("b", &["p3"])], &unit);
    assert_eq!(out, vec![seg("a", &["p1", "p2"]), seg("b", &["p3"])]);
    let flat: Vec<String> = out.iter().flat_map(|(_, ids)| ids.clone()).collect();
    assert_eq!(flat, unit);
}

#[test]
fn c6_unknown_and_duplicate_ids_are_dropped() {
    let unit = strs(&["p1", "p2"]);
    let out = assign_panel_coverage(
        vec![seg("a", &["p9", "p1"]), seg("b", &["p1", "p2"])],
        &unit,
    );
    assert_eq!(out, vec![seg("a", &["p1"]), seg("b", &["p2"])]);
}

#[test]
fn c6_text_of_segments_without_panels_is_merged_not_lost() {
    let unit = strs(&["p1"]);
    let out = assign_panel_coverage(
        vec![seg("intro", &[]), seg("a", &["p1"]), seg("tail", &[])],
        &unit,
    );
    assert_eq!(out, vec![seg("intro a tail", &["p1"])]);

    // A segment whose only IDs were unknown is merged into the previous one.
    let out = assign_panel_coverage(vec![seg("x", &["p1"]), seg("y", &["zz"])], &unit);
    assert_eq!(out, vec![seg("x y", &["p1"])]);
}

#[test]
fn c6_all_garbage_ids_are_spread_over_the_segments() {
    let unit = strs(&["p1", "p2", "p3", "p4"]);
    let out = assign_panel_coverage(
        vec![
            seg("a", &["zz"]),
            seg("b", &["yy"]),
            seg("c", &["xx"]),
            seg("d", &["ww"]),
        ],
        &unit,
    );
    assert_eq!(
        out,
        vec![
            seg("a", &["p1"]),
            seg("b", &["p2"]),
            seg("c", &["p3"]),
            seg("d", &["p4"]),
        ]
    );
}

#[test]
fn c6_empty_input_gives_empty_output() {
    assert!(assign_panel_coverage(Vec::new(), &strs(&["p1"])).is_empty());
    assert!(assign_panel_coverage(vec![seg("a", &["p1"])], &[]).is_empty());
    assert!(assign_panel_coverage(vec![seg("   ", &["p1"])], &strs(&["p1"])).is_empty());
}

// ---------------------------------------------------------------------------
// Criterion 7: replace_script_segments_for_panels
// ---------------------------------------------------------------------------

const CHAPTER_ORDER: &[&str] = &["p1a", "p1b", "p2a"];

#[tokio::test]
async fn c7_saving_two_pages_keeps_both_with_contiguous_indexes() {
    let db = TestDb::open("c7_in_order").await;
    let (chapter, _, _) = two_page_chapter(&db).await;

    save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"]), row("n2", &["p1b"])],
    )
    .await;
    let segs = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p2a"],
        vec![row("n3", &["p2a"])],
    )
    .await;

    assert_eq!(view(&segs), vec![t(0, "n1"), t(1, "n2"), t(2, "n3")]);
    db.close().await;
}

#[tokio::test]
async fn c7_pages_saved_out_of_order_are_still_renumbered_in_reading_order() {
    let db = TestDb::open("c7_out_of_order").await;
    let (chapter, _, _) = two_page_chapter(&db).await;

    save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p2a"],
        vec![row("n3", &["p2a"])],
    )
    .await;
    let segs = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"]), row("n2", &["p1b"])],
    )
    .await;

    assert_eq!(view(&segs), vec![t(0, "n1"), t(1, "n2"), t(2, "n3")]);
    db.close().await;
}

#[tokio::test]
async fn c7_rerunning_one_page_replaces_only_its_unedited_segments() {
    let db = TestDb::open("c7_rerun").await;
    let (chapter, _, _) = two_page_chapter(&db).await;
    save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"]), row("n2", &["p1b"])],
    )
    .await;
    let first = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p2a"],
        vec![row("n3", &["p2a"])],
    )
    .await;
    let n3_id = first.iter().find(|s| s.text == "n3").unwrap().id.clone();

    let segs = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("m1", &["p1a"]), row("m2", &["p1b"])],
    )
    .await;

    assert_eq!(view(&segs), vec![t(0, "m1"), t(1, "m2"), t(2, "n3")]);
    assert_eq!(segs[2].id, n3_id, "page 2 row must be untouched");
    db.close().await;
}

#[tokio::test]
async fn c7_edited_segments_are_kept_and_new_narration_for_other_panels_is_inserted() {
    let db = TestDb::open("c7_edited").await;
    let (chapter, _, _) = two_page_chapter(&db).await;
    let first = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"]), row("n2", &["p1b"])],
    )
    .await;
    let n1_id = first.iter().find(|s| s.text == "n1").unwrap().id.clone();
    update_script_segment(&db.pool, &n1_id, "user edited", None, "hash")
        .await
        .unwrap();

    // Regression: this used to insert nothing once any segment of the page was edited.
    let segs = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("r1", &["p1a"]), row("r2", &["p1b"])],
    )
    .await;

    // r1 is dropped because p1a belongs to the edited segment; r2 is inserted after it.
    assert_eq!(view(&segs), vec![t(0, "user edited"), t(1, "r2")]);
    assert!(segs[0].edited);
    assert!(!segs[1].edited);
    assert_eq!(segs[0].id, n1_id, "the edited row keeps its identity");
    assert_eq!(segs[1].panel_ids, strs(&["p1b"]));
    db.close().await;
}

#[tokio::test]
async fn c7_new_rows_do_not_repeat_panels_owned_by_edited_segments() {
    let db = TestDb::open("c7_no_repeat").await;
    let (chapter, _, _) = two_page_chapter(&db).await;
    let first = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"]), row("n2", &["p1b"])],
    )
    .await;
    let n1_id = first.iter().find(|s| s.text == "n1").unwrap().id.clone();
    update_script_segment(&db.pool, &n1_id, "user edited", None, "hash")
        .await
        .unwrap();

    let segs = save_script(
        &db.pool,
        &chapter,
        CHAPTER_ORDER,
        &["p1a", "p1b"],
        vec![row("mixed", &["p1a", "p1b"])],
    )
    .await;

    assert_eq!(view(&segs), vec![t(0, "user edited"), t(1, "mixed")]);
    assert_eq!(segs[0].panel_ids, strs(&["p1a"]));
    assert_eq!(
        segs[1].panel_ids,
        strs(&["p1b"]),
        "p1a is owned by the edited row"
    );
    db.close().await;
}

#[tokio::test]
async fn c7_unedited_segments_whose_panels_no_longer_exist_are_removed() {
    let db = TestDb::open("c7_orphan").await;
    let (chapter, _, _) = two_page_chapter(&db).await;

    // Narration tied to p2b, a panel that is later removed from the chapter.
    let orphan = replace_script_segments_for_panels(
        &db.pool,
        &chapter,
        &strs(&["p2a", "p2b"]),
        &strs(&["p1a", "p1b", "p2a", "p2b"]),
        &[row("orphan", &["p2b"])],
    )
    .await
    .unwrap();
    assert_eq!(view(&orphan), vec![t(0, "orphan")]);

    let segs = save_script(
        &db.pool,
        &chapter,
        &["p1a", "p1b", "p2a"],
        &["p1a", "p1b"],
        vec![row("n1", &["p1a"])],
    )
    .await;

    assert_eq!(view(&segs), vec![t(0, "n1")]);
    db.close().await;
}

// ---------------------------------------------------------------------------
// Criterion 8: apply_vision_dialogues
// ---------------------------------------------------------------------------

/// Page 1 with three detected regions on panel p1a: A (empty text), B ("Hi there") and
/// C (user-edited, empty). Returns (page 1 id, A, B, C).
async fn vision_page(db: &TestDb) -> (String, String, String, String) {
    let (_chapter, p1, _p2) = two_page_chapter(db).await;
    let regions = replace_unedited_text_regions(
        &db.pool,
        &p1,
        &[
            (
                Some("p1a".into()),
                vec![[0, 0], [10, 10]],
                String::new(),
                0.9,
            ),
            (
                Some("p1a".into()),
                vec![[20, 20], [30, 30]],
                "Hi there".into(),
                0.8,
            ),
            (
                Some("p1a".into()),
                vec![[40, 40], [50, 50]],
                String::new(),
                0.7,
            ),
        ],
    )
    .await
    .unwrap();
    let c = regions[2].id.clone();
    update_text_region(&db.pool, &c, "", Some(""))
        .await
        .unwrap();
    (p1, regions[0].id.clone(), regions[1].id.clone(), c)
}

#[tokio::test]
async fn c8_fills_empty_fields_of_matched_regions_only() {
    let db = TestDb::open("c8_fill").await;
    let (p1, a, b, _c) = vision_page(&db).await;

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p1.clone(),
            panel_id: Some("p1a".into()),
            dialogues: vec![
                dlg(Some(&a), "Hello", "Xin chào"),
                dlg(None, "hi   THERE", "Chào"),
            ],
        }],
    )
    .await
    .unwrap();

    let rows = list_text_regions(&db.pool, &p1).await.unwrap();
    assert_eq!(rows.len(), 3, "matched lines must not add rows");
    let ra = find(&rows, &a);
    assert_eq!(ra.src_text, "Hello");
    assert_eq!(ra.translation, "Xin chào");
    let rb = find(&rows, &b);
    assert_eq!(rb.src_text, "Hi there", "a non-empty source text is kept");
    assert_eq!(rb.translation, "Chào");
    db.close().await;
}

#[tokio::test]
async fn c8_never_changes_edited_regions() {
    let db = TestDb::open("c8_edited").await;
    let (p1, _a, _b, c) = vision_page(&db).await;

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p1.clone(),
            panel_id: Some("p1a".into()),
            dialogues: vec![dlg(Some(&c), "Edited line", "Sửa")],
        }],
    )
    .await
    .unwrap();

    let rows = list_text_regions(&db.pool, &p1).await.unwrap();
    assert_eq!(
        rows.len(),
        3,
        "the edited region is matched, not duplicated"
    );
    let rc = find(&rows, &c);
    assert_eq!(rc.src_text, "");
    assert_eq!(rc.translation, "");
    assert!(rc.edited);
    db.close().await;
}

#[tokio::test]
async fn c8_unmatched_lines_are_inserted_with_an_empty_polygon() {
    let db = TestDb::open("c8_unmatched").await;
    let (p1, _a, _b, _c) = vision_page(&db).await;

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p1.clone(),
            panel_id: Some("p1a".into()),
            dialogues: vec![dlg(None, "Unmatched line", "Dòng lạ")],
        }],
    )
    .await
    .unwrap();

    let rows = list_text_regions(&db.pool, &p1).await.unwrap();
    assert_eq!(rows.len(), 4);
    let new = rows
        .iter()
        .find(|r| r.src_text == "Unmatched line")
        .expect("unmatched line must be stored");
    assert!(new.polygon.is_empty());
    assert_eq!(new.panel_id.as_deref(), Some("p1a"));
    assert_eq!(new.translation, "Dòng lạ");
    db.close().await;
}

#[tokio::test]
async fn c8_running_twice_does_not_duplicate_unmatched_lines() {
    let db = TestDb::open("c8_twice").await;
    let (p1, a, _b, _c) = vision_page(&db).await;
    let dialogues = vec![
        dlg(Some(&a), "Hello", "Xin chào"),
        dlg(None, "hi THERE", "Chào"),
        dlg(None, "Unmatched line", "Dòng lạ"),
    ];
    let input = [VisionPanelDialogues {
        page_id: p1.clone(),
        panel_id: Some("p1a".into()),
        dialogues,
    }];

    apply_vision_dialogues(&db.pool, &input).await.unwrap();
    apply_vision_dialogues(&db.pool, &input).await.unwrap();

    let rows = list_text_regions(&db.pool, &p1).await.unwrap();
    let unmatched = rows.iter().filter(|r| r.polygon.is_empty()).count();
    assert_eq!(unmatched, 1, "the AI-read line must not be duplicated");
    assert_eq!(rows.len(), 4);
    db.close().await;
}

#[tokio::test]
async fn c8_two_lines_with_the_same_region_id_are_both_kept() {
    let db = TestDb::open("c8_same_region").await;
    let (_chapter, _p1, p2) = two_page_chapter(&db).await;
    let regions = replace_unedited_text_regions(
        &db.pool,
        &p2,
        &[(
            Some("p2a".into()),
            vec![[0, 0], [10, 10]],
            String::new(),
            0.9,
        )],
    )
    .await
    .unwrap();
    let d = regions[0].id.clone();

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p2.clone(),
            panel_id: Some("p2a".into()),
            dialogues: vec![
                dlg(Some(&d), "First", "Một"),
                dlg(Some(&d), "Second", "Hai"),
            ],
        }],
    )
    .await
    .unwrap();

    let rows = list_text_regions(&db.pool, &p2).await.unwrap();
    assert_eq!(rows.len(), 2, "the second bubble must not be lost");
    let mut srcs: Vec<String> = rows.iter().map(|r| r.src_text.clone()).collect();
    srcs.sort();
    assert_eq!(srcs, strs(&["First", "Second"]));
    db.close().await;
}

#[tokio::test]
async fn c8_panel_without_dialogues_keeps_its_existing_rows() {
    let db = TestDb::open("c8_no_dialogues").await;
    let (_chapter, _p1, p2) = two_page_chapter(&db).await;
    let regions = replace_unedited_text_regions(
        &db.pool,
        &p2,
        &[(
            Some("p2a".into()),
            vec![[0, 0], [10, 10]],
            "Keep me".into(),
            0.9,
        )],
    )
    .await
    .unwrap();
    let keep = regions[0].id.clone();

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p2.clone(),
            panel_id: Some("p2a".into()),
            dialogues: vec![dlg(None, "Old line", "Cũ")],
        }],
    )
    .await
    .unwrap();
    let before = list_text_regions(&db.pool, &p2).await.unwrap();
    assert_eq!(before.len(), 2);

    apply_vision_dialogues(
        &db.pool,
        &[VisionPanelDialogues {
            page_id: p2.clone(),
            panel_id: Some("p2a".into()),
            dialogues: Vec::new(),
        }],
    )
    .await
    .unwrap();

    let after = list_text_regions(&db.pool, &p2).await.unwrap();
    assert_eq!(
        after.len(),
        2,
        "an empty dialogue list must not delete rows"
    );
    assert_eq!(find(&after, &keep).src_text, "Keep me");
    assert!(after.iter().any(|r| r.src_text == "Old line"));
    db.close().await;
}

#[tokio::test]
async fn c8_whole_page_entries_are_stored_with_a_null_panel_and_are_not_duplicated() {
    let db = TestDb::open("c8_whole_page").await;
    let (_chapter, p1, _p2) = two_page_chapter(&db).await;
    let input = [VisionPanelDialogues {
        page_id: p1.clone(),
        panel_id: None,
        dialogues: vec![dlg(None, "Whole page line", "Cả trang")],
    }];

    apply_vision_dialogues(&db.pool, &input).await.unwrap();
    apply_vision_dialogues(&db.pool, &input).await.unwrap();

    let rows = list_text_regions(&db.pool, &p1).await.unwrap();
    let whole: Vec<&TextRegionRecord> = rows
        .iter()
        .filter(|r| r.panel_id.is_none() && r.src_text == "Whole page line")
        .collect();
    assert_eq!(whole.len(), 1, "a whole-page line must be stored once");
    assert!(whole[0].polygon.is_empty());
    assert_eq!(whole[0].translation, "Cả trang");
    db.close().await;
}

// ---------------------------------------------------------------------------
// Criterion 9: assign_text_region_panels
// ---------------------------------------------------------------------------

#[tokio::test]
async fn c9_assigns_panels_and_drops_only_unedited_unassigned_empty_polygon_rows_of_that_page() {
    let db = TestDb::open("c9_assign").await;
    let (_chapter, p1, p2) = two_page_chapter(&db).await;

    let regions = replace_unedited_text_regions(
        &db.pool,
        &p1,
        &[
            (None, Vec::new(), "dropped ai line".into(), 0.0),
            (None, vec![[0, 0], [5, 5]], "poly region".into(), 0.9),
            (
                Some("p1b".into()),
                Vec::new(),
                "already in panel".into(),
                0.0,
            ),
            (None, Vec::new(), "user kept".into(), 0.0),
        ],
    )
    .await
    .unwrap();
    let dropped = regions[0].id.clone();
    let poly = regions[1].id.clone();
    let in_panel = regions[2].id.clone();
    let kept = regions[3].id.clone();
    update_text_region(&db.pool, &kept, "user kept", Some(""))
        .await
        .unwrap();

    let other = replace_unedited_text_regions(
        &db.pool,
        &p2,
        &[(None, Vec::new(), "page two line".into(), 0.0)],
    )
    .await
    .unwrap();
    let other_id = other[0].id.clone();

    // The second assignment names a region of page 2 under page 1 and must be ignored.
    assign_text_region_panels(
        &db.pool,
        &p1,
        &[
            (poly.clone(), "p1a".to_string()),
            (other_id.clone(), "p1a".to_string()),
        ],
    )
    .await
    .unwrap();

    let page1 = list_text_regions(&db.pool, &p1).await.unwrap();
    assert_eq!(
        page1.len(),
        3,
        "only the unedited unassigned empty-polygon row is dropped"
    );
    assert!(page1.iter().all(|r| r.id != dropped));
    assert_eq!(find(&page1, &poly).panel_id.as_deref(), Some("p1a"));
    assert_eq!(find(&page1, &in_panel).panel_id.as_deref(), Some("p1b"));
    assert!(find(&page1, &kept).edited, "edited rows are never dropped");
    assert!(find(&page1, &kept).panel_id.is_none());

    let page2 = list_text_regions(&db.pool, &p2).await.unwrap();
    assert_eq!(page2.len(), 1, "other pages are untouched");
    assert!(page2[0].panel_id.is_none());
    db.close().await;
}

// ---------------------------------------------------------------------------
// Criterion 10: JobEngine::latest_succeeded_output
// ---------------------------------------------------------------------------

async fn finish_job(pool: &SqlitePool, job_id: &str, status: &str, output: Option<&str>) {
    sqlx::query("UPDATE jobs SET status = ?, output_ref = ? WHERE id = ?")
        .bind(status)
        .bind(output)
        .bind(job_id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn c10_returns_the_output_of_the_most_recent_job_when_it_succeeded() {
    let db = TestDb::open("c10_latest").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());

    let old = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &old, "succeeded", Some("out-old")).await;
    let newer = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &newer, "succeeded", Some("out-new")).await;

    let out = engine
        .latest_succeeded_output(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    assert_eq!(out.as_deref(), Some("out-new"));
    db.close().await;
}

#[tokio::test]
async fn c10_returns_none_after_a_newer_failed_job() {
    let db = TestDb::open("c10_failed").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());

    let ok = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &ok, "succeeded", Some("out-old")).await;
    let failed = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &failed, "failed", None).await;

    let out = engine
        .latest_succeeded_output(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    assert_eq!(out, None);
    db.close().await;
}

#[tokio::test]
async fn c10_returns_none_when_the_most_recent_job_is_stale() {
    let db = TestDb::open("c10_stale").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());

    let ok = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &ok, "succeeded", Some("out-old")).await;
    let stale = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &stale, "stale", Some("out-stale")).await;

    let out = engine
        .latest_succeeded_output(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    assert_eq!(out, None);
    db.close().await;
}

#[tokio::test]
async fn c10_only_matches_the_same_input_hash() {
    let db = TestDb::open("c10_hash").await;
    let chapter = seed_chapter(&db.pool).await;
    let engine = JobEngine::new(db.pool.clone(), ResourceLimits::default());

    let job = engine
        .enqueue_job(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    finish_job(&db.pool, &job, "succeeded", Some("out")).await;

    let same = engine
        .latest_succeeded_output(&chapter, PipelineStep::Script, "page_001_1", "h1")
        .await
        .unwrap();
    assert_eq!(same.as_deref(), Some("out"));
    let other = engine
        .latest_succeeded_output(&chapter, PipelineStep::Script, "page_001_1", "h2")
        .await
        .unwrap();
    assert_eq!(other, None);
    db.close().await;
}
