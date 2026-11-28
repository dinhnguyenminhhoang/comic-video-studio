use crate::ai::pricing::estimate_cost_usd;
use crate::ai::prompts::load_prompt;
use crate::ai::providers::{generate_validated_json, prepare_image_jpeg_base64, HttpLlmProvider};
use crate::ai::{ChatMessage, ContentPart, UnifiedRequest};
use crate::db::{
    get_chapter_by_id, get_series_by_id, list_chapter_panels, list_chapter_text_regions,
    list_characters, list_pages, list_previous_chapter_summaries, list_script_segments,
    record_api_call, replace_unedited_script_segments, slugify, update_chapter_summary,
    update_script_segment, SqlitePool,
};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    ChapterMetadataSuggestion, FilterPanelsResult, FilteredPanelReason, PipelineStep,
    SceneDialogue, ScenePanelSummary, ScriptSegmentRecord, TaskProfile, TextRegionRecord,
};
use crate::settings::load_settings;
use crate::workspace::{sha256_hex, write_atomic, Workspace};
use anyhow::{anyhow, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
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

#[derive(Debug, Deserialize, Serialize)]
struct TranslateItem {
    region_id: String,
    translation: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct TranslateBatchOutput {
    translations: Vec<TranslateItem>,
}

#[derive(Debug, Deserialize, Serialize)]
struct GeneratedSegment {
    text: String,
    #[serde(default)]
    panel_ids: Vec<String>,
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

/// Step 5: Vision scene understanding (+ direct multilingual dialogue reading when local OCR is empty).
/// Batches 4 panels per API call, crops & resizes <= 1024px JPEG, writes `ai/scenes.json` atomically.
pub async fn run_vision_scene_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<Vec<ScenePanelSummary>> {
    let settings = load_settings(pool).await?;
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let characters = list_characters(pool, &series.id).await?;
    let prompt = load_prompt("vision_scene");

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let temp_crops_dir = ws.cache_dir().join("vision_crops");
    std::fs::create_dir_all(&temp_crops_dir)?;

    // Build work items: either each split panel or whole page fallback
    struct PanelItem {
        panel_id: String,
        page_id: String,
        crop_path: PathBuf,
        ocr_lines: Vec<(String, String)>,
    }

    let mut items: Vec<PanelItem> = Vec::new();
    // Iterate page-by-page in reading order: use split panels for each page if present,
    // otherwise fall back to the whole page so unsplit pages are NEVER silently skipped.
    for page in &pages {
        let page_panels: Vec<_> = panels.iter().filter(|p| p.page_id == page.id).collect();
        if page_panels.is_empty() {
            let b64 = prepare_image_jpeg_base64(&PathBuf::from(&page.abs_path), None)?;
            let crop_path = temp_crops_dir.join(format!("{}.jpg", page.id));
            std::fs::write(
                &crop_path,
                base64::engine::general_purpose::STANDARD.decode(&b64)?,
            )?;
            let ocr_lines = regions
                .iter()
                .filter(|r| r.page_id == page.id)
                .map(|r| (r.id.clone(), r.src_text.clone()))
                .collect();
            items.push(PanelItem {
                panel_id: page.id.clone(),
                page_id: page.id.clone(),
                crop_path,
                ocr_lines,
            });
        } else {
            for panel in page_panels {
                let b64 =
                    prepare_image_jpeg_base64(&PathBuf::from(&page.abs_path), Some(&panel.bbox))?;
                let crop_path = temp_crops_dir.join(format!("{}.jpg", panel.id));
                std::fs::write(
                    &crop_path,
                    base64::engine::general_purpose::STANDARD.decode(&b64)?,
                )?;
                let ocr_lines = regions
                    .iter()
                    .filter(|r| r.panel_id.as_deref() == Some(&panel.id))
                    .map(|r| (r.id.clone(), r.src_text.clone()))
                    .collect();
                items.push(PanelItem {
                    panel_id: panel.id.clone(),
                    page_id: page.id.clone(),
                    crop_path,
                    ocr_lines,
                });
            }
        }
    }

    let char_context = serde_json::to_string(&characters)?;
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
                                    "speaker": { "type": "string" },
                                    "text_original": { "type": "string" },
                                    "text_vi": { "type": "string" }
                                },
                                "required": ["text_original", "text_vi"]
                            }
                        }
                    },
                    "required": ["panel_id", "scene_summary", "characters", "emotion", "dialogues"]
                }
            }
        },
        "required": ["panels"]
    });

    let mut all_scenes: Vec<ScenePanelSummary> = Vec::new();
    for (batch_idx, chunk) in items.chunks(6).enumerate() {
        engine.check_api_budget(chapter_id, &settings.budgets).await?;
        let batch_key = format!("batch_{:03}", batch_idx + 1);
        let batch_hash = sha256_hex(
            chunk
                .iter()
                .map(|c| c.panel_id.as_str())
                .collect::<Vec<_>>()
                .join(",")
                .as_bytes(),
        );
        let job_id = engine
            .enqueue_job(chapter_id, PipelineStep::VisionScene, &batch_key, &batch_hash)
            .await?;

        let mut parts = vec![ContentPart {
            text: Some(format!(
                "Series: {}\nGlossary: {}\nCharacters: {}\nAnalyze the following {} panel images in order:",
                series.name, series.glossary_json, char_context, chunk.len()
            )),
            image_path: None,
        }];
        for item in chunk {
            let ocr_desc = serde_json::to_string(&item.ocr_lines)?;
            parts.push(ContentPart {
                text: Some(format!(
                    "Panel ID: {} (Page ID: {}) | Existing OCR regions: {}",
                    item.panel_id, item.page_id, ocr_desc
                )),
                image_path: None,
            });
            parts.push(ContentPart {
                text: None,
                image_path: Some(item.crop_path.clone()),
            });
        }

        let req = UnifiedRequest {
            model: profile.model.clone(),
            system: prompt.text.clone(),
            messages: vec![ChatMessage {
                role: "user".into(),
                parts,
            }],
            json_schema: Some(schema.clone()),
            temperature: Some(profile.temperature),
            max_tokens: Some(4096),
        };

        let provider_clone = provider.clone();
        let model_name = profile.model.clone();
        let prompt_ver = prompt.version.clone();
        let pool_clone = pool.clone();
        let job_id_clone = job_id.clone();

        let batch_json = engine
            .execute_job(
                &job_id,
                chapter_id,
                PipelineStep::VisionScene,
                &batch_key,
                ResourceKind::Api,
                move |_token| {
                    let provider = provider_clone.clone();
                    let req = req.clone();
                    let pool = pool_clone.clone();
                    let model_name = model_name.clone();
                    let prompt_ver = prompt_ver.clone();
                    let jid = job_id_clone.clone();
                    async move {
                        let t0 = Instant::now();
                        let (parsed, resp) =
                            generate_validated_json::<VisionBatchOutput>(&provider, req)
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
                        serde_json::to_string(&parsed)
                            .map_err(|e| JobError::Permanent(e.to_string()))
                    }
                },
            )
            .await
            .map_err(|e| anyhow!(e.to_string()))?;

        let batch_out: VisionBatchOutput = serde_json::from_str(&batch_json)?;
        // Backfill translations/src_text into unedited text_regions when Vision read them
        for panel_summary in &batch_out.panels {
            for dlg in &panel_summary.dialogues {
                if let Some(rid) = &dlg.region_id {
                    let _ = sqlx::query(
                        r#"
                        UPDATE text_regions
                        SET src_text = CASE WHEN TRIM(src_text) = '' THEN ? ELSE src_text END,
                            translation = CASE WHEN TRIM(translation) = '' THEN ? ELSE translation END
                        WHERE id = ? AND edited = 0
                        "#,
                    )
                    .bind(&dlg.text_original)
                    .bind(&dlg.text_vi)
                    .bind(rid)
                    .execute(pool)
                    .await;
                }
            }
        }
        all_scenes.extend(batch_out.panels);
    }

    let scenes_path = chapter_dir.join("ai").join("scenes.json");
    write_atomic(&scenes_path, serde_json::to_string_pretty(&all_scenes)?.as_bytes())?;
    let _ = engine
        .mark_downstream_stale(chapter_id, PipelineStep::VisionScene)
        .await;

    Ok(all_scenes)
}

