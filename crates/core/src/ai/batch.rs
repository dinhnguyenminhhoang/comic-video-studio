//! Splits chapter-wide AI work into small per-page requests so that no single response
//! can outgrow the model's output limit.

use crate::ai::pricing::estimate_cost_usd;
use crate::ai::providers::{InvalidOutput, generate_validated_json_with_check};
use crate::ai::{LlmProvider, ModelInfo, ProviderCaps, UnifiedRequest, UnifiedResponse};
use crate::db::{SqlitePool, record_api_call};
use crate::models::{PanelBbox, PanelRecord, ProviderId};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::Instant;

/// Panels (images) per vision request when calling HTTP proxies. Kept at 3 so with up to 2
/// preceding neighbor panels (`vision_neighbors`) every request stays <= 5 images, preventing
/// OpenAI-compatible / Codex proxies from silently dropping the oldest image (`[image omitted]`).
pub const VISION_PANELS_PER_REQUEST: usize = 3;
/// Panels (images) per vision request in local Agent Handoff mode: 8 panels keeps razor-sharp
/// visual attention on every speech bubble and facial expression while parallel subagents handle throughput.
pub const HANDOFF_VISION_PANELS_PER_REQUEST: usize = 8;
/// Panels per narration request: a whole page in practice.
pub const SCRIPT_PANELS_PER_REQUEST: usize = 12;
/// Panels per narration request in local Agent Handoff mode (rich literary pacing per part).
pub const HANDOFF_SCRIPT_PANELS_PER_REQUEST: usize = 24;
/// Dialogue lines per translation request.
pub const TRANSLATE_LINES_PER_REQUEST: usize = 30;
/// Dialogue lines per translation request in local Agent Handoff mode.
pub const HANDOFF_TRANSLATE_LINES_PER_REQUEST: usize = 50;
pub const MAX_OUTPUT_TOKENS: u32 = 32_768;

/// A bounded request covering one page shard or a few adjacent pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageUnit<T> {
    /// 1-based page number.
    pub page_no: usize,
    pub end_page_no: usize,
    /// 1-based part within the page.
    pub part: usize,
    pub parts: usize,
    pub items: Vec<T>,
}

impl<T> PageUnit<T> {
    /// Stable job `item_key`.
    pub fn key(&self) -> String {
        if self.end_page_no != self.page_no {
            return format!("pages_{:03}_{:03}", self.page_no, self.end_page_no);
        }
        format!("page_{:03}_{}", self.page_no, self.part)
    }

    /// Human readable name used in progress and error messages.
    pub fn label(&self) -> String {
        if self.end_page_no != self.page_no {
            return format!("trang {}–{}", self.page_no, self.end_page_no);
        }
        if self.parts > 1 {
            format!("trang {} (phần {}/{})", self.page_no, self.part, self.parts)
        } else {
            format!("trang {}", self.page_no)
        }
    }
}

/// Turns `(page_no, items)` into units of at most `max` items. Pages without items are skipped.
pub fn page_units<T: Clone>(pages: Vec<(usize, Vec<T>)>, max: usize) -> Vec<PageUnit<T>> {
    let max = max.max(1);
    let mut units = Vec::new();
    for (page_no, items) in pages {
        let parts = items.len().div_ceil(max);
        for (i, chunk) in items.chunks(max).enumerate() {
            units.push(PageUnit {
                page_no,
                end_page_no: page_no,
                part: i + 1,
                parts,
                items: chunk.to_vec(),
            });
        }
    }
    units
}

/// Pack small, unfinished pages into bounded requests. Cached pages and split pages
/// remain separate, preserving their existing job identities and manual checkpoints.
pub fn pack_missing_units<T: Clone>(
    units: Vec<PageUnit<T>>,
    cached: &[bool],
    max_items: usize,
    max_pages: usize,
) -> Vec<PageUnit<T>> {
    let mut packed: Vec<PageUnit<T>> = Vec::new();
    let mut can_merge = false;
    for (i, unit) in units.into_iter().enumerate() {
        let cached = cached.get(i).copied().unwrap_or(false);
        let small = !cached && unit.parts == 1;
        if small
            && can_merge
            && let Some(last) = packed.last_mut()
            && unit.page_no == last.end_page_no + 1
            && unit.page_no - last.page_no < max_pages.max(1)
            && last.items.len() + unit.items.len() <= max_items.max(1)
        {
            last.end_page_no = unit.end_page_no;
            last.items.extend(unit.items);
            continue;
        }
        can_merge = small;
        packed.push(unit);
    }
    packed
}

/// Integer allocation preserves the chapter budget even for hundreds of short pages.
pub fn proportional_words(
    total: usize,
    positions: impl IntoIterator<Item = usize>,
    count: usize,
) -> usize {
    let count = count.max(1);
    positions
        .into_iter()
        .map(|i| total * (i + 1) / count - total * i / count)
        .sum()
}

