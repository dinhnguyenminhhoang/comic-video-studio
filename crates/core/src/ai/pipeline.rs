use crate::ai::batch::{
    HANDOFF_SCRIPT_PANELS_PER_REQUEST, HANDOFF_TRANSLATE_LINES_PER_REQUEST,
    HANDOFF_VISION_PANELS_PER_REQUEST, MAX_OUTPUT_TOKENS, PageUnit, RecordingProvider,
    SCRIPT_PANELS_PER_REQUEST, ScriptFallbackReason, TRANSLATE_LINES_PER_REQUEST,
    VISION_PANELS_PER_REQUEST, assign_panel_coverage, assign_region_panel,
    generate_script_split_checked, generate_split_checked, narration_word_budget,
    pack_missing_units, page_units, proportional_words, relative_box,
};
use crate::ai::fallback::{FallbackState, PrimaryFailure, TrackedPrimary, fallback_required};
use crate::ai::pricing::estimate_cost_usd;
use crate::ai::prompts::load_prompt;
use crate::ai::providers::{
    HttpLlmProvider, InvalidOutput, generate_validated_json, generate_validated_json_with_check,
    prepare_image_jpeg_bytes,
};
use crate::ai::vietnamese::{is_ocr_noise, validate_vietnamese_text};
use crate::ai::{ChatMessage, ContentPart, UnifiedRequest};
use crate::db::{
    SqlitePool, VisionPanelDialogues, apply_ai_translations, apply_vision_dialogues,
    assign_text_region_panels, get_chapter_by_id, get_series_by_id, list_chapter_panels,
    list_chapter_text_regions, list_characters, list_pages, list_script_segments, record_api_call,
    save_generated_script, slugify, update_script_segment,
};
use crate::job::{JobEngine, JobError, ResourceKind, is_connection_error, is_transient_error};
use crate::language::{WritingTask, system_prompt};
use crate::models::{
    AudioMode, BudgetConfig, ChapterMetadataSuggestion, FilterPanelsResult, FilteredPanelReason,
    JobStatus, NewScriptSegment, PanelBbox, PanelRecord, PipelineStep, ScenePanelSummary,
    ScriptSegmentRecord, ShortCutMode, ShortsSettings, TaskProfile, TextRegionRecord,
    TimelineDocument,
};
use crate::settings::load_settings;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Result, anyhow};
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tokio::sync::{Mutex, mpsc};

fn require_profile(profiles: &HashMap<String, TaskProfile>, key: &str) -> Result<TaskProfile> {
    let p = profiles
        .get(key)
        .ok_or_else(|| anyhow!("Chưa cấu hình profile AI cho tác vụ '{key}' trong Cài đặt."))?;
    if p.model.trim().is_empty() {
        return Err(anyhow!(
            "Chưa chọn tên model cho tác vụ '{key}'. Vào Cài đặt → kiểm tra API key và chọn model."
        ));
    }
    Ok(p.clone())
}

/// Pause before asking again when there was no answer; short outages need longer than a back-off.
const RECONNECT_DELAY_SECS: u64 = 10;

pub(crate) fn classify_llm_error(err: anyhow::Error) -> JobError {
    if fallback_required(&err) {
        return JobError::Permanent(format!("{err:#}"));
    }
    if let Some(primary) = err.downcast_ref::<PrimaryFailure>() {
        let chain = format!("{err:#}");
        let retry_after_secs = err
            .downcast_ref::<crate::ai::rate_limit::HttpFailure>()
            .and_then(|failure| failure.retry_after_secs)
            .or_else(|| is_connection_error(&chain).then_some(RECONNECT_DELAY_SECS));
        return JobError::FallbackRetry {
            message: chain,
            retry_after_secs,
            max_attempts: primary.retry_budget,
        };
    }
    let msg = err.to_string();
    if let Some(failure) = err.downcast_ref::<crate::ai::rate_limit::HttpFailure>()
        && (failure.status == 429 || failure.status >= 500)
    {
        return JobError::Retryable {
            message: msg,
            retry_after_secs: failure.retry_after_secs,
        };
    }
    // It quotes the model, whose words must not be mistaken for a network error. A pending
    // handoff quotes a directory name, and only an answer file can resolve it.
    if err.downcast_ref::<InvalidOutput>().is_some()
        || err
            .downcast_ref::<crate::ai::handoff::HandoffPending>()
            .is_some()
    {
        return JobError::Permanent(msg);
    }
    let chain = format!("{err:#}");
    if is_transient_error(&chain) {
        JobError::Retryable {
            message: msg,
            retry_after_secs: is_connection_error(&chain).then_some(RECONNECT_DELAY_SECS),
        }
    } else {
        JobError::Permanent(msg)
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct VisionBatchOutput {
    panels: Vec<AnalyzedScenePanel>,
}

/// Require an explicit keep/skip decision in new AI responses while allowing old scene files.
#[derive(Debug, Deserialize, Serialize)]
struct AnalyzedScenePanel {
    panel_id: String,
    scene_summary: String,
    #[serde(default, deserialize_with = "null_as_default")]
    characters: Vec<String>,
    /// Only a fallback for dialogue lines, which are checked on their own.
    #[serde(default, deserialize_with = "null_as_default")]
    emotion: String,
    dialogues: Vec<crate::models::SceneDialogue>,
    is_story: bool,
    /// Checked to be present whenever a panel is excluded.
    #[serde(default, deserialize_with = "null_as_default")]
    skip_reason: String,
}

fn null_as_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

impl From<AnalyzedScenePanel> for ScenePanelSummary {
    fn from(p: AnalyzedScenePanel) -> Self {
        Self {
            panel_id: p.panel_id,
            scene_summary: p.scene_summary,
            characters: p.characters,
            emotion: p.emotion,
            dialogues: p.dialogues,
            is_story: p.is_story,
            skip_reason: p.skip_reason,
        }
    }
}

type TranslateItem = crate::models::DialogueTranslation;

#[derive(Debug, Deserialize, Serialize)]
struct TranslateBatchOutput {
    translations: Vec<TranslateItem>,
}

/// An empty answer must not erase the translation made while reading the image.
fn has_text(region: &TextRegionRecord, item: &TranslateItem) -> bool {
    !item.translation.trim().is_empty() || item.text_kind == "sfx" || region.edited
}

fn is_usable(region: &TextRegionRecord, item: &TranslateItem) -> bool {
    item.region_id == region.id
        && !item.emotion.trim().is_empty()
        && ["dialogue", "narration", "sfx"].contains(&item.text_kind.as_str())
        && has_text(region, item)
}

fn scene_image_was_omitted(scene_summary: &str, skip_reason: &str) -> bool {
    let combined = format!(
        "{} {}",
        scene_summary.to_lowercase(),
        skip_reason.to_lowercase()
    );
    [
        "ảnh bị lược bỏ",
        "ảnh khung bị lược bỏ",
        "ảnh của khung này bị lược bỏ",
        "ảnh đã bị lược bỏ",
        "hình ảnh bị lược bỏ",
        "không có dữ liệu hình ảnh",
        "ảnh khung bị thiếu dữ liệu",
        "không có ảnh hiển thị",
        "không có ảnh khả dụng",
    ]
    .iter()
    .any(|marker| combined.contains(marker))
}

fn usable_scene(
    scene_summary: &str,
    is_story: bool,
    skip_reason: &str,
    emotion: &str,
    dialogues: &[crate::models::SceneDialogue],
) -> bool {
    scene_rejection(scene_summary, is_story, skip_reason, emotion, dialogues).is_none()
}

fn scene_rejection(
    summary: &str,
    is_story: bool,
    skip_reason: &str,
    emotion: &str,
    dialogues: &[crate::models::SceneDialogue],
) -> Option<&'static str> {
    if scene_image_was_omitted(summary, skip_reason) {
        return Some("image_omitted");
    }
    if !is_story && skip_reason.trim().is_empty() {
        return Some("missing_skip_reason");
    }
    for line in dialogues {
        if line.emotion.trim().is_empty() && emotion.trim().is_empty() {
            return Some("missing_emotion");
        }
        if !["dialogue", "narration", "sfx"].contains(&line.text_kind.as_str()) {
            return Some("invalid_text_kind");
        }
    }
    None
}

fn missing_vision_panels(
    chunk: &[VisionItem],
    output: &mut VisionBatchOutput,
    job_id: &str,
    model: &str,
    bible: &crate::ai::character_guard::CharacterBible,
) -> Vec<VisionItem> {
    let returned = output.panels.len();
    let mut rejected = HashMap::new();
    let mut accepted = std::collections::HashSet::new();
    output.panels.retain(|p| {
        if !chunk.iter().any(|item| item.panel_id == p.panel_id) || accepted.contains(&p.panel_id) {
            return false;
        }
        let reason = scene_rejection(
            &p.scene_summary,
            p.is_story,
            &p.skip_reason,
            &p.emotion,
            &p.dialogues,
        )
        .or_else(|| {
            check_vision_content(p, bible)
                .err()
                .map(|(reason, _)| reason)
        });
        if let Some(reason) = reason {
            rejected.insert(p.panel_id.clone(), reason);
            return false;
        }
        accepted.insert(p.panel_id.clone())
    });
    chunk
        .iter()
        .filter(|item| {
            if accepted.contains(&item.panel_id) {
                return false;
            }
            let reason = rejected
                .get(&item.panel_id)
                .copied()
                .unwrap_or(if returned == 0 {
                    "empty_panels"
                } else {
                    "panel_id_not_found"
                });
            tracing::warn!(job_id, model, page_id = %item.page_id, panel_id = %item.panel_id,
            reason, requested = chunk.len(), returned,
            "Vision: không có kết quả hợp lệ cho khung");
            true
        })
        .cloned()
        .collect()
}

fn check_vision_content(
    p: &AnalyzedScenePanel,
    bible: &crate::ai::character_guard::CharacterBible,
) -> std::result::Result<(), (&'static str, String)> {
    validate_vietnamese_text(&p.scene_summary).map_err(|e| ("invalid_scene_language", e))?;
    for d in &p.dialogues {
        if d.text_kind != "sfx" {
            validate_vietnamese_text(&d.text_vi).map_err(|e| ("invalid_dialogue_language", e))?;
        }
    }
    let scene = ScenePanelSummary {
        panel_id: p.panel_id.clone(),
        scene_summary: p.scene_summary.clone(),
        characters: p.characters.clone(),
        emotion: p.emotion.clone(),
        dialogues: p.dialogues.clone(),
        is_story: p.is_story,
        skip_reason: p.skip_reason.clone(),
    };
    crate::ai::character_guard::validate_vision_characters(bible, &[scene])
        .map_err(|e| ("invalid_character", e))
}

fn validate_vision_output(
    chunk: &[VisionItem],
    output: &VisionBatchOutput,
    bible: &crate::ai::character_guard::CharacterBible,
    job_id: &str,
) -> std::result::Result<(), String> {
    let mut first_error = None;
    for p in &output.panels {
        let Some(item) = chunk.iter().find(|item| item.panel_id == p.panel_id) else {
            continue;
        };
        if !usable_scene(
            &p.scene_summary,
            p.is_story,
            &p.skip_reason,
            &p.emotion,
            &p.dialogues,
        ) {
            continue;
        }
        if let Err((reason, error)) = check_vision_content(p, bible) {
            tracing::warn!(job_id, page_id = %item.page_id, panel_id = %item.panel_id,
                reason, "Vision: khung không đạt kiểm tra nội dung");
            first_error.get_or_insert(error);
        } else {
            // Keep valid siblings. The missing callback will isolate the other panels.
            return Ok(());
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod vision_recovery_tests {
    use super::*;

    #[test]
    fn primary_failure_remains_retryable_before_fallback() {
        let error = anyhow!("HTTP 401").context(PrimaryFailure { retry_budget: 4 });
        assert!(matches!(classify_llm_error(error), JobError::FallbackRetry { .. }));
        assert!(matches!(
            classify_llm_error(crate::ai::fallback::FallbackRequired.into()),
            JobError::Permanent(_)
        ));
    }

    fn item(id: &str) -> VisionItem {
        VisionItem {
            panel_id: id.into(),
            page_id: "page-11".into(),
            db_panel_id: None,
            crop_path: PathBuf::new(),
            ocr_desc: String::new(),
            identity: id.into(),
        }
    }

    #[test]
    fn mixed_vision_results_keep_only_requested_valid_panels() {
        let chunk = [item("a"), item("b"), item("c")];
        let panel = |id: &str, text: &str| {
            json!({
                "panel_id": id, "scene_summary": text, "dialogues": [], "is_story": true
            })
        };
        let mut output: VisionBatchOutput = serde_json::from_value(json!({"panels":[
            panel("unexpected", "Mây trắng."), panel("a", "Ảnh bị lược bỏ"),
            panel("a", "Trời mưa."), panel("a", "Trời nắng."),
            {"panel_id":"b", "scene_summary":"", "dialogues":[], "is_story":false}
        ]}))
        .unwrap();
        let bible = crate::ai::character_guard::CharacterBible::default();
        validate_vision_output(&chunk, &output, &bible, "test").unwrap();
        let missing = missing_vision_panels(&chunk, &mut output, "test", "mock", &bible);
        assert_eq!(output.panels.len(), 1);
        assert_eq!(output.panels[0].scene_summary, "Trời mưa.");
        assert_eq!(
            missing
                .iter()
                .map(|i| i.panel_id.as_str())
                .collect::<Vec<_>>(),
            ["b", "c"]
        );
    }

    #[test]
    fn vision_reasons_match_scene_acceptance() {
        let mut lines: Vec<crate::models::SceneDialogue> = serde_json::from_value(json!([
            {"text_original":"", "text_vi":"Xin chào.", "text_kind":"unknown"}
        ]))
        .unwrap();
        assert_eq!(
            scene_rejection("Ảnh bị lược bỏ", true, "", "", &[]),
            Some("image_omitted")
        );
        assert_eq!(
            scene_rejection("", false, " ", "", &[]),
            Some("missing_skip_reason")
        );
        assert_eq!(
            scene_rejection("", true, "", "", &lines),
            Some("missing_emotion")
        );
        assert_eq!(
            scene_rejection("", true, "", "vui", &lines),
            Some("invalid_text_kind")
        );
        lines[0].text_kind = "dialogue".into();
        assert!(usable_scene("", true, "", "vui", &lines));
        assert!(usable_scene("", false, "Quảng cáo", "", &[]));
    }
}

pub fn build_speaker_names(characters: &[crate::models::CharacterRecord]) -> HashMap<String, String> {
    characters
        .iter()
        .filter_map(|c| {
            let name = if !c.profile.vietnamese_name.trim().is_empty() {
                c.profile.vietnamese_name.trim()
            } else {
                c.name.trim()
            };
            (!name.is_empty()).then(|| (c.id.clone(), name.to_string()))
        })
        .collect()
}

pub fn resolve_scene_characters(
    characters: &[String],
    speaker_names: &HashMap<String, String>,
) -> Vec<String> {
    let mut resolved = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in characters {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = speaker_names
            .get(trimmed)
            .map(String::as_str)
            .unwrap_or(trimmed);
        let key = name.to_lowercase();
        if seen.insert(key) {
            resolved.push(name.to_string());
        }
    }
    resolved
}

fn resolve_scene_characters_with_bible(
    characters: &[String],
    bible: &crate::ai::character_guard::CharacterBible,
    speaker_names: &HashMap<String, String>,
) -> Vec<String> {
    let mut resolved = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in characters {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let name = bible
            .canonical_display_name(trimmed)
            .or_else(|| speaker_names.get(trimmed).cloned())
            .unwrap_or_else(|| trimmed.to_string());
        if name.starts_with("ai-") || uuid::Uuid::parse_str(&name).is_ok() {
            continue;
        }
        let key = crate::ai::character_guard::normalize_name(&name);
        if seen.insert(key) {
            resolved.push(name);
        }
    }
    resolved
}

/// Deterministic post-pass that upgrades generic appearance labels in scenes.json and
/// unedited text_regions once a canonical identity is confirmed anywhere in the chapter.
pub async fn reconcile_chapter_characters(
    pool: &SqlitePool,
    ws: &Workspace,
    series_id: &str,
    chapter_id: &str,
) -> Result<()> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {series_id}"))?;
    let bible = crate::ai::character_guard::CharacterBible::load(pool, series_id, chapter_id).await?;
    let speaker_names = build_speaker_names(&list_characters(pool, series_id).await?);

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let scenes_path = chapter_dir.join("ai").join("scenes.json");
    let mut scenes: Vec<ScenePanelSummary> = match std::fs::read_to_string(&scenes_path) {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(s) => s,
            Err(_) => Vec::new(),
        },
        Err(_) => Vec::new(),
    };
    let regions = list_chapter_text_regions(pool, chapter_id).await?;

    let confirmed_refs = bible.chapter_confirmed_refs(&scenes, &regions);
    let mut full_pool: Vec<&crate::ai::character_guard::BibleCharacter> = confirmed_refs.clone();
    for c in &bible.characters {
        if !c.is_generic
            && (c.appeared_before || c.manual_authored)
            && !full_pool.iter().any(|existing| {
                crate::ai::character_guard::normalize_name(&existing.canonical_name)
                    == crate::ai::character_guard::normalize_name(&c.canonical_name)
            })
        {
            full_pool.push(c);
        }
    }

    // 1. Reconcile generic ai-* speaker_ids on unedited text_regions when unambiguously resolved.
    for r in &regions {
        if r.delivery_edited || r.text_kind != "dialogue" {
            continue;
        }
        let Some(sid) = r.speaker_id.as_deref() else {
            continue;
        };
        let Some(bc) = bible.resolve_name(sid) else {
            continue;
        };
        if !bc.is_generic {
            continue;
        }
        let matched = bible
            .resolve_generic_by_appearance(&bc.canonical_name, &confirmed_refs)
            .or_else(|| bible.resolve_generic_by_appearance(&bc.canonical_name, &full_pool));
        if let Some(target) = matched
            && let Some(target_id) = &target.id
            && target_id != sid
        {
            sqlx::query("UPDATE text_regions SET speaker_id = ? WHERE id = ? AND delivery_edited = 0")
                .bind(target_id)
                .bind(&r.id)
                .execute(pool)
                .await?;
        }
    }

    // Reload regions after any speaker_id updates so scenes.json uses updated speakers.
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let mut scenes_changed = false;
    for scene in &mut scenes {
        let mut panel_refs = Vec::new();
        for r in regions.iter().filter(|r| {
            r.panel_id.as_deref() == Some(scene.panel_id.as_str())
                || (r.panel_id.is_none() && r.page_id == scene.panel_id)
        }) {
            if let Some(sid) = &r.speaker_id
                && let Some(bc) = bible.resolve_name(sid)
                && !bc.is_generic
            {
                panel_refs.push(bc);
            }
        }
        let mut next_chars = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for c in &scene.characters {
            let mut resolved = bible
                .canonical_display_name(c)
                .or_else(|| speaker_names.get(c.trim()).cloned())
                .unwrap_or_else(|| c.trim().to_string());
            if crate::story_memory::is_generic_appearance_name(&resolved) {
                let matched = bible
                    .resolve_generic_by_appearance(&resolved, &panel_refs)
                    .or_else(|| bible.resolve_generic_by_appearance(&resolved, &confirmed_refs))
                    .or_else(|| bible.resolve_generic_by_appearance(&resolved, &full_pool));
                if let Some(target) = matched {
                    resolved = target.canonical_name.clone();
                }
            }
            if resolved.is_empty()
                || resolved.starts_with("ai-")
                || uuid::Uuid::parse_str(&resolved).is_ok()
            {
                continue;
            }
            let k = crate::ai::character_guard::normalize_name(&resolved);
            if seen.insert(k) {
                next_chars.push(resolved);
            }
        }
        if next_chars != scene.characters {
            scene.characters = next_chars;
            scenes_changed = true;
        }
    }
    if scenes_changed && !scenes.is_empty() {
        write_atomic(
            &scenes_path,
            serde_json::to_string_pretty(&scenes)?.as_bytes(),
        )?;
    }
    Ok(())
}

/// Strips Step 5's unrefined dialogue drafts so downstream steps rely on refined/edited text_regions.
fn lean_scene(s: &ScenePanelSummary, speaker_names: &HashMap<String, String>) -> serde_json::Value {
    json!({
        "panel_id": s.panel_id,
        "scene_summary": s.scene_summary,
        "characters": resolve_scene_characters(&s.characters, speaker_names),
        "emotion": s.emotion,
    })
}

#[derive(Debug, Deserialize, Serialize)]
struct GeneratedSegment {
    text: String,
    #[serde(default)]
    panel_ids: Vec<String>,
    #[serde(default)]
    emotion: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct ScriptGenOutput {
    #[serde(default)]
    chapter_summary: String,
    segments: Vec<GeneratedSegment>,
}

#[derive(Debug, Deserialize, Serialize)]
struct RewriteSegmentOutput {
    text: String,
}

/// A finished unit: its serialized output, and the job that produced it unless it was reused.
struct UnitOutput {
    json: String,
    job_id: Option<String>,
}

/// Which parts of a step to request from the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Only parts that never succeeded with their current input.
    MissingOnly,
    /// Every part, replacing earlier results.
    All,
}

/// Looks up the results that `mode` allows to be reused instead of requested again.
async fn reusable_outputs(
    engine: &JobEngine,
    chapter_id: &str,
    step: PipelineStep,
    units: &[(String, String)],
    mode: RunMode,
) -> Result<Vec<Option<String>>> {
    if mode == RunMode::All {
        return Ok(vec![None; units.len()]);
    }
    let mut found = Vec::with_capacity(units.len());
    for (key, input_hash) in units {
        found.push(
            engine
                .latest_succeeded_output(chapter_id, step, key, input_hash)
                .await?,
        );
    }
    Ok(found)
}

type UnitPlan<T> = (Vec<PageUnit<T>>, Vec<(String, String)>, Vec<Option<String>>);

/// Reuse old per-page checkpoints before packing unfinished pages. A changed batching
/// strategy must not turn a resumed chapter into a full paid rerun.
async fn prepare_units<T: Clone>(
    engine: &JobEngine,
    chapter_id: &str,
    step: PipelineStep,
    mode: RunMode,
    units: Vec<PageUnit<T>>,
    limits: (usize, usize),
    hash: impl Fn(&PageUnit<T>) -> String,
) -> Result<UnitPlan<T>> {
    let keys = units.iter().map(|u| (u.key(), hash(u))).collect::<Vec<_>>();
    let cached = reusable_outputs(engine, chapter_id, step, &keys, mode).await?;
    let units = pack_missing_units(
        units,
        &cached.iter().map(Option::is_some).collect::<Vec<_>>(),
        limits.0,
        limits.1,
    );
    let keys = units.iter().map(|u| (u.key(), hash(u))).collect::<Vec<_>>();
    let cached = reusable_outputs(engine, chapter_id, step, &keys, mode).await?;
    Ok((units, keys, cached))
}

/// Runs one unit as its own job, unless `reused` already holds its output.
#[allow(clippy::too_many_arguments)]
async fn run_unit<F, Fut>(
    engine: &JobEngine,
    budgets: &BudgetConfig,
    chapter_id: &str,
    step: PipelineStep,
    key: &str,
    input_hash: &str,
    reused: Option<String>,
    mode: RunMode,
    task: F,
) -> std::result::Result<UnitOutput, String>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = std::result::Result<String, JobError>>,
{
    if let Some(json) = reused {
        return Ok(UnitOutput { json, job_id: None });
    }
    let _writer = engine
        .lock_cache(&format!(
            "ai:{chapter_id}:{}:{key}:{input_hash}",
            step.as_str()
        ))
        .await
        .map_err(|e| e.to_string())?;
    if mode != RunMode::All
        && let Some(json) = engine
            .latest_succeeded_output(chapter_id, step, key, input_hash)
            .await
            .map_err(|e| e.to_string())?
    {
        return Ok(UnitOutput { json, job_id: None });
    }
    let job_id = engine
        .enqueue_job(chapter_id, step, key, input_hash)
        .await
        .map_err(|e| e.to_string())?;
    let result = engine
        .execute_job(
            &job_id,
            chapter_id,
            step,
            key,
            ResourceKind::Api,
            |_token| {
                let work = task(job_id.clone());
                async move {
                    engine
                        .check_api_budget(chapter_id, budgets)
                        .await
                        .map_err(|e| JobError::Permanent(e.to_string()))?;
                    work.await
                }
            },
        )
        .await;
    match result {
        Ok(json) => Ok(UnitOutput {
            json,
            job_id: Some(job_id),
        }),
        Err(JobError::Permanent(msg)) => {
            Err(msg.trim_start_matches("permanent error: ").to_string())
        }
        Err(err) => Err(err.to_string()),
    }
}

fn report_progress(
    engine: &JobEngine,
    chapter_id: &str,
    step: PipelineStep,
    key: &str,
    job_id: Option<&str>,
    done: usize,
    total: usize,
) {
    engine.emit_progress(
        job_id.unwrap_or(key),
        chapter_id,
        step.as_str(),
        key,
        JobStatus::Succeeded,
        100,
        Some(format!("Đã xong {done}/{total} phần")),
        true,
    );
}

fn unit_failure(label: &str, message: &str) -> String {
    let short: String = message.chars().take(200).collect();
    format!("- {label}: {short}")
}

fn finish_units(total: usize, failures: &[String]) -> Result<()> {
    if failures.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "Xong {}/{total} phần (phần xong đã được lưu). Phần lỗi:\n{}\nBấm nút \"phần thiếu\" của bước này để chỉ làm tiếp phần lỗi.",
        total - failures.len(),
        failures.join("\n")
    ))
}

