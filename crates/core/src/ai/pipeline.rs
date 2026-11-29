use crate::ai::batch::{
    MAX_OUTPUT_TOKENS, RecordingProvider, SCRIPT_PANELS_PER_REQUEST, TRANSLATE_LINES_PER_REQUEST,
    VISION_PANELS_PER_REQUEST, assign_panel_coverage, assign_region_panel, generate_split,
    page_units, relative_box,
};
use crate::ai::pricing::estimate_cost_usd;
use crate::ai::prompts::load_prompt;
use crate::ai::providers::{HttpLlmProvider, generate_validated_json, prepare_image_jpeg_base64};
use crate::ai::{ChatMessage, ContentPart, UnifiedRequest};
use crate::db::{
    SqlitePool, VisionPanelDialogues, apply_ai_translations, apply_vision_dialogues,
    assign_text_region_panels, get_chapter_by_id, get_series_by_id, list_chapter_panels,
    list_chapter_text_regions, list_characters, list_pages, list_previous_chapter_summaries,
    list_script_segments, record_api_call, save_generated_script, slugify, update_chapter_summary,
    update_script_segment,
};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    AudioMode, BudgetConfig, ChapterMetadataSuggestion, FilterPanelsResult, FilteredPanelReason,
    JobStatus, NewScriptSegment, PanelBbox, PanelRecord, PipelineStep, ScenePanelSummary,
    ScriptSegmentRecord, TaskProfile, TextRegionRecord,
};
use crate::settings::load_settings;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Result, anyhow};
use base64::Engine as _;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Instant;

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