/// Calibrate Vietnamese whitespace words (mostly syllables) against this voice's saved
/// audio. Without samples, 260 syllables/minute is a conservative natural reading rate.
pub async fn narration_word_budget(
    pool: &SqlitePool,
    cfg: &crate::models::TtsConfig,
    minutes: f32,
) -> Result<usize> {
    anyhow::ensure!(
        minutes.is_finite() && minutes > 0.0,
        "Thời lượng mục tiêu phải lớn hơn 0."
    );
    let samples: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT text, duration_ms, audio_config_json FROM script_segments WHERE audio_voice = ? AND audio_file IS NOT NULL AND duration_ms BETWEEN 2000 AND 60000 ORDER BY rowid DESC LIMIT 60"
    ).bind(&cfg.voice).fetch_all(pool).await?;
    let mut rates = samples
        .into_iter()
        .filter_map(|(text, ms, config)| {
            let old: crate::models::TtsConfig = serde_json::from_str(config.as_deref()?).ok()?;
            if old.backend != cfg.backend || !old.speed.is_finite() || old.speed <= 0.0 {
                return None;
            }
            let rate =
                text.split_whitespace().count() as f64 * 60_000.0 / ms as f64 / old.speed as f64;
            (80.0..=500.0).contains(&rate).then_some(rate)
        })
        .collect::<Vec<_>>();
    rates.sort_by(f64::total_cmp);
    let rate = if rates.len() >= 5 {
        rates[rates.len() / 2]
    } else {
        260.0
    };
    Ok((minutes as f64 * rate * cfg.speed.clamp(0.5, 2.0) as f64)
        .round()
        .max(1.0) as usize)
}

/// Runs one unit of work. When the response is cut off or unreadable the items are halved and
/// retried; when the response skips some items only those are requested again. Items the model
/// keeps skipping are left out, and the unit fails only if no request produced anything.
///
/// `build` receives the items to request and the outputs already collected for this unit.
/// `missing` returns the requested items that an output did not cover.
pub async fn generate_split<I, T>(
    provider: &dyn LlmProvider,
    items: Vec<I>,
    build: impl Fn(&[I], &[T]) -> UnifiedRequest + Send + Sync,
    missing: impl Fn(&[I], &T) -> Vec<I> + Send + Sync,
) -> Result<Vec<T>>
where
    I: Send + Sync,
    T: DeserializeOwned + Send + Sync,
{
    generate_split_checked(provider, items, build, missing, |_, _| Ok(())).await
}

/// Same as `generate_split`, plus a semantic/quality check on each parsed chunk response.
pub async fn generate_split_checked<I, T>(
    provider: &dyn LlmProvider,
    items: Vec<I>,
    build: impl Fn(&[I], &[T]) -> UnifiedRequest + Send + Sync,
    missing: impl Fn(&[I], &T) -> Vec<I> + Send + Sync,
    check: impl Fn(&[I], &T) -> std::result::Result<(), String> + Send + Sync,
) -> Result<Vec<T>>
where
    I: Send + Sync,
    T: DeserializeOwned + Send + Sync,
{
    let requested = items.len();
    let mut outputs: Vec<T> = Vec::new();
    let mut pending: Vec<Vec<I>> = vec![items];
    while let Some(mut chunk) = pending.pop() {
        if chunk.is_empty() {
            continue;
        }
        let req = build(&chunk, &outputs);
        match generate_validated_json_with_check::<T, _>(provider, req, |parsed| {
            check(&chunk, parsed)
        })
        .await
        {
            Ok((parsed, _)) => {
                let rest = missing(&chunk, &parsed);
                if rest.len() >= chunk.len() {
                    // No progress: asking again would loop forever.
                    continue;
                }
                outputs.push(parsed);
                if !rest.is_empty() {
                    pending.push(rest);
                }
            }
            Err(err) if chunk.len() > 1 && err.downcast_ref::<InvalidOutput>().is_some() => {
                let second = chunk.split_off(chunk.len() / 2);
                // Stack order: the first half is processed first.
                pending.push(second);
                pending.push(chunk);
            }
            Err(err) => return Err(err),
        }
    }
    if outputs.is_empty() && requested > 0 {
        return Err(anyhow!(
            "AI không trả về kết quả cho mục nào trong {requested} mục đã gửi."
        ));
    }
    Ok(outputs)
}

/// Successfully analyzed Vision chunks and the items that neither model could cover.
#[derive(Debug)]
pub struct VisionSplitResult<I, T> {
    pub outputs: Vec<T>,
    pub missing: Vec<I>,
}
/// Why a single Vision item needs its dedicated fallback request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisionFallbackReason {
    NoUsableItems,
    InvalidOutput,
    ProviderError,
}
/// Vision-only recovery that also halves a response containing no usable requested items.
///
/// Every retry either splits a chunk or removes at least one covered item. For nonempty
/// input, chunk attempts are bounded by `2 * items.len() - 1` (excluding JSON corrections).
/// An unresolved singleton gets at most one custom fallback call. Other task types retain
/// `generate_split_checked`'s existing behavior.
///
/// `missing` may discard unusable or unrequested output before it is retained. Its final
/// argument and `invalid_output`'s final argument identify fallback responses, allowing the
/// caller to report the correct model without exposing raw AI responses. Fallback output is
/// checked in the same way as primary output. Invalid or empty fallback results remain in
/// `missing`, even when no item succeeds; other provider errors are returned immediately.
pub async fn generate_vision_split_checked<I, T, F, Fut>(
    provider: &dyn LlmProvider,
    items: Vec<I>,
    build: impl Fn(&[I], &[T]) -> UnifiedRequest + Send + Sync,
    missing: impl Fn(&[I], &mut T, bool) -> Vec<I> + Send + Sync,
    check: impl Fn(&[I], &T) -> std::result::Result<(), String> + Send + Sync,
    invalid_output: impl Fn(&[I], bool) + Send + Sync,
    fallback: F,
) -> Result<VisionSplitResult<I, T>>
where
    I: Clone + Send + Sync,
    T: DeserializeOwned + Send + Sync,
    F: Fn(I, VisionFallbackReason) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Option<T>>> + Send,
{
    generate_vision_split_with_recovery(
        provider,
        items,
        build,
        missing,
        check,
        invalid_output,
        |_| false,
        |chunk, reason| fallback(chunk.into_iter().next().unwrap(), reason),
    )
    .await
}

