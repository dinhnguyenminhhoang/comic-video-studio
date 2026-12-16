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