/// Step 6: Translates unedited dialogue lines using series glossary & character context.
pub async fn run_translate_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<Vec<TextRegionRecord>> {
    let settings = load_settings(pool).await?;
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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

    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let to_translate: Vec<&TextRegionRecord> = regions
        .iter()
        .filter(|r| !r.edited && !r.src_text.trim().is_empty())
        .collect();
    if to_translate.is_empty() {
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
                        "translation": { "type": "string" }
                    },
                    "required": ["region_id", "translation"]
                }
            }
        },
        "required": ["translations"]
    });

    let mut all_translations = Vec::new();
    for (idx, chunk) in to_translate.chunks(30).enumerate() {
        engine.check_api_budget(chapter_id, &settings.budgets).await?;
        let batch_key = format!("translate_{:03}", idx + 1);
        let payload_items: Vec<serde_json::Value> = chunk
            .iter()
            .map(|r| json!({ "region_id": r.id, "src_text": r.src_text }))
            .collect();
        let input_json = serde_json::to_string(&payload_items)?;
        let input_hash = sha256_hex(format!("{input_json}:{}", series.glossary_json).as_bytes());
        let job_id = engine
            .enqueue_job(chapter_id, PipelineStep::Translate, &batch_key, &input_hash)
            .await?;

        let req = UnifiedRequest {
            model: profile.model.clone(),
            system: prompt.text.clone(),
            messages: vec![ChatMessage {
                role: "user".into(),
                parts: vec![ContentPart {
                    text: Some(format!(
                        "Series: {}\nGlossary (must follow strictly): {}\nDialogues to translate to Vietnamese:\n{}",
                        series.name, series.glossary_json, input_json
                    )),
                    image_path: None,
                }],
            }],
            json_schema: Some(schema.clone()),
            temperature: Some(profile.temperature),
            max_tokens: Some(4096),
        };

        let provider_clone = provider.clone();
        let pool_clone = pool.clone();
        let model_name = profile.model.clone();
        let prompt_ver = prompt.version.clone();
        let jid = job_id.clone();

        let out_str = engine
            .execute_job(
                &job_id,
                chapter_id,
                PipelineStep::Translate,
                &batch_key,
                ResourceKind::Api,
                move |_token| {
                    let provider = provider_clone.clone();
                    let req = req.clone();
                    let pool = pool_clone.clone();
                    let model_name = model_name.clone();
                    let prompt_ver = prompt_ver.clone();
                    let jid = jid.clone();
                    async move {
                        let t0 = Instant::now();
                        let (parsed, resp) =
                            generate_validated_json::<TranslateBatchOutput>(&provider, req)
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
                        serde_json::to_string(&parsed)
                            .map_err(|e| JobError::Permanent(e.to_string()))
                    }
                },
            )
            .await
            .map_err(|e| anyhow!(e.to_string()))?;

        let batch: TranslateBatchOutput = serde_json::from_str(&out_str)?;
        for item in batch.translations {
            sqlx::query(
                "UPDATE text_regions SET translation = ? WHERE id = ? AND edited = 0",
            )
            .bind(&item.translation)
            .bind(&item.region_id)
            .execute(pool)
            .await?;
            all_translations.push(item);
        }
    }

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    write_atomic(
        &chapter_dir.join("ai").join("translation.json"),
        serde_json::to_string_pretty(&all_translations)?.as_bytes(),
    )?;
    let _ = engine
        .mark_downstream_stale(chapter_id, PipelineStep::Translate)
        .await;

    list_chapter_text_regions(pool, chapter_id).await
}