/// Extends Vision recovery to provider failures when the caller's retry policy allows it.
/// Provider failures send the original chunk to fallback without making smaller primary
/// requests. A missing fallback preserves the original error; local/budget errors should
/// always be rejected by `recover_provider_error`. The callback can also request immediate
/// fallback after the primary output has failed its correction pass.
#[allow(clippy::too_many_arguments)]
pub async fn generate_vision_split_with_recovery<I, T, F, Fut>(
    provider: &dyn LlmProvider,
    items: Vec<I>,
    build: impl Fn(&[I], &[T]) -> UnifiedRequest + Send + Sync,
    missing: impl Fn(&[I], &mut T, bool) -> Vec<I> + Send + Sync,
    check: impl Fn(&[I], &T) -> std::result::Result<(), String> + Send + Sync,
    invalid_output: impl Fn(&[I], bool) + Send + Sync,
    recover_provider_error: impl Fn(&anyhow::Error) -> bool + Send + Sync,
    fallback: F,
) -> Result<VisionSplitResult<I, T>>
where
    I: Clone + Send + Sync,
    T: DeserializeOwned + Send + Sync,
    F: Fn(Vec<I>, VisionFallbackReason) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Option<T>>> + Send,
{
    let mut outputs = Vec::new();
    let mut uncovered = Vec::new();
    let mut pending = vec![items];
    while let Some(mut chunk) = pending.pop() {
        if chunk.is_empty() {
            continue;
        }
        let req = build(&chunk, &outputs);
        let mut provider_error = None;
        let mut fallback_now = false;
        let reason = match generate_validated_json_with_check::<T, _>(provider, req, |parsed| {
            check(&chunk, parsed)
        })
        .await
        {
            Ok((mut parsed, _)) => {
                let rest = missing(&chunk, &mut parsed, false);
                if rest.len() < chunk.len() {
                    outputs.push(parsed);
                    if !rest.is_empty() {
                        pending.push(rest);
                    }
                    continue;
                }
                VisionFallbackReason::NoUsableItems
            }
            Err(err) if err.downcast_ref::<InvalidOutput>().is_some() => {
                invalid_output(&chunk, false);
                fallback_now = recover_provider_error(&err);
                VisionFallbackReason::InvalidOutput
            }
            Err(err) if recover_provider_error(&err) => {
                provider_error = Some(err);
                fallback_now = true;
                VisionFallbackReason::ProviderError
            }
            Err(err) => return Err(err),
        };
        if chunk.len() > 1 && !fallback_now {
            let second = chunk.split_off(chunk.len() / 2);
            // Stack order preserves the requested reading order.
            pending.push(second);
            pending.push(chunk);
            continue;
        }
        match fallback(chunk.clone(), reason).await {
            Ok(Some(mut parsed)) => {
                if check(&chunk, &parsed).is_err() {
                    invalid_output(&chunk, true);
                } else {
                    let rest = missing(&chunk, &mut parsed, true);
                    if rest.len() < chunk.len() {
                        outputs.push(parsed);
                        uncovered.extend(rest);
                        continue;
                    }
                }
            }
            Ok(None) => {
                if let Some(err) = provider_error {
                    return Err(err);
                }
            }
            Err(err) if err.downcast_ref::<InvalidOutput>().is_some() => {
                invalid_output(&chunk, true);
            }
            Err(err) => return Err(err),
        }
        uncovered.extend(chunk);
    }
    Ok(VisionSplitResult {
        outputs,
        missing: uncovered,
    })
}
/// Why a script chunk needs its fallback model or splitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptFallbackReason {
    NoUsableItems,
    InvalidOutput,
    ProviderError,
}

/// Script-specific recovery that tries a configured fallback model on the failing chunk first
/// (keeping narration cohesive across consecutive panels), then halves the chunk if fallback is
/// absent or also produces unusable/invalid output.
///
/// Every loop step either covers at least one item, halves a multi-item chunk, or returns an error
/// on an unresolved singleton. A tracked repeated provider error goes straight to fallback;
/// other provider/budget errors return to job-level retry or pause handling.
pub async fn generate_script_split_checked<I, T, F, Fut>(
    provider: &dyn LlmProvider,
    items: Vec<I>,
    build: impl Fn(&[I], &[T]) -> UnifiedRequest + Send + Sync,
    missing: impl Fn(&[I], &T) -> Vec<I> + Send + Sync,
    check: impl Fn(&[I], &T) -> std::result::Result<(), String> + Send + Sync,
    fallback: F,
) -> Result<Vec<T>>
where
    I: Clone + Send + Sync,
    T: DeserializeOwned + Send + Sync,
    F: Fn(Vec<I>, UnifiedRequest, ScriptFallbackReason) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Option<T>>> + Send,
{
    let requested = items.len();
    let mut outputs: Vec<T> = Vec::new();
    let mut pending: Vec<Vec<I>> = vec![items];
    while let Some(mut chunk) = pending.pop() {
        if chunk.is_empty() {
            continue;
        }
        let req = build(&chunk, &outputs);
        let (reason, primary_err) =
            match generate_validated_json_with_check::<T, _>(provider, req.clone(), |parsed| {
                check(&chunk, parsed)
            })
            .await
            {
                Ok((parsed, _)) => {
                    let rest = missing(&chunk, &parsed);
                    if rest.len() < chunk.len() {
                        outputs.push(parsed);
                        if !rest.is_empty() {
                            pending.push(rest);
                        }
                        continue;
                    }
                    (ScriptFallbackReason::NoUsableItems, None)
                }
                Err(err) if err.downcast_ref::<InvalidOutput>().is_some() => {
                    (ScriptFallbackReason::InvalidOutput, Some(err))
                }
                Err(err) if crate::ai::fallback::fallback_required(&err) => {
                    (ScriptFallbackReason::ProviderError, Some(err))
                }
                Err(err) => return Err(err),
            };

        let mut fallback_used = false;
        let mut fallback_err: Option<anyhow::Error> = None;
        match fallback(chunk.clone(), req, reason).await {
            Ok(Some(parsed)) => {
                fallback_used = true;
                if check(&chunk, &parsed).is_ok() {
                    let rest = missing(&chunk, &parsed);
                    if rest.len() < chunk.len() {
                        outputs.push(parsed);
                        if !rest.is_empty() {
                            pending.push(rest);
                        }
                        continue;
                    }
                }
            }
            Ok(None) => {}
            Err(err) if err.downcast_ref::<InvalidOutput>().is_some() => {
                fallback_used = true;
                fallback_err = Some(err);
            }
            Err(err) => return Err(err),
        }

        if chunk.len() > 1 {
            let second = chunk.split_off(chunk.len() / 2);
            // Stack order preserves the requested reading order.
            pending.push(second);
            pending.push(chunk);
            continue;
        }

        if let Some(err) = fallback_err {
            return Err(err);
        }
        if let Some(err) = primary_err {
            return Err(err);
        }
        return Err(anyhow!(
            "AI không trả về kết quả hợp lệ cho phần này trong {requested} mục đã gửi sau khi tách nhỏ{}.",
            if fallback_used {
                " và thử model dự phòng"
            } else {
                ""
            }
        ));
    }
    if outputs.is_empty() && requested > 0 {
        return Err(anyhow!(
            "AI không trả về kết quả cho mục nào trong {requested} mục đã gửi."
        ));
    }
    Ok(outputs)
}