fn classify_llm_error(err: anyhow::Error) -> JobError {
    let msg = err.to_string();
    if msg.contains("HTTP 429") || msg.contains("HTTP 5") || msg.contains("timeout") {
        JobError::Retryable {
            message: msg,
            retry_after_secs: None,
        }
    } else {
        JobError::Permanent(msg)
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct VisionBatchOutput {
    panels: Vec<ScenePanelSummary>,
}

type TranslateItem = crate::models::DialogueTranslation;

#[derive(Debug, Deserialize, Serialize)]
struct TranslateBatchOutput {
    translations: Vec<TranslateItem>,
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
    task: F,
) -> std::result::Result<UnitOutput, String>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = std::result::Result<String, JobError>>,
{
    if let Some(json) = reused {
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

/// Step 5: Vision scene understanding (+ direct multilingual dialogue reading when local OCR is empty).
/// Sends at most one page (6 panels) per request. Each finished request is saved immediately to
/// `text_regions` and `ai/scenes.json`, so one failing page does not lose the others.
pub async fn run_vision_scene_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    mode: RunMode,
) -> Result<Vec<ScenePanelSummary>> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "vision_scene")?;
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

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
    let characters = list_characters(pool, &series.id).await?;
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
    let mut page_items: Vec<(usize, Vec<VisionItem>)> = Vec::new();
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

        let mut items = Vec::with_capacity(frames.len());
        for (panel, frame) in frames {
            let panel_id = panel
                .map(|p| p.id.clone())
                .unwrap_or_else(|| page.id.clone());
            let b64 =
                prepare_image_jpeg_base64(&PathBuf::from(&page.abs_path), panel.map(|p| &p.bbox))?;
            let crop_path = temp_crops_dir.join(format!("{panel_id}.jpg"));
            std::fs::write(
                &crop_path,
                base64::engine::general_purpose::STANDARD.decode(&b64)?,
            )?;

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

            items.push(VisionItem {
                panel_id,
                page_id: page.id.clone(),
                db_panel_id: panel.map(|p| p.id.clone()),
                crop_path,
                ocr_desc,
                identity,
            });
        }
        page_items.push((page_pos + 1, items));
    }

    let reading_order: Vec<String> = page_items
        .iter()
        .flat_map(|(_, items)| items.iter().map(|i| i.panel_id.clone()))
        .collect();
    let units = page_units(page_items, VISION_PANELS_PER_REQUEST);

    let char_context =
        json!({"characters": crate::project::ai_characters(&characters), "project": crate::project::ai_context(&series)})
            .to_string();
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
                        "characters": { "type": "array", "items": { "type": "string" } },
                        "emotion": { "type": "string" },
                        "dialogues": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "region_id": { "type": "string" },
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
                    "required": ["panel_id", "scene_summary", "characters", "emotion", "dialogues"]
                }
            }
        },
        "required": ["panels"]
    });

    let keys: Vec<(String, String)> = units
        .iter()
        .map(|u| {
            let identity = u
                .items
                .iter()
                .map(|i| i.identity.as_str())
                .collect::<Vec<_>>()
                .join("|");
            let hash = sha256_hex(
                format!(
                    "{}|{}|{}|{}|{char_context}|{identity}",
                    profile.provider.as_str(),
                    profile.model,
                    prompt.text,
                    series.glossary_json
                )
                .as_bytes(),
            );
            (u.key(), hash)
        })
        .collect();
    let reused =
        reusable_outputs(engine, chapter_id, PipelineStep::VisionScene, &keys, mode).await?;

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

    let mut jobs = Vec::with_capacity(units.len());
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
        let (schema, char_context, budgets) = (&schema, &char_context, &settings.budgets);
        jobs.push(async move {
            let task = move |job_id: String| async move {
                let recorder = RecordingProvider {
                    inner: provider,
                    pool,
                    job_id: &job_id,
                    prompt_version: &prompt.version,
                };
                let outputs = generate_split::<VisionItem, VisionBatchOutput>(
                    &recorder,
                    unit.items.clone(),
                    |chunk, _done| {
                        let mut parts = vec![ContentPart {
                            text: Some(format!(
                                "Series: {}\nGlossary: {}\nCharacters: {}\nAnalyze the following {} panel images in order. Return one entry for every Panel ID and keep each scene_summary under 40 words. OCR regions list `box` as [x1,y1,x2,y2] on a 0-1000 scale of that panel image: reuse a region_id for the text found in its box, and omit region_id for text without a listed region.",
                                series.name, series.glossary_json, char_context, chunk.len()
                            )),
                            image_path: None,
                        }];
                        for item in chunk {
                            parts.push(ContentPart {
                                text: Some(format!(
                                    "Panel ID: {} (Page ID: {}) | Existing OCR regions: {}",
                                    item.panel_id, item.page_id, item.ocr_desc
                                )),
                                image_path: None,
                            });
                            parts.push(ContentPart {
                                text: None,
                                image_path: Some(item.crop_path.clone()),
                            });
                        }
                        UnifiedRequest {
                            model: profile.model.clone(),
                            system: prompt.text.clone(),
                            messages: vec![ChatMessage {
                                role: "user".into(),
                                parts,
                            }],
                            json_schema: Some(schema.clone()),
                            temperature: Some(profile.temperature),
                            max_tokens: Some(MAX_OUTPUT_TOKENS),
                        }
                    },
                    |chunk, output| {
                        chunk
                            .iter()
                            .filter(|i| !output.panels.iter().any(|p| p.panel_id == i.panel_id && p.dialogues.iter().all(|d|
                                (!d.emotion.trim().is_empty() || !p.emotion.trim().is_empty()) && ["dialogue", "narration", "sfx"].contains(&d.text_kind.as_str())
                            )))
                            .cloned()
                            .collect()
                    },
                )
                .await
                .map_err(classify_llm_error)?;

                let mut answered: HashMap<String, ScenePanelSummary> = outputs
                    .into_iter()
                    .flat_map(|o| o.panels)
                    .map(|p| (p.panel_id.clone(), p))
                    .collect();
                // Only panels that were requested, in request order.
                let result: Vec<ScenePanelSummary> = unit
                    .items
                    .iter()
                    .filter_map(|i| answered.remove(&i.panel_id))
                    .collect();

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
                task,
            )
            .await;
            (unit, outcome)
        });
    }

    let total = jobs.len();
    let mut stream = stream::iter(jobs).buffer_unordered(settings.api_concurrency.max(1));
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
                produced_new |= job_id.is_some();
                // Replay delivery metadata from successful cached results too; manual locks
                // are enforced in the database independently of translation edits.
                let writes = unit
                    .items
                    .iter()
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
                for scene in unit_scenes {
                    scenes.insert(scene.panel_id.clone(), scene);
                }
                write_atomic(
                    &scenes_path,
                    serde_json::to_string_pretty(&ordered(&scenes))?.as_bytes(),
                )?;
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
            }
            Err(message) => failures.push(unit_failure(&label, &message)),
        }
    }

    if produced_new {
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::VisionScene)
            .await;
    }
    failures.sort();
    finish_units(total, &failures)?;

    Ok(ordered(&scenes))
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
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "translate")?;
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let characters = list_characters(pool, &series.id).await?;
    let previous = list_previous_chapter_summaries(pool, &series.id, chapter_id, 3).await?;
    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let scenes: Vec<ScenePanelSummary> =
        std::fs::read_to_string(chapter_dir.join("ai/scenes.json"))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
    let page_lines: Vec<(usize, Vec<TextRegionRecord>)> = pages
        .iter()
        .enumerate()
        .map(|(pos, page)| {
            let lines = regions
                .iter()
                .filter(|r| {
                    r.page_id == page.id
                        && (!r.edited || !r.delivery_edited)
                        && !r.src_text.trim().is_empty()
                })
                .cloned()
                .collect();
            (pos + 1, lines)
        })
        .collect();
    let units = page_units(page_lines, TRANSLATE_LINES_PER_REQUEST);
    if units.is_empty() {
        return Ok(regions);
    }

    let prompt = load_prompt("translate");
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
    let payload = |lines: &[TextRegionRecord]| -> String {
        let page_ids = lines.iter().map(|r| &r.page_id).collect::<Vec<_>>();
        let panel_ids = lines
            .iter()
            .filter_map(|r| r.panel_id.as_ref())
            .collect::<Vec<_>>();
        json!({
            "project": crate::project::ai_context(&series),
            "characters": crate::project::ai_characters(&characters),
            "previous_chapters": previous,
            "scenes": scenes.iter().filter(|s| panel_ids.contains(&&s.panel_id) || page_ids.contains(&&s.panel_id)).collect::<Vec<_>>(),
            "nearby_dialogues": regions.iter().filter(|r| page_ids.contains(&&r.page_id)).map(|r| json!({"region_id": r.id, "source": r.src_text, "speaker_id": r.delivery_edited.then_some(&r.speaker_id), "emotion": r.delivery_edited.then_some(&r.emotion)})).collect::<Vec<_>>(),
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

    let keys: Vec<(String, String)> = units
        .iter()
        .map(|u| {
            let hash = sha256_hex(
                format!(
                    "{}|{}|{}|{}|{}|{}",
                    profile.provider.as_str(),
                    profile.model,
                    profile.temperature,
                    prompt.text,
                    series.glossary_json,
                    payload(&u.items)
                )
                .as_bytes(),
            );
            (u.key(), hash)
        })
        .collect();
    let reused = reusable_outputs(engine, chapter_id, PipelineStep::Translate, &keys, mode).await?;

    let mut jobs = Vec::with_capacity(units.len());
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
        let (schema, payload, budgets) = (&schema, &payload, &settings.budgets);
        jobs.push(async move {
            let task = move |job_id: String| async move {
                let recorder = RecordingProvider {
                    inner: provider,
                    pool,
                    job_id: &job_id,
                    prompt_version: &prompt.version,
                };
                let outputs = generate_split::<TextRegionRecord, TranslateBatchOutput>(
                    &recorder,
                    unit.items.clone(),
                    |chunk, _done| UnifiedRequest {
                        model: profile.model.clone(),
                        system: prompt.text.clone(),
                        messages: vec![ChatMessage {
                            role: "user".into(),
                            parts: vec![ContentPart {
                                text: Some(format!(
                                    "Series: {}\nGlossary (must follow strictly): {}\nDialogues to translate to Vietnamese:\n{}",
                                    series.name,
                                    series.glossary_json,
                                    payload(chunk)
                                )),
                                image_path: None,
                            }],
                        }],
                        json_schema: Some(schema.clone()),
                        temperature: Some(profile.temperature),
                        max_tokens: Some(MAX_OUTPUT_TOKENS),
                    },
                    |chunk, output| {
                        chunk
                            .iter()
                            .filter(|r| !output.translations.iter().any(|t| t.region_id == r.id && !t.emotion.trim().is_empty() && ["dialogue", "narration", "sfx"].contains(&t.text_kind.as_str())))
                            .cloned()
                            .collect()
                    },
                )
                .await
                .map_err(classify_llm_error)?;

                let result: Vec<TranslateItem> = outputs
                    .into_iter()
                    .flat_map(|o| o.translations)
                    .filter(|t| unit.items.iter().any(|r| r.id == t.region_id))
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
                task,
            )
            .await;
            (unit.label(), unit.key(), outcome)
        });
    }

    let total = jobs.len();
    let mut stream = stream::iter(jobs).buffer_unordered(settings.api_concurrency.max(1));
    let mut done = 0usize;
    let mut produced_new = false;
    let mut failures = Vec::new();
    while let Some((label, key, outcome)) = stream.next().await {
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
                if let Err(error) = apply_ai_translations(pool, chapter_id, &rows).await {
                    failures.push(unit_failure(&label, &error.to_string()));
                    continue;
                }
                done += 1;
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
            Err(message) => failures.push(unit_failure(&label, &message)),
        }
    }

    let updated = list_chapter_text_regions(pool, chapter_id).await?;
    let translated: Vec<TranslateItem> = updated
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
    )?;
    if produced_new {
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::Translate)
            .await;
    }
    failures.sort();
    finish_units(total, &failures)?;

    Ok(updated)
}