#[derive(Clone)]
struct VisionItem {
    panel_id: String,
    page_id: String,
    /// `None` when the whole page stands in for a panel.
    db_panel_id: Option<String>,
    crop_path: PathBuf,
    /// OCR regions described to the model.
    ocr_desc: String,
    /// Input identity used to decide whether an earlier result is still valid.
    identity: String,
}

fn vision_neighbors<'a>(sequence: &'a [VisionItem], chunk: &[VisionItem]) -> &'a [VisionItem] {
    let Some(first) = chunk.first() else { return &[] };
    let Some(i) = sequence.iter().position(|item| item.panel_id == first.panel_id) else { return &[] };
    &sequence[i.saturating_sub(2)..i]
}

#[test]
fn reference_images_cross_pages_but_never_include_the_target() {
    let sequence: Vec<_> = (0..6).map(|i| VisionItem {
        panel_id: i.to_string(), page_id: (i / 4).to_string(), db_panel_id: None,
        crop_path: PathBuf::new(), ocr_desc: String::new(), identity: i.to_string(),
    }).collect();
    assert!(vision_neighbors(&sequence, &sequence[..4]).is_empty());
    let prev = vision_neighbors(&sequence, &sequence[4..]);
    assert_eq!(prev.iter().map(|i| i.panel_id.as_str()).collect::<Vec<_>>(), ["2","3"]);
    assert_eq!(vision_neighbors(&sequence, &sequence[5..])[1].panel_id, "4");
}

#[test]
fn continuity_contact_sheets_pack_all_story_panels_within_proxy_limit() {
    let dir = std::env::temp_dir().join(format!("sheets-test-{}", uuid::Uuid::new_v4()));
    let ws = Workspace::new(&dir);
    ws.ensure_initialized().unwrap();
    let crops_dir = ws.root().join("cache/vision_crops");
    std::fs::create_dir_all(&crops_dir).unwrap();
    let ch_dir = dir.join("ch");
    std::fs::create_dir_all(ch_dir.join("ai")).unwrap();

    let mut scenes = Vec::new();
    for i in 0..10 {
        let pid = format!("p{i}");
        let img = image::RgbImage::from_pixel(64, 64, image::Rgb([120, 80, 40]));
        img.save(crops_dir.join(format!("{pid}.jpg"))).unwrap();
        scenes.push(ScenePanelSummary {
            panel_id: pid,
            scene_summary: format!("Scene {i}"),
            characters: vec![],
            emotion: "trung tính".into(),
            dialogues: vec![],
            is_story: i >= 2,
            skip_reason: if i < 2 { "credit".into() } else { String::new() },
        });
    }
    let sheets = build_continuity_contact_sheets(&ws, &ch_dir, &scenes).unwrap();
    assert!(!sheets.is_empty() && sheets.len() <= MAX_CONTINUITY_SHEETS);
    let combined_legend: String = sheets.iter().map(|(_, _, l)| l.as_str()).collect::<Vec<_>>().join(" ");
    for i in 2..10 {
        assert!(combined_legend.contains(&format!("#{i} ")));
        assert!(combined_legend.contains(&format!("panel_id=p{i}")));
    }
    assert!(!combined_legend.contains("panel_id=p0"));
    assert!(!combined_legend.contains("panel_id=p1"));

    // Verify the dedicated header strip carries bright yellow index pixels without overlapping panel art.
    let first_sheet = image::open(&sheets[0].0).unwrap().to_rgb8();
    let has_yellow_badge = (10..200).any(|x| {
        (10..38).any(|y| {
            let p = first_sheet.get_pixel(x, y);
            p[0] > 200 && p[1] > 180 && p[2] < 120
        })
    });
    assert!(has_yellow_badge, "contact sheet header must stamp high-contrast index badges");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_recent_first_keeps_latest_manhua_appearance_ahead_of_old_novel_description() {
    let old_novel = "Con nuôi thứ tám của Lý gia tại Thiên Thủy Quốc, thanh niên tuấn tú mặc cẩm bào bạc xanh Lý gia thời kỳ đầu truyện";
    let recent_manhua = "Tóc nâu rẽ ngôi giữa, mặc áo choàng tím, khăn cổ xám, cụt một tay";
    let merged = crate::ai::character_guard::merge_recent_first_trait_text(old_novel, recent_manhua, 110);
    assert!(merged.starts_with(recent_manhua), "got: {merged}");
}

/// Step 5: Vision scene understanding (+ direct multilingual dialogue reading when local OCR is empty).
/// Packs up to four small pages (six panels) per request. Each finished request is saved immediately to
/// `text_regions` and `ai/scenes.json`, so one failing page does not lose the others.
pub async fn run_vision_scene_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
) -> Result<Vec<ScenePanelSummary>> {
    vision_chapter(pool, ws, engine, chapter_id, mode, None).await
}

/// Tells a follower which pages Vision has finished saving.
struct PageFeed<'a> {
    /// Page ID, and whether the page was analysed just now rather than reused.
    ready: mpsc::UnboundedSender<(String, bool)>,
    /// Held while results are written, so the two steps never write at once.
    apply: &'a Mutex<()>,
}

struct BudgetedLlmProvider<'a> {
    inner: &'a dyn crate::ai::LlmProvider,
    engine: &'a JobEngine,
    chapter_id: &'a str,
    budgets: &'a BudgetConfig,
}

#[async_trait::async_trait]
impl crate::ai::LlmProvider for BudgetedLlmProvider<'_> {
    fn id(&self) -> crate::models::ProviderId {
        self.inner.id()
    }

    fn caps(&self, model: &str) -> crate::ai::ProviderCaps {
        self.inner.caps(model)
    }

    async fn list_models(&self) -> Result<Vec<crate::ai::ModelInfo>> {
        self.inner.list_models().await
    }

    async fn generate(&self, req: UnifiedRequest) -> Result<crate::ai::UnifiedResponse> {
        self.engine
            .check_api_budget(self.chapter_id, self.budgets)
            .await?;
        self.inner.generate(req).await
    }
}