/// Records token usage for every model response, including ones later rejected as invalid.
pub struct RecordingProvider<'a> {
    pub inner: &'a dyn LlmProvider,
    pub pool: &'a SqlitePool,
    pub job_id: &'a str,
    pub prompt_version: &'a str,
}

#[async_trait]
impl LlmProvider for RecordingProvider<'_> {
    fn id(&self) -> ProviderId {
        self.inner.id()
    }

    fn caps(&self, model: &str) -> ProviderCaps {
        self.inner.caps(model)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        self.inner.list_models().await
    }

    async fn generate(&self, req: UnifiedRequest) -> Result<UnifiedResponse> {
        let model = req.model.clone();
        let started = Instant::now();
        let resp = self.inner.generate(req).await?;
        let cost = estimate_cost_usd(self.inner.id(), &model, &resp.usage);
        let _ = record_api_call(
            self.pool,
            Some(self.job_id),
            self.inner.id(),
            &model,
            self.prompt_version,
            resp.usage.input_tokens,
            resp.usage.output_tokens,
            cost,
            started.elapsed().as_millis() as u64,
        )
        .await;
        Ok(resp)
    }
}

fn polygon_bounds(polygon: &[[i32; 2]]) -> Option<(i64, i64, i64, i64)> {
    let first = polygon.first()?;
    let mut b = (
        first[0] as i64,
        first[1] as i64,
        first[0] as i64,
        first[1] as i64,
    );
    for p in polygon {
        b.0 = b.0.min(p[0] as i64);
        b.1 = b.1.min(p[1] as i64);
        b.2 = b.2.max(p[0] as i64);
        b.3 = b.3.max(p[1] as i64);
    }
    Some(b)
}

/// Picks the panel of the same page that overlaps a text region the most, or the nearest one
/// when the region lies outside every panel. `None` when there is no polygon or no panel.
pub fn assign_region_panel(polygon: &[[i32; 2]], page_panels: &[PanelRecord]) -> Option<String> {
    let (x1, y1, x2, y2) = polygon_bounds(polygon)?;
    page_panels
        .iter()
        .map(|p| {
            let b = &p.bbox;
            let (px1, py1) = (b.x as i64, b.y as i64);
            let (px2, py2) = (px1 + b.w as i64, py1 + b.h as i64);
            let overlap = (x2.min(px2) - x1.max(px1)).max(0) * (y2.min(py2) - y1.max(py1)).max(0);
            // Doubled coordinates keep the centre distance in integers.
            let dx = (x1 + x2) - (px1 + px2);
            let dy = (y1 + y2) - (py1 + py2);
            (p, overlap, dx * dx + dy * dy)
        })
        .max_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)))
        .map(|(p, _, _)| p.id.clone())
}

/// Position of a text region inside a panel crop as `[x1, y1, x2, y2]` on a 0-1000 scale.
pub fn relative_box(polygon: &[[i32; 2]], frame: &PanelBbox) -> Option<[i64; 4]> {
    let (x1, y1, x2, y2) = polygon_bounds(polygon)?;
    let w = (frame.w as i64).max(1);
    let h = (frame.h as i64).max(1);
    let sx = |v: i64| ((v - frame.x as i64) * 1000 / w).clamp(0, 1000);
    let sy = |v: i64| ((v - frame.y as i64) * 1000 / h).clamp(0, 1000);
    Some([sx(x1), sy(y1), sx(x2), sy(y2)])
}