/// Step 7: Generates Vietnamese narration script segments + chapter continuity summary.
/// Writes one page per request, in reading order, so every page is narrated and saved on its own.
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
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương."))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện."))?;
    let audio_mode = chapter.audio_mode.unwrap_or(series.audio_mode);
    let existing = list_script_segments(pool, chapter_id).await?;
    let mode_changed = chapter.script_audio_mode != audio_mode;
    if mode_changed && !existing.is_empty() && !confirm_mode_change {
        return Err(anyhow!(
            "Đổi chế độ audio sẽ thay thế kịch bản và audio hiện tại, kể cả đoạn sửa tay. Cần xác nhận tạo lại."
        ));
    }
    if audio_mode == AudioMode::Dubbing {
        let pages = list_pages(pool, chapter_id, ws.root()).await?;
        let panels = list_chapter_panels(pool, chapter_id).await?;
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
        let regions = list_chapter_text_regions(pool, chapter_id).await?;
        let rows = crate::project::dubbing_rows(&regions, &panel_ids)?;
        let result = save_generated_script(
            pool,
            chapter_id,
            &panel_ids,
            &panel_ids,
            &rows,
            mode_changed,
        )
        .await?;
        sqlx::query("UPDATE chapters SET script_audio_mode = 'dubbing' WHERE id = ?")
            .bind(chapter_id)
            .execute(pool)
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
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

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
    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let panels = list_chapter_panels(pool, chapter_id).await?;
    let characters = list_characters(pool, &series.id).await?;
    let prev_summaries = list_previous_chapter_summaries(pool, &series.id, chapter_id, 3).await?;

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
    let units = page_units(page_panel_ids, SCRIPT_PANELS_PER_REQUEST);
    if units.is_empty() {
        return Err(anyhow!("Chương chưa có trang ảnh nào."));
    }

    // Context budget guard: keep glossary intact, trim older summaries first if large
    let prev_text: String = serde_json::to_string(&prev_summaries)?
        .chars()
        .take(6000)
        .collect();
    let characters_json =
        json!({"characters": crate::project::ai_characters(&characters), "project": crate::project::ai_context(&series)})
            .to_string();
    let total_words = (target_minutes * 155.0).round().max(1.0) as usize;

    let prompt = load_prompt("script");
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
                    part: usize,
                    ids: &[String]|
     -> (
        Vec<ScenePanelSummary>,
        Vec<(Option<String>, serde_json::Value)>,
    ) {
        let page = &pages[page_no - 1];
        let page_panels: Vec<PanelRecord> = panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .cloned()
            .collect();
        let unit_scenes = scenes
            .iter()
            .filter(|s| ids.contains(&s.panel_id))
            .cloned()
            .collect();
        let lines = regions
            .iter()
            .filter(|r| {
                r.page_id == page.id
                    && !(r.src_text.trim().is_empty() && r.translation.trim().is_empty())
            })
            .filter_map(|r| {
                let panel_id = if page_panels.is_empty() {
                    Some(page.id.clone())
                } else {
                    r.panel_id
                        .clone()
                        .or_else(|| assign_region_panel(&r.polygon, &page_panels))
                };
                // Lines that cannot be placed go with the first part of their page.
                let belongs = panel_id
                    .as_ref()
                    .map(|p| ids.contains(p))
                    .unwrap_or(part == 1);
                belongs.then(|| {
                    let line =
                        json!({ "panel_id": panel_id, "src": r.src_text, "vi": r.translation, "speaker_id": r.speaker_id, "emotion": r.emotion, "text_kind": r.text_kind });
                    (panel_id, line)
                })
            })
            .collect();
        (unit_scenes, lines)
    };

    let words_for = |count: usize| (total_words * count / chapter_panel_ids.len()).max(30);

    let keys: Vec<(String, String)> = units
        .iter()
        .map(|u| {
            let (unit_scenes, lines) = material(u.page_no, u.part, &u.items);
            let identity = json!({
                "provider": profile.provider.as_str(),
                "model": profile.model,
                "prompt": prompt.text,
                "audio_mode": "narration",
                "temperature": profile.temperature,
                "style": series.style_prompt,
                "glossary": series.glossary_json,
                "characters": characters_json,
                "previous": prev_text,
                "words": words_for(u.items.len()),
                "panels": u.items,
                "first": u.items.first() == chapter_panel_ids.first(),
                "last": u.items.last() == chapter_panel_ids.last(),
                "scenes": unit_scenes,
                "lines": lines.iter().map(|(_, l)| l).collect::<Vec<_>>(),
            })
            .to_string();
            (u.key(), sha256_hex(identity.as_bytes()))
        })
        .collect();
    let reused = reusable_outputs(engine, chapter_id, PipelineStep::Script, &keys, mode).await?;

    let total = units.len();
    let mut done = 0usize;
    let mut produced_new = false;
    let mut failures = Vec::new();
    let mut generated: Vec<ScriptGenOutput> = Vec::new();
    let mut replace_mode = mode_changed;

    // Sequential on purpose: each page continues from the narration before it.
    for ((unit, (key, input_hash)), reused) in units.iter().zip(&keys).zip(reused) {
        let (unit_scenes, lines) = material(unit.page_no, unit.part, &unit.items);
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
        let tail = before[before.len().saturating_sub(2)..]
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let task = |job_id: String| {
            let (provider, prompt, profile, series) = (&provider, &prompt, &profile, &series);
            let (schema, chapter, pages, chapter_panel_ids) =
                (&schema, &chapter, &pages, &chapter_panel_ids);
            let (characters_json, prev_text, tail) = (&characters_json, &prev_text, &tail);
            let (material, words_for) = (&material, &words_for);
            async move {
                let recorder = RecordingProvider {
                    inner: provider,
                    pool,
                    job_id: &job_id,
                    prompt_version: &prompt.version,
                };
                let outputs = generate_split::<String, ScriptGenOutput>(
                    &recorder,
                    unit.items.clone(),
                    |chunk, previous_parts| {
                        let (chunk_scenes, chunk_lines) = material(unit.page_no, unit.part, chunk);
                        let narrated = previous_parts
                            .iter()
                            .flat_map(|o| o.segments.iter().map(|s| s.text.as_str()))
                            .last()
                            .unwrap_or(tail.as_str());
                        let opening = if chunk.first() == chapter_panel_ids.first() {
                            "This part OPENS the chapter: the first segment is the hook."
                        } else {
                            "This part is NOT the opening: ignore the hook rule, no greeting, no re-introduction, continue the story seamlessly."
                        };
                        let ending = if chunk.last() == chapter_panel_ids.last() {
                            "This part ends the chapter."
                        } else {
                            "The chapter continues after this part: do not conclude it."
                        };
                        let payload = format!(
                            "Series: {} (Chapter {}). You are narrating page {} of {}, one part of the chapter.\n{opening} {ending}\nStyle prompt: {}\nTarget length for this part: ~{} Vietnamese words\nIMPORTANT COVERAGE RULE: assign EVERY panel_id listed below, exactly once and in reading order, across your segments (group consecutive panel_ids when there are many).\n`chapter_summary` must summarize only this part in 1-2 sentences.\nGlossary (strict): {}\nCharacters: {}\nPrevious chapters summary: {}\nNarration just before this part (continue from it, do not repeat it): {}\nPanel IDs of this part in reading order: {}\nVision scenes: {}\nTranslated dialogues: {}",
                            series.name,
                            chapter.number,
                            unit.page_no,
                            pages.len(),
                            series.style_prompt,
                            words_for(chunk.len()),
                            series.glossary_json,
                            characters_json,
                            prev_text,
                            narrated,
                            json!(chunk),
                            json!(chunk_scenes),
                            json!(chunk_lines.iter().map(|(_, l)| l).collect::<Vec<_>>()),
                        );
                        UnifiedRequest {
                            model: profile.model.clone(),
                            system: prompt.text.clone(),
                            messages: vec![ChatMessage {
                                role: "user".into(),
                                parts: vec![ContentPart {
                                    text: Some(payload),
                                    image_path: None,
                                }],
                            }],
                            json_schema: Some(schema.clone()),
                            temperature: Some(profile.temperature),
                            max_tokens: Some(MAX_OUTPUT_TOKENS),
                        }
                    },
                    |chunk, output| {
                        if output.segments.iter().all(|s| s.text.trim().is_empty()) {
                            chunk.to_vec()
                        } else {
                            Vec::new()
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
                    sqlx::query("UPDATE chapters SET script_audio_mode = 'narration' WHERE id = ?")
                        .bind(chapter_id)
                        .execute(pool)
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
    if !combined.chapter_summary.is_empty() {
        update_chapter_summary(pool, chapter_id, &combined.chapter_summary).await?;
    }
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
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

    let segments = list_script_segments(pool, chapter_id).await?;
    let target = segments
        .iter()
        .find(|s| s.id == segment_id)
        .ok_or_else(|| anyhow!("Script segment not found: {segment_id}"))?;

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

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: "You are a Vietnamese YouTube comic narration editor. Rewrite only the provided segment according to the user's instruction. Return JSON `{ \"text\": \"...\" }`.".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(format!(
                    "Current narration segment:\n{}\n\nInstruction:\n{}",
                    target.text, instruction
                )),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature),
        max_tokens: Some(1024),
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
                    let (parsed, resp) =
                        generate_validated_json::<RewriteSegmentOutput>(&provider, req)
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

/// Generates YouTube metadata (title <= 100 chars without < or >, description, tags).
pub async fn generate_chapter_metadata(
    pool: &SqlitePool,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<ChapterMetadataSuggestion> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "metadata")?;
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let prompt = load_prompt("metadata");
    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::PublishYoutube,
            "metadata",
            &sha256_hex(chapter.summary.as_bytes()),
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
                text: Some(format!(
                    "Series: {}\nChapter: {} {}\nSummary:\n{}",
                    series.name, chapter.number, chapter.title, chapter.summary
                )),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature),
        max_tokens: Some(1024),
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let prompt_ver = prompt.version.clone();
    let jid = job_id.clone();

    let out_str = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::PublishYoutube,
            "metadata",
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

    let mut meta: ChapterMetadataSuggestion = serde_json::from_str(&out_str)?;
    // Enforce YouTube title constraints: <= 100 chars and no '<' or '>'
    meta.title = meta
        .title
        .replace(['<', '>'], "")
        .chars()
        .take(100)
        .collect();
    Ok(meta)
}

#[derive(Debug, Deserialize, Serialize)]
struct PanelFilterItem {
    panel_id: String,
    is_story: bool,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct PanelFilterOutput {
    decisions: Vec<PanelFilterItem>,
}

/// Uses AI Vision (1 cheap call inspecting the first 3 & last 3 unlocked panels of a chapter)
/// to detect and remove non-story promo banners, scanlation credit cards, Discord ads, etc.
pub async fn filter_non_story_panels_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<FilterPanelsResult> {
    let settings = load_settings(pool).await?;
    engine
        .check_api_budget(chapter_id, &settings.budgets)
        .await?;
    let profile = require_profile(&settings.task_profiles, "vision_scene")?;
    let base_url = settings
        .provider_base_urls
        .get(&profile.provider)
        .map(String::as_str);
    let provider = HttpLlmProvider::from_keyring_with_base(profile.provider, base_url)?;

    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    let page_map: HashMap<String, _> = pages.iter().map(|p| (p.id.clone(), p)).collect();
    let panels = list_chapter_panels(pool, chapter_id).await?;
    if panels.is_empty() {
        return Err(anyhow!(
            "Chưa có khung nào. Hãy bấm 'Tách cả chương' ở Bước 2 trước khi lọc."
        ));
    }

    // Check first 3 + last 3 panels (where intro/outro credit banners live), or all if <= 6
    let mut candidate_indices: Vec<usize> = Vec::new();
    if panels.len() <= 6 {
        candidate_indices.extend(0..panels.len());
    } else {
        candidate_indices.extend(0..3);
        candidate_indices.extend((panels.len() - 3)..panels.len());
    }

    let temp_dir = ws.cache_dir().join("panel_filter");
    std::fs::create_dir_all(&temp_dir)?;

    let mut parts = vec![ContentPart {
        text: Some(
            "Inspect each comic panel image below. Classify whether it is actual comic story content (`is_story: true`) or a non-story promo/credit/advertisement/Discord recruitment/website banner (`is_story: false`). Title art that is part of the chapter artwork itself counts as `is_story: true`. Return strictly valid JSON `{ \"decisions\": [{ \"panel_id\": \"...\", \"is_story\": true/false, \"reason\": \"...\" }] }`."
                .into(),
        ),
        image_path: None,
    }];

    let mut checked_panels = Vec::new();
    for idx in candidate_indices {
        let p = &panels[idx];
        if p.locked {
            continue;
        }
        let Some(page) = page_map.get(&p.page_id) else {
            continue;
        };
        let b64 = prepare_image_jpeg_base64(&PathBuf::from(&page.abs_path), Some(&p.bbox))?;
        let crop_path = temp_dir.join(format!("{}.jpg", p.id));
        std::fs::write(
            &crop_path,
            base64::engine::general_purpose::STANDARD.decode(&b64)?,
        )?;
        parts.push(ContentPart {
            text: Some(format!(
                "Panel ID: {} (position #{}/{})",
                p.id,
                idx + 1,
                panels.len()
            )),
            image_path: None,
        });
        parts.push(ContentPart {
            text: None,
            image_path: Some(crop_path),
        });
        checked_panels.push(p.id.clone());
    }

    if checked_panels.is_empty() {
        return Ok(FilterPanelsResult {
            checked_count: 0,
            removed_count: 0,
            removed: vec![],
        });
    }

    let schema = json!({
        "type": "object",
        "properties": {
            "decisions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "panel_id": { "type": "string" },
                        "is_story": { "type": "boolean" },
                        "reason": { "type": "string" }
                    },
                    "required": ["panel_id", "is_story", "reason"]
                }
            }
        },
        "required": ["decisions"]
    });

    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::PanelSplit,
            "ai_filter_non_story",
            &sha256_hex(checked_panels.join(",").as_bytes()),
        )
        .await?;

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: "You are a comic panel quality filter. Detect non-story credit banners, website promos, and recruitment ads accurately.".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts,
        }],
        json_schema: Some(schema),
        temperature: Some(0.1),
        max_tokens: Some(4096),
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let jid = job_id.clone();

    let out_str = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::PanelSplit,
            "ai_filter_non_story",
            ResourceKind::Api,
            move |_token| {
                let provider = provider.clone();
                let req = req.clone();
                let pool = pool_clone.clone();
                let model_name = model_name.clone();
                let jid = jid.clone();
                async move {
                    let t0 = Instant::now();
                    let (parsed, resp) =
                        generate_validated_json::<PanelFilterOutput>(&provider, req)
                            .await
                            .map_err(classify_llm_error)?;
                    let cost = estimate_cost_usd(profile.provider, &model_name, &resp.usage);
                    let _ = record_api_call(
                        &pool,
                        Some(&jid),
                        profile.provider,
                        &model_name,
                        "panel_filter.v1",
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

    let out: PanelFilterOutput = serde_json::from_str(&out_str)?;
    let mut removed = Vec::new();
    for dec in out.decisions {
        if !dec.is_story && checked_panels.iter().any(|id| id == &dec.panel_id) {
            sqlx::query("DELETE FROM panels WHERE id = ? AND locked = 0")
                .bind(&dec.panel_id)
                .execute(pool)
                .await?;
            removed.push(FilteredPanelReason {
                panel_id: dec.panel_id,
                reason: dec.reason,
            });
        }
    }

    if !removed.is_empty() {
        let _ = engine
            .mark_downstream_stale(chapter_id, PipelineStep::PanelSplit)
            .await;
    }

    Ok(FilterPanelsResult {
        checked_count: checked_panels.len(),
        removed_count: removed.len(),
        removed,
    })
}