async fn vision_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
    feed: Option<PageFeed<'_>>,
) -> Result<Vec<ScenePanelSummary>> {
    type BudgetedVisionProvider<'a> = BudgetedLlmProvider<'a>;

    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "vision_scene")?;
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;
    let fallback_profile = settings.fallback_profile("vision_scene");
    let fallback_provider = tokio::sync::OnceCell::<HttpLlmProvider>::new();

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    if pages.is_empty() {
        return Err(anyhow!("Chương chưa có trang ảnh nào."));
    }

    let panels = list_chapter_panels(pool, chapter_id).await?;
    let bible =
        crate::ai::character_guard::CharacterBible::load(pool, &series.id, chapter_id).await?;
    let memory_hints = crate::story_memory::chapter_hints(pool, ws, chapter_id).await?;
    let mut continuity =
        crate::story_memory::prompt_context(pool, &series, chapter_id, &memory_hints).await?;
    let plot = continuity["novel_reference"]["plot"].as_str().unwrap_or_default();
    let visual_roster = bible.visual_roster_json(plot);
    if !visual_roster.is_empty() {
        continuity["visual_character_roster"] = json!(visual_roster);
    }
    let cache_context = crate::story_memory::cache_context(pool, &series, chapter_id)
        .await?
        .to_string();
    let prompt = load_prompt("vision_scene");

    // Text detection may have run before the panels were split, so link regions to panels here.
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    for page in &pages {
        let page_panels: Vec<PanelRecord> = panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .cloned()
            .collect();
        if page_panels.is_empty() {
            continue;
        }
        let assignments: Vec<(String, String)> = regions
            .iter()
            .filter(|r| r.page_id == page.id)
            .filter(|r| {
                !page_panels
                    .iter()
                    .any(|p| r.panel_id.as_deref() == Some(p.id.as_str()))
            })
            .filter_map(|r| {
                assign_region_panel(&r.polygon, &page_panels).map(|pid| (r.id.clone(), pid))
            })
            .collect();
        assign_text_region_panels(pool, &page.id, &assignments).await?;
    }
    let regions = list_chapter_text_regions(pool, chapter_id).await?;

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let temp_crops_dir = ws.cache_dir().join("vision_crops");
    std::fs::create_dir_all(&temp_crops_dir)?;

    // One item per split panel, or per whole page so unsplit pages are NEVER silently skipped.
    struct CropJob {
        page_pos: usize,
        panel_id: String,
        page_id: String,
        db_panel_id: Option<String>,
        src_path: PathBuf,
        crop_bbox: Option<PanelBbox>,
        crop_path: PathBuf,
        ocr_desc: String,
        identity: String,
    }
    let mut crop_jobs: Vec<CropJob> = Vec::new();
    for (page_pos, page) in pages.iter().enumerate() {
        let page_panels: Vec<_> = panels.iter().filter(|p| p.page_id == page.id).collect();
        let frames: Vec<(Option<&PanelRecord>, PanelBbox)> = if page_panels.is_empty() {
            vec![(
                None,
                PanelBbox {
                    x: 0,
                    y: 0,
                    w: page.width as i32,
                    h: page.height as i32,
                },
            )]
        } else {
            page_panels
                .iter()
                .map(|p| (Some(*p), p.bbox.clone()))
                .collect()
        };

        for (panel, frame) in frames {
            let panel_id = panel
                .map(|p| p.id.clone())
                .unwrap_or_else(|| page.id.clone());
            let crop_path = temp_crops_dir.join(format!("{panel_id}.jpg"));

            // Unedited lines that an earlier Vision run added are replaced, so they are neither
            // shown to the model nor part of the input identity.
            let known: Vec<&TextRegionRecord> = regions
                .iter()
                .filter(|r| r.page_id == page.id)
                .filter(|r| panel.is_none() || r.panel_id.as_deref() == Some(panel_id.as_str()))
                .filter(|r| r.edited || !r.polygon.is_empty())
                .collect();
            let ocr_desc = json!(
                known
                    .iter()
                    .map(|r| json!({
                        "region_id": r.id,
                        "text": r.src_text,
                        "box": relative_box(&r.polygon, &frame),
                    }))
                    .collect::<Vec<_>>()
            )
            .to_string();
            let identity = json!({
                "panel": panel_id,
                "page_hash": page.hash,
                "bbox": frame,
                "regions": known
                    .iter()
                    .map(|r| (&r.id, r.edited.then_some(&r.src_text)))
                    .collect::<Vec<_>>(),
            })
            .to_string();

            crop_jobs.push(CropJob {
                page_pos,
                panel_id,
                page_id: page.id.clone(),
                db_panel_id: panel.map(|p| p.id.clone()),
                src_path: PathBuf::from(&page.abs_path),
                crop_bbox: panel.map(|p| p.bbox.clone()),
                crop_path,
                ocr_desc,
                identity,
            });
        }
    }

    let crop_results = stream::iter(crop_jobs.into_iter().map(|job| async move {
        let src_path = job.src_path.clone();
        let crop_bbox = job.crop_bbox.clone();
        let crop_path = job.crop_path.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let jpeg_bytes = prepare_image_jpeg_bytes(&src_path, crop_bbox.as_ref())?;
            write_atomic(&crop_path, &jpeg_bytes)?;
            Ok(())
        })
        .await
        .map_err(|e| anyhow!(e.to_string()))??;
        Ok::<_, anyhow::Error>(job)
    }))
    .buffered(6)
    .collect::<Vec<_>>()
    .await;

    let mut page_items: Vec<(usize, Vec<VisionItem>)> =
        (0..pages.len()).map(|p| (p + 1, Vec::new())).collect();
    for res in crop_results {
        let job = res?;
        page_items[job.page_pos].1.push(VisionItem {
            panel_id: job.panel_id,
            page_id: job.page_id,
            db_panel_id: job.db_panel_id,
            crop_path: job.crop_path,
            ocr_desc: job.ocr_desc,
            identity: job.identity,
        });
    }
    page_items.retain(|(_, items)| !items.is_empty());

    let reading_order: Vec<String> = page_items
        .iter()
        .flat_map(|(_, items)| items.iter().map(|i| i.panel_id.clone()))
        .collect();
    let vision_max = if crate::ai::handoff::is_active() {
        HANDOFF_VISION_PANELS_PER_REQUEST
    } else {
        VISION_PANELS_PER_REQUEST
    };
    // Preserve adjacent images across page boundaries and split/retry requests.
    let sequence: Vec<_> = page_items.iter().flat_map(|(_, items)| items.iter().cloned()).collect();
    let units = page_units(page_items, vision_max);

    let char_context = continuity.to_string();
    let schema = json!({
        "type": "object",
        "properties": {
            "panels": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "panel_id": { "type": "string" },
                        "scene_summary": { "type": "string" },
                        "is_story": { "type": "boolean" },
                        "skip_reason": { "type": "string" },
                        "characters": { "type": "array", "items": { "type": "string" } },
                        "emotion": { "type": "string" },
                        "dialogues": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "region_id": { "type": ["string", "null"] },
                                    "speaker": { "type": ["string", "null"] },
                                    "text_original": { "type": "string" },
                                    "text_vi": { "type": "string" },
                                    "emotion": { "type": "string", "minLength": 1 },
                                    "text_kind": { "type": "string", "enum": ["dialogue", "narration", "sfx"] }
                                },
                                "required": ["speaker", "text_original", "text_vi", "emotion", "text_kind"]
                            }
                        }
                    },
                    "required": ["panel_id", "scene_summary", "is_story", "skip_reason", "characters", "emotion", "dialogues"]
                }
            }
        },
        "required": ["panels"]
    });

    let token_identity = profile
        .max_output_tokens
        .filter(|tokens| *tokens != MAX_OUTPUT_TOKENS)
        .map(|tokens| format!("|max_output_tokens={tokens}"))
        .unwrap_or_default();
    let hash = |u: &PageUnit<VisionItem>| {
        let identity = vision_neighbors(&sequence, &u.items)
            .iter().chain(&u.items)
            .map(|i| i.identity.as_str())
            .collect::<Vec<_>>()
            .join("|");
        let hash = sha256_hex(
            format!(
                "vision-cache.v6|{}|{}|{}|{}|{}|{cache_context}|{identity}{token_identity}",
                provider.cache_identity(),
                profile.model,
                profile.temperature,
                prompt.text,
                series.glossary_json
            )
            .as_bytes(),
        );
        hash
    };
    let (units, keys, reused) = prepare_units(
        engine,
        chapter_id,
        PipelineStep::VisionScene,
        mode,
        units,
        (vision_max, if crate::ai::handoff::is_active() { 2 } else { 4 }),
        hash,
    )
    .await?;

    let scenes_path = chapter_dir.join("ai").join("scenes.json");
    let mut scenes: HashMap<String, ScenePanelSummary> = std::fs::read_to_string(&scenes_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ScenePanelSummary>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.panel_id.clone(), s))
        .collect();
    let ordered = |scenes: &HashMap<String, ScenePanelSummary>| -> Vec<ScenePanelSummary> {
        reading_order
            .iter()
            .filter_map(|id| scenes.get(id).cloned())
            .collect()
    };

    // A page is handed on once every request that covers it has been saved.
    let mut open_units: HashMap<String, (usize, bool)> = HashMap::new();
    for unit in &units {
        for page_id in unit
            .items
            .iter()
            .map(|i| &i.page_id)
            .collect::<std::collections::HashSet<_>>()
        {
            open_units.entry(page_id.clone()).or_default().0 += 1;
        }
    }

    let mut jobs = Vec::with_capacity(units.len());
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
        let sequence = &sequence;
        let (schema, char_context, budgets) = (&schema, &char_context, &settings.budgets);
        let (settings, fallback_provider) = (&settings, &fallback_provider);
        let bible = &bible;
        jobs.push(async move {
            let fallback_state = FallbackState::with_retries(fallback_profile.is_some(), settings.fallback_retries_for("vision_scene"));
            let fallback_state = &fallback_state;
            let task = move |job_id: String| async move {
                let budgeted = BudgetedVisionProvider {
                    inner: provider,
                    engine,
                    chapter_id,
                    budgets,
                };
                let job_id = job_id.as_str();
                let recorder = RecordingProvider {
                    inner: &budgeted,
                    pool,
                    job_id,
                    prompt_version: &prompt.version,
                };
                let primary = TrackedPrimary {
                    inner: &recorder,
                    state: fallback_state,
                };
                let build = |chunk: &[VisionItem], _done: &[VisionBatchOutput]| {
                    let mut parts = vec![ContentPart {
                        text: Some(format!(
                            "Bộ truyện: {}\nNgữ cảnh (JSON gồm project, characters, visual_character_roster, glossary, story_memory): {}\n\nDưới đây là {} khung cần phân tích (được gửi TRƯỚC TIÊN theo đúng thứ tự #1..#{}). Mảng `panels` phải có đúng {} phần tử tương ứng đúng các `panel_id` này, theo đúng thứ tự từ #1 đến #{}. `scene_summary` dưới 40 từ. Các ảnh tham chiếu phụ đứng ở CUỐI (nếu có) TUYỆT ĐỐI không xuất vào `panels`.",
                            series.name, char_context, chunk.len(), chunk.len(), chunk.len(), chunk.len()
                        )),
                        image_path: None,
                    }];
                    for (idx, item) in chunk.iter().enumerate() {
                        parts.push(ContentPart {
                            text: Some(format!(
                                "KHUNG CẦN PHÂN TÍCH #{}/{} | panel_id: {} | Vùng chữ có sẵn: {}",
                                idx + 1,
                                chunk.len(),
                                item.panel_id,
                                item.ocr_desc
                            )),
                            image_path: None,
                        });
                        parts.push(ContentPart {
                            text: None,
                            image_path: Some(item.crop_path.clone()),
                        });
                    }
                    let neighbors = vision_neighbors(sequence, chunk);
                    if !neighbors.is_empty() {
                        parts.push(ContentPart {
                            text: Some("CÁC ẢNH THAM CHIẾU PHỤ BÊN DƯỚI nằm ngay trước khung #1. CHỈ dùng để đối chiếu nhân vật/mạch cảnh, TUYỆT ĐỐI KHÔNG xuất panel hay chép thoại của ảnh tham chiếu vào `panels`.".into()),
                            image_path: None,
                        });
                        for (n_idx, neighbor) in neighbors.iter().enumerate() {
                            parts.push(ContentPart {
                                text: Some(format!(
                                    "ẢNH THAM CHIẾU PHỤ #{} (nằm trước khung #1 — KHÔNG XUẤT): Vùng chữ: {}",
                                    n_idx + 1,
                                    neighbor.ocr_desc
                                )),
                                image_path: None,
                            });
                            parts.push(ContentPart {
                                text: None,
                                image_path: Some(neighbor.crop_path.clone()),
                            });
                        }
                    }
                    let chunk_sig = sha256_hex(
                        chunk
                            .iter()
                            .map(|i| i.panel_id.as_str())
                            .collect::<Vec<_>>()
                            .join("|")
                            .as_bytes(),
                    );
                    UnifiedRequest {
                        model: profile.model.clone(),
                        system: prompt.text.clone(),
                        messages: vec![ChatMessage {
                            role: "user".into(),
                            parts,
                        }],
                        json_schema: Some(schema.clone()),
                        temperature: Some(profile.temperature),
                        max_tokens: Some(profile.max_output_tokens.unwrap_or(MAX_OUTPUT_TOKENS)),
                        handoff_key: Some(format!(
                            "vision_{key}_{}_{}",
                            &input_hash[..8],
                            &chunk_sig[..6]
                        )),
                    }
                };
                let outputs = crate::ai::batch::generate_vision_split_with_recovery::<
                    VisionItem,
                    VisionBatchOutput,
                    _,
                    _,
                >(
                    &primary,
                    unit.items.clone(),
                    &build,
                    |chunk, output, is_fallback| {
                        let model = if is_fallback {
                            fallback_profile.map_or(profile.model.as_str(), |p| p.model.as_str())
                        } else {
                            profile.model.as_str()
                        };
                        missing_vision_panels(chunk, output, job_id, model, bible)
                    },
                    |chunk, output| validate_vision_output(chunk, output, bible, job_id),
                    |chunk, is_fallback| {
                        let model = if is_fallback {
                            fallback_profile.map_or(profile.model.as_str(), |p| p.model.as_str())
                        } else {
                            profile.model.as_str()
                        };
                        for item in chunk {
                            tracing::warn!(
                                job_id,
                                page_id = %item.page_id,
                                panel_id = %item.panel_id,
                                model,
                                reason = "invalid_output",
                                "Vision output rejected before usable panels could be read"
                            );
                        }
                    },
                    |err| {
                        fallback_profile.is_some()
                            && (fallback_required(err)
                                || err.downcast_ref::<InvalidOutput>()
                                    .is_some_and(|output| !output.truncated))
                    },
                    |chunk, reason| {
                        let build = &build;
                        async move {
                            let Some(fallback_profile) = fallback_profile else {
                                return Ok(None);
                            };
                            engine.check_api_budget(chapter_id, budgets).await?;
                            let fallback_provider = fallback_provider
                                .get_or_try_init(|| async {
                                    let profile = require_profile(
                                        &settings.task_profiles,
                                        "vision_scene_fallback",
                                    )?;
                                    HttpLlmProvider::from_profile(settings, &profile)
                                })
                                .await?;
                            fallback_state.activate();
                            tracing::warn!(
                                job_id,
                                primary_model = %profile.model,
                                fallback_model = %fallback_profile.model,
                                panel_count = chunk.len(),
                                reason = ?reason,
                                "Vision switching to configured fallback model"
                            );
                            engine.emit_progress(
                                job_id, chapter_id, PipelineStep::VisionScene.as_str(), key,
                                JobStatus::Running, 10,
                                Some(format!("Đang dùng model Vision dự phòng: {}", fallback_profile.model)),
                                true,
                            );
                            let fallback_budgeted = BudgetedVisionProvider {
                                inner: fallback_provider,
                                engine,
                                chapter_id,
                                budgets,
                            };
                            let fallback_recorder = RecordingProvider {
                                inner: &fallback_budgeted,
                                pool,
                                job_id,
                                prompt_version: &prompt.version,
                            };
                            let chunk = chunk.as_slice();
                            let mut request = build(chunk, &[]);
                            request.model = fallback_profile.model.clone();
                            request.temperature = Some(fallback_profile.temperature);
                            request.max_tokens = Some(
                                fallback_profile.max_output_tokens.unwrap_or(MAX_OUTPUT_TOKENS),
                            );
                            request.handoff_key = request
                                .handoff_key
                                .map(|key| format!("{key}_fallback"));
                            let (output, _) = generate_validated_json_with_check(
                                &fallback_recorder,
                                request,
                                |output| validate_vision_output(chunk, output, bible, job_id),
                            )
                            .await?;
                            Ok(Some(output))
                        }
                    },
                )
                .await
                .map_err(classify_llm_error)?;

                if outputs.outputs.is_empty() && !unit.items.is_empty() {
                    return Err(JobError::Permanent(format!(
                        "AI không trả về khung hợp lệ nào trong {} khung còn thiếu sau các bước khôi phục{}. Kiểm tra model Vision hoặc bấm Chạy phần thiếu để thử lại.",
                        outputs.missing.len(),
                        if fallback_profile.is_some() { " và thử model dự phòng" } else { "" },
                    )));
                }
                let mut answered: HashMap<String, ScenePanelSummary> = outputs
                    .outputs
                    .into_iter()
                    .flat_map(|o| o.panels)
                    .map(|p| (p.panel_id.clone(), p.into()))
                    .collect();
                // Only panels that were requested, in request order.
                let mut result: Vec<ScenePanelSummary> = unit
                    .items
                    .iter()
                    .filter_map(|i| answered.remove(&i.panel_id))
                    .collect();

                for scene in &mut result {
                    crate::ai::character_guard::neutralize_conflicting_description(
                        bible, &scene.characters, &mut scene.scene_summary,
                    );
                }
                serde_json::to_string(&result).map_err(|e| JobError::Permanent(e.to_string()))
            };
            let outcome = run_unit(
                engine,
                budgets,
                chapter_id,
                PipelineStep::VisionScene,
                key,
                input_hash,
                reused,
                mode,
            task,
            )
            .await;
            (unit, outcome)
        });
    }

    let total = jobs.len();
    let mut stream = stream::iter(jobs).buffer_unordered(crate::models::MAX_CONCURRENCY);
    let mut done = 0usize;
    let mut produced_new = false;
    let mut failures = Vec::new();
    while let Some((unit, outcome)) = stream.next().await {
        let label = unit.label();
        let key = unit.key();
        let parsed = outcome.and_then(|out| {
            serde_json::from_str::<Vec<ScenePanelSummary>>(&out.json)
                .map(|s| (s, out.job_id))
                .map_err(|e| e.to_string())
        });
        match parsed {
            Ok((unit_scenes, job_id)) => {
                let unit_scenes = unit_scenes
                    .into_iter()
                    .filter(|p| usable_scene(&p.scene_summary, p.is_story, &p.skip_reason, &p.emotion, &p.dialogues))
                    .collect::<Vec<_>>();
                let complete = unit.items.iter().all(|item| {
                    unit_scenes
                        .iter()
                        .any(|scene| scene.panel_id == item.panel_id)
                });
                let _writing = match &feed {
                    Some(feed) => Some(feed.apply.lock().await),
                    None => None,
                };
                // A follower starts new work right away, so older results are marked stale
                // before it does instead of at the end (which would mark its work too).
                if feed.is_some() && job_id.is_some() && !produced_new {
                    crate::story_memory::invalidate_source(pool, chapter_id).await?;
                    let _ = engine
                        .mark_downstream_stale(chapter_id, PipelineStep::VisionScene)
                        .await;
                }
                produced_new |= job_id.is_some();
                let decisions = unit
                    .items
                    .iter()
                    .filter_map(|item| {
                        unit_scenes
                            .iter()
                            .find(|s| s.panel_id == item.panel_id)
                            .map(|scene| crate::models::VisualDecision {
                                visual_id: item.panel_id.clone(),
                                page_id: item.page_id.clone(),
                                panel_id: item.db_panel_id.clone(),
                                excluded: !scene.is_story,
                                manual: false,
                                reason: scene.skip_reason.clone(),
                            })
                    })
                    .collect::<Vec<_>>();
                if let Err(error) =
                    crate::story::save_visual_decisions(pool, chapter_id, &decisions).await
                {
                    failures.push(unit_failure(&label, &error.to_string()));
                    continue;
                }
                // Replay delivery metadata from successful cached results too; manual locks
                // are enforced in the database independently of translation edits.
                let writes = unit
                    .items
                    .iter()
                    .filter(|item| {
                        unit_scenes.iter().any(|scene| scene.panel_id == item.panel_id)
                    })
                    .map(|item| VisionPanelDialogues {
                        page_id: item.page_id.clone(),
                        panel_id: item.db_panel_id.clone(),
                        dialogues: unit_scenes
                            .iter()
                            .find(|s| s.panel_id == item.panel_id)
                            .map(|s| {
                                s.dialogues
                                    .iter()
                                    .cloned()
                                    .map(|mut d| {
                                        if d.emotion.trim().is_empty() {
                                            d.emotion = s.emotion.clone();
                                        }
                                        if d.text_kind == "dialogue"
                                            && let Some(sp) = d.speaker.as_deref()
                                            && let Some(bc) = bible.resolve_name(sp)
                                        {
                                            d.speaker = Some(
                                                bc.id
                                                    .clone()
                                                    .unwrap_or_else(|| bc.canonical_name.clone()),
                                            );
                                        }
                                        d
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect::<Vec<_>>();
                if let Err(error) = apply_vision_dialogues(pool, &writes).await {
                    failures.push(unit_failure(&label, &error.to_string()));
                    continue;
                }
                let speaker_names = list_characters(pool, &series.id)
                    .await
                    .map(|chars| build_speaker_names(&chars))
                    .unwrap_or_default();
                for mut scene in unit_scenes {
                    scene.characters =
                        resolve_scene_characters_with_bible(&scene.characters, &bible, &speaker_names);
                    scenes.insert(scene.panel_id.clone(), scene);
                }
                write_atomic(
                    &scenes_path,
                    serde_json::to_string_pretty(&ordered(&scenes))?.as_bytes(),
                )?;
                if !complete {
                    let reason = "AI chưa trả đủ khung hợp lệ; các khung đã đọc được đã lưu. Bấm Chạy phần thiếu để làm tiếp.";
                    if let Some((_, hash)) = keys.iter().find(|(k, _)| k == &key) {
                        engine
                            .reject_cached_output(
                                chapter_id,
                                PipelineStep::VisionScene,
                                &key,
                                hash,
                                reason,
                            )
                            .await?;
                    }
                    failures.push(unit_failure(&label, reason));
                    continue;
                }
                done += 1;
                report_progress(
                    engine,
                    chapter_id,
                    PipelineStep::VisionScene,
                    &key,
                    job_id.as_deref(),
                    done,
                    total,
                );
                if let Some(feed) = &feed {
                    let mut page_ids = unit
                        .items
                        .iter()
                        .map(|i| i.page_id.clone())
                        .collect::<Vec<_>>();
                    page_ids.dedup();
                    for page_id in page_ids {
                        if let Some((left, fresh)) = open_units.get_mut(&page_id) {
                            *left -= 1;
                            *fresh |= job_id.is_some();
                            if *left == 0 {
                                let _ = feed.ready.send((page_id, *fresh));
                            }
                        }
                    }
                }
            }
            Err(message) => failures.push(unit_failure(&label, &message)),
        }
    }

    if produced_new && feed.is_none() {
        crate::story_memory::invalidate_source(pool, chapter_id).await?;
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::VisionScene)
            .await;
    }
    failures.sort();
    finish_units(total, &failures)?;

    reconcile_chapter_characters(pool, ws, &series.id, chapter_id).await?;
    let reconciled: HashMap<String, ScenePanelSummary> = std::fs::read_to_string(&scenes_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ScenePanelSummary>>(&raw).ok())
        .map(|list| list.into_iter().map(|s| (s.panel_id.clone(), s)).collect())
        .unwrap_or(scenes);

    Ok(ordered(&reconciled))
}


fn chapter_state_notes(chapter_dir: &std::path::Path) -> serde_json::Value {
    std::fs::read_to_string(chapter_dir.join("ai/continuity_review.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .map(|value| json!({"state_notes": value["state_notes"], "inactive_intervals":value["inactive_intervals"], "uncertainties": value["uncertainties"]}))
        .unwrap_or(serde_json::Value::Null)
}

const MAX_CONTINUITY_SHEETS: usize = 5;

fn bitmap_glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '#' => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '[' => [0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110],
        ']' => [0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110],
        _ => [0; 7],
    }
}

fn draw_bitmap_text(
    canvas: &mut image::RgbImage,
    mut x: u32,
    y: u32,
    text: &str,
    scale: u32,
    color: image::Rgb<u8>,
) -> u32 {
    let scale = scale.max(1);
    let (cw, ch) = canvas.dimensions();
    for ch_val in text.chars() {
        let rows = bitmap_glyph_5x7(ch_val);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits >> (4 - rx)) & 1 == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = x + rx * scale + dx;
                        let py = y + (ry as u32) * scale + dy;
                        if px < cw && py < ch {
                            canvas.put_pixel(px, py, color);
                        }
                    }
                }
            }
        }
        x += 6 * scale;
    }
    x
}