/// Makes narration segments `(text, panel_ids)` cover `unit_ids` exactly once, in reading order.
///
/// Unknown and repeated IDs are dropped, text of a segment left without panels is merged into
/// its neighbour, and panels the model forgot join the preceding segment.
pub fn assign_panel_coverage(
    segments: Vec<(String, Vec<String>)>,
    unit_ids: &[String],
) -> Vec<(String, Vec<String>)> {
    let mut segments: Vec<(String, Vec<String>)> = segments
        .into_iter()
        .filter(|(text, _)| !text.trim().is_empty())
        .collect();
    if segments.is_empty() || unit_ids.is_empty() {
        return Vec::new();
    }

    let order: HashMap<&str, usize> = unit_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    for (_, ids) in &mut segments {
        ids.retain(|id| order.contains_key(id.as_str()) && seen.insert(id.clone()));
    }

    if seen.is_empty() {
        // The model returned no usable ID at all: spread the panels evenly.
        let n = segments.len();
        for (i, id) in unit_ids.iter().enumerate() {
            segments[i * n / unit_ids.len()].1.push(id.clone());
        }
    }

    let mut merged: Vec<(String, Vec<String>)> = Vec::new();
    let mut leading_text = String::new();
    for (text, ids) in segments {
        if ids.is_empty() {
            match merged.last_mut() {
                Some(prev) => {
                    prev.0.push(' ');
                    prev.0.push_str(text.trim());
                }
                None => {
                    leading_text.push_str(text.trim());
                    leading_text.push(' ');
                }
            }
        } else {
            let text = format!("{leading_text}{}", text.trim());
            leading_text.clear();
            merged.push((text, ids));
        }
    }

    let covered: HashSet<String> = merged.iter().flat_map(|(_, ids)| ids.clone()).collect();
    let mut current = 0usize;
    for id in unit_ids {
        if covered.contains(id) {
            if let Some(pos) = merged.iter().position(|(_, ids)| ids.contains(id)) {
                current = pos;
            }
        } else {
            merged[current].1.push(id.clone());
        }
    }
    for (_, ids) in &mut merged {
        ids.sort_by_key(|id| order[id.as_str()]);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TokenUsage;
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockProvider {
        replies: Mutex<VecDeque<Result<UnifiedResponse>>>,
        requests: Mutex<Vec<UnifiedRequest>>,
    }

    impl MockProvider {
        fn new(replies: Vec<Result<UnifiedResponse>>) -> Self {
            Self {
                replies: Mutex::new(replies.into()),
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl LlmProvider for MockProvider {
        fn id(&self) -> ProviderId {
            ProviderId::Custom
        }

        fn caps(&self, _: &str) -> ProviderCaps {
            ProviderCaps {
                vision: true,
                json_schema: false,
                max_images: 10,
            }
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>> {
            Ok(Vec::new())
        }

        async fn generate(&self, req: UnifiedRequest) -> Result<UnifiedResponse> {
            self.requests.lock().unwrap().push(req);
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected mock request")
        }
    }

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    struct TestOutput {
        ids: Vec<usize>,
    }

    fn response(ids: &[usize]) -> Result<UnifiedResponse> {
        Ok(UnifiedResponse {
            text: None,
            json: Some(json!({"ids": ids})),
            usage: TokenUsage::default(),
            finish_reason: "stop".into(),
            raw_id: None,
        })
    }

    fn unreadable_response(truncated: bool) -> Result<UnifiedResponse> {
        Ok(UnifiedResponse {
            text: Some("unparseable answer".into()),
            json: None,
            usage: TokenUsage::default(),
            finish_reason: if truncated { "length" } else { "stop" }.into(),
            raw_id: None,
        })
    }

    fn request(items: &[usize], previous: &[TestOutput]) -> UnifiedRequest {
        UnifiedRequest {
            model: "primary".into(),
            system: json!({
                "items": items,
                "previous": previous.iter().flat_map(|out| out.ids.iter()).collect::<Vec<_>>()
            })
            .to_string(),
            messages: Vec::new(),
            json_schema: None,
            temperature: None,
            max_tokens: None,
            handoff_key: None,
        }
    }

    fn missing(items: &[usize], output: &mut TestOutput, _: bool) -> Vec<usize> {
        output.ids.retain(|id| items.contains(id));
        items
            .iter()
            .copied()
            .filter(|id| !output.ids.contains(id))
            .collect()
    }

    fn ids(outputs: &[TestOutput]) -> Vec<usize> {
        outputs.iter().flat_map(|out| out.ids.clone()).collect()
    }

    #[tokio::test]
    async fn zero_usable_batches_split_in_reading_order_and_stay_bounded() -> Result<()> {
        let provider = MockProvider::new((0..7).map(|_| response(&[])).collect());
        let fallbacks = Mutex::new(Vec::new());
        let result = generate_vision_split_checked(
            &provider,
            vec![1, 2, 3, 4],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| panic!("valid empty JSON is not InvalidOutput"),
            |item, reason| {
                fallbacks.lock().unwrap().push((item, reason));
                async move { Ok((item % 2 == 1).then_some(TestOutput { ids: vec![item] })) }
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1, 3]);
        assert_eq!(result.missing, vec![2, 4]);
        assert_eq!(
            *fallbacks.lock().unwrap(),
            (1..=4)
                .map(|id| (id, VisionFallbackReason::NoUsableItems))
                .collect::<Vec<_>>()
        );
        let requested = provider
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|req| serde_json::from_str::<Value>(&req.system).unwrap()["items"].clone())
            .collect::<Vec<_>>();
        assert_eq!(
            requested,
            vec![
                json!([1, 2, 3, 4]),
                json!([1, 2]),
                json!([1]),
                json!([2]),
                json!([3, 4]),
                json!([3]),
                json!([4]),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn partial_success_is_retained_when_singleton_stays_missing() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[1, 3]), response(&[])]);
        let result = generate_vision_split_checked(
            &provider,
            vec![1, 2, 3],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| panic!("empty output is not InvalidOutput"),
            |item, reason| async move {
                assert_eq!(item, 2);
                assert_eq!(reason, VisionFallbackReason::NoUsableItems);
                Ok(None)
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1, 3]);
        assert_eq!(result.missing, vec![2]);
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(&requests[1].system)?,
            json!({"items": [2], "previous": [1, 3]})
        );
        Ok(())
    }

    #[tokio::test]
    async fn invalid_chunks_report_items_and_use_singleton_fallback() -> Result<()> {
        let provider = MockProvider::new(vec![
            unreadable_response(true),
            response(&[1]),
            unreadable_response(true),
        ]);
        let invalid = Mutex::new(Vec::new());
        let coverage_sources = Mutex::new(Vec::new());
        let result = generate_vision_split_checked(
            &provider,
            vec![1, 2],
            request,
            |items, output, is_fallback| {
                coverage_sources
                    .lock()
                    .unwrap()
                    .push((items.to_vec(), is_fallback));
                missing(items, output, is_fallback)
            },
            |_, _| Ok(()),
            |items, is_fallback| invalid.lock().unwrap().push((items.to_vec(), is_fallback)),
            |item, reason| async move {
                assert_eq!(item, 2);
                assert_eq!(reason, VisionFallbackReason::InvalidOutput);
                Ok(Some(TestOutput { ids: vec![item] }))
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1, 2]);
        assert!(result.missing.is_empty());
        assert_eq!(
            *invalid.lock().unwrap(),
            vec![(vec![1, 2], false), (vec![2], false)]
        );
        assert_eq!(
            *coverage_sources.lock().unwrap(),
            vec![(vec![1], false), (vec![2], true)]
        );
        assert_eq!(provider.requests.lock().unwrap().len(), 3);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_json_and_quality_errors_recover_without_losing_valid_items() -> Result<()> {
        let provider = MockProvider::new(vec![
            unreadable_response(false),
            unreadable_response(false),
            response(&[0]),
            response(&[0]),
            response(&[2]),
        ]);
        let invalid = Mutex::new(Vec::new());
        let result = generate_vision_split_checked(
            &provider,
            vec![1, 2],
            request,
            missing,
            |_, output| {
                if output.ids.contains(&0) {
                    Err("unusable analysis".into())
                } else {
                    Ok(())
                }
            },
            |items, is_fallback| invalid.lock().unwrap().push((items.to_vec(), is_fallback)),
            |item, reason| async move {
                assert_eq!(reason, VisionFallbackReason::InvalidOutput);
                Ok(Some(TestOutput { ids: vec![item] }))
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1, 2]);
        assert!(result.missing.is_empty());
        assert_eq!(
            *invalid.lock().unwrap(),
            vec![(vec![1, 2], false), (vec![1], false)]
        );
        assert_eq!(provider.requests.lock().unwrap().len(), 5);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_fallback_preserves_prior_success_and_reports_missing_item() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[1]), unreadable_response(true)]);
        let invalid = Mutex::new(Vec::new());
        let result = generate_vision_split_checked(
            &provider,
            vec![1, 2],
            request,
            missing,
            |_, _| Ok(()),
            |items, is_fallback| invalid.lock().unwrap().push((items.to_vec(), is_fallback)),
            |_, _| async {
                Err(InvalidOutput {
                    truncated: false,
                    detail: "private response detail that must not reach the observer".into(),
                }
                .into())
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1]);
        assert_eq!(result.missing, vec![2]);
        assert_eq!(
            *invalid.lock().unwrap(),
            vec![(vec![2], false), (vec![2], true)]
        );
        Ok(())
    }

    #[tokio::test]
    async fn fallback_cannot_introduce_unrequested_items() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[999])]);
        let result = generate_vision_split_checked(
            &provider,
            vec![7],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| panic!("unrequested IDs are filtered by coverage"),
            |item, reason| async move {
                assert_eq!(reason, VisionFallbackReason::NoUsableItems);
                Ok(Some(TestOutput {
                    ids: vec![item, 999],
                }))
            },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![7]);
        assert!(result.missing.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn fallback_quality_failure_is_reported_and_left_missing() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[])]);
        let invalid = Mutex::new(Vec::new());
        let result = generate_vision_split_checked(
            &provider,
            vec![7],
            request,
            missing,
            |_, output| {
                if output.ids.contains(&0) {
                    Err("unusable fallback analysis".into())
                } else {
                    Ok(())
                }
            },
            |items, is_fallback| invalid.lock().unwrap().push((items.to_vec(), is_fallback)),
            |_, _| async { Ok(Some(TestOutput { ids: vec![0] })) },
        )
        .await?;
        assert!(result.outputs.is_empty());
        assert_eq!(result.missing, vec![7]);
        assert_eq!(*invalid.lock().unwrap(), vec![(vec![7], true)]);
        Ok(())
    }

    #[tokio::test]
    async fn provider_error_does_not_trigger_split_or_fallback() {
        let provider = MockProvider::new(vec![Err(anyhow!("connection failed"))]);
        let error = generate_vision_split_checked(
            &provider,
            vec![1, 2],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| panic!("provider error is not InvalidOutput"),
            |_, _| async { panic!("provider error must not trigger fallback") },
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "connection failed");
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }

    fn provider_failure() -> anyhow::Error {
        crate::ai::rate_limit::HttpFailure {
            status: 502,
            retry_after_secs: None,
            message: "Could not connect to custom provider".into(),
        }
        .into()
    }

    #[tokio::test]
    async fn validation_uses_the_configured_retry_count() -> Result<()> {
        use crate::ai::fallback::{FallbackState, TrackedPrimary};
        for retries in [0, 1, 3] {
            let provider = MockProvider::new((0..=retries).map(|_| unreadable_response(false)).collect());
            let state = FallbackState::with_retries(true, retries);
            let primary = TrackedPrimary { inner: &provider, state: &state };
            let error = generate_validated_json_with_check::<TestOutput, _>(
                &primary, request(&[1], &[]), |_| Ok(()),
            ).await.unwrap_err();
            assert!(error.is::<InvalidOutput>());
            assert_eq!(provider.requests.lock().unwrap().len(), retries as usize + 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn successful_primary_response_resets_errors_and_switching_stops_primary_calls()
    -> Result<()> {
        use crate::ai::fallback::{
            FallbackState, PrimaryFailure, TrackedPrimary, fallback_required,
        };
        let provider = MockProvider::new(vec![
            Err(provider_failure()),
            response(&[1]),
            Err(provider_failure()),
            Err(provider_failure()),
        ]);
        let state = FallbackState::new(true);
        let primary = TrackedPrimary {
            inner: &provider,
            state: &state,
        };
        assert!(
            primary
                .generate(request(&[1], &[]))
                .await
                .unwrap_err()
                .is::<PrimaryFailure>()
        );
        primary.generate(request(&[1], &[])).await?;
        assert!(
            primary
                .generate(request(&[1], &[]))
                .await
                .unwrap_err()
                .is::<PrimaryFailure>()
        );
        assert!(fallback_required(
            &primary.generate(request(&[1], &[])).await.unwrap_err()
        ));
        assert!(fallback_required(
            &primary.generate(request(&[1], &[])).await.unwrap_err()
        ));
        assert_eq!(provider.requests.lock().unwrap().len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn vision_provider_failure_uses_fallback_after_two_matching_errors() -> Result<()> {
        use crate::ai::fallback::{FallbackState, TrackedPrimary, fallback_required};
        let provider = MockProvider::new((0..2).map(|_| Err(provider_failure())).collect());
        let state = FallbackState::new(true);
        let primary = TrackedPrimary {
            inner: &provider,
            state: &state,
        };
        let fallback = MockProvider::new(vec![response(&[1, 2])]);
        for attempt in 1..=2 {
            let result = generate_vision_split_with_recovery(
                &primary,
                vec![1, 2],
                request,
                missing,
                |_, _| Ok(()),
                |_, _| panic!("provider failure is not invalid output"),
                fallback_required,
                |chunk, reason| {
                    assert_eq!(reason, VisionFallbackReason::ProviderError);
                    assert_eq!(chunk, vec![1, 2]);
                    let fallback = &fallback;
                    async move {
                        let mut req = request(&chunk, &[]);
                        req.model = "gpt-luna-fallback".into();
                        Ok(Some(
                            generate_validated_json_with_check::<TestOutput, _>(
                                fallback,
                                req,
                                |_| Ok(()),
                            )
                            .await?
                            .0,
                        ))
                    }
                },
            )
            .await;
            if attempt < 2 {
                assert!(
                    result
                        .unwrap_err()
                        .downcast_ref::<crate::ai::rate_limit::HttpFailure>()
                        .is_some()
                );
                assert!(fallback.requests.lock().unwrap().is_empty());
            } else {
                let result = result?;
                assert_eq!(ids(&result.outputs), vec![1, 2]);
                assert!(result.missing.is_empty());
            }
        }
        assert_eq!(provider.requests.lock().unwrap().len(), 2);
        let calls = fallback.requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].model, "gpt-luna-fallback");
        Ok(())
    }

    #[tokio::test]
    async fn vision_provider_failure_without_fallback_preserves_original_error() {
        let primary = MockProvider::new(vec![Err(provider_failure())]);
        let error = generate_vision_split_with_recovery::<_, TestOutput, _, _>(
            &primary,
            vec![1, 2],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| {},
            |_| true,
            |_, _| async { Ok(None) },
        )
        .await
        .unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<crate::ai::rate_limit::HttpFailure>()
                .unwrap()
                .status,
            502
        );
        assert_eq!(primary.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn vision_provider_fallback_failure_is_returned_without_looping() {
        let primary = MockProvider::new(vec![Err(provider_failure())]);
        let error = generate_vision_split_with_recovery::<_, TestOutput, _, _>(
            &primary,
            vec![1, 2],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| {},
            |_| true,
            |_, _| async { Err(anyhow!("fallback provider also failed")) },
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "fallback provider also failed");
        assert_eq!(primary.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn vision_provider_fallback_retains_valid_items_and_reports_missing() -> Result<()> {
        let primary = MockProvider::new(vec![Err(provider_failure())]);
        let result = generate_vision_split_with_recovery(
            &primary,
            vec![1, 2],
            request,
            missing,
            |_, _| Ok(()),
            |_, _| {},
            |_| true,
            |_, _| async { Ok(Some(TestOutput { ids: vec![1, 99] })) },
        )
        .await?;
        assert_eq!(ids(&result.outputs), vec![1]);
        assert_eq!(result.missing, vec![2]);
        assert_eq!(primary.requests.lock().unwrap().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn other_tasks_keep_zero_progress_and_singleton_error_behavior() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[])]);
        let error = generate_split_checked(
            &provider,
            vec![1, 2],
            request,
            |items, output| {
                items
                    .iter()
                    .copied()
                    .filter(|id| !output.ids.contains(id))
                    .collect()
            },
            |_, _| Ok(()),
        )
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<InvalidOutput>().is_none());
        assert_eq!(provider.requests.lock().unwrap().len(), 1);

        let provider = MockProvider::new(vec![unreadable_response(true)]);
        let error = generate_split_checked(
            &provider,
            vec![1],
            request,
            |items, _| items.to_vec(),
            |_, _| Ok(()),
        )
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<InvalidOutput>().is_some());
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn script_empty_output_uses_fallback_on_full_chunk_before_splitting() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[])]);
        let fallbacks = Mutex::new(Vec::new());
        let outputs = generate_script_split_checked(
            &provider,
            vec![1, 2, 3, 4],
            request,
            |items, output| {
                if output.ids.is_empty() {
                    items.to_vec()
                } else {
                    Vec::new()
                }
            },
            |_, _| Ok(()),
            |chunk, _req, reason| {
                fallbacks.lock().unwrap().push((chunk.clone(), reason));
                async move { Ok(Some(TestOutput { ids: chunk })) }
            },
        )
        .await?;
        assert_eq!(ids(&outputs), vec![1, 2, 3, 4]);
        assert_eq!(
            *fallbacks.lock().unwrap(),
            vec![(vec![1, 2, 3, 4], ScriptFallbackReason::NoUsableItems)]
        );
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn script_empty_output_without_fallback_splits_and_recovers() -> Result<()> {
        let provider = MockProvider::new(vec![response(&[]), response(&[1, 2]), response(&[3, 4])]);
        let outputs = generate_script_split_checked(
            &provider,
            vec![1, 2, 3, 4],
            request,
            |items, output| {
                if output.ids.is_empty() {
                    items.to_vec()
                } else {
                    Vec::new()
                }
            },
            |_, _| Ok(()),
            |_, _, _| async { Ok(None) },
        )
        .await?;
        assert_eq!(ids(&outputs), vec![1, 2, 3, 4]);
        let requested = provider
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|req| serde_json::from_str::<Value>(&req.system).unwrap()["items"].clone())
            .collect::<Vec<_>>();
        assert_eq!(
            requested,
            vec![json!([1, 2, 3, 4]), json!([1, 2]), json!([3, 4])]
        );
        Ok(())
    }

    #[tokio::test]
    async fn script_invalid_fallback_then_splits_and_recovers_in_reading_order() -> Result<()> {
        let provider = MockProvider::new(vec![
            unreadable_response(true),
            response(&[1, 2]),
            unreadable_response(true),
        ]);
        let fallbacks = Mutex::new(Vec::new());
        let outputs = generate_script_split_checked(
            &provider,
            vec![1, 2, 3, 4],
            request,
            |items, output| {
                if output.ids.is_empty() {
                    items.to_vec()
                } else {
                    Vec::new()
                }
            },
            |_, _| Ok(()),
            |chunk, _req, reason| {
                fallbacks.lock().unwrap().push((chunk.clone(), reason));
                async move {
                    if chunk.len() > 2 {
                        Err(InvalidOutput {
                            truncated: true,
                            detail: "fallback also truncated".into(),
                        }
                        .into())
                    } else {
                        Ok(Some(TestOutput { ids: chunk }))
                    }
                }
            },
        )
        .await?;
        assert_eq!(ids(&outputs), vec![1, 2, 3, 4]);
        assert_eq!(
            *fallbacks.lock().unwrap(),
            vec![
                (vec![1, 2, 3, 4], ScriptFallbackReason::InvalidOutput),
                (vec![3, 4], ScriptFallbackReason::InvalidOutput),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn script_provider_error_does_not_trigger_split_or_fallback() {
        let provider = MockProvider::new(vec![Err(anyhow!("connection failed"))]);
        let error = generate_script_split_checked(
            &provider,
            vec![1, 2],
            request,
            |items, _| items.to_vec(),
            |_, _| Ok(()),
            |_, _, _| async { panic!("provider error must not trigger fallback") },
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "connection failed");
        assert_eq!(provider.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn script_retries_stay_on_fallback_after_two_matching_primary_errors() -> Result<()> {
        use crate::ai::fallback::{FallbackState, TrackedPrimary};
        let provider = MockProvider::new(vec![Err(provider_failure()), Err(provider_failure())]);
        let state = FallbackState::new(true);
        let primary = TrackedPrimary {
            inner: &provider,
            state: &state,
        };
        let fallback_calls = std::sync::atomic::AtomicUsize::new(0);
        for attempt in 1..=3 {
            let result = generate_script_split_checked(
                &primary,
                vec![1, 2],
                request,
                |items, output: &TestOutput| {
                    items
                        .iter()
                        .copied()
                        .filter(|id| !output.ids.contains(id))
                        .collect()
                },
                |_, _| Ok(()),
                |chunk, req, reason| {
                    assert_eq!(reason, ScriptFallbackReason::ProviderError);
                    assert_eq!(req.model, "primary");
                    let call = fallback_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async move {
                        if call == 0 {
                            Err(provider_failure())
                        } else {
                            Ok(Some(TestOutput { ids: chunk }))
                        }
                    }
                },
            )
            .await;
            if attempt < 3 {
                assert!(result.is_err());
            } else {
                assert_eq!(ids(&result?), vec![1, 2]);
            }
        }
        assert_eq!(provider.requests.lock().unwrap().len(), 2);
        assert_eq!(fallback_calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        Ok(())
    }

    #[tokio::test]
    async fn script_singleton_failure_preserves_invalid_output_error() {
        let provider = MockProvider::new(vec![unreadable_response(true)]);
        let error = generate_script_split_checked(
            &provider,
            vec![1],
            request,
            |items, _| items.to_vec(),
            |_, _| Ok(()),
            |_, _, _| async {
                Err(InvalidOutput {
                    truncated: false,
                    detail: "fallback invalid".into(),
                }
                .into())
            },
        )
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<InvalidOutput>().is_some());
        assert!(error.to_string().contains("fallback invalid"));
    }
}