/// Step 7: Generates Vietnamese narration script segments + chapter continuity summary.
pub async fn run_generate_script_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    target_minutes: f32,
) -> Result<Vec<ScriptSegmentRecord>> {
    let settings = load_settings(pool).await?;
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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
    let scenes_raw = std::fs::read_to_string(chapter_dir.join("ai").join("scenes.json"))
        .unwrap_or_else(|_| "[]".to_string());
    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    let regions = list_chapter_text_regions(pool, chapter_id).await?;
    let panels = list_chapter_panels(pool, chapter_id).await?;
    let characters = list_characters(pool, &series.id).await?;
    let prev_summaries =
        list_previous_chapter_summaries(pool, &series.id, chapter_id, 3).await?;

    // Include split panels per page, or whole-page ID for any unsplit page
    let mut panel_ids: Vec<String> = Vec::new();
    for page in &pages {
        let p_ids: Vec<String> = panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .map(|p| p.id.clone())
            .collect();
        if p_ids.is_empty() {
            panel_ids.push(page.id.clone());
        } else {
            panel_ids.extend(p_ids);
        }
    }
    let dialogue_lines: Vec<serde_json::Value> = regions
        .iter()
        .map(|r| {
            json!({
                "panel_id": r.panel_id,
                "src": r.src_text,
                "vi": r.translation,
            })
        })
        .collect();

    // Context budget guard: keep glossary intact, trim older summaries first if large
    let mut prev_text = serde_json::to_string(&prev_summaries)?;
    if prev_text.len() > 6000 {
        prev_text.truncate(6000);
    }

    let prompt = load_prompt("script");
    let user_payload = format!(
        "Series: {} (Chapter {}, {} pages, {} panels total)\nStyle prompt: {}\nTarget duration: {:.1} minutes (~{} Vietnamese words)\nIMPORTANT COVERAGE RULE: You MUST narrate the ENTIRE chapter from the first panel to the last panel across ALL {} pages, assigning EVERY panel_id in reading order across your segments (group multiple consecutive panel_ids per segment when there are many panels). Do NOT stop after page 1.\nGlossary (strict): {}\nCharacters: {}\nPrevious chapters summary: {}\nAvailable panel IDs in reading order: {}\nVision scenes: {}\nTranslated dialogues: {}",
        series.name,
        chapter.number,
        pages.len(),
        panel_ids.len(),
        series.style_prompt,
        target_minutes,
        (target_minutes * 155.0).round() as u32,
        pages.len(),
        series.glossary_json,
        serde_json::to_string(&characters)?,
        prev_text,
        serde_json::to_string(&panel_ids)?,
        scenes_raw,
        serde_json::to_string(&dialogue_lines)?
    );

    let input_hash = sha256_hex(user_payload.as_bytes());
    let job_id = engine
        .enqueue_job(chapter_id, PipelineStep::Script, "chapter_script", &input_hash)
        .await?;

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
                        "panel_ids": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["text", "panel_ids"]
                }
            }
        },
        "required": ["chapter_summary", "segments"]
    });

    let req = UnifiedRequest {
        model: profile.model.clone(),
        system: prompt.text.clone(),
        messages: vec![ChatMessage {
            role: "user".into(),
            parts: vec![ContentPart {
                text: Some(user_payload),
                image_path: None,
            }],
        }],
        json_schema: Some(schema),
        temperature: Some(profile.temperature),
        max_tokens: Some(6144),
    };

    let pool_clone = pool.clone();
    let model_name = profile.model.clone();
    let prompt_ver = prompt.version.clone();
    let jid = job_id.clone();

    let out_str = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::Script,
            "chapter_script",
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
                        generate_validated_json::<ScriptGenOutput>(&provider, req)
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
                    serde_json::to_string(&parsed)
                        .map_err(|e| JobError::Permanent(e.to_string()))
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let generated: ScriptGenOutput = serde_json::from_str(&out_str)?;
    if !generated.chapter_summary.trim().is_empty() {
        update_chapter_summary(pool, chapter_id, &generated.chapter_summary).await?;
    }

    let rows: Vec<(String, Vec<String>, String)> = generated
        .segments
        .iter()
        .map(|s| {
            let h = sha256_hex(s.text.as_bytes());
            (s.text.clone(), s.panel_ids.clone(), h)
        })
        .collect();

    let saved = replace_unedited_script_segments(pool, chapter_id, &rows).await?;
    write_atomic(
        &chapter_dir.join("ai").join("script.json"),
        serde_json::to_string_pretty(&generated)?.as_bytes(),
    )?;
    let _ = engine
        .mark_downstream_stale(chapter_id, PipelineStep::Script)
        .await;

    Ok(saved)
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
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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
                    serde_json::to_string(&parsed)
                        .map_err(|e| JobError::Permanent(e.to_string()))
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
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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
                    serde_json::to_string(&parsed)
                        .map_err(|e| JobError::Permanent(e.to_string()))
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

#[allow(dead_code)]
fn _keep_scene_dialogue_used(_d: &SceneDialogue) {}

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
    engine.check_api_budget(chapter_id, &settings.budgets).await?;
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
            text: Some(format!("Panel ID: {} (position #{}/{})", p.id, idx + 1, panels.len())),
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
                    serde_json::to_string(&parsed)
                        .map_err(|e| JobError::Permanent(e.to_string()))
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