fn render_contact_sheets(
    sheets_dir: &std::path::Path,
    panels: &[(usize, &str, PathBuf)],
) -> Result<Vec<(PathBuf, String, String)>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::{self, FilterType};
    use image::{GenericImageView, Rgb, RgbImage};
    use std::io::Cursor;

    if panels.is_empty() {
        return Ok(Vec::new());
    }

    std::fs::create_dir_all(sheets_dir)?;
    let per_sheet = panels.len().div_ceil(MAX_CONTINUITY_SHEETS).max(1);
    let chunks: Vec<&[(usize, &str, PathBuf)]> = panels.chunks(per_sheet).collect();
    let total_sheets = chunks.len();
    let mut out = Vec::with_capacity(total_sheets);

    for (sheet_idx, chunk) in chunks.iter().enumerate() {
        let cols: usize = if chunk.len() <= 2 {
            chunk.len().max(1)
        } else if chunk.len() <= 6 {
            3
        } else {
            4
        };
        let rows = chunk.len().div_ceil(cols);
        let header_h: u32 = 30;
        let cell_w: u32 = if cols <= 3 { 540 } else { 512 };
        let body_h: u32 = if cols <= 3 { 540 } else { 512 };
        let cell_h: u32 = header_h + body_h;
        let gap: u32 = 10;
        let canvas_w = (cols as u32) * cell_w + ((cols as u32) + 1) * gap;
        let canvas_h = (rows as u32) * cell_h + ((rows as u32) + 1) * gap;
        let mut canvas = RgbImage::from_pixel(canvas_w, canvas_h, Rgb([20, 20, 24]));
        let border = Rgb([72, 76, 90]);
        let header_bg = Rgb([30, 34, 48]);
        let index_fg = Rgb([255, 224, 64]);
        let grid_fg = Rgb([196, 210, 232]);
        let mut cells = Vec::with_capacity(chunk.len());

        for (pos, (scene_idx, panel_id, path)) in chunk.iter().enumerate() {
            let r = pos / cols;
            let c = pos % cols;
            let x0 = gap + (c as u32) * (cell_w + gap);
            let y0 = gap + (r as u32) * (cell_h + gap);

            // Dedicated header strip above each panel so index badges never obscure comic art or bubbles.
            for y in y0..y0 + header_h {
                for x in x0..x0 + cell_w {
                    canvas.put_pixel(x, y, header_bg);
                }
            }
            let idx_label = format!("#{scene_idx}");
            let grid_label = format!("[H{}-C{}]", r + 1, c + 1);
            let next_x = draw_bitmap_text(&mut canvas, x0 + 8, y0 + 5, &idx_label, 3, index_fg);
            draw_bitmap_text(&mut canvas, next_x + 10, y0 + 8, &grid_label, 2, grid_fg);

            // Thin 1px border around cell and divider under header to keep adjacent panels visually distinct.
            for x in x0..x0 + cell_w {
                canvas.put_pixel(x, y0, border);
                canvas.put_pixel(x, y0 + header_h, border);
                canvas.put_pixel(x, y0 + cell_h - 1, border);
            }
            for y in y0..y0 + cell_h {
                canvas.put_pixel(x0, y, border);
                canvas.put_pixel(x0 + cell_w - 1, y, border);
            }

            if let Ok(img) = image::open(path) {
                let (iw, ih) = img.dimensions();
                if iw > 0 && ih > 0 {
                    let inner_w = cell_w.saturating_sub(4).max(1);
                    let inner_h = body_h.saturating_sub(4).max(1);
                    let scale = (inner_w as f32 / iw as f32).min(inner_h as f32 / ih as f32);
                    let nw = ((iw as f32 * scale).round() as u32).max(1).min(inner_w);
                    let nh = ((ih as f32 * scale).round() as u32).max(1).min(inner_h);
                    let resized = img.resize_exact(nw, nh, FilterType::Triangle).to_rgb8();
                    let dx = x0 + (cell_w - nw) / 2;
                    let dy = y0 + header_h + (body_h - nh) / 2;
                    imageops::overlay(&mut canvas, &resized, dx as i64, dy as i64);
                }
            }
            cells.push(format!("#{scene_idx} [H{}-C{}] panel_id={panel_id}", r + 1, c + 1));
        }

        let mut buf = Cursor::new(Vec::new());
        let mut encoder = JpegEncoder::new_with_quality(&mut buf, 90);
        encoder.encode_image(&canvas)?;
        let bytes = buf.into_inner();
        let hash = sha256_hex(&bytes);
        let sheet_path = sheets_dir.join(format!("sheet_{}.jpg", sheet_idx + 1));
        write_atomic(&sheet_path, &bytes)?;
        let legend = format!(
            "Bảng ảnh kiểm chứng {}/{} (lưới {} cột × {} hàng, mỗi ô có nhãn vàng #chỉ_số [H-C] in trực tiếp trên đầu ô): {}",
            sheet_idx + 1,
            total_sheets,
            cols,
            rows,
            cells.join(" | ")
        );
        out.push((sheet_path, hash, legend));
    }

    Ok(out)
}

fn build_continuity_contact_sheets(
    ws: &Workspace,
    chapter_dir: &std::path::Path,
    scenes: &[ScenePanelSummary],
) -> Result<Vec<(PathBuf, String, String)>> {
    let mut panels: Vec<(usize, &str, PathBuf)> = scenes
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_story)
        .filter_map(|(idx, s)| {
            let path = ws
                .root()
                .join("cache/vision_crops")
                .join(format!("{}.jpg", s.panel_id));
            path.is_file().then(|| (idx, s.panel_id.as_str(), path))
        })
        .collect();
    if panels.is_empty() {
        panels = scenes
            .iter()
            .enumerate()
            .filter_map(|(idx, s)| {
                let path = ws
                    .root()
                    .join("cache/vision_crops")
                    .join(format!("{}.jpg", s.panel_id));
                path.is_file().then(|| (idx, s.panel_id.as_str(), path))
            })
            .collect();
    }
    let sheets_dir = chapter_dir.join("ai/continuity_sheets");
    render_contact_sheets(&sheets_dir, &panels)
}

/// A focused second pass sees the whole chapter before speaker labels become
/// translations. It edits identities only, preserving dialogue and panel order.
async fn review_chapter_continuity(
    pool: &SqlitePool, ws: &Workspace, engine: &JobEngine, chapter_id: &str,
) -> Result<()> {
    use crate::ai::continuity::{self, ChapterReview};
    let chapter = get_chapter_by_id(pool, chapter_id).await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương."))?;
    let series = get_series_by_id(pool, &chapter.series_id).await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện."))?;
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let scenes_path = chapter_dir.join("ai/scenes.json");
    let scenes: Vec<ScenePanelSummary> = std::fs::read_to_string(&scenes_path)
        .ok().and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
    if scenes.is_empty() { return Ok(()); }
    let plot = crate::story_memory::novel_plot(pool, chapter_id).await?;
    let settings = load_settings(pool).await?;
    let review_key = if settings.task_profiles.contains_key("continuity_review") {
        "continuity_review"
    } else {
        "script"
    };
    let profile = require_profile(&settings.task_profiles, review_key)?;
    let review_tokens = profile.max_output_tokens.unwrap_or(MAX_OUTPUT_TOKENS);
    let review_temperature = if review_key == "script" { 0.1 } else { profile.temperature };
    // Keep existing chapter fingerprints when the review still uses the original defaults.
    let review_version = if review_temperature == 0.1 && review_tokens == MAX_OUTPUT_TOKENS {
        "continuity-review.v5".to_owned()
    } else {
        format!("continuity-review.v5/{review_temperature}/{review_tokens}")
    };
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;
    let bible = crate::ai::character_guard::CharacterBible::load(pool, &series.id, chapter_id).await?;
    let mut hints = vec![plot.clone()];
    for scene in &scenes {
        hints.extend(scene.characters.clone());
        hints.extend(scene.dialogues.iter().filter_map(|d| d.speaker.clone()));
    }
    let cast = bible.active_cast_dossier(&hints, true);
    let memory = crate::story_memory::retrieve_context(pool, &series.id, chapter_id, &hints.join(" ")).await?;
    let review_memory = json!({
        "rolling_summary": memory["rolling_summary"],
        "recent_chapters": memory["recent_chapters"],
        "events": memory["events"],
        "open_threads": memory["open_threads"],
        "relationships": memory["relationships"],
        "characters": memory["characters"],
        "glossary": memory["glossary"],
    });
    let prompt = include_str!("../../../../resources/prompts/continuity_review.v1.md");

    let ws_clone = ws.clone();
    let dir_clone = chapter_dir.clone();
    let scenes_clone = scenes.clone();
    let sheets = tokio::task::spawn_blocking(move || {
        build_continuity_contact_sheets(&ws_clone, &dir_clone, &scenes_clone)
    })
    .await
    .map_err(|e| anyhow!(e.to_string()))??;

    let indexed_scenes: Vec<serde_json::Value> = scenes
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_story)
        .map(|(idx, s)| {
            json!({
                "panel_index": idx,
                "panel_id": s.panel_id,
                "scene_summary": s.scene_summary,
                "characters": s.characters,
                "emotion": s.emotion,
                "dialogues": s.dialogues,
            })
        })
        .collect();

    let mut parts = vec![ContentPart {
        text: Some(json!({
            "novel_reference": plot,
            "story_memory": review_memory,
            "cast": cast,
            "scenes": indexed_scenes,
        }).to_string()),
        image_path: None,
    }];
    let mut image_ids = Vec::with_capacity(sheets.len());
    for (sheet_path, hash, legend) in sheets {
        image_ids.push((
            sheet_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string(),
            hash,
        ));
        parts.push(ContentPart { text: Some(legend), image_path: None });
        parts.push(ContentPart { text: None, image_path: Some(sheet_path) });
    }
    let source_hash = sha256_hex(serde_json::to_string(&scenes)?.as_bytes());
    let characters = list_characters(pool, &series.id).await?;
    let review_fingerprint = sha256_hex(json!({
        "version":review_version,
        "prompt":prompt,"model":profile.model,"provider":provider.cache_identity(),
        "reference":plot,"story_memory":review_memory,"images":image_ids,
        "profiles":crate::project::manual_ai_characters(&characters)
    }).to_string().as_bytes());
    let cache_path = chapter_dir.join("ai/continuity_review.applied.json");
    let applied = std::fs::read_to_string(&cache_path).ok()
        .and_then(|raw|serde_json::from_str::<serde_json::Value>(&raw).ok());
    if applied.as_ref().is_some_and(|cached|
        cached["fingerprint"].as_str()==Some(review_fingerprint.as_str())
        && cached["output_hash"].as_str()==Some(source_hash.as_str()))
    {
        return Ok(());
    }
    let identity = sha256_hex(json!({
        "version":review_version, "prompt":prompt,"model":profile.model,
        "provider":provider.cache_identity(),"input":parts[0].text,"images":image_ids
    }).to_string().as_bytes());
    let request = UnifiedRequest {
        model:profile.model.clone(),system:prompt.into(),
        messages:vec![ChatMessage {role:"user".into(),parts}],
        json_schema:Some(json!({
            "type":"object","properties":{
                "visual_identities":{"type":"array","maxItems":24,"items":{"type":"object","properties":{
                    "character":{"type":"string"},
                    "visual_traits":{"type":"string"},
                    "panel_indices":{"type":"array","items":{"type":"integer","minimum":0}}
                },"required":["character","visual_traits","panel_indices"]}},
                "state_notes":{"type":"string","maxLength":3500},
                "inactive_intervals":{"type":"array","items":{"type":"object","properties":{
                    "character":{"type":"string"},"from_panel_id":{"type":"string"},
                    "to_panel_id":{"type":["string","null"]},"evidence":{"type":"string"}
                },"required":["character","from_panel_id","to_panel_id","evidence"]}},
                "corrections":{"type":"array","items":{"type":"object","properties":{
                    "panel_id":{"type":"string"},"scene_summary":{"type":"string"},
                    "characters":{"type":"array","items":{"type":"string"}},
                    "speakers":{"type":"array","items":{"type":"object","properties":{
                        "dialogue_index":{"type":"integer","minimum":0},"speaker":{"type":["string","null"]}
                    },"required":["dialogue_index","speaker"]}},
                    "reason":{"type":"string"}
                },"required":["panel_id","scene_summary","characters","speakers","reason"]}},
                "uncertainties":{"type":"array","maxItems":32,"items":{"type":"string"}}
            },"required":["visual_identities","state_notes","inactive_intervals","corrections","uncertainties"]
        })),
        temperature:Some(review_temperature),max_tokens:Some(review_tokens),
        handoff_key:Some(format!("continuity_review_{}", &identity[..12])),
    };
    let outcome = run_unit(engine,&settings.budgets,chapter_id,PipelineStep::VisionScene,
        "chapter_continuity",&identity,None,RunMode::MissingOnly,|job_id| {
        let request=request.clone();
        let provider=&provider;let bible=&bible;let scenes=&scenes;
        async move {
            let recorder=RecordingProvider {inner:provider,pool,job_id:&job_id,prompt_version:"continuity_review.v1"};
            let last_parsed = std::sync::Mutex::new(None::<ChapterReview>);
            let res = generate_validated_json_with_check::<ChapterReview,_>(
                &recorder,request,|r| {
                    *last_parsed.lock().unwrap() = Some(r.clone());
                    continuity::apply(bible,scenes,r).map(|_| ()).map_err(|e| e.to_string())
                }
            ).await;
            let review = match res {
                Ok((review, _)) => review,
                Err(err) if err.downcast_ref::<InvalidOutput>().is_some() => {
                    if let Some(mut fallback) = last_parsed.lock().unwrap().take() {
                        match continuity::sanitize_and_apply(bible, scenes, &mut fallback) {
                            Ok(_) => {
                                tracing::warn!(%chapter_id, %err, "Khôi phục kết quả đối chiếu liên tục sau khi làm sạch các mục mâu thuẫn");
                                fallback
                            }
                            Err(clean_err) => return Err(JobError::Permanent(clean_err.to_string())),
                        }
                    } else {
                        tracing::warn!(%chapter_id, %err, "Bỏ qua đối chiếu liên tục do AI trả sai khuôn JSON hai lần; giữ nguyên kết quả đọc ảnh gốc");
                        ChapterReview {
                            visual_identities: Vec::new(),
                            state_notes: String::new(),
                            inactive_intervals: Vec::new(),
                            corrections: Vec::new(),
                            uncertainties: vec![format!("Bỏ qua đối chiếu tự động do lỗi định dạng phản hồi: {err}")],
                        }
                    }
                }
                Err(err) => return Err(classify_llm_error(err)),
            };
            serde_json::to_string(&review).map_err(|e| JobError::Permanent(e.to_string()))
        }
    }).await.map_err(anyhow::Error::msg)?;
    let mut review: ChapterReview=serde_json::from_str(&outcome.json)?;
    let corrected=match continuity::apply(&bible,&scenes,&review) {
        Ok(c) => c,
        Err(_) => continuity::sanitize_and_apply(&bible,&scenes,&mut review)?,
    };
    let regions=list_chapter_text_regions(pool,chapter_id).await?;
    let mut tx=pool.begin().await?;
    for patch in &review.corrections {
        let Some(scene) = scenes.iter().find(|s| s.panel_id == patch.panel_id) else {
            continue;
        };
        for speaker in &patch.speakers {
            let Some(dialogue) = scene.dialogues.get(speaker.dialogue_index) else {
                continue;
            };
            let matching:Vec<_>=regions.iter().filter(|r|
                !r.delivery_edited && r.panel_id.as_deref()==Some(scene.panel_id.as_str())
                && (dialogue.region_id.as_deref()==Some(r.id.as_str())
                    || crate::ai::character_guard::normalize_name(&dialogue.text_original)
                        ==crate::ai::character_guard::normalize_name(&r.src_text))
            ).collect();
            if matching.len()!=1 { continue; }
            let target=speaker.speaker.as_deref().and_then(|s|bible.resolve_name(s)).and_then(|c|c.id.as_deref());
            if speaker.speaker.is_some() && target.is_none() { continue; }
            sqlx::query("UPDATE text_regions SET speaker_id=? WHERE id=? AND delivery_edited=0 AND speaker_id IS NOT ?")
                .bind(target).bind(&matching[0].id).bind(target).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    write_atomic(&scenes_path,serde_json::to_string_pretty(&corrected)?.as_bytes())?;
    write_atomic(&chapter_dir.join("ai/continuity_review.json"),outcome.json.as_bytes())?;
    write_atomic(&cache_path, json!({
        "fingerprint":review_fingerprint,"input_hash":source_hash,
        "output_hash":sha256_hex(serde_json::to_string(&corrected)?.as_bytes())
    }).to_string().as_bytes())?;
    if !review.corrections.is_empty() {
        let _=engine.mark_downstream_stale(chapter_id,PipelineStep::VisionScene).await;
    }
    tracing::info!(%chapter_id, corrections=review.corrections.len(), uncertainties=?review.uncertainties,
        "Đã đối chiếu danh tính và trạng thái xuyên suốt chương");
    Ok(())
}

/// Step 6: Translates unedited dialogue lines using series glossary & character context.
/// Sends one page per request and saves each page as soon as it returns.
pub async fn run_translate_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
) -> Result<Vec<TextRegionRecord>> {
    translate_chapter(pool, ws, engine, chapter_id, mode, None).await
}

/// Runs AI Vision, full-chapter continuity review, and full-chapter translation sequentially so
/// every series (with or without a novel reference) receives complete cross-panel character names,
/// physical-state checks, `adjacent_scenes`, and consistent chapter-wide dialogue translations.
pub async fn run_vision_translate_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
) -> Result<Vec<TextRegionRecord>> {
    vision_chapter(pool, ws, engine, chapter_id, mode, None).await?;
    review_chapter_continuity(pool, ws, engine, chapter_id).await?;
    translate_chapter(pool, ws, engine, chapter_id, mode, None).await
}

/// Translation of a small ready batch, made while Vision is still running.
struct OnePage<'a> {
    page_ids: Vec<String>,
    fresh: bool,
    apply: &'a Mutex<()>,
    changed: &'a AtomicBool,
}

async fn save_translation_file(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    regions: &[TextRegionRecord],
) -> Result<()> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
    let translated: Vec<TranslateItem> = regions
        .iter()
        .filter(|r| !r.translation.trim().is_empty())
        .map(|r| TranslateItem {
            region_id: r.id.clone(),
            translation: r.translation.clone(),
            speaker: r.speaker_id.clone(),
            emotion: r.emotion.clone(),
            text_kind: r.text_kind.clone(),
        })
        .collect();
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    write_atomic(
        &chapter_dir.join("ai").join("translation.json"),
        serde_json::to_string_pretty(&translated)?.as_bytes(),
    )
}

async fn translate_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
    only: Option<OnePage<'_>>,
) -> Result<Vec<TextRegionRecord>> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "translate")?;
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let story = crate::story::load_story_material(pool, ws, chapter_id).await?;
    let pages = story.pages;
    let regions = story.regions;
    let bible =
        crate::ai::character_guard::CharacterBible::load(pool, &series.id, chapter_id).await?;
    let speaker_names = build_speaker_names(&list_characters(pool, &series.id).await?);
    let memory_hints = crate::story_memory::chapter_hints(pool, ws, chapter_id).await?;
    let continuity =
        crate::story_memory::prompt_context(pool, &series, chapter_id, &memory_hints).await?;
    let cache_context = crate::story_memory::cache_context(pool, &series, chapter_id).await?;
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let scenes: Vec<ScenePanelSummary> =
        std::fs::read_to_string(chapter_dir.join("ai/scenes.json"))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
    let mut continuity = continuity;
    continuity["chapter_state"] = chapter_state_notes(&chapter_dir);
    let chapter_confirmed_cast = bible.chapter_confirmed_cast(&scenes, &regions, true);
    let chapter_confirmed_refs = bible.chapter_confirmed_refs(&scenes, &regions);
    // While Vision runs, pages keep dropping out of the story, so a single page is numbered
    // by its place in the whole chapter to keep its job key stable.
    let all_pages = match &only {
        Some(_) => list_pages(pool, chapter_id, ws.root()).await?,
        None => Vec::new(),
    };
    let page_lines: Vec<(usize, Vec<TextRegionRecord>)> = pages
        .iter()
        .enumerate()
        .filter(|(_, page)| {
            only.as_ref()
                .is_none_or(|one| one.page_ids.contains(&page.id))
        })
        .map(|(pos, page)| {
            let pos = all_pages
                .iter()
                .position(|p| p.id == page.id)
                .unwrap_or(pos);
            let lines = regions
                .iter()
                .filter(|r| {
                    r.page_id == page.id
                        && (!r.edited || !r.delivery_edited)
                        && !r.src_text.trim().is_empty()
                        && (r.edited
                            || !r.translation.trim().is_empty()
                            || !is_ocr_noise(&r.src_text))
                })
                .cloned()
                .collect();
            (pos + 1, lines)
        })
        .collect();
    let translate_limits = if crate::ai::handoff::is_active() {
        (HANDOFF_TRANSLATE_LINES_PER_REQUEST, 5)
    } else {
        (TRANSLATE_LINES_PER_REQUEST, 4)
    };
    let units = page_units(page_lines, translate_limits.0);
    if units.is_empty() && only.is_some() {
        return Ok(Vec::new());
    }
    if units.is_empty() {
        crate::story_memory::update_after_translation(pool, ws, engine, chapter_id).await?;
        return Ok(regions);
    }

    let prompt = load_prompt("translate");
    let system = system_prompt(
        &prompt.text,
        &series.project_settings.language,
        WritingTask::Translation,
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "translations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "region_id": { "type": "string" },
                        "translation": { "type": "string" },
                        "speaker": { "type": ["string", "null"] },
                        "emotion": { "type": "string", "minLength": 1 },
                        "text_kind": { "type": "string", "enum": ["dialogue", "narration", "sfx"] }
                    },
                    "required": ["region_id", "translation", "speaker", "emotion", "text_kind"]
                }
            }
        },
        "required": ["translations"]
    });
    let payload = |lines: &[TextRegionRecord], for_cache: bool| -> String {
        let page_ids = lines.iter().map(|r| &r.page_id).collect::<Vec<_>>();
        let panel_ids = lines
            .iter()
            .filter_map(|r| r.panel_id.as_ref())
            .collect::<Vec<_>>();
        let min_page_pos = pages
            .iter()
            .position(|p| page_ids.contains(&&p.id));
        let prev_page_id = min_page_pos
            .and_then(|pos| pos.checked_sub(1))
            .map(|prev| &pages[prev].id);
        let mut nearby: Vec<serde_json::Value> = Vec::new();
        if !for_cache
            && let Some(prev_id) = prev_page_id
        {
            let prev_lines: Vec<&TextRegionRecord> = regions
                .iter()
                .filter(|r| &r.page_id == prev_id && !r.src_text.trim().is_empty())
                .collect();
            for r in prev_lines.iter().rev().take(4).rev() {
                // When translating pages in parallel, fall back to Vision's draft Vietnamese
                // dialogue + speaker from `scenes` so page boundaries always have full VI context.
                let vision_draft = scenes
                    .iter()
                    .filter(|s| r.panel_id.as_deref() == Some(s.panel_id.as_str()) || s.panel_id == *prev_id)
                    .flat_map(|s| s.dialogues.iter())
                    .find(|d| {
                        d.region_id.as_deref() == Some(r.id.as_str())
                            || d.text_original.trim() == r.src_text.trim()
                    });
                let eff_translation = if !r.translation.trim().is_empty() {
                    Some(r.translation.as_str())
                } else {
                    vision_draft
                        .map(|d| d.text_vi.as_str())
                        .filter(|t| !t.trim().is_empty())
                };
                let eff_speaker_id = r
                    .speaker_id
                    .as_deref()
                    .or_else(|| vision_draft.and_then(|d| d.speaker.as_deref()));
                let speaker_name = eff_speaker_id
                    .and_then(|id| speaker_names.get(id).cloned().or_else(|| Some(id.to_string())));
                let eff_emotion = if !r.emotion.trim().is_empty() {
                    Some(r.emotion.as_str())
                } else {
                    vision_draft
                        .map(|d| d.emotion.as_str())
                        .filter(|e| !e.trim().is_empty())
                };
                nearby.push(json!({
                    "region_id": r.id,
                    "source": r.src_text,
                    "translation": eff_translation,
                    "speaker_id": eff_speaker_id,
                    "speaker_name": speaker_name,
                    "emotion": eff_emotion,
                    "previous_page": true
                }));
            }
        }
        nearby.extend(
            regions
                .iter()
                .filter(|r| page_ids.contains(&&r.page_id))
                .map(|r| {
                    json!({
                        "region_id": r.id,
                        "source": r.src_text,
                        "speaker_id": r.delivery_edited.then_some(&r.speaker_id),
                        "emotion": r.delivery_edited.then_some(&r.emotion)
                    })
                }),
        );
        let batch_scenes: Vec<serde_json::Value> = scenes
            .iter()
            .filter(|s| panel_ids.contains(&&s.panel_id) || page_ids.contains(&&s.panel_id))
            .map(|s| lean_scene(s, &speaker_names))
            .collect();
        let mut adjacent_scenes = Vec::new();
        if only.is_none() {
            let targets = |s: &ScenePanelSummary| panel_ids.contains(&&s.panel_id) || page_ids.contains(&&s.panel_id);
            if let (Some(first), Some(last)) = (scenes.iter().position(targets), scenes.iter().rposition(targets)) {
                for (side, window) in [
                    ("before", &scenes[first.saturating_sub(3)..first]),
                    ("after", &scenes[last+1..(last+3).min(scenes.len())]),
                ] {
                    for scene in window {
                        adjacent_scenes.push(json!({"side":side,"scene":lean_scene(scene, &speaker_names)}));
                    }
                }
            }
        }
        if for_cache {
            let cache_continuity = cache_context.clone();
            return json!({
                "project": crate::project::ai_context(&series),
                "continuity": cache_continuity,
                "continuity_notes": &continuity["chapter_state"],
                "scenes": batch_scenes, "adjacent_scenes": adjacent_scenes,
                "nearby_dialogues": nearby,
                "items": lines
                    .iter()
                    .map(|r| json!({ "region_id": r.id, "src_text": r.src_text, "panel_id": r.panel_id,
                        "translation_edited": r.edited, "current_translation": r.edited.then_some(&r.translation),
                        "delivery_edited": r.delivery_edited,
                        "speaker_id": r.delivery_edited.then_some(&r.speaker_id), "emotion": r.delivery_edited.then_some(&r.emotion), "text_kind": r.delivery_edited.then_some(&r.text_kind) }))
                    .collect::<Vec<_>>()
            })
            .to_string();
        }
        let mut batch_hints = Vec::new();
        for s in scenes
            .iter()
            .filter(|s| panel_ids.contains(&&s.panel_id) || page_ids.contains(&&s.panel_id))
        {
            batch_hints.push(s.scene_summary.clone());
            batch_hints.extend(s.characters.clone());
        }
        for r in lines {
            batch_hints.push(r.src_text.clone());
            if !r.translation.trim().is_empty() {
                batch_hints.push(r.translation.clone());
            }
            if let Some(sid) = &r.speaker_id {
                batch_hints.push(sid.clone());
                if let Some(name) = speaker_names.get(sid) {
                    batch_hints.push(name.clone());
                }
            }
        }
        for n in &nearby {
            batch_hints.push(n.to_string());
        }
        let active_cast_dossier = bible.active_cast_dossier(&batch_hints, true);
        json!({
            "project": crate::project::ai_context(&series),
            "continuity": &continuity,
            "continuity_notes": &continuity["chapter_state"],
            "active_cast_dossier": active_cast_dossier,
            "chapter_confirmed_characters": &chapter_confirmed_cast,
            "scenes": batch_scenes, "adjacent_scenes": adjacent_scenes,
            "nearby_dialogues": nearby,
            "items": lines
                .iter()
                .map(|r| json!({ "region_id": r.id, "src_text": r.src_text, "panel_id": r.panel_id,
                    "translation_edited": r.edited, "current_translation": r.edited.then_some(&r.translation),
                    "delivery_edited": r.delivery_edited,
                    "speaker_id": r.delivery_edited.then_some(&r.speaker_id), "emotion": r.delivery_edited.then_some(&r.emotion), "text_kind": r.delivery_edited.then_some(&r.text_kind) }))
                .collect::<Vec<_>>()
        })
        .to_string()
    };

    let hash = |u: &PageUnit<TextRegionRecord>| {
        let hash = sha256_hex(
            format!(
                "{}|{}|{}|{}|{}|{}",
                provider.cache_identity(),
                profile.model,
                profile.temperature,
                system,
                "See continuity context",
                payload(&u.items, true)
            )
            .as_bytes(),
        );
        hash
    };
    let translation_mode = if only.as_ref().is_some_and(|one| one.fresh) {
        RunMode::All
    } else {
        mode
    };
    let (units, keys, reused) = prepare_units(
        engine,
        chapter_id,
        PipelineStep::Translate,
        translation_mode,
        units,
        translate_limits,
        hash,
    )
    .await?;

    let mut jobs = Vec::with_capacity(units.len());
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
        let (schema, payload, budgets) = (&schema, &payload, &settings.budgets);
        let (system, bible, chapter_confirmed_refs) =
            (&system, &bible, &chapter_confirmed_refs);
        jobs.push(async move {
            let task = move |job_id: String| async move {
                let recorder = RecordingProvider {
                    inner: provider,
                    pool,
                    job_id: &job_id,
                    prompt_version: &prompt.version,
                };
                let outputs = generate_split_checked::<TextRegionRecord, TranslateBatchOutput>(
                    &recorder,
                    unit.items.clone(),
                    |chunk, _done| {
                        let chunk_sig = sha256_hex(
                            chunk
                                .iter()
                                .map(|r| r.id.as_str())
                                .collect::<Vec<_>>()
                                .join("|")
                                .as_bytes(),
                        );
                        UnifiedRequest {
                            model: profile.model.clone(),
                            system: system.clone(),
                            messages: vec![ChatMessage {
                                role: "user".into(),
                                parts: vec![ContentPart {
                                    text: Some(format!(
                                        "Bộ truyện: {}\nDịch đúng {} câu trong `items` sang tiếng Việt. Mảng `translations` phải có đúng {} phần tử, mỗi region_id trong `items` xuất hiện một lần. Dữ liệu (JSON):\n{}",
                                        series.name,
                                        chunk.len(),
                                        chunk.len(),
                                        payload(chunk, false)
                                    )),
                                    image_path: None,
                                }],
                            }],
                            json_schema: Some(schema.clone()),
                            temperature: Some(profile.temperature),
                            max_tokens: Some(MAX_OUTPUT_TOKENS),
                            handoff_key: Some(format!(
                                "translate_{key}_{}_{}",
                                &input_hash[..8],
                                &chunk_sig[..6]
                            )),
                        }
                    },
                    |chunk, output| {
                        chunk
                            .iter()
                            .filter(|r| !output.translations.iter().any(|t| is_usable(r, t)))
                            .cloned()
                            .collect()
                    },
                    |chunk, output| {
                        for t in &output.translations {
                            if t.text_kind == "sfx" {
                                continue;
                            }
                            let is_edited = chunk.iter().any(|r| r.id == t.region_id && r.edited);
                            if !is_edited {
                                validate_vietnamese_text(&t.translation)?;
                            }
                        }
                        crate::ai::character_guard::validate_translate_characters(
                            bible,
                            chunk,
                            &output.translations,
                            chapter_confirmed_refs,
                        )
                    },
                )
                .await
                .map_err(classify_llm_error)?;

                // A line that was asked again has several answers: a usable one wins, and one
                // without text is dropped. Other faults are kept, to be reported when saving.
                let answers: Vec<TranslateItem> =
                    outputs.into_iter().flat_map(|o| o.translations).collect();
                let result: Vec<TranslateItem> = unit
                    .items
                    .iter()
                    .filter_map(|r| {
                        let mut mine = answers.iter().rev().filter(|t| t.region_id == r.id);
                        mine.clone()
                            .find(|t| is_usable(r, t))
                            .or_else(|| mine.find(|t| has_text(r, t)))
                            .cloned()
                    })
                    .collect();
                serde_json::to_string(&result).map_err(|e| JobError::Permanent(e.to_string()))
            };
            let outcome = run_unit(
                engine,
                budgets,
                chapter_id,
                PipelineStep::Translate,
                key,
                input_hash,
                reused,
                translation_mode,
            task,
            )
            .await;
            (unit, unit.label(), unit.key(), outcome)
        });
    }

    let total = jobs.len();
    let mut stream = stream::iter(jobs).buffer_unordered(crate::models::MAX_CONCURRENCY);
    let mut done = 0usize;
    let mut produced_new = false;
    let mut failures = Vec::new();
    while let Some((unit, label, key, outcome)) = stream.next().await {
        match outcome {
            Ok(out) => {
                produced_new |= out.job_id.is_some();
                let rows: Vec<TranslateItem> = match serde_json::from_str(&out.json) {
                    Ok(rows) => rows,
                    Err(error) => {
                        failures.push(unit_failure(&label, &error.to_string()));
                        continue;
                    }
                };
                let rows = rows
                    .into_iter()
                    .filter(|t| unit.items.iter().any(|r| is_usable(r, t)))
                    .collect::<Vec<_>>();
                let complete = unit
                    .items
                    .iter()
                    .all(|r| rows.iter().any(|t| is_usable(r, t)));
                let applied = {
                    let _writing = match &only {
                        Some(one) => Some(one.apply.lock().await),
                        None => None,
                    };
                    apply_ai_translations(pool, chapter_id, &rows).await
                };
                if let Err(error) = applied {
                    failures.push(unit_failure(&label, &error.to_string()));
                    continue;
                }
                if !complete {
                    let reason = "AI chưa dịch/phân tích đủ các câu; phần hợp lệ đã lưu. Bấm Dịch phần thiếu để làm tiếp.";
                    if let Some((_, hash)) = keys.iter().find(|(k, _)| k == &key) {
                        engine
                            .reject_cached_output(
                                chapter_id,
                                PipelineStep::Translate,
                                &key,
                                hash,
                                reason,
                            )
                            .await?;
                    }
                    failures.push(unit_failure(&label, reason));
                    continue;
                }
                done += 1;
                // Counts of a single page would only confuse; its job events still arrive.
                if only.is_none() {
                    report_progress(
                        engine,
                        chapter_id,
                        PipelineStep::Translate,
                        &key,
                        out.job_id.as_deref(),
                        done,
                        total,
                    );
                }
            }
            Err(message) => failures.push(unit_failure(&label, &message)),
        }
    }

    if let Some(one) = &only {
        // The chapter-wide follow-up happens once, after every page.
        if produced_new {
            one.changed.store(true, Ordering::Relaxed);
        }
        failures.sort();
        finish_units(total, &failures)?;
        return Ok(Vec::new());
    }

    if produced_new {
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::Translate)
            .await;
    }
    failures.sort();
    finish_units(total, &failures)?;

    reconcile_chapter_characters(pool, ws, &series.id, chapter_id).await?;
    let updated = list_chapter_text_regions(pool, chapter_id).await?;
    save_translation_file(pool, ws, chapter_id, &updated).await?;
    crate::story_memory::update_after_translation(pool, ws, engine, chapter_id).await?;
    Ok(updated)
}

/// Step 7: Generates Vietnamese narration script segments + chapter continuity summary.
/// Writes a few adjacent pages per request, preserving reading order and completed checkpoints.
pub async fn run_generate_script_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    target_minutes: f32,
    mode: RunMode,
) -> Result<Vec<ScriptSegmentRecord>> {
    run_generate_script_confirmed(pool, ws, engine, chapter_id, target_minutes, mode, false).await
}

pub async fn run_generate_script_confirmed(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    target_minutes: f32,
    mode: RunMode,
    confirm_mode_change: bool,
) -> Result<Vec<ScriptSegmentRecord>> {
    run_generate_script_configured(
        pool,
        ws,
        engine,
        chapter_id,
        target_minutes,
        mode,
        confirm_mode_change,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_generate_script_configured(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    target_minutes: f32,
    mode: RunMode,
    confirm_mode_change: bool,
    speech_config: Option<&crate::models::TtsConfig>,
) -> Result<Vec<ScriptSegmentRecord>> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương."))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện."))?;
    let audio_mode = chapter.audio_mode.unwrap_or(series.audio_mode);
    let existing = list_script_segments(pool, chapter_id).await?;
    let mode_changed = chapter.script_audio_mode != audio_mode;
    if crate::project::script_replacement_needs_confirmation(&chapter, audio_mode, &existing)
        && !confirm_mode_change
    {
        return Err(anyhow!(
            "Chế độ audio hoặc phần nội dung giữ/bỏ đã thay đổi. Cần xác nhận tạo lại kịch bản và audio, kể cả các đoạn sửa tay."
        ));
    }
    if !crate::story_memory::novel_plot(pool, chapter_id).await?.is_empty() {
        review_chapter_continuity(pool, ws, engine, chapter_id).await?;
        if crate::story_memory::list_memories(pool, &series.id).await?.iter()
            .any(|m|m.chapter_id==chapter_id && m.stale)
        {
            crate::story_memory::update_after_translation(pool,ws,engine,chapter_id).await?;
        }
    }
    let chapter = get_chapter_by_id(pool, chapter_id).await?
        .ok_or_else(||anyhow!("Không tìm thấy chương."))?;
    let selection_changed = chapter.story_revision != chapter.script_story_revision;
    let story = crate::story::load_story_material(pool, ws, chapter_id).await?;
    if story.pages.is_empty() {
        return Err(anyhow!(
            "Không còn khung nội dung nào sau khi AI lọc. Hãy giữ lại khung cần dùng ở Bước 2."
        ));
    }
    let direct_opening = story.decisions.iter().any(|d| d.excluded);
    if audio_mode == AudioMode::Dubbing {
        let pages = story.pages;
        let panels = story.panels;
        let panel_ids = pages
            .iter()
            .flat_map(|page| {
                let ids = panels
                    .iter()
                    .filter(|p| p.page_id == page.id)
                    .map(|p| p.id.clone())
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    vec![page.id.clone()]
                } else {
                    ids
                }
            })
            .collect::<Vec<_>>();
        let regions = story.regions;
        let rows = crate::project::dubbing_rows(&regions, &panel_ids)?;
        let result = save_generated_script(
            pool,
            chapter_id,
            &panel_ids,
            &panel_ids,
            &rows,
            mode_changed || selection_changed,
        )
        .await?;
        crate::story::mark_script_selection(pool, chapter_id, "dubbing", chapter.story_revision)
            .await?;
        let dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
        write_atomic(
            &dir.join("ai/script.json"),
            serde_json::to_string_pretty(&result)?.as_bytes(),
        )?;
        engine
            .mark_downstream_stale(chapter_id, PipelineStep::Script)
            .await?;
        return Ok(result);
    }
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "script")?;
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;
    let fallback_profile = settings.fallback_profile("script");
    let fallback_provider = tokio::sync::OnceCell::<HttpLlmProvider>::new();

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let scenes: Vec<ScenePanelSummary> =
        std::fs::read_to_string(chapter_dir.join("ai").join("scenes.json"))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
    let pages = story.pages;
    let regions = story.regions;
    let panels = story.panels;
    let characters = list_characters(pool, &series.id).await?;
    let bible =
        crate::ai::character_guard::CharacterBible::load(pool, &series.id, chapter_id).await?;
    let speaker_names = build_speaker_names(&characters);
    let memory_hints = crate::story_memory::chapter_hints(pool, ws, chapter_id).await?;
    let continuity =
        crate::story_memory::prompt_context(pool, &series, chapter_id, &memory_hints).await?;
    let mut script_continuity = continuity.clone();
    let state_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    script_continuity["chapter_state"] = chapter_state_notes(&state_dir);
    let state_review = std::fs::read_to_string(state_dir.join("ai/continuity_review.json"))
        .ok().and_then(|raw| serde_json::from_str::<crate::ai::continuity::ChapterReview>(&raw).ok());
    if let Some(arr) = script_continuity["characters"].as_array_mut() {
        for item in arr {
            if let Some(obj) = item.as_object_mut() {
                obj.remove("id");
                if let Some(pronouns) = obj.get_mut("pronouns").and_then(|v| v.as_array_mut()) {
                    for p in pronouns {
                        if let Some(p_obj) = p.as_object_mut() {
                            p_obj.remove("target_id");
                        }
                    }
                }
            }
        }
    }
    let chapter_confirmed_cast = bible.chapter_confirmed_cast(&scenes, &regions, false);
    let chapter_confirmed_refs = bible.chapter_confirmed_refs(&scenes, &regions);

    // Include split panels per page, or whole-page ID for any unsplit page
    let page_panel_ids: Vec<(usize, Vec<String>)> = pages
        .iter()
        .enumerate()
        .map(|(pos, page)| {
            let mut ids: Vec<String> = panels
                .iter()
                .filter(|p| p.page_id == page.id)
                .map(|p| p.id.clone())
                .collect();
            if ids.is_empty() {
                ids.push(page.id.clone());
            }
            (pos + 1, ids)
        })
        .collect();
    let chapter_panel_ids: Vec<String> = page_panel_ids
        .iter()
        .flat_map(|(_, ids)| ids.clone())
        .collect();
    let script_max = if crate::ai::handoff::is_active() {
        HANDOFF_SCRIPT_PANELS_PER_REQUEST
    } else {
        SCRIPT_PANELS_PER_REQUEST
    };
    let units = page_units(page_panel_ids, script_max);
    if units.is_empty() {
        return Err(anyhow!("Chương chưa có trang ảnh nào."));
    }

    crate::db::set_chapter_target_minutes(pool, chapter_id, target_minutes).await?;

    // Context budget guard: keep glossary intact, trim older summaries first if large
    let prev_text = script_continuity["story_memory"].to_string();
    let characters_json = script_continuity.to_string();
    // Vietnamese whitespace words are mostly syllables; estimate from real voice samples
    // when available, otherwise use a natural 260 syllables/minute before speed adjustment.
    let speech_config = speech_config.unwrap_or(&series.project_settings.tts);
    let budget_identity = sha256_hex(
        json!({"minutes": target_minutes, "tts": speech_config, "story": chapter.story_revision})
            .to_string()
            .as_bytes(),
    );
    let budget_path = chapter_dir.join("ai/narration_budget.json");
    let stored_budget = if mode == RunMode::All {
        None
    } else {
        std::fs::read_to_string(&budget_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .filter(|value| value["identity"].as_str() == Some(budget_identity.as_str()))
            .and_then(|value| value["words"].as_u64())
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    let total_words = match stored_budget {
        Some(words) => words,
        None => {
            let words = narration_word_budget(pool, speech_config, target_minutes).await?;
            write_atomic(
                &budget_path,
                json!({"identity": budget_identity, "words": words})
                    .to_string()
                    .as_bytes(),
            )?;
            words
        }
    };

    let prompt = load_prompt("script");
    let system = system_prompt(
        &prompt.text,
        &series.project_settings.language,
        WritingTask::Narration,
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "chapter_summary": { "type": "string" },
            "segments": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "panel_ids": { "type": "array", "items": { "type": "string" } },
                        "emotion": { "type": "string" }
                    },
                    "required": ["text", "panel_ids", "emotion"]
                }
            }
        },
        "required": ["chapter_summary", "segments"]
    });

    // Scenes and dialogue belonging to one batch of panels.
    let material = |page_no: usize,
                    end_page_no: usize,
                    part: usize,
                    ids: &[String]|
     -> (
        Vec<serde_json::Value>,
        Vec<(Option<String>, serde_json::Value)>,
    ) {
        let unit_scenes = scenes
            .iter()
            .filter(|s| ids.contains(&s.panel_id))
            .map(|s| {
                if regions.is_empty() {
                    let mut resolved = s.clone();
                    resolved.characters = resolve_scene_characters(&s.characters, &speaker_names);
                    json!(resolved)
                } else {
                    lean_scene(s, &speaker_names)
                }
            })
            .collect();
        let mut lines = Vec::new();
        for page in &pages[page_no - 1..end_page_no] {
            let page_panels = panels
                .iter()
                .filter(|p| p.page_id == page.id)
                .cloned()
                .collect::<Vec<_>>();
            lines.extend(
                regions
                    .iter()
                    .filter(|r| {
                        if r.page_id != page.id {
                            return false;
                        }
                        if !r.translation.trim().is_empty() {
                            !is_ocr_noise(&r.translation)
                        } else {
                            !is_ocr_noise(&r.src_text)
                        }
                    })
                    .filter_map(|r| {
                        let panel_id = if page_panels.is_empty() {
                            Some(page.id.clone())
                        } else {
                            r.panel_id
                                .clone()
                                .or_else(|| assign_region_panel(&r.polygon, &page_panels))
                        };
                        let belongs = panel_id
                            .as_ref()
                            .map(|p| ids.contains(p))
                            .unwrap_or(part == 1);
                        belongs.then(|| {
                            let speaker = r
                                .speaker_id
                                .as_deref()
                                .and_then(|id| speaker_names.get(id).cloned())
                                .or_else(|| r.speaker_id.clone());
                            let item = if !r.translation.trim().is_empty() {
                                json!({
                                    "panel_id": panel_id,
                                    "vi": r.translation.trim(),
                                    "speaker": speaker,
                                    "emotion": r.emotion,
                                    "text_kind": r.text_kind,
                                })
                            } else {
                                json!({
                                    "panel_id": panel_id,
                                    "src": r.src_text.trim(),
                                    "vi": "",
                                    "speaker": speaker,
                                    "emotion": r.emotion,
                                    "text_kind": r.text_kind,
                                })
                            };
                            (panel_id.clone(), item)
                        })
                    }),
            );
        }
        (unit_scenes, lines)
    };

    let word_positions = chapter_panel_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect::<HashMap<_, _>>();
    let words_for = |ids: &[String]| {
        proportional_words(
            total_words,
            ids.iter()
                .filter_map(|id| word_positions.get(id.as_str()).copied()),
            chapter_panel_ids.len(),
        )
        .max(1)
    };

    let hash = |u: &PageUnit<String>| {
        let (unit_scenes, lines) = material(u.page_no, u.end_page_no, u.part, &u.items);
        let identity = json!({
                "provider": provider.cache_identity(),
                "model": profile.model,
                "prompt": system,
                "audio_mode": "narration",
                "direct_opening": direct_opening,
                "temperature": profile.temperature,
                "style": series.style_prompt,
                "glossary": continuity["glossary"],
                "characters": json!(characters_json),
                "previous": prev_text.as_str(),
                // Preserve old per-page cache identities when resuming pre-batching work.
                "words": if u.end_page_no == u.page_no {
                    ((target_minutes * 155.0).round().max(1.0) as usize * u.items.len() / chapter_panel_ids.len()).max(30)
                } else { words_for(&u.items) },
                "panels": u.items,
                "first": u.items.first() == chapter_panel_ids.first(),
                "last": u.items.last() == chapter_panel_ids.last(),
                "scenes": unit_scenes,
                "lines": lines.iter().map(|(_, l)| l).collect::<Vec<_>>(),
            })
            .to_string();
        sha256_hex(identity.as_bytes())
    };
    let script_limits = if crate::ai::handoff::is_active() {
        (HANDOFF_SCRIPT_PANELS_PER_REQUEST, 6)
    } else if target_minutes <= 8.0 {
        (24, 8)
    } else {
        (SCRIPT_PANELS_PER_REQUEST, 4)
    };
    let (units, keys, reused) = prepare_units(
        engine,
        chapter_id,
        PipelineStep::Script,
        mode,
        units,
        script_limits,
        hash,
    )
    .await?;

    // Compact whole-chapter arc so every batch (especially the opening Hook) sees the climax.
    let chapter_arc = {
        let mut beats = String::new();
        let step = (scenes.len() / 12).max(1);
        for (i, s) in scenes.iter().enumerate() {
            if i % step != 0 && i + 1 != scenes.len() {
                continue;
            }
            let summary = s.scene_summary.trim();
            if summary.is_empty() {
                continue;
            }
            if !beats.is_empty() {
                beats.push_str(" → ");
            }
            beats.push_str(summary);
            if beats.chars().count() >= 1_100 {
                break;
            }
        }
        beats.chars().take(1_200).collect::<String>()
    };

    let total = units.len();
    let mut done = 0usize;
    let mut produced_new = false;
    let mut failures = Vec::new();
    let mut generated: Vec<ScriptGenOutput> = Vec::new();
    let mut replace_mode = mode_changed || selection_changed;

    // Batches remain sequential so each continues from the narration before it.
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (unit_scenes, lines) = material(unit.page_no, unit.end_page_no, unit.part, &unit.items);
        if unit_scenes.is_empty() && lines.is_empty() {
            failures.push(unit_failure(
                &unit.label(),
                "chưa có dữ liệu cảnh/thoại. Hãy chạy 'AI Hiểu ảnh' (Bước 5) trước.",
            ));
            continue;
        }

        let existing = list_script_segments(pool, chapter_id).await?;
        let first_position = chapter_panel_ids
            .iter()
            .position(|id| unit.items.first() == Some(id))
            .unwrap_or(0);
        let before: Vec<&ScriptSegmentRecord> = existing
            .iter()
            .filter(|s| {
                s.panel_ids
                    .iter()
                    .any(|id| chapter_panel_ids[..first_position].contains(id))
            })
            .collect();
        let tail_lines: Vec<String> = before[before.len().saturating_sub(5)..]
            .iter()
            .map(|s| s.text.clone())
            .collect();

        let raw_chunk_material = |page_no: usize,
                                  end_page_no: usize,
                                  part: usize,
                                  ids: &[String]|
         -> (Vec<ScenePanelSummary>, Vec<TextRegionRecord>) {
            let chunk_scenes: Vec<ScenePanelSummary> = scenes
                .iter()
                .filter(|s| ids.contains(&s.panel_id))
                .cloned()
                .collect();
            let mut chunk_regions = Vec::new();
            for page in &pages[page_no - 1..end_page_no] {
                let page_panels = panels
                    .iter()
                    .filter(|p| p.page_id == page.id)
                    .cloned()
                    .collect::<Vec<_>>();
                chunk_regions.extend(
                    regions
                        .iter()
                        .filter(|r| {
                            r.page_id == page.id
                                && if !r.translation.trim().is_empty() {
                                    !is_ocr_noise(&r.translation)
                                } else {
                                    !is_ocr_noise(&r.src_text)
                                }
                        })
                        .filter(|r| {
                            let panel_id = if page_panels.is_empty() {
                                Some(page.id.clone())
                            } else {
                                r.panel_id
                                    .clone()
                                    .or_else(|| assign_region_panel(&r.polygon, &page_panels))
                            };
                            panel_id
                                .as_ref()
                                .map(|p| ids.contains(p))
                                .unwrap_or(part == 1)
                        })
                        .cloned(),
                );
            }
            (chunk_scenes, chunk_regions)
        };

        let fallback_state = FallbackState::with_retries(fallback_profile.is_some(), settings.fallback_retries_for("script"));
        let task = |job_id: String| {
            let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
            let (settings, fallback_profile, fallback_provider) =
                (&settings, fallback_profile, &fallback_provider);
            let (schema, chapter, pages, chapter_panel_ids) =
                (&schema, &chapter, &pages, &chapter_panel_ids);
            let (characters_json, tail_lines, chapter_arc) =
                (&characters_json, &tail_lines, &chapter_arc);
            let (material, raw_chunk_material, words_for) =
                (&material, &raw_chunk_material, &words_for);
            let (bible, chapter_confirmed_cast, chapter_confirmed_refs, speaker_names) = (
                &bible,
                &chapter_confirmed_cast,
                &chapter_confirmed_refs,
                &speaker_names,
            );
            let system = &system;
            let scenes = &scenes;
            let state_review = &state_review;
            let fallback_state = &fallback_state;
            async move {
                let budgeted_primary = BudgetedLlmProvider {
                    inner: provider,
                    engine,
                    chapter_id,
                    budgets: &settings.budgets,
                };
                let recorder = RecordingProvider {
                    inner: &budgeted_primary,
                    pool,
                    job_id: &job_id,
                    prompt_version: &prompt.version,
                };
                let primary = TrackedPrimary {
                    inner: &recorder,
                    state: fallback_state,
                };
                let validate_script_chunk =
                    |chunk: &[String], output: &ScriptGenOutput| -> std::result::Result<(), String> {
                        if output.segments.iter().all(|s| s.text.trim().is_empty()) {
                            return Err("`segments` không được rỗng — hãy viết lời kể tiếng Việt cho các panel_id được giao.".into());
                        }
                        validate_vietnamese_text(&output.chapter_summary)?;
                        for seg in &output.segments {
                            validate_vietnamese_text(&seg.text)?;
                            let lower = seg.text.to_lowercase();
                            for banned in [
                                "khung hình này",
                                "ở khung tiếp theo",
                                "khung tranh tiếp theo",
                                "bức tranh cho thấy",
                                "hai khung đầu không hiển thị",
                                "không hiển thị nội dung",
                                "người kể bình",
                                "câu bình ",
                                "câu bình:",
                                "trên nền trắng",
                                "khung chữ suy tư",
                                "khung chữ trên nền",
                                "bong bóng thoại",
                                "cận mặt ",
                            ] {
                                if lower.contains(banned) {
                                    return Err(format!(
                                        "Lời kể chứa cụm từ tả tranh máy móc `{banned}` — hãy viết lại tự nhiên theo mạch truyện."
                                    ));
                                }
                            }
                            if !series.project_settings.language.trend_slang {
                                for cliche in [
                                    "vãi cả nho",
                                    "ao trình",
                                    "out trình",
                                    "hết nước chấm",
                                    "u là trời",
                                    "xỉu ngang",
                                    "ét o ét",
                                ] {
                                    if lower.contains(cliche) {
                                        return Err(format!(
                                            "Lời kể chứa cụm tiếng lóng lặp sáo mòn `{cliche}` — bỏ câu cửa miệng mạng, giữ nhịp cảnh và độ gắt theo cấu hình."
                                        ));
                                    }
                                }
                            }
                        }
                        let raw_segs: Vec<(String, Vec<String>)> = output
                            .segments
                            .iter()
                            .map(|s| (s.text.clone(), s.panel_ids.clone()))
                            .collect();
                        let (raw_scenes, raw_regions) =
                            raw_chunk_material(unit.page_no, unit.end_page_no, unit.part, chunk);
                        crate::ai::character_guard::validate_script_characters(
                            bible,
                            &raw_segs,
                            &output.chapter_summary,
                            &raw_scenes,
                            &raw_regions,
                            chapter_confirmed_refs,
                        )?;
                        if let Some(review) = state_review {
                            crate::ai::continuity::validate_narration(review, scenes, &raw_segs)?;
                        }
                        Ok(())
                    };
                let outputs = generate_script_split_checked::<String, ScriptGenOutput, _, _>(
                    &primary,
                    unit.items.clone(),
                    |chunk, previous_parts| {
                        let (chunk_scenes, chunk_lines) = material(unit.page_no, unit.end_page_no, unit.part, chunk);
                        let (raw_scenes, raw_regions) = raw_chunk_material(unit.page_no, unit.end_page_no, unit.part, chunk);
                        let mut recent_narrated: Vec<&str> =
                            tail_lines.iter().map(String::as_str).collect();
                        recent_narrated.extend(
                            previous_parts
                                .iter()
                                .flat_map(|o| o.segments.iter().map(|s| s.text.as_str())),
                        );
                        let narrated = recent_narrated
                            [recent_narrated.len().saturating_sub(5)..]
                            .join("\n");
                        let mut chunk_hints = Vec::new();
                        if !narrated.trim().is_empty() {
                            chunk_hints.push(narrated.to_string());
                        }
                        for s in &raw_scenes {
                            chunk_hints.push(s.scene_summary.clone());
                            chunk_hints.extend(s.characters.clone());
                        }
                        for r in &raw_regions {
                            if !r.translation.trim().is_empty() {
                                chunk_hints.push(r.translation.clone());
                            }
                            if let Some(sid) = &r.speaker_id {
                                chunk_hints.push(sid.clone());
                                if let Some(name) = speaker_names.get(sid) {
                                    chunk_hints.push(name.clone());
                                }
                            }
                        }
                        let active_cast_dossier = bible.active_cast_dossier(&chunk_hints, false);
                        let opening = if chunk.first() == chapter_panel_ids.first() {
                            if direct_opening {
                                "BẮT ĐẦU TRỰC TIẾP bằng diễn biến truyện đầu tiên. Các khung giới thiệu/credit đã bị bỏ. Bỏ quy tắc Hook: không chào, không mở bài, không tóm tắt lại, không bịa câu mở đầu và không nhắc phần đã bỏ."
                            } else {
                                "MỞ ĐẦU CHƯƠNG: đoạn đầu là Hook ngắn gọn, kịch tính."
                            }
                        } else {
                            "KHÔNG PHẢI MỞ ĐẦU: bỏ quy tắc Hook, không chào, không giới thiệu lại, kể nối tiếp liền mạch."
                        };
                        let ending = if chunk.last() == chapter_panel_ids.last() {
                            "KẾT THÚC CHƯƠNG: đây là phần cuối của chương."
                        } else {
                            "Chương vẫn tiếp tục sau phần này: chưa kết thúc chương."
                        };
                        let first_idx = chunk
                            .first()
                            .and_then(|id| chapter_panel_ids.iter().position(|p| p == id))
                            .unwrap_or(0);
                        let last_idx = chunk
                            .last()
                            .and_then(|id| chapter_panel_ids.iter().position(|p| p == id))
                            .unwrap_or(0);
                        let boundary_before: Vec<serde_json::Value> = chapter_panel_ids
                            [first_idx.saturating_sub(2)..first_idx]
                            .iter()
                            .filter_map(|pid| scenes.iter().find(|s| &s.panel_id == pid))
                            .map(|s| lean_scene(s, speaker_names))
                            .collect();
                        let boundary_after: Vec<serde_json::Value> = chapter_panel_ids
                            .get(last_idx + 1..(last_idx + 3).min(chapter_panel_ids.len()))
                            .unwrap_or(&[])
                            .iter()
                            .filter_map(|pid| scenes.iter().find(|s| &s.panel_id == pid))
                            .map(|s| lean_scene(s, speaker_names))
                            .collect();
                        let payload = format!(
                            "Bộ truyện: {} (Chương {}). Bạn đang viết lời kể cho trang {}–{} trên tổng {} trang.\n{opening} {ending}\nPhong cách riêng: {}\nĐộ dài mục tiêu cho phần này: khoảng {} từ tiếng Việt. Giữ sát mức độ dài này; gộp các khung liên tiếp vào cùng một đoạn thay vì tách thành nhiều đoạn dài lê thê. Không kéo dài các tình tiết ngắn.\nNhịp kể theo cảnh. Kể rõ ai làm gì và vì sao. Giữ một nét thơ ở cảnh tĩnh, chuyển sang câu ngắn khi giao tranh. Khi gặp pha gáy sớm, phản bội hay lật kèo, lột tả sự trớ trêu tự nhiên hòa thẳng vào mạch kể theo đúng mức độ gắt đã chọn; TUYỆT ĐỐI không viết chữ meta kiểu 'Người kể bình', 'Câu bình', 'lời bình', không chép lại mô tả bố cục tranh ('Cận mặt', 'Trên nền trắng', 'Khung chữ', 'Bong bóng thoại') và không tả thao tác đọc ảnh. Tránh lặp cách mở câu và cấu trúc chốt đoạn của đoạn trước.\nNếu hai khung liên tiếp do cắt trang bị lặp cùng một câu thoại hoặc cùng một hành động, gộp tự nhiên thành một nhịp kể cho cả hai `panel_id`, tuyệt đối không kể lặp lại như hai sự việc riêng.\nQUY TẮC PHỦ KHUNG BẮT BUỘC: gán ĐẦY ĐỦ mọi panel_id trong danh sách bên dưới, mỗi ID xuất hiện đúng một lần và đúng thứ tự đọc, xuyên suốt các phần tử `segments` (gộp các panel_id liền nhau khi cần).\n`chapter_summary` chỉ tóm tắt diễn biến của riêng phần này trong 1–2 câu tiếng Việt có dấu đầy đủ.\nToàn cảnh mạch truyện chương này (chỉ dùng để tạo Hook mở đầu trúng cao trào và giữ nhịp — chỉ viết lời kể cho các panel_id của phần này): {}\nNgữ cảnh (JSON gồm project, characters, glossary, story_memory của các chương trước, và chapter_state từ kiểm chứng toàn chương): {}\nHồ sơ BẮT BUỘC của nhân vật đang xuất hiện trong phần này (active_cast_dossier — dùng đúng tên, bộc lộ chính xác 100% tính cách, khẩu khí và xưng hô): {}\nNhân vật dự kiến từ nhận diện toàn chương, cần đối chiếu lại theo từng cảnh (chapter_confirmed_characters): {}\nLời kể ngay trước phần này (kể nối tiếp, không lặp lại): {}\nCảnh ngay trước phần này (để bắt nhịp chuyển cảnh mượt mà khi viết song song, KHÔNG kể lại): {}\nCảnh ngay sau phần này (để khép phần này tự nhiên hướng tới diễn biến kế tiếp, KHÔNG kể lấn sang): {}\nDanh sách panel_id của phần này theo thứ tự đọc: {}\nMô tả cảnh (Vision scenes): {}\nThoại đã dịch (Translated dialogues), kiểm tra lại nhãn người nói theo quan hệ và lời đáp: {}",
                            series.name,
                            chapter.number,
                            unit.page_no,
                            unit.end_page_no,
                            pages.len(),
                            series.style_prompt,
                            words_for(chunk),
                            chapter_arc,
                            characters_json,
                            json!(active_cast_dossier),
                            json!(chapter_confirmed_cast),
                            narrated,
                            json!(boundary_before),
                            json!(boundary_after),
                            json!(chunk),
                            json!(chunk_scenes),
                            json!(chunk_lines.iter().map(|(_, l)| l).collect::<Vec<_>>()),
                        );
                        let chunk_sig = sha256_hex(chunk.join("|").as_bytes());
                        UnifiedRequest {
                            model: profile.model.clone(),
                            system: system.clone(),
                            messages: vec![ChatMessage {
                                role: "user".into(),
                                parts: vec![ContentPart {
                                    text: Some(payload),
                                    image_path: None,
                                }],
                            }],
                            json_schema: Some(schema.clone()),
                            temperature: Some(profile.temperature),
                            max_tokens: Some(
                                profile.max_output_tokens.unwrap_or(MAX_OUTPUT_TOKENS),
                            ),
                            handoff_key: Some(format!(
                                "script_{key}_{}_{}",
                                &input_hash[..8],
                                &chunk_sig[..6]
                            )),
                        }
                    },
                    |chunk, output| {
                        if output.segments.iter().all(|s| s.text.trim().is_empty()) {
                            chunk.to_vec()
                        } else {
                            Vec::new()
                        }
                    },
                    &validate_script_chunk,
                    |chunk, mut request, reason| {
                        let validate_script_chunk = &validate_script_chunk;
                        let job_id = &job_id;
                        async move {
                            let Some(fallback_profile) = fallback_profile else {
                                return Ok(None);
                            };
                            engine
                                .check_api_budget(chapter_id, &settings.budgets)
                                .await?;
                            let fallback_provider = fallback_provider
                                .get_or_try_init(|| async {
                                    let profile = require_profile(
                                        &settings.task_profiles,
                                        "script_fallback",
                                    )?;
                                    HttpLlmProvider::from_profile(settings, &profile)
                                })
                                .await?;
                            fallback_state.activate();
                            tracing::warn!(
                                job_id = %job_id,
                                primary_model = %profile.model,
                                fallback_model = %fallback_profile.model,
                                panels = chunk.len(),
                                reason = match reason {
                                    ScriptFallbackReason::NoUsableItems => "no_usable_items",
                                    ScriptFallbackReason::InvalidOutput => "invalid_output",
                                    ScriptFallbackReason::ProviderError => "repeated_provider_error",
                                },
                                "Script: thử lại lô kịch bản bằng model dự phòng"
                            );
                            engine.emit_progress(
                                job_id, chapter_id, PipelineStep::Script.as_str(), key,
                                JobStatus::Running, 10,
                                Some(format!("Đang dùng model kịch bản dự phòng: {}", fallback_profile.model)),
                                true,
                            );
                            let fallback_budgeted = BudgetedLlmProvider {
                                inner: fallback_provider,
                                engine,
                                chapter_id,
                                budgets: &settings.budgets,
                            };
                            let fallback_recorder = RecordingProvider {
                                inner: &fallback_budgeted,
                                pool,
                                job_id,
                                prompt_version: &prompt.version,
                            };
                            request.model = fallback_profile.model.clone();
                            request.temperature = Some(fallback_profile.temperature);
                            request.max_tokens = Some(
                                fallback_profile
                                    .max_output_tokens
                                    .unwrap_or(MAX_OUTPUT_TOKENS),
                            );
                            request.handoff_key = request
                                .handoff_key
                                .map(|key| format!("{key}_fallback"));
                            let (output, _) = generate_validated_json_with_check(
                                &fallback_recorder,
                                request,
                                |output| validate_script_chunk(&chunk, output),
                            )
                            .await?;
                            Ok(Some(output))
                        }
                    },
                )
                .await
                .map_err(classify_llm_error)?;

                let summary = outputs
                    .iter()
                    .map(|o| o.chapter_summary.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let raw_segments = outputs
                    .into_iter()
                    .flat_map(|o| o.segments)
                    .collect::<Vec<_>>();
                let raw = raw_segments
                    .iter()
                    .map(|s| (s.text.clone(), s.panel_ids.clone()))
                    .collect();
                let result = ScriptGenOutput {
                    chapter_summary: summary,
                    segments: assign_panel_coverage(raw, &unit.items)
                        .into_iter()
                        .map(|(text, panel_ids)| {
                            let emotion = raw_segments
                                .iter()
                                .find(|s| s.text == text)
                                .or_else(|| {
                                    raw_segments
                                        .iter()
                                        .find(|s| s.panel_ids.iter().any(|p| panel_ids.contains(p)))
                                })
                                .map(|s| s.emotion.clone())
                                .unwrap_or_default();
                            GeneratedSegment {
                                text,
                                panel_ids,
                                emotion,
                            }
                        })
                        .collect(),
                };
                serde_json::to_string(&result).map_err(|e| JobError::Permanent(e.to_string()))
            }
        };

        let outcome = run_unit(
            engine,
            &settings.budgets,
            chapter_id,
            PipelineStep::Script,
            key,
            input_hash,
            reused,
            mode,
            task,
        )
        .await
        .and_then(|out| {
            serde_json::from_str::<ScriptGenOutput>(&out.json)
                .map(|g| (g, out.job_id))
                .map_err(|e| e.to_string())
        });

        match outcome {
            Ok((output, job_id)) => {
                // A reused result is only written back if its panels currently have no narration.
                let narrated = existing
                    .iter()
                    .any(|s| s.panel_ids.iter().any(|id| unit.items.contains(id)));
                if job_id.is_some() || !narrated || replace_mode {
                    let rows: Vec<NewScriptSegment> = output
                        .segments
                        .iter()
                        .map(|s| NewScriptSegment {
                            text: s.text.clone(),
                            input_hash: sha256_hex(s.text.as_bytes()),
                            panel_ids: s.panel_ids.clone(),
                            emotion: s.emotion.clone(),
                            speaker_id: None,
                            source_region_id: None,
                        })
                        .collect();
                    save_generated_script(
                        pool,
                        chapter_id,
                        &unit.items,
                        &chapter_panel_ids,
                        &rows,
                        replace_mode,
                    )
                    .await?;
                    replace_mode = false;
                    crate::story::mark_script_selection(
                        pool,
                        chapter_id,
                        "narration",
                        chapter.story_revision,
                    )
                    .await?;
                    produced_new = true;
                }
                generated.push(output);
                done += 1;
                report_progress(
                    engine,
                    chapter_id,
                    PipelineStep::Script,
                    key,
                    job_id.as_deref(),
                    done,
                    total,
                );
            }
            Err(message) => failures.push(unit_failure(&unit.label(), &message)),
        }
    }

    if produced_new {
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::Script)
            .await;
    }
    finish_units(total, &failures)?;

    let combined = ScriptGenOutput {
        chapter_summary: generated
            .iter()
            .map(|g| g.chapter_summary.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        segments: generated.into_iter().flat_map(|g| g.segments).collect(),
    };
    write_atomic(
        &chapter_dir.join("ai").join("script.json"),
        serde_json::to_string_pretty(&combined)?.as_bytes(),
    )?;

    list_script_segments(pool, chapter_id).await
}

/// Rewrites a single script segment according to user instruction without touching other segments.
pub async fn rewrite_script_segment(
    pool: &SqlitePool,
    engine: &JobEngine,
    chapter_id: &str,
    segment_id: &str,
    instruction: &str,
) -> Result<ScriptSegmentRecord> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "script")?;
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;

    let segments = list_script_segments(pool, chapter_id).await?;
    let target = segments
        .iter()
        .find(|s| s.id == segment_id)
        .ok_or_else(|| anyhow!("Script segment not found: {segment_id}"))?;
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::Script,
            &format!("rewrite:{segment_id}"),
            &sha256_hex(format!("{}:{instruction}", target.text).as_bytes()),
        )
        .await?;

    let schema = json!({
        "type": "object",
        "properties": { "text": { "type": "string" } },
        "required": ["text"]
    });

    let bible =
        crate::ai::character_guard::CharacterBible::load(pool, &chapter.series_id, chapter_id)
            .await?;
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let mut hints = vec![target.text.clone(), instruction.to_string()];
    for r in &regions {
        if r.panel_id
            .as_ref()
            .is_some_and(|pid| target.panel_ids.contains(pid))
            || target.panel_ids.contains(&r.page_id)
        {
            if let Some(sid) = &r.speaker_id {
                hints.push(sid.clone());
            }
            if !r.translation.trim().is_empty() {
                hints.push(r.translation.clone());
            }
        }
    }
    let active_cast_dossier = bible.active_cast_dossier(&hints, false);

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: system_prompt(
            "Bạn là biên tập viên lời kể review truyện tranh tiếng Việt. Chỉ viết lại ĐÚNG đoạn lời kể được cung cấp theo yêu cầu của người dùng. Giữ đúng tên nhân vật, tính cách, cách nói và xưng hô theo hồ sơ. Bắt buộc viết tiếng Việt có dấu đầy đủ, đúng chính tả, không viết dính chữ, không gõ lỗi Telex. Trả về JSON `{ \"text\": \"...\" }`.",
            &series.project_settings.language,
            WritingTask::Narration,
        ),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(format!(
                    "Hồ sơ nhân vật liên quan (giữ đúng tên, tính cách, khẩu khí và xưng hô): {}\nThuật ngữ (Glossary): {}\nĐoạn lời kể hiện tại:\n{}\n\nYêu cầu chỉnh sửa:\n{}",
                    json!(active_cast_dossier),
                    series.glossary_json,
                    target.text,
                    instruction
                )),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature),
        max_tokens: Some(1024),
        handoff_key: None,
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let jid = job_id.clone();
    let seg_key = format!("rewrite:{segment_id}");

    let out_str = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::Script,
            &seg_key,
            ResourceKind::Api,
            move |_token| {
                let provider = provider.clone();
                let req = req.clone();
                let pool = pool_clone.clone();
                let model_name = model_name.clone();
                let jid = jid.clone();
                async move {
                    let t0 = Instant::now();
                    let (parsed, resp) = generate_validated_json_with_check::<
                        RewriteSegmentOutput,
                        _,
                    >(&provider, req, |out| {
                        validate_vietnamese_text(&out.text)?;
                        if crate::ai::character_guard::contains_raw_character_id(&out.text) {
                            return Err("Lời kể không được chứa mã ID `ai-...` hay UUID.".into());
                        }
                        Ok(())
                    })
                    .await
                    .map_err(classify_llm_error)?;
                    let cost = estimate_cost_usd(profile.provider, &model_name, &resp.usage);
                    let _ = record_api_call(
                        &pool,
                        Some(&jid),
                        profile.provider,
                        &model_name,
                        "script.rewrite.v1",
                        resp.usage.input_tokens,
                        resp.usage.output_tokens,
                        cost,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    serde_json::to_string(&parsed).map_err(|e| JobError::Permanent(e.to_string()))
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let rewritten: RewriteSegmentOutput = serde_json::from_str(&out_str)?;
    let new_hash = sha256_hex(rewritten.text.as_bytes());
    let updated = update_script_segment(pool, segment_id, &rewritten.text, None, &new_hash).await?;
    let _ = engine
        .mark_downstream_stale(chapter_id, PipelineStep::Script)
        .await;
    Ok(updated)
}

async fn generate_metadata_with_context(
    pool: &SqlitePool,
    engine: &JobEngine,
    job_chapter_id: &str,
    item_key: &str,
    input_hash: &str,
    user_text: String,
) -> Result<ChapterMetadataSuggestion> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(job_chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "metadata")?;
    let provider = HttpLlmProvider::from_profile(&settings, &profile)?;

    let prompt = load_prompt("metadata");
    let job_id = engine
        .enqueue_job(
            job_chapter_id,
            PipelineStep::PublishYoutube,
            item_key,
            input_hash,
        )
        .await?;

    let schema = json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "description": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["title", "description", "tags"]
    });

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: prompt.text.clone(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(user_text),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature),
        max_tokens: Some(1024),
        handoff_key: Some(format!("metadata_{item_key}_{}", &input_hash[..8])),
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let prompt_ver = prompt.version.clone();
    let jid = job_id.clone();

    let out_str = engine
        .execute_job(
            &job_id,
            job_chapter_id,
            PipelineStep::PublishYoutube,
            item_key,
            ResourceKind::Api,
            move |_token| {
                let provider = provider.clone();
                let req = req.clone();
                let pool = pool_clone.clone();
                let model_name = model_name.clone();
                let prompt_ver = prompt_ver.clone();
                let jid = jid.clone();
                async move {
                    let t0 = Instant::now();
                    let (parsed, resp) =
                        generate_validated_json::<ChapterMetadataSuggestion>(&provider, req)
                            .await
                            .map_err(classify_llm_error)?;
                    let cost = estimate_cost_usd(profile.provider, &model_name, &resp.usage);
                    let _ = record_api_call(
                        &pool,
                        Some(&jid),
                        profile.provider,
                        &model_name,
                        &prompt_ver,
                        resp.usage.input_tokens,
                        resp.usage.output_tokens,
                        cost,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    serde_json::to_string(&parsed).map_err(|e| JobError::Permanent(e.to_string()))
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    Ok(crate::youtube::fit_metadata(serde_json::from_str(
        &out_str,
    )?))
}

/// Generates YouTube metadata (title <= 100 chars without < or >, description, tags).
pub async fn generate_chapter_metadata(
    pool: &SqlitePool,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<ChapterMetadataSuggestion> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let user_text = format!(
        "Series: {}\nChapter: {} {}\nSummary:\n{}",
        series.name, chapter.number, chapter.title, chapter.summary
    );
    generate_metadata_with_context(
        pool,
        engine,
        chapter_id,
        "metadata",
        &sha256_hex(chapter.summary.as_bytes()),
        user_text,
    )
    .await
}

/// Generates YouTube metadata for a compiled video spanning multiple chapters.
pub async fn generate_compilation_metadata(
    pool: &SqlitePool,
    engine: &JobEngine,
    compilation_id: &str,
) -> Result<ChapterMetadataSuggestion> {
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let series = get_series_by_id(pool, &compilation.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", compilation.series_id))?;
    let anchor_chapter_id = crate::compilation::anchor_chapter_id(pool, &compilation).await?;
    let range_label =
        crate::compilation::range_label(&compilation.from_number, &compilation.to_number);

    let mut summary_parts = Vec::new();
    for cid in &compilation.chapter_ids {
        let Some(chapter) = get_chapter_by_id(pool, cid).await? else {
            continue;
        };
        let s = chapter.summary.trim();
        if s.is_empty() {
            continue;
        }
        let title_part = if chapter.title.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", chapter.title.trim())
        };
        summary_parts.push(format!("Chương {}{}: {}", chapter.number, title_part, s));
    }
    let combined_raw = summary_parts.join("\n");
    let combined: String = combined_raw.chars().take(12_000).collect();

    let user_text = format!(
        "Series: {}\nCompilation: {} ({} chapters)\nCombined chapter summaries:\n{}",
        series.name,
        range_label,
        compilation.chapter_ids.len(),
        combined
    );
    let item_key = format!("compilation_metadata:{compilation_id}");
    let mut meta = generate_metadata_with_context(
        pool,
        engine,
        &anchor_chapter_id,
        &item_key,
        &sha256_hex(combined.as_bytes()),
        user_text,
    )
    .await?;
    if let Some(markers) =
        crate::compilation::compilation_time_markers(pool, None, &compilation).await
    {
        meta.description =
            crate::youtube::inject_compilation_timestamps(&meta.description, &markers);
    }
    Ok(meta)
}

/// Reuse the complete Vision pass so non-story cards are found anywhere in a chapter.
/// Source pages/panels stay available for preview and explicit restoration.
pub async fn filter_non_story_panels_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<FilterPanelsResult> {
    let scenes =
        run_vision_scene_chapter(pool, ws, engine, chapter_id, RunMode::MissingOnly).await?;
    let decisions = crate::story::list_visual_decisions(pool, chapter_id).await?;
    let removed = decisions
        .into_iter()
        .filter(|d| d.excluded)
        .map(|d| FilteredPanelReason {
            panel_id: d.visual_id,
            reason: d.reason,
        })
        .collect::<Vec<_>>();
    Ok(FilterPanelsResult {
        checked_count: scenes.len(),
        removed_count: removed.len(),
        removed,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiShortClipProposal {
    pub start_segment_idx: usize,
    pub end_segment_idx: usize,
    pub hook_title: String,
    pub caption: String,
    pub cut_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AiShortsPlanResponse {
    clips: Vec<AiShortClipProposal>,
}

/// Plans engaging Short video cuts over `timeline.segments` using the configured LLM profile.
pub async fn plan_chapter_shorts_ai(
    pool: &SqlitePool,
    engine: &JobEngine,
    chapter_id: &str,
    timeline: &TimelineDocument,
    shorts: &ShortsSettings,
) -> Result<Vec<AiShortClipProposal>> {
    if timeline.segments.is_empty() {
        return Ok(Vec::new());
    }
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let app_settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &app_settings.budgets)
        .await?;
    let profile = require_profile(&app_settings.task_profiles, "script")
        .or_else(|_| require_profile(&app_settings.task_profiles, "metadata"))?;
    let provider = HttpLlmProvider::from_profile(&app_settings, &profile)?;

    let mut transcript = String::new();
    let per_seg_limit = if timeline.segments.len() > 140 { 110 } else { 220 };
    for (i, seg) in timeline.segments.iter().enumerate() {
        let secs = (seg.duration_ms + seg.pause_ms) as f64 / 1000.0;
        let snippet: String = seg.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let short_txt: String = if snippet.chars().count() > per_seg_limit {
            format!("{}…", snippet.chars().take(per_seg_limit).collect::<String>())
        } else {
            snippet
        };
        let line = format!("[{i}] ({secs:.1}s) {short_txt}\n");
        if transcript.chars().count() + line.chars().count() > 23_500 {
            transcript.push_str(&format!("[{i}] ({secs:.1}s) ...\n"));
        } else {
            transcript.push_str(&line);
        }
    }

    let mode_str = match shorts.mode {
        ShortCutMode::Sequential => "sequential",
        ShortCutMode::Highlights => "highlights",
    };
    let last_idx = timeline.segments.len().saturating_sub(1);
    let user_text = format!(
        "Series: {}\nChapter: {}\nTotal segments: {} (indices 0..={})\nCut mode: {}\nTarget duration: {}s (min: {}s, max: {}s)\nMax highlights: {}\n\nSegments:\n{}",
        series.name,
        chapter.number,
        timeline.segments.len(),
        last_idx,
        mode_str,
        shorts.target_duration_sec,
        shorts.min_duration_sec,
        shorts.max_duration_sec,
        shorts.max_highlights,
        transcript
    );

    let prompt = load_prompt("shorts_plan");
    let input_hash = sha256_hex(user_text.as_bytes());
    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::TimelineRender,
            "shorts_plan_ai",
            &input_hash,
        )
        .await?;

    let schema = json!({
        "type": "object",
        "properties": {
            "clips": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "start_segment_idx": { "type": "integer" },
                        "end_segment_idx": { "type": "integer" },
                        "hook_title": { "type": "string" },
                        "caption": { "type": "string" },
                        "cut_reason": { "type": "string" }
                    },
                    "required": ["start_segment_idx", "end_segment_idx", "hook_title", "caption", "cut_reason"]
                }
            }
        },
        "required": ["clips"]
    });

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: prompt.text.clone(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(user_text),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature.max(0.3)),
        max_tokens: Some(4096),
        handoff_key: Some(format!("shorts_plan_{}", &input_hash[..10])),
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let prompt_ver = prompt.version.clone();
    let jid = job_id.clone();

    let out_str = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::TimelineRender,
            "shorts_plan_ai",
            ResourceKind::Api,
            move |_token| {
                let provider = provider.clone();
                let req = req.clone();
                let pool = pool_clone.clone();
                let model_name = model_name.clone();
                let prompt_ver = prompt_ver.clone();
                let jid = jid.clone();
                async move {
                    let t0 = Instant::now();
                    let (parsed, resp) =
                        generate_validated_json::<AiShortsPlanResponse>(&provider, req)
                            .await
                            .map_err(classify_llm_error)?;
                    let cost = estimate_cost_usd(profile.provider, &model_name, &resp.usage);
                    let _ = record_api_call(
                        &pool,
                        Some(&jid),
                        profile.provider,
                        &model_name,
                        &prompt_ver,
                        resp.usage.input_tokens,
                        resp.usage.output_tokens,
                        cost,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    serde_json::to_string(&parsed).map_err(|e| JobError::Permanent(e.to_string()))
                }
            },
        )
        .await
        .map_err(|e| anyhow!("AI lập kế hoạch Video Short thất bại: {e}"))?;

    let parsed: AiShortsPlanResponse = serde_json::from_str(&out_str)?;
    Ok(parsed.clips)
}
