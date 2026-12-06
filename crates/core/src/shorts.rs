//! Shorts (9:16 / 16:9) planning, heuristic & AI cliffhanger cutting, and ultra-fast rendering.
use crate::ai::pipeline::{AiShortClipProposal, plan_chapter_shorts_ai};
use crate::db::{get_chapter_by_id, get_series_by_id};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    Chapter, LogoPosition, MotionPreset, PanelBbox, PipelineStep, RenderShortsResult, Series,
    ShortAspect, ShortClipSpec, ShortCutMode, ShortsPlanDocument, ShortsSettings, TimelineClip,
    TimelineDocument, TimelineSegment, VideoCard,
};
use crate::process_group::{HideWindow, ProcessGroup};
use crate::render::{
    PrebakedLogo, apply_pcm16_micro_fade, compose_blurred_frame_cached, detect_ffmpeg_capabilities,
    escape_concat_path, escape_ffmpeg_subtitle_path, finalize_vfr_concat_lines,
    load_cropped_source, motion_vf_filter, parse_pcm16_wav, prepare_prebaked_logo,
    prepare_scroll_assets, resolve_ffmpeg_binaries, run_ffmpeg_with_progress, save_jpeg_quality,
    segment_render_hash, video_codec_args,
};
use crate::timeline::{
    build_srt_cues_window, chapter_render_dir, format_srt_timestamp, load_chapter_timeline,
    split_into_subtitle_cues, validate_timeline_sources,
};
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow, ensure};
use futures_util::stream::{self, StreamExt};
use image::imageops::FilterType;
use image::DynamicImage;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool as Pool;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::UNIX_EPOCH;
use tokio::process::Command;

pub const SHORTS_PLAN_FILENAME: &str = "shorts_plan.json";
const AI_PLAN_CACHE_FILENAME: &str = "ai_plan_cache.json";
const SHORT_V_W: u32 = 1080;
const SHORT_V_H: u32 = 1920;

const DRAMA_KEYWORDS: &[&str] = &[
    "bất ngờ",
    "đột nhiên",
    "không ngờ",
    "sốc",
    "bí mật",
    "kinh hoàng",
    "lộ diện",
    "nguy hiểm",
    "hóa ra",
    "sự thật",
    "phản bội",
    "lật kèo",
    "cảnh báo",
    "không thể tin",
    "chấn động",
    "thức tỉnh",
    "tuyệt vọng",
    "chết tiệt",
    "cẩn thận",
    "khoan đã",
    "dừng lại",
    "but",
    "suddenly",
    "however",
    "until",
    "impossible",
    "shocked",
    "little did they know",
    "plot twist",
    "secret",
    "betray",
    "betrayal",
    "truth",
    "revealed",
    "unleashed",
    "terrifying",
    "awakened",
    "wait",
    "stop",
    "no way",
    "danger",
    "trap",
    "ambush",
    "realized",
    "too late",
    "shattered",
];

const HOOK_OPENING_KEYWORDS: &[&str] = &[
    "khoan",
    "tại sao",
    "chuyện gì",
    "không thể nào",
    "cẩn thận",
    "ngay lúc",
    "đúng lúc",
    "bất ngờ",
    "thực ra",
    "bí mật",
    "hãy nhìn",
    "cuối cùng",
    "wait",
    "why",
    "what",
    "impossible",
    "no way",
    "suddenly",
    "just then",
    "watch out",
    "secret",
    "turns out",
    "everyone thought",
    "little did",
    "finally",
];

const DANGLING_END_WORDS: &[&str] = &[
    "và",
    "nhưng",
    "nhưng mà",
    "tuy nhiên",
    "khi",
    "rồi",
    "để",
    "vì",
    "bởi vì",
    "nếu",
    "mà",
    "của",
    "với",
    "trong",
    "trên",
    "dưới",
    "hoặc",
    "hay",
    "thì",
    "nên",
    "tuy",
    "and",
    "but",
    "or",
    "so",
    "because",
    "when",
    "while",
    "if",
    "although",
    "though",
    "until",
    "unless",
    "that",
    "which",
    "who",
    "with",
    "from",
    "into",
    "onto",
    "about",
    "then",
    "however",
    "therefore",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AiPlanCacheEntry {
    cache_key: String,
    proposals: Vec<AiShortClipProposal>,
}

/// Deterministic hash of the chapter timeline's segments so stale Shorts plans are detected.
pub fn timeline_segments_hash(timeline: &TimelineDocument) -> String {
    let payload: Vec<_> = timeline
        .segments
        .iter()
        .map(|s| {
            serde_json::json!({
                "id": s.segment_id,
                "idx": s.idx,
                "text": s.text,
                "dur": s.duration_ms,
                "pause": s.pause_ms,
                "audio": s.audio_abs_path,
            })
        })
        .collect();
    sha256_hex(serde_json::Value::Array(payload).to_string().as_bytes())[..16].to_string()
}

pub async fn chapter_shorts_dir(
    pool: &Pool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<PathBuf> {
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    Ok(render_dir.join("shorts"))
}

pub async fn load_chapter_shorts_plan(
    pool: &Pool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<Option<ShortsPlanDocument>> {
    let shorts_dir = chapter_shorts_dir(pool, ws, chapter_id).await?;
    let path = shorts_dir.join(SHORTS_PLAN_FILENAME);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let mut doc: ShortsPlanDocument = serde_json::from_str(&raw)?;
    for clip in &mut doc.clips {
        if let Some(ref p) = clip.output_abs_path
            && !Path::new(p).is_file()
        {
            clip.output_abs_path = None;
            clip.rendered_duration_ms = None;
            clip.rendered_at = None;
        }
        if let Some(ref p) = clip.srt_abs_path
            && !Path::new(p).is_file()
        {
            clip.srt_abs_path = None;
        }
    }
    Ok(Some(doc))
}

pub async fn save_chapter_shorts_plan(
    pool: &Pool,
    ws: &Workspace,
    plan: &ShortsPlanDocument,
) -> Result<ShortsPlanDocument> {
    crate::project::validate_shorts_settings(&plan.settings)?;
    let timeline = load_chapter_timeline(pool, ws, &plan.chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có timeline.json. Hãy dựng Timeline ở Bước 9 trước."))?;
    ensure!(
        !timeline.segments.is_empty(),
        "Timeline chưa có đoạn nào để cắt Video Short."
    );
    let max_idx = timeline.segments.len() - 1;
    let mut normalized = plan.clone();
    normalized.source_timeline_hash = timeline_segments_hash(&timeline);

    for (pos, clip) in normalized.clips.iter_mut().enumerate() {
        clip.index = pos + 1;
        if clip.id.trim().is_empty() {
            clip.id = format!("short_{:02}_{}", pos + 1, &uuid::Uuid::new_v4().simple().to_string()[..6]);
        }
        clip.start_segment_idx = clip.start_segment_idx.min(max_idx);
        clip.end_segment_idx = clip.end_segment_idx.clamp(clip.start_segment_idx, max_idx);
        clip.hook_title = sanitize_hook_title(&clip.hook_title);
        clip.body_duration_ms = sum_segment_range_ms(&timeline, clip.start_segment_idx, clip.end_segment_idx);
        if let Some(ref card) = clip.intro_override {
            crate::project::validate_video_card("Mở đầu riêng phân đoạn", card)?;
        }
        if let Some(ref card) = clip.outro_override {
            crate::project::validate_video_card("Kết thúc riêng phân đoạn", card)?;
        }
    }

    let shorts_dir = chapter_shorts_dir(pool, ws, &normalized.chapter_id).await?;
    std::fs::create_dir_all(&shorts_dir)?;
    let path = shorts_dir.join(SHORTS_PLAN_FILENAME);
    write_atomic(&path, serde_json::to_string_pretty(&normalized)?.as_bytes())?;
    Ok(normalized)
}

fn seg_total_ms(seg: &TimelineSegment) -> u64 {
    (seg.duration_ms + seg.pause_ms).max(400)
}

fn sum_segment_range_ms(timeline: &TimelineDocument, start: usize, end: usize) -> u64 {
    if timeline.segments.is_empty() || start > end || end >= timeline.segments.len() {
        return 0;
    }
    timeline.segments[start..=end]
        .iter()
        .map(seg_total_ms)
        .sum()
}

fn sanitize_hook_title(raw: &str) -> String {
    let cleaned: String = raw
        .replace(['<', '>', '#'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = cleaned.chars();
    let count = cleaned.chars().count();
    if count <= 60 {
        cleaned
    } else {
        let truncated: String = chars.by_ref().take(57).collect();
        let trimmed = truncated.trim_end();
        format!("{trimmed}…")
    }
}

fn fallback_hook_title(segments: &[TimelineSegment], start: usize, end: usize) -> String {
    let mut best_sentence = String::new();
    let mut best_score = i32::MIN;
    for seg in &segments[start..=end] {
        for raw_sent in seg.text.split(['.', '!', '?', '…', '\n']) {
            let s = raw_sent.trim();
            let chars = s.chars().count();
            if chars < 8 {
                continue;
            }
            let lower = s.to_lowercase();
            let mut score = 0i32;
            if chars <= 54 {
                score += 12;
            }
            if DRAMA_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
                score += 24;
            }
            if seg.text.contains('!') || seg.text.contains('?') {
                score += 10;
            }
            if score > best_score {
                best_score = score;
                best_sentence = s.to_string();
            }
        }
    }
    if best_sentence.is_empty() {
        best_sentence = segments[start].text.trim().to_string();
    }
    let words: Vec<&str> = best_sentence.split_whitespace().collect();
    let mut out = String::new();
    for w in words {
        let next_len = if out.is_empty() {
            w.chars().count()
        } else {
            out.chars().count() + 1 + w.chars().count()
        };
        if next_len > 52 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    if out.is_empty() {
        sanitize_hook_title(&best_sentence)
    } else {
        sanitize_hook_title(&out)
    }
}

fn fallback_caption(
    series_name: &str,
    chapter_number: &str,
    part: usize,
    total: usize,
    hook_title: &str,
    is_highlight: bool,
) -> String {
    let series_tag: String = series_name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let extra_tag = if series_tag.is_empty() {
        String::new()
    } else {
        format!(" #{series_tag}")
    };
    crate::output_labels::short_fallback_caption(
        series_name,
        chapter_number,
        part,
        total,
        hook_title,
        is_highlight,
        &extra_tag,
    )
}

/// Scores how good a cut right AFTER `segments[i]` is for viewer retention.
fn boundary_score(segments: &[TimelineSegment], i: usize) -> f64 {
    if i + 1 >= segments.len() {
        return 40.0;
    }
    let cur = &segments[i];
    let next = &segments[i + 1];
    let trimmed = cur.text.trim();
    let lower = trimmed.to_lowercase();
    let mut score = 0.0f64;

    // Cliffhanger / dramatic sentence endings
    if trimmed.ends_with('?') {
        score += 36.0;
    } else if trimmed.ends_with('!') {
        score += 28.0;
    } else if trimmed.ends_with('…') || trimmed.ends_with("...") {
        score += 32.0;
    } else if trimmed.ends_with('.') {
        score += 10.0;
    } else if trimmed.ends_with(',') || trimmed.ends_with(':') || trimmed.ends_with(';') {
        score -= 40.0;
    } else {
        // Mid-sentence without terminal punctuation
        score -= 32.0;
    }

    // Dangling conjunction check at end of segment
    let last_word = lower
        .trim_end_matches(|c: char| !c.is_alphanumeric())
        .split_whitespace()
        .last()
        .unwrap_or("");
    if DANGLING_END_WORDS.contains(&last_word) {
        score -= 48.0;
    }

    // Dramatic / plot-twist keywords
    if DRAMA_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        score += 22.0;
    }

    // Visual scene transition (different image page between segments)
    let cur_img = cur.clips.last().map(|c| c.image_abs_path.as_str());
    let next_img = next.clips.first().map(|c| c.image_abs_path.as_str());
    if cur_img != next_img {
        score += 14.0;
    }

    // Strong opening hook in the NEXT segment boosts sequential cut quality
    let next_lower = next.text.trim().to_lowercase();
    if HOOK_OPENING_KEYWORDS.iter().any(|kw| next_lower.contains(kw))
        || next.text.contains('!')
        || next.text.contains('?')
    {
        score += 12.0;
    }

    score
}

fn segment_drama_score(seg: &TimelineSegment) -> f64 {
    let t = seg.text.trim();
    let lower = t.to_lowercase();
    let mut s = 0.0;
    if t.contains('!') {
        s += 10.0;
    }
    if t.contains('?') {
        s += 10.0;
    }
    if t.contains('…') || t.contains("...") {
        s += 8.0;
    }
    for kw in DRAMA_KEYWORDS {
        if lower.contains(kw) {
            s += 14.0;
        }
    }
    s
}

fn describe_cut_reason(segments: &[TimelineSegment], start: usize, end: usize) -> String {
    let end_txt = segments[end].text.trim();
    let end_lower = end_txt.to_lowercase();
    let cliff = if end_txt.ends_with('?') {
        "kết thúc ở câu hỏi bỏ lửng"
    } else if end_txt.ends_with('!') {
        "chốt ở tình tiết cao trào"
    } else if end_txt.ends_with('…') || end_txt.ends_with("...") {
        "ngắt nhịp hồi hộp"
    } else if DRAMA_KEYWORDS.iter().any(|kw| end_lower.contains(kw)) {
        "dừng đúng bước ngoặt bất ngờ"
    } else {
        "trọn ý, khớp nhịp chuyển cảnh"
    };
    let dur_s = (segments[start..=end]
        .iter()
        .map(seg_total_ms)
        .sum::<u64>() as f64
        / 1000.0)
        .round() as u64;
    format!("Đoạn #{}-#{} (~{}s): {}.", start + 1, end + 1, dur_s, cliff)
}

/// Deterministic smart heuristic cutter for Sequential (DP partition) and Highlights modes.
pub fn build_heuristic_shorts(
    timeline: &TimelineDocument,
    series_name: &str,
    chapter_number: &str,
    settings: &ShortsSettings,
) -> Vec<ShortClipSpec> {
    let segs = &timeline.segments;
    let n = segs.len();
    if n == 0 {
        return Vec::new();
    }

    let durs: Vec<u64> = segs.iter().map(seg_total_ms).collect();
    let mut prefix = vec![0u64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + durs[i];
    }
    let total_ms = prefix[n];
    let target_ms = (settings.target_duration_sec as u64) * 1000;
    let min_ms = (settings.min_duration_sec as u64) * 1000;
    let max_ms = (settings.max_duration_sec as u64) * 1000;

    let ranges: Vec<(usize, usize)> = match settings.mode {
        ShortCutMode::Sequential => {
            if total_ms <= max_ms {
                vec![(0, n - 1)]
            } else {
                // O(N^2) DP minimizing duration deviation - boundary_score
                let mut dp = vec![f64::INFINITY; n + 1];
                let mut prev = vec![0usize; n + 1];
                dp[0] = 0.0;

                for j in 1..=n {
                    let is_final = j == n;
                    for i in (0..j).rev() {
                        let span_ms = prefix[j] - prefix[i];
                        // Allow single-segment spans if one segment exceeds max_ms
                        let single_seg = j - i == 1;
                        if span_ms > max_ms && !single_seg {
                            break;
                        }
                        if dp[i].is_infinite() {
                            continue;
                        }
                        let too_short = span_ms < min_ms && !single_seg;
                        if too_short && !is_final {
                            // Still allow if desperate, with heavy penalty
                            let short_sec = (min_ms - span_ms) as f64 / 1000.0;
                            let dev = (target_ms as f64 - span_ms as f64).abs() / 1000.0;
                            let b_score = if is_final { 20.0 } else { boundary_score(segs, j - 1) };
                            let cost = dp[i] + dev * 1.4 + short_sec * 6.0 - b_score + 12.0;
                            if cost < dp[j] {
                                dp[j] = cost;
                                prev[j] = i;
                            }
                            continue;
                        }
                        let dev_sec = (span_ms as f64 - target_ms as f64).abs() / 1000.0;
                        let tail_penalty = if is_final && span_ms < min_ms / 2 && !single_seg {
                            ((min_ms / 2 - span_ms) as f64 / 1000.0) * 4.0
                        } else {
                            0.0
                        };
                        let b_score = if is_final { 25.0 } else { boundary_score(segs, j - 1) };
                        let cost = dp[i] + dev_sec * 1.6 + tail_penalty - b_score + 10.0;
                        if cost < dp[j] {
                            dp[j] = cost;
                            prev[j] = i;
                        }
                    }
                }

                let mut out = Vec::new();
                let mut cur = n;
                while cur > 0 {
                    let start = prev[cur];
                    out.push((start, cur - 1));
                    cur = start;
                }
                out.reverse();

                // Merge tiny trailing slice (< 12s) into previous clip if combined <= max_ms + 12s
                if out.len() >= 2 {
                    let (last_s, last_e) = *out.last().unwrap();
                    let last_ms = prefix[last_e + 1] - prefix[last_s];
                    if last_ms < 12_000 {
                        let (prev_s, _) = out[out.len() - 2];
                        let combined_ms = prefix[last_e + 1] - prefix[prev_s];
                        if combined_ms <= max_ms + 12_000 {
                            out.pop();
                            out.last_mut().unwrap().1 = last_e;
                        }
                    }
                }
                out
            }
        }
        ShortCutMode::Highlights => {
            if total_ms <= max_ms {
                vec![(0, n - 1)]
            } else {
                let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
                for i in 0..n {
                    let open_bonus = {
                        let t = segs[i].text.trim().to_lowercase();
                        let mut b = 0.0;
                        if HOOK_OPENING_KEYWORDS.iter().any(|kw| t.contains(kw)) {
                            b += 16.0;
                        }
                        if t.contains('!') || t.contains('?') {
                            b += 10.0;
                        }
                        b
                    };
                    for j in i..n {
                        let span_ms = prefix[j + 1] - prefix[i];
                        if span_ms > max_ms && j > i {
                            break;
                        }
                        if span_ms < min_ms && !(i == 0 && j == n - 1) && j > i {
                            continue;
                        }
                        let drama_sum: f64 = segs[i..=j].iter().map(segment_drama_score).sum();
                        let end_b = boundary_score(segs, j);
                        let dev_sec = (span_ms as f64 - target_ms as f64).abs() / 1000.0;
                        let score = open_bonus + drama_sum * 0.7 + end_b - dev_sec * 1.1;
                        candidates.push((score, i, j));
                    }
                }
                if candidates.is_empty() {
                    vec![(0, n - 1)]
                } else {
                    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
                    let max_pick = settings.max_highlights.max(1) as usize;
                    let mut chosen: Vec<(usize, usize)> = Vec::new();
                    for (_, s, e) in candidates {
                        if chosen.len() >= max_pick {
                            break;
                        }
                        let overlaps = chosen.iter().any(|&(cs, ce)| s <= ce && e >= cs);
                        if !overlaps {
                            chosen.push((s, e));
                        }
                    }
                    chosen.sort_by_key(|&(s, _)| s);
                    chosen
                }
            }
        }
    };

    let total_parts = ranges.len();
    let is_highlight = settings.mode == ShortCutMode::Highlights;
    ranges
        .into_iter()
        .enumerate()
        .map(|(idx, (start, end))| {
            let part = idx + 1;
            let hook_title = fallback_hook_title(segs, start, end);
            let caption =
                fallback_caption(series_name, chapter_number, part, total_parts, &hook_title, is_highlight);
            ShortClipSpec {
                id: format!("short_{:02}", part),
                index: part,
                enabled: true,
                hook_title,
                caption,
                cut_reason: describe_cut_reason(segs, start, end),
                start_segment_idx: start,
                end_segment_idx: end,
                body_duration_ms: prefix[end + 1] - prefix[start],
                intro_override: None,
                outro_override: None,
                output_abs_path: None,
                srt_abs_path: None,
                rendered_duration_ms: None,
                rendered_at: None,
            }
        })
        .collect()
}

/// Validates and repairs AI-proposed cut ranges into clean, valid `ShortClipSpec`s.
pub fn normalize_ai_proposals(
    proposals: Vec<AiShortClipProposal>,
    timeline: &TimelineDocument,
    series_name: &str,
    chapter_number: &str,
    settings: &ShortsSettings,
) -> Vec<ShortClipSpec> {
    let n = timeline.segments.len();
    if n == 0 {
        return Vec::new();
    }
    if proposals.is_empty() {
        return build_heuristic_shorts(timeline, series_name, chapter_number, settings);
    }

    let max_idx = n - 1;
    let mut cleaned: Vec<AiShortClipProposal> = proposals
        .into_iter()
        .map(|mut p| {
            p.start_segment_idx = p.start_segment_idx.min(max_idx);
            p.end_segment_idx = p.end_segment_idx.clamp(p.start_segment_idx, max_idx);
            p.hook_title = sanitize_hook_title(&p.hook_title);
            p
        })
        .collect();
    cleaned.sort_by_key(|p| (p.start_segment_idx, p.end_segment_idx));

    match settings.mode {
        ShortCutMode::Sequential => {
            // Repair gaps/overlaps so 0..=max_idx is partitioned contiguously
            let mut repaired: Vec<AiShortClipProposal> = Vec::new();
            let mut cursor = 0usize;
            for mut p in cleaned {
                if cursor > max_idx {
                    break;
                }
                if p.end_segment_idx < cursor {
                    continue;
                }
                p.start_segment_idx = cursor;
                if p.end_segment_idx < p.start_segment_idx {
                    p.end_segment_idx = p.start_segment_idx;
                }
                cursor = p.end_segment_idx + 1;
                repaired.push(p);
            }
            if repaired.is_empty() {
                return build_heuristic_shorts(timeline, series_name, chapter_number, settings);
            }
            if cursor <= max_idx {
                let tail_ms = sum_segment_range_ms(timeline, cursor, max_idx);
                if tail_ms < 12_000 {
                    repaired.last_mut().unwrap().end_segment_idx = max_idx;
                } else {
                    let tail_clips = build_heuristic_shorts(
                        &TimelineDocument {
                            segments: timeline.segments[cursor..=max_idx].to_vec(),
                            ..timeline.clone()
                        },
                        series_name,
                        chapter_number,
                        settings,
                    );
                    for tc in tail_clips {
                        repaired.push(AiShortClipProposal {
                            start_segment_idx: cursor + tc.start_segment_idx,
                            end_segment_idx: cursor + tc.end_segment_idx,
                            hook_title: tc.hook_title,
                            caption: tc.caption,
                            cut_reason: tc.cut_reason,
                        });
                    }
                }
            }
            let total = repaired.len();
            repaired
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let part = i + 1;
                    let hook = if p.hook_title.is_empty() {
                        fallback_hook_title(&timeline.segments, p.start_segment_idx, p.end_segment_idx)
                    } else {
                        p.hook_title
                    };
                    let caption = if p.caption.trim().is_empty() {
                        fallback_caption(series_name, chapter_number, part, total, &hook, false)
                    } else {
                        p.caption.trim().to_string()
                    };
                    let reason = if p.cut_reason.trim().is_empty() {
                        describe_cut_reason(&timeline.segments, p.start_segment_idx, p.end_segment_idx)
                    } else {
                        p.cut_reason.trim().to_string()
                    };
                    ShortClipSpec {
                        id: format!("short_{:02}", part),
                        index: part,
                        enabled: true,
                        hook_title: hook,
                        caption,
                        cut_reason: reason,
                        start_segment_idx: p.start_segment_idx,
                        end_segment_idx: p.end_segment_idx,
                        body_duration_ms: sum_segment_range_ms(
                            timeline,
                            p.start_segment_idx,
                            p.end_segment_idx,
                        ),
                        intro_override: None,
                        outro_override: None,
                        output_abs_path: None,
                        srt_abs_path: None,
                        rendered_duration_ms: None,
                        rendered_at: None,
                    }
                })
                .collect()
        }
        ShortCutMode::Highlights => {
            let max_pick = settings.max_highlights.max(1) as usize;
            let mut chosen: Vec<AiShortClipProposal> = Vec::new();
            for p in cleaned {
                if chosen.len() >= max_pick {
                    break;
                }
                let overlaps = chosen.iter().any(|c| {
                    p.start_segment_idx <= c.end_segment_idx
                        && p.end_segment_idx >= c.start_segment_idx
                });
                if !overlaps {
                    chosen.push(p);
                }
            }
            if chosen.is_empty() {
                return build_heuristic_shorts(timeline, series_name, chapter_number, settings);
            }
            let total = chosen.len();
            chosen
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let part = i + 1;
                    let hook = if p.hook_title.is_empty() {
                        fallback_hook_title(&timeline.segments, p.start_segment_idx, p.end_segment_idx)
                    } else {
                        p.hook_title
                    };
                    let caption = if p.caption.trim().is_empty() {
                        fallback_caption(series_name, chapter_number, part, total, &hook, true)
                    } else {
                        p.caption.trim().to_string()
                    };
                    let reason = if p.cut_reason.trim().is_empty() {
                        describe_cut_reason(&timeline.segments, p.start_segment_idx, p.end_segment_idx)
                    } else {
                        p.cut_reason.trim().to_string()
                    };
                    ShortClipSpec {
                        id: format!("short_{:02}", part),
                        index: part,
                        enabled: true,
                        hook_title: hook,
                        caption,
                        cut_reason: reason,
                        start_segment_idx: p.start_segment_idx,
                        end_segment_idx: p.end_segment_idx,
                        body_duration_ms: sum_segment_range_ms(
                            timeline,
                            p.start_segment_idx,
                            p.end_segment_idx,
                        ),
                        intro_override: None,
                        outro_override: None,
                        output_abs_path: None,
                        srt_abs_path: None,
                        rendered_duration_ms: None,
                        rendered_at: None,
                    }
                })
                .collect()
        }
    }
}

/// Plans Short segments for a chapter using AI (with cache & automatic heuristic fallback).
pub async fn plan_chapter_shorts(
    pool: &Pool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    settings_override: Option<ShortsSettings>,
    force_ai: bool,
) -> Result<ShortsPlanDocument> {
    let timeline = load_chapter_timeline(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có timeline.json. Hãy bấm 'Đồng bộ Timeline' ở Bước 9 trước."))?;
    validate_timeline_sources(pool, ws, &timeline).await?;
    ensure!(
        !timeline.segments.is_empty(),
        "Timeline chưa có đoạn kịch bản nào để cắt Video Short."
    );

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let existing = load_chapter_shorts_plan(pool, ws, chapter_id).await?;
    let settings = match settings_override {
        Some(s) => s,
        None => existing
            .as_ref()
            .map(|p| p.settings.clone())
            .unwrap_or_else(|| series.project_settings.shorts.clone()),
    };
    crate::project::validate_shorts_settings(&settings)?;

    let tl_hash = timeline_segments_hash(&timeline);
    let shorts_dir = chapter_shorts_dir(pool, ws, chapter_id).await?;
    std::fs::create_dir_all(&shorts_dir)?;
    let ai_cache_path = shorts_dir.join(AI_PLAN_CACHE_FILENAME);
    let ai_cache_key = sha256_hex(
        serde_json::json!({
            "tl": tl_hash,
            "mode": settings.mode,
            "target": settings.target_duration_sec,
            "min": settings.min_duration_sec,
            "max": settings.max_duration_sec,
            "max_highlights": settings.max_highlights,
        })
        .to_string()
        .as_bytes(),
    );

    let (clips, planner_source, planner_note) = if settings.use_ai_cuts {
        let cached_proposals = if !force_ai && ai_cache_path.is_file() {
            std::fs::read_to_string(&ai_cache_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<AiPlanCacheEntry>(&raw).ok())
                .filter(|entry| entry.cache_key == ai_cache_key && !entry.proposals.is_empty())
                .map(|entry| entry.proposals)
        } else {
            None
        };

        if let Some(proposals) = cached_proposals {
            let clips = normalize_ai_proposals(
                proposals,
                &timeline,
                &series.name,
                &chapter.number,
                &settings,
            );
            (
                clips,
                "ai".to_string(),
                Some("Dùng kết quả phân tích AI đã lưu cache.".to_string()),
            )
        } else {
            match plan_chapter_shorts_ai(pool, engine, chapter_id, &timeline, &settings).await {
                Ok(proposals) if !proposals.is_empty() => {
                    let cache_entry = AiPlanCacheEntry {
                        cache_key: ai_cache_key,
                        proposals: proposals.clone(),
                    };
                    let _ = write_atomic(
                        &ai_cache_path,
                        serde_json::to_string_pretty(&cache_entry)?.as_bytes(),
                    );
                    let clips = normalize_ai_proposals(
                        proposals,
                        &timeline,
                        &series.name,
                        &chapter.number,
                        &settings,
                    );
                    (clips, "ai".to_string(), None)
                }
                Ok(_) => {
                    let clips = build_heuristic_shorts(
                        &timeline,
                        &series.name,
                        &chapter.number,
                        &settings,
                    );
                    (
                        clips,
                        "heuristic".to_string(),
                        Some("AI trả danh sách trống; đã dùng bộ cắt nhịp cao trào thông minh.".to_string()),
                    )
                }
                Err(err) => {
                    let clips = build_heuristic_shorts(
                        &timeline,
                        &series.name,
                        &chapter.number,
                        &settings,
                    );
                    (
                        clips,
                        "heuristic".to_string(),
                        Some(format!(
                            "Không gọi được AI ({err}); đã tự động cắt bằng thuật toán nhịp kịch tính."
                        )),
                    )
                }
            }
        }
    } else {
        let clips = build_heuristic_shorts(&timeline, &series.name, &chapter.number, &settings);
        (clips, "heuristic".to_string(), None)
    };

    let mut plan = ShortsPlanDocument {
        chapter_id: chapter_id.to_string(),
        source_timeline_hash: tl_hash,
        planner_source,
        planner_note,
        settings,
        clips,
    };

    // Preserve rendered paths for clips whose segment range did not change when planning again
    if let Some(prev) = existing {
        for clip in &mut plan.clips {
            if let Some(old) = prev.clips.iter().find(|o| {
                o.start_segment_idx == clip.start_segment_idx
                    && o.end_segment_idx == clip.end_segment_idx
                    && o.hook_title == clip.hook_title
                    && o.output_abs_path.as_deref().is_some_and(|p| Path::new(p).is_file())
            }) {
                clip.output_abs_path = old.output_abs_path.clone();
                clip.srt_abs_path = old.srt_abs_path.clone();
                clip.rendered_duration_ms = old.rendered_duration_ms;
                clip.rendered_at = old.rendered_at.clone();
            }
        }
    }

    save_chapter_shorts_plan(pool, ws, &plan).await
}

/// Composes a vertical 9:16 (1080×1920) frame over a blurred darkened backdrop + top/bottom
/// readability scrims + crisp Lanczos3 foreground inside the Shorts-safe vertical window.
fn compose_vertical_short_frame(
    src: &DynamicImage,
    out_w: u32,
    out_h: u32,
    logo: Option<&PrebakedLogo>,
    has_top_banner: bool,
    is_card_fullbleed: bool,
    out_path: &Path,
) -> Result<()> {
    let bg_w = (out_w / 8).max(16);
    let bg_h = (out_h / 8).max(16);
    let bg_small = src
        .resize_to_fill(bg_w, bg_h, FilterType::Triangle)
        .blur(5.0)
        .brighten(-48);
    let mut canvas: image::RgbImage = bg_small
        .resize_exact(out_w, out_h, FilterType::Triangle)
        .to_rgb8();

    // Subtle dark gradient scrims at top (hook area) and bottom (subtitles / mobile UI safe area)
    let top_scrim_h = if has_top_banner { 320u32 } else { 180u32 }.min(out_h / 3);
    for y in 0..top_scrim_h {
        let t = 1.0 - (y as f32 / top_scrim_h as f32);
        let factor = 1.0 - 0.62 * t;
        for x in 0..out_w {
            let px = canvas.get_pixel_mut(x, y);
            px[0] = (px[0] as f32 * factor) as u8;
            px[1] = (px[1] as f32 * factor) as u8;
            px[2] = (px[2] as f32 * factor) as u8;
        }
    }
    let bot_scrim_h = 460u32.min(out_h / 3);
    let bot_start = out_h.saturating_sub(bot_scrim_h);
    for y in bot_start..out_h {
        let t = (y - bot_start) as f32 / bot_scrim_h as f32;
        let factor = 1.0 - 0.72 * t;
        for x in 0..out_w {
            let px = canvas.get_pixel_mut(x, y);
            px[0] = (px[0] as f32 * factor) as u8;
            px[1] = (px[1] as f32 * factor) as u8;
            px[2] = (px[2] as f32 * factor) as u8;
        }
    }

    let (safe_top, safe_bottom, side_margin) = if is_card_fullbleed {
        (0u32, out_h, 0u32)
    } else {
        let top = if has_top_banner { 290u32 } else { 150u32 };
        let bottom = out_h.saturating_sub(450).max(top + 200);
        (top, bottom, 20u32)
    };
    let box_w = out_w.saturating_sub(side_margin * 2).max(64);
    let box_h = safe_bottom.saturating_sub(safe_top).max(64);

    let fg_rgb: image::RgbImage = src.resize(box_w, box_h, FilterType::Lanczos3).to_rgb8();
    let (fw, fh) = fg_rgb.dimensions();
    let ox = (out_w.saturating_sub(fw)) / 2;
    let oy = safe_top + (box_h.saturating_sub(fh)) / 2;

    if !is_card_fullbleed && fw > 8 && fh > 8 {
        let bx0 = ox.saturating_sub(2);
        let by0 = oy.saturating_sub(2);
        let bx1 = (ox + fw + 2).min(out_w);
        let by1 = (oy + fh + 2).min(out_h);
        for y in by0..by1 {
            for x in bx0..bx1 {
                if x < ox || x >= ox + fw || y < oy || y >= oy + fh {
                    let px = canvas.get_pixel_mut(x, y);
                    px[0] = 28;
                    px[1] = 28;
                    px[2] = 34;
                }
            }
        }
    }

    let dst_stride = out_w as usize * 3;
    let src_stride = fw as usize * 3;
    let dst_buf = canvas.as_mut();
    let src_buf = fg_rgb.as_raw();
    for y in 0..fh as usize {
        let dst_off = (oy as usize + y) * dst_stride + ox as usize * 3;
        let src_off = y * src_stride;
        dst_buf[dst_off..dst_off + src_stride]
            .copy_from_slice(&src_buf[src_off..src_off + src_stride]);
    }

    if let Some(lg) = logo {
        let (lw, lh) = lg.image.dimensions();
        let top_y = 68u32;
        let bot_y = out_h.saturating_sub(lh + 340);
        let side_x = 28u32;
        let (lx, ly) = match lg.position {
            LogoPosition::TopLeft => (side_x, top_y),
            LogoPosition::TopRight => (out_w.saturating_sub(lw + side_x), top_y),
            LogoPosition::BottomLeft => (side_x, bot_y),
            LogoPosition::BottomRight => (out_w.saturating_sub(lw + side_x), bot_y),
        };
        let draw_w = lw.min(out_w.saturating_sub(lx));
        let draw_h = lh.min(out_h.saturating_sub(ly));
        for py in 0..draw_h {
            for px in 0..draw_w {
                let src_px = lg.image.get_pixel(px, py);
                let alpha = src_px[3] as u32;
                if alpha == 0 {
                    continue;
                }
                let dst_px = canvas.get_pixel_mut(lx + px, ly + py);
                if alpha == 255 {
                    dst_px[0] = src_px[0];
                    dst_px[1] = src_px[1];
                    dst_px[2] = src_px[2];
                } else {
                    let inv = 255 - alpha;
                    dst_px[0] =
                        ((src_px[0] as u32 * alpha + dst_px[0] as u32 * inv + 127) / 255) as u8;
                    dst_px[1] =
                        ((src_px[1] as u32 * alpha + dst_px[1] as u32 * inv + 127) / 255) as u8;
                    dst_px[2] =
                        ((src_px[2] as u32 * alpha + dst_px[2] as u32 * inv + 127) / 255) as u8;
                }
            }
        }
    }

    save_jpeg_quality(&canvas, out_path, 90)?;
    Ok(())
}

fn compose_short_frame_cached(
    aspect: ShortAspect,
    image_path: &Path,
    bbox: Option<&PanelBbox>,
    out_w: u32,
    out_h: u32,
    frames_dir: &Path,
    logo: Option<&PrebakedLogo>,
    has_top_banner: bool,
    is_card_fullbleed: bool,
) -> Result<PathBuf> {
    if aspect == ShortAspect::Horizontal16x9 {
        return compose_blurred_frame_cached(image_path, bbox, out_w, out_h, frames_dir, logo);
    }

    static SHORT_FRAME_LOCKS: std::sync::OnceLock<
        std::sync::Mutex<HashMap<PathBuf, std::sync::Arc<std::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();

    let meta = std::fs::metadata(image_path)
        .with_context(|| format!("Cannot open clip image {}", image_path.display()))?;
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = sha256_hex(
        serde_json::json!({
            "v": "vshort_9x16_v1",
            "path": image_path.display().to_string(),
            "len": meta.len(),
            "mtime": mtime_secs,
            "bbox": bbox,
            "w": out_w,
            "h": out_h,
            "top_banner": has_top_banner,
            "fullbleed": is_card_fullbleed,
            "logo": logo.map(|l| l.cache_key.as_str()),
        })
        .to_string()
        .as_bytes(),
    );
    let cache_path = frames_dir.join(format!("vshort_{}.jpg", &key[..16]));
    if cache_path.is_file()
        && cache_path
            .metadata()
            .map(|m| m.len() > 512)
            .unwrap_or(false)
    {
        return Ok(cache_path);
    }
    let lock = {
        let mut map = SHORT_FRAME_LOCKS
            .get_or_init(Default::default)
            .lock()
            .unwrap();
        map.entry(cache_path.clone()).or_default().clone()
    };
    let _guard = lock.lock().unwrap();
    if cache_path.is_file()
        && cache_path
            .metadata()
            .map(|m| m.len() > 512)
            .unwrap_or(false)
    {
        return Ok(cache_path);
    }
    let source = load_cropped_source(image_path, bbox)?;
    compose_vertical_short_frame(
        &source,
        out_w,
        out_h,
        logo,
        has_top_banner,
        is_card_fullbleed,
        &cache_path,
    )?;
    Ok(cache_path)
}

fn format_ass_timestamp_ms(ms: u64) -> String {
    let cs_total = (ms + 5) / 10;
    let cs = cs_total % 100;
    let total_secs = cs_total / 100;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours}:{mins:02}:{secs:02}.{cs:02}")
}

/// Escapes user/AI text for ASS Dialogue lines so `{`, `}`, `\`, and newlines are safe.
pub fn escape_ass_text(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace("\r\n", "\n")
        .replace('\n', "\\N")
}

#[derive(Debug, Clone)]
pub struct AssEventTiming {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Builds complete ASS subtitle & optional creative Hook/Part-Badge script for a single Short.
pub fn build_short_ass_content(
    aspect: ShortAspect,
    out_w: u32,
    out_h: u32,
    segments: &[TimelineSegment],
    intro_ms: u64,
    body_ms: u64,
    part_label: Option<&str>,
    hook_title: Option<&str>,
    burn_subtitles: bool,
) -> (String, Vec<AssEventTiming>) {
    let is_vertical = aspect == ShortAspect::Vertical9x16;
    let (play_w, play_h) = (out_w, out_h);
    let scale = if is_vertical {
        play_w as f64 / 1080.0
    } else {
        play_h as f64 / 1080.0
    };
    let badge_fs = ((if is_vertical { 34.0 } else { 26.0 }) * scale).round() as u32;
    let hook_fs = ((if is_vertical { 50.0 } else { 36.0 }) * scale).round() as u32;
    let sub_fs = ((if is_vertical { 52.0 } else { 46.0 }) * scale).round() as u32;
    let badge_mv = ((if is_vertical { 112.0 } else { 24.0 }) * scale).round() as u32;
    let hook_mv = ((if is_vertical { 164.0 } else { 64.0 }) * scale).round() as u32;
    let sub_mv = ((if is_vertical { 350.0 } else { 48.0 }) * scale).round() as u32;

    let mut ass = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {play_w}\nPlayResY: {play_h}\nWrapStyle: 1\nScaledBorderAndShadow: yes\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: PartBadge,Segoe UI,{badge_fs},&H0018B8FF,&H000000FF,&H00000000,&H96000000,-1,0,0,0,100,100,1,0,1,3,1,8,40,40,{badge_mv},1\nStyle: HookTitle,Segoe UI,{hook_fs},&H00FFFFFF,&H000000FF,&H00000000,&HB0000000,-1,0,0,0,100,100,0,0,1,4,2,8,48,48,{hook_mv},1\nStyle: ShortSub,Segoe UI,{sub_fs},&H00FFFFFF,&H000000FF,&H00000000,&H96000000,-1,0,0,0,100,100,0,0,1,3.5,1.5,2,44,44,{sub_mv},1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );

    let mut timings = Vec::new();
    let body_start = intro_ms;
    let body_end = intro_ms + body_ms;

    if body_end > body_start {
        if let Some(badge) = part_label.map(str::trim).filter(|s| !s.is_empty()) {
            let start_s = format_ass_timestamp_ms(body_start);
            let end_s = format_ass_timestamp_ms(body_end);
            ass.push_str(&format!(
                "Dialogue: 2,{start_s},{end_s},PartBadge,,0,0,0,,{}\n",
                escape_ass_text(badge)
            ));
            timings.push(AssEventTiming {
                start_ms: body_start,
                end_ms: body_end,
            });
        }
        if let Some(hook) = hook_title.map(str::trim).filter(|s| !s.is_empty()) {
            let max_chars = if is_vertical { 24 } else { 42 };
            let wrapped = split_into_subtitle_cues(hook, max_chars, 2)
                .into_iter()
                .next()
                .unwrap_or_else(|| hook.to_string());
            let start_s = format_ass_timestamp_ms(body_start);
            let end_s = format_ass_timestamp_ms(body_end);
            ass.push_str(&format!(
                "Dialogue: 2,{start_s},{end_s},HookTitle,,0,0,0,,{}\n",
                escape_ass_text(&wrapped)
            ));
            timings.push(AssEventTiming {
                start_ms: body_start,
                end_ms: body_end,
            });
        }
    }

    if burn_subtitles {
        let cues = build_short_cues(segments, is_vertical);
        for (s_ms, e_ms, text) in cues {
            let start_s = format_ass_timestamp_ms(s_ms);
            let end_s = format_ass_timestamp_ms(e_ms);
            ass.push_str(&format!(
                "Dialogue: 0,{start_s},{end_s},ShortSub,,0,0,0,,{}\n",
                escape_ass_text(&text)
            ));
            timings.push(AssEventTiming {
                start_ms: s_ms,
                end_ms: e_ms,
            });
        }
    }

    (ass, timings)
}

fn build_short_cues(segments: &[TimelineSegment], is_vertical: bool) -> Vec<(u64, u64, String)> {
    let max_chars = if is_vertical { 24 } else { 42 };
    let mut out = Vec::new();
    let mut cursor_ms = 0u64;
    for seg in segments {
        let cues = split_into_subtitle_cues(&seg.text, max_chars, 2);
        let seg_speech_ms = seg.duration_ms.max(400);
        if !cues.is_empty() {
            let total_chars: usize = cues.iter().map(|c| c.chars().count().max(1)).sum();
            let mut local_start = cursor_ms;
            for (i, cue) in cues.iter().enumerate() {
                let cue_chars = cue.chars().count().max(1);
                let local_end = if i + 1 == cues.len() {
                    cursor_ms + seg_speech_ms
                } else {
                    let frac = cue_chars as f64 / total_chars as f64;
                    (local_start + (seg_speech_ms as f64 * frac).round() as u64)
                        .min(cursor_ms + seg_speech_ms)
                };
                let clamped_end = local_end.max(local_start + 100);
                out.push((local_start, clamped_end, cue.clone()));
                local_start = local_end;
            }
        }
        cursor_ms += seg_speech_ms + seg.pause_ms;
    }
    out
}

fn write_short_srt_file(path: &Path, segments: &[TimelineSegment]) -> Result<()> {
    let total_ms: u64 = segments.iter().map(seg_total_ms).sum();
    let cues = build_srt_cues_window(segments, 0, total_ms.max(400));
    let mut out = String::new();
    for (idx, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_srt_timestamp(cue.start_ms),
            format_srt_timestamp(cue.end_ms),
            cue.text
        ));
    }
    write_atomic(path, out.as_bytes())?;
    Ok(())
}

struct ResolvedShortCard {
    segment: TimelineSegment,
    image_identity: Option<String>,
    is_custom_image: bool,
}

async fn resolve_short_card(
    pool: &Pool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter: &Chapter,
    series: &Series,
    body_segments: &[TimelineSegment],
    kind: &str,
    card: &VideoCard,
    part: usize,
    total_parts: usize,
    hook: &str,
) -> Result<Option<ResolvedShortCard>> {
    if !card.is_active() {
        return Ok(None);
    }
    let label = if kind.contains("intro") {
        "mở đầu Video Short"
    } else {
        "kết thúc Video Short"
    };
    let expanded_text =
        card.expanded_short_text(&series.name, &chapter.number, part, total_parts, hook);
    let custom_path = card
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());

    let ((image_abs_path, bbox), image_identity, is_custom_image) = match custom_path {
        Some(path) => {
            if !Path::new(path).is_file() {
                return Err(anyhow!("Không tìm thấy ảnh {label}: {path}"));
            }
            let identity = sha256_hex(&std::fs::read(path)?);
            ((path.to_string(), None), Some(identity), true)
        }
        None => {
            if expanded_text.is_empty() {
                return Ok(None);
            }
            let fallback_clip = if kind.contains("intro") {
                body_segments.first().and_then(|s| s.clips.first())
            } else {
                body_segments.last().and_then(|s| s.clips.last())
            }
            .ok_or_else(|| anyhow!("Chưa có khung ảnh nào để làm nền cho {label}."))?;
            (
                (
                    fallback_clip.image_abs_path.clone(),
                    fallback_clip.bbox.clone(),
                ),
                None,
                false,
            )
        }
    };

    let (duration_ms, pause_ms, audio_abs_path) = if !expanded_text.is_empty() {
        let (wav_path, audio_ms) = crate::tts::synthesize_card_tts(
            pool,
            ws,
            engine,
            &chapter.id,
            kind,
            &expanded_text,
        )
        .await?;
        (
            audio_ms.max(400),
            card.pause_ms,
            Some(wav_path.display().to_string()),
        )
    } else {
        (card.pause_ms.max(1_000), 0, None)
    };

    let total_ms = duration_ms + pause_ms;
    let segment = TimelineSegment {
        segment_id: format!("__{kind}_{part}__"),
        idx: 0,
        text: expanded_text,
        audio_abs_path,
        duration_ms,
        pause_ms,
        motion: MotionPreset::Static,
        clips: vec![TimelineClip {
            panel_id: format!("__{kind}_{part}__"),
            image_abs_path,
            bbox,
            duration_ms: total_ms,
            motion: MotionPreset::Static,
        }],
    };
    Ok(Some(ResolvedShortCard {
        segment,
        image_identity,
        is_custom_image,
    }))
}

#[derive(Clone)]
struct ShortSegmentEntry {
    segment: TimelineSegment,
    is_custom_card_image: bool,
}

async fn assemble_short_master_wav(
    entries: &[ShortSegmentEntry],
    out_wav: &Path,
    ffmpeg: &Path,
) -> Result<u64> {
    use std::io::Write;

    const SAMPLE_RATE: u32 = 48_000;
    const CHANNELS: u16 = 2;
    const BLOCK_ALIGN: usize = 4;

    let total_ms: u64 = entries.iter().map(|e| seg_total_ms(&e.segment)).sum();
    let total_frames = ((total_ms as u128 * SAMPLE_RATE as u128) / 1000) as usize;
    let total_payload = total_frames
        .checked_mul(BLOCK_ALIGN)
        .ok_or_else(|| anyhow!("Thời lượng audio Short vượt quá giới hạn."))?;
    ensure!(
        total_payload <= (u32::MAX as usize).saturating_sub(44),
        "File WAV tổng hợp Short vượt quá giới hạn."
    );

    let tmp_wav = out_wav.with_extension("tmp.wav");
    if let Some(parent) = tmp_wav.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let file = std::fs::File::create(&tmp_wav)?;
    let mut w = std::io::BufWriter::with_capacity(256 * 1024, file);
    let data_u32 = total_payload as u32;
    let riff_u32 = data_u32 + 36;
    let byte_rate = SAMPLE_RATE * BLOCK_ALIGN as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&riff_u32.to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&CHANNELS.to_le_bytes())?;
    w.write_all(&SAMPLE_RATE.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&(block_align_u16(BLOCK_ALIGN)).to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_u32.to_le_bytes())?;

    let zeros = [0u8; 32 * 1024];
    let fade_frames = ((SAMPLE_RATE as usize * 8) / 1000).max(1);
    let mut written_frames = 0usize;
    let mut cum_ms = 0u64;

    for entry in entries {
        let seg_ms = seg_total_ms(&entry.segment);
        cum_ms += seg_ms;
        let target_end_frame = ((cum_ms as u128 * SAMPLE_RATE as u128) / 1000) as usize;
        let budget_frames = target_end_frame.saturating_sub(written_frames);

        let mut wrote_frames = 0usize;
        if let Some(path_str) = entry
            .segment
            .audio_abs_path
            .as_deref()
            .filter(|p| Path::new(p).is_file())
        {
            let file_bytes = std::fs::read(path_str)?;
            let mut stereo_samples: Vec<i16> =
                if let Some((sr, ch, data)) = parse_pcm16_wav(&file_bytes)
                    && sr == SAMPLE_RATE
                {
                    let ch_usize = ch as usize;
                    let frame_bytes = ch_usize * 2;
                    let n_frames = data.len() / frame_bytes;
                    let mut out = Vec::with_capacity(n_frames * 2);
                    if ch_usize == 1 {
                        for b in data[..n_frames * 2].chunks_exact(2) {
                            let s = i16::from_le_bytes([b[0], b[1]]);
                            out.push(s);
                            out.push(s);
                        }
                    } else {
                        for b in data[..n_frames * frame_bytes].chunks_exact(frame_bytes) {
                            out.push(i16::from_le_bytes([b[0], b[1]]));
                            out.push(i16::from_le_bytes([b[2], b[3]]));
                        }
                    }
                    out
                } else {
                    let child = Command::new(ffmpeg)
                        .hide_window()
                        .args([
                            "-v",
                            "error",
                            "-i",
                            path_str,
                            "-ar",
                            "48000",
                            "-ac",
                            "2",
                            "-f",
                            "s16le",
                            "pipe:1",
                        ])
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .kill_on_drop(true)
                        .spawn()
                        .with_context(|| format!("Failed to decode audio {path_str}"))?;
                    let _pg = ProcessGroup::new().ok().inspect(|pg| {
                        if let Some(pid) = child.id() {
                            let _ = pg.assign_pid(pid);
                        }
                    });
                    let out = child.wait_with_output().await?;
                    if !out.status.success() {
                        let _ = std::fs::remove_file(&tmp_wav);
                        anyhow::bail!(
                            "Không giải mã được audio {}: {}",
                            path_str,
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                    }
                    let usable = (out.stdout.len() / 4) * 4;
                    out.stdout[..usable]
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]))
                        .collect()
                };

            let keep_frames = (stereo_samples.len() / 2).min(budget_frames);
            if keep_frames > 0 {
                stereo_samples.truncate(keep_frames * 2);
                apply_pcm16_micro_fade(&mut stereo_samples, 2, fade_frames);
                let mut pcm_bytes = Vec::with_capacity(stereo_samples.len() * 2);
                for s in stereo_samples {
                    pcm_bytes.extend_from_slice(&s.to_le_bytes());
                }
                w.write_all(&pcm_bytes)?;
                wrote_frames = keep_frames;
            }
        }

        let mut rem_bytes = budget_frames.saturating_sub(wrote_frames) * BLOCK_ALIGN;
        while rem_bytes > 0 {
            let chunk = rem_bytes.min(zeros.len());
            w.write_all(&zeros[..chunk])?;
            rem_bytes -= chunk;
        }
        written_frames += budget_frames;
    }

    w.flush()?;
    drop(w);
    std::fs::rename(&tmp_wav, out_wav)?;
    Ok(total_ms)
}

fn block_align_u16(v: usize) -> u16 {
    v as u16
}

fn build_bgm_and_audio_args(
    args: &mut Vec<String>,
    bgm_path: Option<&str>,
    bgm_volume: f32,
    total_secs: f64,
    audio_input_idx: usize,
    audio_bitrate: &str,
    video_map_label: &str,
    pre_filter: Option<&str>,
) {
    let valid_bgm = bgm_path.filter(|p| !p.trim().is_empty() && Path::new(p).is_file());
    if let Some(bgm) = valid_bgm {
        args.extend([
            "-stream_loop".into(),
            "-1".into(),
            "-i".into(),
            bgm.into(),
        ]);
        let bgm_idx = audio_input_idx + 1;
        let fade_in = 1.2_f64.min(total_secs * 0.25);
        let bgm_chain = if total_secs > 3.5 {
            let fade_out_start = (total_secs - 1.5).max(fade_in);
            format!(
                "[{bgm_idx}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={:.3},afade=t=in:st=0:d={fade_in:.2},afade=t=out:st={fade_out_start:.2}:d=1.5,atrim=0:{total_secs:.3},asetpts=PTS-STARTPTS[bgm_raw]",
                bgm_volume.clamp(0.0, 1.0)
            )
        } else {
            format!(
                "[{bgm_idx}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={:.3},afade=t=in:st=0:d={fade_in:.2},atrim=0:{total_secs:.3},asetpts=PTS-STARTPTS[bgm_raw]",
                bgm_volume.clamp(0.0, 1.0)
            )
        };
        let audio_filter = format!(
            "[{audio_input_idx}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,asplit=2[voice][sc];{bgm_chain};[bgm_raw][sc]sidechaincompress=threshold=0.03:ratio=4:attack=30:release=350[bgm_duck];[voice][bgm_duck]amix=inputs=2:duration=first:dropout_transition=0:normalize=0,alimiter=limit=0.891:attack=5:release=60:level=disabled:latency=enabled[aout]"
        );
        let full_filter = match pre_filter {
            Some(vf) => format!("{vf};{audio_filter}"),
            None => audio_filter,
        };
        args.extend([
            "-filter_complex".into(),
            full_filter,
            "-map".into(),
            video_map_label.into(),
            "-map".into(),
            "[aout]".into(),
        ]);
    } else {
        if let Some(vf) = pre_filter {
            args.extend(["-filter_complex".into(), vf.into()]);
        }
        args.extend([
            "-map".into(),
            video_map_label.into(),
            "-map".into(),
            format!("{audio_input_idx}:a:0"),
        ]);
    }
    let _ = audio_bitrate;
}

/// Renders selected (or all enabled) Video Shorts from `shorts_plan.json` in parallel,
/// reusing cached frames, TTS audio, and unchanged Short MP4s.
pub async fn render_chapter_shorts(
    pool: &Pool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_ids: Option<Vec<String>>,
) -> Result<RenderShortsResult> {
    let ffmpeg = resolve_ffmpeg_binaries().0.ok_or_else(|| {
        anyhow!(
            "Không tìm thấy FFmpeg. Tải bản Windows từ BtbN/FFmpeg-Builds và đặt vào src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe hoặc thêm vào PATH."
        )
    })?;

    let timeline = load_chapter_timeline(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có timeline.json. Hãy bấm 'Đồng bộ Timeline' ở Bước 9 trước."))?;
    validate_timeline_sources(pool, ws, &timeline).await?;

    let mut plan = match load_chapter_shorts_plan(pool, ws, chapter_id).await? {
        Some(p) if p.source_timeline_hash == timeline_segments_hash(&timeline) => p,
        _ => plan_chapter_shorts(pool, ws, engine, chapter_id, None, false).await?,
    };
    crate::project::validate_shorts_settings(&plan.settings)?;

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let filter_set: Option<HashSet<String>> = clip_ids.map(|ids| ids.into_iter().collect());
    let target_indices: Vec<usize> = plan
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| match &filter_set {
            Some(set) => set.contains(&c.id),
            None => c.enabled,
        })
        .map(|(idx, _)| idx)
        .collect();
    ensure!(
        !target_indices.is_empty(),
        "Không có phân đoạn Video Short nào được chọn để xuất."
    );

    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let main_parts_dir = render_dir.join("parts");
    let shorts_dir = chapter_shorts_dir(pool, ws, chapter_id).await?;
    let frames_dir = shorts_dir.join("frames");
    let work_dir = shorts_dir.join("work");
    std::fs::create_dir_all(&shorts_dir)?;
    std::fs::create_dir_all(&frames_dir)?;
    std::fs::create_dir_all(&work_dir)?;

    let settings = &plan.settings;
    let (out_w, out_h) = match settings.aspect {
        ShortAspect::Vertical9x16 => (SHORT_V_W, SHORT_V_H),
        ShortAspect::Horizontal16x9 => (timeline.width, timeline.height),
    };
    let fps = timeline.fps.max(24);
    let total_enabled = plan.clips.iter().filter(|c| c.enabled).count().max(1);

    let logo_identity = if settings.use_main_logo {
        timeline
            .logo_path
            .as_ref()
            .filter(|p| Path::new(p).is_file())
            .map(|path| std::fs::read(path).map(|bytes| sha256_hex(&bytes)))
            .transpose()?
    } else {
        None
    };
    let prebaked_logo = if settings.use_main_logo {
        prepare_prebaked_logo(&timeline, out_w, false, logo_identity.as_deref())
            .map(std::sync::Arc::new)
    } else {
        None
    };
    let bgm_path_opt = if settings.use_main_bgm {
        timeline
            .bgm_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty() && Path::new(p).is_file())
            .map(String::from)
    } else {
        None
    };
    let bgm_identity = bgm_path_opt
        .as_deref()
        .map(|p| {
            let meta = std::fs::metadata(p).ok();
            format!(
                "{}:{}",
                p,
                meta.as_ref().map(|m| m.len()).unwrap_or(0)
            )
        });

    #[derive(Clone)]
    struct PreparedShort {
        clip_idx: usize,
        out_mp4: PathBuf,
        out_srt: PathBuf,
        hash_file: PathBuf,
        short_hash: String,
        entries: Vec<ShortSegmentEntry>,
        intro_ms: u64,
        body_ms: u64,
        total_ms: u64,
        part_label: Option<String>,
        hook_title: Option<String>,
        has_top_banner: bool,
        is_static: bool,
        stream_copy_parts: Option<Vec<PathBuf>>,
        cached: bool,
    }

    let mut prepared_list: Vec<PreparedShort> = Vec::with_capacity(target_indices.len());
    let mut needs_hw_encoder = false;

    for &clip_idx in &target_indices {
        let clip = &plan.clips[clip_idx];
        let max_seg_idx = timeline.segments.len() - 1;
        let s_idx = clip.start_segment_idx.min(max_seg_idx);
        let e_idx = clip.end_segment_idx.clamp(s_idx, max_seg_idx);
        let mut body_segs: Vec<TimelineSegment> = timeline.segments[s_idx..=e_idx].to_vec();

        // Extend segment durations if actual WAV on disk is longer
        for seg in &mut body_segs {
            if let Some(audio_p) = seg
                .audio_abs_path
                .as_deref()
                .filter(|p| Path::new(p).is_file())
            {
                if let Ok(bytes) = std::fs::read(audio_p)
                    && let Some(actual_ms) = crate::tts::parse_wav_duration_ms(&bytes)
                    && actual_ms > seg.duration_ms
                {
                    let delta = actual_ms - seg.duration_ms;
                    seg.duration_ms = actual_ms;
                    if let Some(last_clip) = seg.clips.last_mut() {
                        last_clip.duration_ms = last_clip.duration_ms.saturating_add(delta);
                    }
                }
            }
        }

        let intro_card = clip.intro_override.as_ref().unwrap_or(&settings.intro);
        let outro_card = clip.outro_override.as_ref().unwrap_or(&settings.outro);
        let intro_res = resolve_short_card(
            pool,
            ws,
            engine,
            &chapter,
            &series,
            &body_segs,
            "short_intro",
            intro_card,
            clip.index,
            total_enabled,
            &clip.hook_title,
        )
        .await?;
        let outro_res = resolve_short_card(
            pool,
            ws,
            engine,
            &chapter,
            &series,
            &body_segs,
            "short_outro",
            outro_card,
            clip.index,
            total_enabled,
            &clip.hook_title,
        )
        .await?;

        let intro_ms = intro_res
            .as_ref()
            .map(|c| seg_total_ms(&c.segment))
            .unwrap_or(0);
        let body_ms: u64 = body_segs.iter().map(seg_total_ms).sum();
        let outro_ms = outro_res
            .as_ref()
            .map(|c| seg_total_ms(&c.segment))
            .unwrap_or(0);
        let total_ms = (intro_ms + body_ms + outro_ms).max(400);

        let part_label = if settings.show_part_badge && settings.mode == ShortCutMode::Sequential {
            Some(crate::output_labels::short_part_badge(clip.index, total_enabled))
        } else {
            None
        };
        let hook_title = if settings.show_hook_banner && !clip.hook_title.trim().is_empty() {
            Some(clip.hook_title.trim().to_string())
        } else {
            None
        };
        let has_top_banner = part_label.is_some() || hook_title.is_some();

        let mut entries: Vec<ShortSegmentEntry> = Vec::with_capacity(body_segs.len() + 2);
        let mut card_identities = Vec::new();
        if let Some(c) = intro_res {
            if let Some(id) = c.image_identity {
                card_identities.push(id);
            }
            entries.push(ShortSegmentEntry {
                segment: c.segment,
                is_custom_card_image: c.is_custom_image,
            });
        }
        for seg in body_segs {
            entries.push(ShortSegmentEntry {
                segment: seg,
                is_custom_card_image: false,
            });
        }
        if let Some(c) = outro_res {
            if let Some(id) = c.image_identity {
                card_identities.push(id);
            }
            entries.push(ShortSegmentEntry {
                segment: c.segment,
                is_custom_card_image: c.is_custom_image,
            });
        }

        let is_static = entries
            .iter()
            .all(|e| !e.segment.clips.is_empty() && e.segment.clips.iter().all(|c| c.motion == MotionPreset::Static));
        if !is_static {
            needs_hw_encoder = true;
        }

        // Check 16:9 zero-reencode stream-copy eligibility
        let stream_copy_parts = if settings.aspect == ShortAspect::Horizontal16x9
            && !has_top_banner
            && settings.burn_subtitles == timeline.burn_subtitles
            && settings.use_main_logo
            && intro_ms == 0
            && outro_ms == 0
            && main_parts_dir.is_dir()
        {
            let mut part_paths = Vec::with_capacity(entries.len());
            let mut all_found = !entries.is_empty();
            for entry in &entries {
                let seg = &entry.segment;
                let seg_ms = seg_total_ms(seg);
                let seg_is_static = !seg.clips.is_empty()
                    && seg.clips.iter().all(|c| c.motion == MotionPreset::Static);
                if !seg_is_static {
                    all_found = false;
                    break;
                }
                let decorations = serde_json::json!({
                    "subtitles": timeline.burn_subtitles.then_some(&seg.text),
                    "logo": logo_identity,
                    "position": timeline.logo_position,
                    "opacity": timeline.logo_opacity,
                });
                let part_hash = segment_render_hash(
                    &seg.clips,
                    seg.audio_abs_path.as_deref(),
                    seg_ms,
                    out_w,
                    out_h,
                    fps,
                    "libx264_still_vfr",
                    &decorations,
                );
                let prefix = format!("seg_{:04}", seg.idx + 1);
                let candidate = main_parts_dir.join(format!("{prefix}_{part_hash}.mp4"));
                if candidate.is_file()
                    && candidate.metadata().map(|m| m.len() > 1024).unwrap_or(false)
                {
                    part_paths.push(candidate);
                } else {
                    all_found = false;
                    break;
                }
            }
            all_found.then_some(part_paths)
        } else {
            None
        };

        let segs_payload: Vec<_> = entries.iter().map(|e| &e.segment).collect();
        let short_hash = sha256_hex(
            serde_json::json!({
                "v": "short_render_v1",
                "aspect": settings.aspect,
                "w": out_w,
                "h": out_h,
                "fps": fps,
                "segments": segs_payload,
                "cards": card_identities,
                "part_label": part_label,
                "hook_title": hook_title,
                "burn_subtitles": settings.burn_subtitles,
                "logo": logo_identity,
                "logo_pos": settings.use_main_logo.then_some(timeline.logo_position),
                "logo_op": settings.use_main_logo.then_some(timeline.logo_opacity),
                "bgm": bgm_identity,
                "bgm_vol": bgm_identity.as_ref().map(|_| timeline.bgm_volume),
            })
            .to_string()
            .as_bytes(),
        )[..16]
            .to_string();

        let out_mp4 = shorts_dir.join(format!("short_{:02}.mp4", clip.index));
        let out_srt = shorts_dir.join(format!("short_{:02}.srt", clip.index));
        let hash_file = shorts_dir.join(format!("short_{:02}.hash", clip.index));

        let cached = out_mp4.is_file()
            && out_mp4.metadata().map(|m| m.len() > 1024).unwrap_or(false)
            && std::fs::read_to_string(&hash_file)
                .ok()
                .is_some_and(|h| h.trim() == short_hash);

        prepared_list.push(PreparedShort {
            clip_idx,
            out_mp4,
            out_srt,
            hash_file,
            short_hash,
            entries,
            intro_ms,
            body_ms,
            total_ms,
            part_label,
            hook_title,
            has_top_banner,
            is_static,
            stream_copy_parts,
            cached,
        });
    }

    let encoder_label = if needs_hw_encoder {
        detect_ffmpeg_capabilities().await.recommended_encoder
    } else {
        "libx264".to_string()
    };

    let parallel_workers = std::thread::available_parallelism()
        .map(|n| (n.get() * 2 / 3).clamp(2, 6))
        .unwrap_or(4);

    // Pre-warm unique static frames across parallel workers so FFmpeg processes hit warm disk cache
    let mut frame_keys: Vec<(PathBuf, Option<PanelBbox>, bool, bool)> = Vec::new();
    let mut seen_frames = HashSet::new();
    for item in &prepared_list {
        if item.cached || item.stream_copy_parts.is_some() {
            continue;
        }
        for entry in &item.entries {
            if !entry.segment.clips.is_empty()
                && entry
                    .segment
                    .clips
                    .iter()
                    .all(|c| c.motion == MotionPreset::Static)
            {
                for clip in &entry.segment.clips {
                    let key = (
                        clip.image_abs_path.clone(),
                        serde_json::to_string(&clip.bbox).unwrap_or_default(),
                        item.has_top_banner,
                        entry.is_custom_card_image,
                    );
                    if seen_frames.insert(key) {
                        frame_keys.push((
                            PathBuf::from(&clip.image_abs_path),
                            clip.bbox.clone(),
                            item.has_top_banner,
                            entry.is_custom_card_image,
                        ));
                    }
                }
            }
        }
    }

    let mut rendered_count = 0usize;
    let mut reused_count = 0usize;

    // Acquire shared chapter FFmpeg slot for the Shorts batch
    let _ffmpeg_guard = engine.acquire_resource(ResourceKind::Ffmpeg).await?;

    if !frame_keys.is_empty() {
        let aspect = settings.aspect;
        let mut prewarm = stream::iter(frame_keys.into_iter().map(
            |(path, bbox, has_banner, is_card)| {
                let frames_dir = frames_dir.clone();
                let logo = prebaked_logo.clone();
                async move {
                    tokio::task::spawn_blocking(move || {
                        compose_short_frame_cached(
                            aspect,
                            &path,
                            bbox.as_ref(),
                            out_w,
                            out_h,
                            &frames_dir,
                            logo.as_deref(),
                            has_banner,
                            is_card,
                        )
                    })
                    .await
                    .map_err(|e| anyhow!(e.to_string()))?
                    .map(|_| ())
                }
            },
        ))
        .buffer_unordered(parallel_workers);
        while let Some(res) = prewarm.next().await {
            res?;
        }
    }

    let mut uncached_jobs = Vec::new();
    for item in prepared_list {
        let segs_only: Vec<TimelineSegment> =
            item.entries.iter().map(|e| e.segment.clone()).collect();
        write_short_srt_file(&item.out_srt, &segs_only)?;

        if item.cached {
            reused_count += 1;
            let clip_ref = &mut plan.clips[item.clip_idx];
            clip_ref.output_abs_path = Some(item.out_mp4.display().to_string());
            clip_ref.srt_abs_path = Some(item.out_srt.display().to_string());
            clip_ref.rendered_duration_ms = Some(item.total_ms);
            continue;
        }
        rendered_count += 1;
        let job_id = engine
            .enqueue_job(
                chapter_id,
                PipelineStep::TimelineRender,
                &format!("short_{:02}", plan.clips[item.clip_idx].index),
                &item.short_hash,
            )
            .await?;
        uncached_jobs.push((item, job_id));
    }

    let aspect = settings.aspect;
    let burn_subtitles = settings.burn_subtitles;
    let bgm_volume = timeline.bgm_volume;
    let clip_results: Vec<Result<(usize, String, String, u64)>> = stream::iter(
        uncached_jobs.into_iter().map(|(item, job_id)| {
            let ffmpeg = ffmpeg.clone();
            let engine = engine.clone();
            let frames_dir = frames_dir.clone();
            let work_dir = work_dir.clone();
            let prebaked_logo = prebaked_logo.clone();
            let bgm_path = bgm_path_opt.clone();
            let encoder_label = encoder_label.clone();
            let chapter_id = chapter_id.to_string();
            let clip_idx = item.clip_idx;
            let total_ms = item.total_ms;
            let clip_index = plan.clips[clip_idx].index;
            let item_key = format!("short_{clip_index:02}");
            async move {
                let out_path_str = engine
                    .execute_job(
                        &job_id,
                        &chapter_id,
                        PipelineStep::TimelineRender,
                        &item_key,
                        ResourceKind::Cpu,
                        |_token| {
                            let item = item.clone();
                            let ffmpeg = ffmpeg.clone();
                            let engine = engine.clone();
                            let frames_dir = frames_dir.clone();
                            let work_dir = work_dir.clone();
                            let prebaked_logo = prebaked_logo.clone();
                            let bgm_path = bgm_path.clone();
                            let encoder_label = encoder_label.clone();
                            let chapter_id = chapter_id.clone();
                            let job_id = job_id.clone();
                            let item_key = item_key.clone();
                            async move {
                                let res: Result<String> = async {
                                    let segs_only: Vec<TimelineSegment> =
                                        item.entries.iter().map(|e| e.segment.clone()).collect();
                                    let tmp_mp4 = item.out_mp4.with_extension("tmp.mp4");
                                    let master_wav = work_dir.join(format!("{item_key}_master.wav"));
                                    assemble_short_master_wav(&item.entries, &master_wav, &ffmpeg)
                                        .await?;
                                    let total_secs = (item.total_ms as f64 / 1000.0).max(0.5);
                                    let total_secs_str = format!("{total_secs:.3}");

                                    if let Some(copy_parts) = &item.stream_copy_parts {
                                        let concat_list = work_dir.join(format!("{item_key}_copy.txt"));
                                        let body = copy_parts
                                            .iter()
                                            .enumerate()
                                            .map(|(i, p)| {
                                                let ms = seg_total_ms(&item.entries[i].segment);
                                                format!(
                                                    "file '{}'\nduration {:.3}",
                                                    escape_concat_path(p),
                                                    ms.max(40) as f64 / 1000.0
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        std::fs::write(&concat_list, body)?;

                                        let mut args = vec![
                                            "-f".into(),
                                            "concat".into(),
                                            "-safe".into(),
                                            "0".into(),
                                            "-i".into(),
                                            concat_list.display().to_string(),
                                            "-i".into(),
                                            master_wav.display().to_string(),
                                        ];
                                        build_bgm_and_audio_args(
                                            &mut args,
                                            bgm_path.as_deref(),
                                            bgm_volume,
                                            total_secs,
                                            1,
                                            "256k",
                                            "0:v:0",
                                            None,
                                        );
                                        args.extend([
                                            "-c:v".into(),
                                            "copy".into(),
                                            "-c:a".into(),
                                            "aac".into(),
                                            "-ar".into(),
                                            "48000".into(),
                                            "-ac".into(),
                                            "2".into(),
                                            "-b:a".into(),
                                            "256k".into(),
                                            "-t".into(),
                                            total_secs_str,
                                            "-movflags".into(),
                                            "+faststart".into(),
                                            tmp_mp4.display().to_string(),
                                        ]);
                                        let run_res = run_ffmpeg_with_progress(
                                            &ffmpeg,
                                            &args,
                                            item.total_ms * 1000,
                                            &engine,
                                            &job_id,
                                            &chapter_id,
                                            &item_key,
                                        )
                                        .await;
                                        let _ = std::fs::remove_file(&concat_list);
                                        run_res?;
                                    } else if item.is_static {
                                        let (ass_text, ass_timings) = build_short_ass_content(
                                            aspect,
                                            out_w,
                                            out_h,
                                            &segs_only,
                                            item.intro_ms,
                                            item.body_ms,
                                            item.part_label.as_deref(),
                                            item.hook_title.as_deref(),
                                            burn_subtitles,
                                        );
                                        let has_ass = !ass_timings.is_empty();
                                        let ass_path = work_dir.join(format!("{item_key}.ass"));
                                        if has_ass {
                                            write_atomic(&ass_path, ass_text.as_bytes())?;
                                        }

                                        let mut clip_frames: Vec<PathBuf> = Vec::new();
                                        let mut clip_windows: Vec<(usize, u64, u64)> = Vec::new();
                                        let mut cursor_ms = 0u64;
                                        for entry in &item.entries {
                                            let seg_ms = seg_total_ms(&entry.segment);
                                            let seg_end = cursor_ms + seg_ms;
                                            let mut seg_cursor = cursor_ms;
                                            let n_clips = entry.segment.clips.len();
                                            for (ci, c) in entry.segment.clips.iter().enumerate() {
                                                let frame = compose_short_frame_cached(
                                                    aspect,
                                                    Path::new(&c.image_abs_path),
                                                    c.bbox.as_ref(),
                                                    out_w,
                                                    out_h,
                                                    &frames_dir,
                                                    prebaked_logo.as_deref(),
                                                    item.has_top_banner,
                                                    entry.is_custom_card_image,
                                                )?;
                                                let f_idx = clip_frames.len();
                                                clip_frames.push(frame);
                                                let start = seg_cursor.min(seg_end);
                                                let end = if ci + 1 == n_clips {
                                                    seg_end
                                                } else {
                                                    (start + c.duration_ms.max(400)).min(seg_end)
                                                };
                                                if end > start {
                                                    clip_windows.push((f_idx, start, end));
                                                }
                                                seg_cursor = end;
                                            }
                                            cursor_ms = seg_end;
                                        }
                                        if clip_windows.is_empty() && !clip_frames.is_empty() {
                                            clip_windows.push((0, 0, item.total_ms));
                                        }

                                        let mut boundaries = vec![0u64, item.total_ms];
                                        for &(_, s, e) in &clip_windows {
                                            boundaries.push(s);
                                            boundaries.push(e);
                                        }
                                        for ev in &ass_timings {
                                            let on_ms = if ev.start_ms == 0 {
                                                0
                                            } else {
                                                (((ev.start_ms + 9) / 10) * 10 + 5).min(item.total_ms)
                                            };
                                            let off_ms = (((ev.end_ms + 9) / 10) * 10 + 5)
                                                .min(item.total_ms);
                                            boundaries.push(on_ms);
                                            boundaries.push(off_ms);
                                        }
                                        boundaries.sort_unstable();
                                        boundaries.dedup();
                                        let mut clean_bounds: Vec<u64> =
                                            Vec::with_capacity(boundaries.len());
                                        for b in boundaries {
                                            if let Some(&prev) = clean_bounds.last() {
                                                if b.saturating_sub(prev) < 20
                                                    && b != item.total_ms
                                                {
                                                    continue;
                                                }
                                                if b == item.total_ms
                                                    && b.saturating_sub(prev) < 20
                                                    && clean_bounds.len() > 1
                                                {
                                                    *clean_bounds.last_mut().unwrap() =
                                                        item.total_ms;
                                                    continue;
                                                }
                                            }
                                            clean_bounds.push(b);
                                        }
                                        if clean_bounds.len() < 2 {
                                            clean_bounds = vec![0, item.total_ms];
                                        }

                                        let mut concat_lines = String::new();
                                        let mut last_frame: Option<PathBuf> = None;
                                        for pair in clean_bounds.windows(2) {
                                            let (mut t0, t1) = (pair[0], pair[1]);
                                            while t1.saturating_sub(t0) > 2_000 {
                                                let frame_idx = clip_windows
                                                    .iter()
                                                    .find(|&&(_, s, e)| {
                                                        t0 + 1_000 >= s && t0 + 1_000 < e
                                                    })
                                                    .or_else(|| clip_windows.last())
                                                    .map(|&(i, _, _)| i)
                                                    .unwrap_or(0);
                                                let frame = &clip_frames[frame_idx];
                                                last_frame = Some(frame.clone());
                                                concat_lines.push_str(&format!(
                                                    "file '{}'\nduration 2.000\n",
                                                    escape_concat_path(frame)
                                                ));
                                                t0 += 2_000;
                                            }
                                            if t1 > t0 {
                                                let mid = t0 + (t1 - t0) / 2;
                                                let frame_idx = clip_windows
                                                    .iter()
                                                    .find(|&&(_, s, e)| mid >= s && mid < e)
                                                    .or_else(|| clip_windows.last())
                                                    .map(|&(i, _, _)| i)
                                                    .unwrap_or(0);
                                                let frame = &clip_frames[frame_idx];
                                                last_frame = Some(frame.clone());
                                                concat_lines.push_str(&format!(
                                                    "file '{}'\nduration {:.3}\n",
                                                    escape_concat_path(frame),
                                                    (t1 - t0) as f64 / 1000.0
                                                ));
                                            }
                                        }
                                        finalize_vfr_concat_lines(&mut concat_lines, last_frame);

                                        let vfr_list = work_dir.join(format!("{item_key}_vfr.txt"));
                                        std::fs::write(&vfr_list, concat_lines)?;

                                        let vf = if has_ass {
                                            format!(
                                                "[0:v]setpts=PTS-STARTPTS,setsar=1,format=yuv420p,subtitles='{}'[vout]",
                                                escape_ffmpeg_subtitle_path(&ass_path)
                                            )
                                        } else {
                                            "[0:v]setpts=PTS-STARTPTS,setsar=1,format=yuv420p[vout]".into()
                                        };
                                        let mut args = vec![
                                            "-f".into(),
                                            "concat".into(),
                                            "-safe".into(),
                                            "0".into(),
                                            "-i".into(),
                                            vfr_list.display().to_string(),
                                            "-i".into(),
                                            master_wav.display().to_string(),
                                        ];
                                        build_bgm_and_audio_args(
                                            &mut args,
                                            bgm_path.as_deref(),
                                            bgm_volume,
                                            total_secs,
                                            1,
                                            "256k",
                                            "[vout]",
                                            Some(&vf),
                                        );
                                        let x264_preset =
                                            if out_w >= 2560 { "ultrafast" } else { "superfast" };
                                        args.extend([
                                            "-fps_mode".into(),
                                            "vfr".into(),
                                            "-video_track_timescale".into(),
                                            "30000".into(),
                                            "-c:v".into(),
                                            "libx264".into(),
                                            "-preset".into(),
                                            x264_preset.into(),
                                            "-qp".into(),
                                            "18".into(),
                                            "-x264-params".into(),
                                            "keyint=1:min-keyint=1:scenecut=0".into(),
                                            "-bsf:v".into(),
                                            "dump_extra".into(),
                                            "-threads".into(),
                                            "2".into(),
                                            "-pix_fmt".into(),
                                            "yuv420p".into(),
                                            "-c:a".into(),
                                            "aac".into(),
                                            "-ar".into(),
                                            "48000".into(),
                                            "-ac".into(),
                                            "2".into(),
                                            "-b:a".into(),
                                            "256k".into(),
                                            "-t".into(),
                                            total_secs_str,
                                            "-movflags".into(),
                                            "+faststart".into(),
                                            tmp_mp4.display().to_string(),
                                        ]);
                                        let run_res = run_ffmpeg_with_progress(
                                            &ffmpeg,
                                            &args,
                                            item.total_ms * 1000,
                                            &engine,
                                            &job_id,
                                            &chapter_id,
                                            &item_key,
                                        )
                                        .await;
                                        let _ = std::fs::remove_file(&vfr_list);
                                        let _ = std::fs::remove_file(&ass_path);
                                        run_res?;
                                    } else {
                                        // Motion-enabled Short: render each clip at target aspect + overlay ASS once
                                        let mut clip_mp4s = Vec::new();
                                        let mut flat_idx = 0usize;
                                        for entry in &item.entries {
                                            for clip in &entry.segment.clips {
                                                let clip_secs = (clip.duration_ms as f64 / 1000.0).max(0.4);
                                                let clip_secs_str = format!("{clip_secs:.3}");
                                                let clip_mp4 = work_dir.join(format!("{item_key}_m{flat_idx:03}.mp4"));
                                                let wants_scroll = matches!(clip.motion, MotionPreset::ScrollDown);
                                                let mut c_args = if wants_scroll {
                                                    let bg_jpg = frames_dir.join(format!("{item_key}_m{flat_idx:03}_bg.jpg"));
                                                    let fg_jpg = frames_dir.join(format!("{item_key}_m{flat_idx:03}_fg.jpg"));
                                                    let image_path = PathBuf::from(&clip.image_abs_path);
                                                    let bbox = clip.bbox.clone();
                                                    let use_scroll = tokio::task::spawn_blocking({
                                                        let bg_jpg = bg_jpg.clone();
                                                        let fg_jpg = fg_jpg.clone();
                                                        move || -> Result<bool> {
                                                            let src = load_cropped_source(&image_path, bbox.as_ref())?;
                                                            prepare_scroll_assets(&src, out_w, out_h, &bg_jpg, &fg_jpg)
                                                        }
                                                    })
                                                    .await
                                                    .map_err(|e| anyhow!(e.to_string()))??;
                                                    if use_scroll {
                                                        vec![
                                                            "-loop".into(), "1".into(),
                                                            "-framerate".into(), fps.to_string(),
                                                            "-t".into(), clip_secs_str.clone(),
                                                            "-i".into(), bg_jpg.display().to_string(),
                                                            "-loop".into(), "1".into(),
                                                            "-framerate".into(), fps.to_string(),
                                                            "-t".into(), clip_secs_str.clone(),
                                                            "-i".into(), fg_jpg.display().to_string(),
                                                            "-filter_complex".into(),
                                                            format!("[0:v][1:v]overlay=x=(W-w)/2:y='max(H-h\\,-(h-H)*t/{clip_secs_str})':shortest=1,format=yuv420p[vout]"),
                                                            "-map".into(), "[vout]".into(),
                                                            "-an".into(),
                                                        ]
                                                    } else {
                                                        let frame_jpg = compose_short_frame_cached(
                                                            aspect,
                                                            Path::new(&clip.image_abs_path),
                                                            clip.bbox.as_ref(),
                                                            out_w,
                                                            out_h,
                                                            &frames_dir,
                                                            prebaked_logo.as_deref(),
                                                            item.has_top_banner,
                                                            entry.is_custom_card_image,
                                                        )?;
                                                        let clip_frames = (clip_secs * fps as f64).round().max(2.0) as u64;
                                                        let vf = motion_vf_filter(clip.motion, out_w, out_h, fps, clip_frames);
                                                        vec![
                                                            "-i".into(), frame_jpg.display().to_string(),
                                                            "-vf".into(), vf,
                                                            "-t".into(), clip_secs_str,
                                                            "-an".into(),
                                                        ]
                                                    }
                                                } else if matches!(clip.motion, MotionPreset::Static) {
                                                    let frame_jpg = compose_short_frame_cached(
                                                        aspect,
                                                        Path::new(&clip.image_abs_path),
                                                        clip.bbox.as_ref(),
                                                        out_w,
                                                        out_h,
                                                        &frames_dir,
                                                        prebaked_logo.as_deref(),
                                                        item.has_top_banner,
                                                        entry.is_custom_card_image,
                                                    )?;
                                                    vec![
                                                        "-loop".into(), "1".into(),
                                                        "-framerate".into(), fps.to_string(),
                                                        "-i".into(), frame_jpg.display().to_string(),
                                                        "-t".into(), clip_secs_str,
                                                        "-vf".into(), "format=yuv420p".into(),
                                                        "-r".into(), fps.to_string(),
                                                        "-an".into(),
                                                    ]
                                                } else {
                                                    let frame_jpg = compose_short_frame_cached(
                                                        aspect,
                                                        Path::new(&clip.image_abs_path),
                                                        clip.bbox.as_ref(),
                                                        out_w,
                                                        out_h,
                                                        &frames_dir,
                                                        prebaked_logo.as_deref(),
                                                        item.has_top_banner,
                                                        entry.is_custom_card_image,
                                                    )?;
                                                    let clip_frames = (clip_secs * fps as f64).round().max(2.0) as u64;
                                                    let vf = motion_vf_filter(clip.motion, out_w, out_h, fps, clip_frames);
                                                    vec![
                                                        "-i".into(), frame_jpg.display().to_string(),
                                                        "-vf".into(), vf,
                                                        "-t".into(), clip_secs_str,
                                                        "-an".into(),
                                                    ]
                                                };
                                                for a in video_codec_args(&encoder_label, false) {
                                                    c_args.push(a.to_string());
                                                }
                                                c_args.extend(["-pix_fmt".into(), "yuv420p".into(), clip_mp4.display().to_string()]);
                                                run_ffmpeg_with_progress(&ffmpeg, &c_args, clip.duration_ms * 1000, &engine, &job_id, &chapter_id, &item_key).await?;
                                                clip_mp4s.push(clip_mp4);
                                                flat_idx += 1;
                                            }
                                        }

                                        let video_only = if clip_mp4s.len() == 1 {
                                            clip_mp4s[0].clone()
                                        } else {
                                            let list_txt = work_dir.join(format!("{item_key}_mclips.txt"));
                                            let list_body = clip_mp4s
                                                .iter()
                                                .map(|p| format!("file '{}'", escape_concat_path(p)))
                                                .collect::<Vec<_>>()
                                                .join("\n");
                                            std::fs::write(&list_txt, list_body)?;
                                            let merged = work_dir.join(format!("{item_key}_mvideo.mp4"));
                                            let m_args = vec![
                                                "-f".into(), "concat".into(),
                                                "-safe".into(), "0".into(),
                                                "-i".into(), list_txt.display().to_string(),
                                                "-c".into(), "copy".into(),
                                                merged.display().to_string(),
                                            ];
                                            run_ffmpeg_with_progress(&ffmpeg, &m_args, item.total_ms * 1000, &engine, &job_id, &chapter_id, &item_key).await?;
                                            let _ = std::fs::remove_file(&list_txt);
                                            merged
                                        };

                                        let (ass_text, ass_timings) = build_short_ass_content(
                                            aspect,
                                            out_w,
                                            out_h,
                                            &segs_only,
                                            item.intro_ms,
                                            item.body_ms,
                                            item.part_label.as_deref(),
                                            item.hook_title.as_deref(),
                                            burn_subtitles,
                                        );
                                        let has_ass = !ass_timings.is_empty();
                                        let ass_path = work_dir.join(format!("{item_key}.ass"));
                                        if has_ass {
                                            write_atomic(&ass_path, ass_text.as_bytes())?;
                                        }

                                        let mut args = vec![
                                            "-i".into(),
                                            video_only.display().to_string(),
                                            "-i".into(),
                                            master_wav.display().to_string(),
                                        ];
                                        if has_ass {
                                            let vf = format!(
                                                "[0:v]subtitles='{}'[vout]",
                                                escape_ffmpeg_subtitle_path(&ass_path)
                                            );
                                            build_bgm_and_audio_args(
                                                &mut args,
                                                bgm_path.as_deref(),
                                                bgm_volume,
                                                total_secs,
                                                1,
                                                "256k",
                                                "[vout]",
                                                Some(&vf),
                                            );
                                            for a in video_codec_args(&encoder_label, false) {
                                                args.push(a.to_string());
                                            }
                                            args.extend(["-pix_fmt".into(), "yuv420p".into()]);
                                        } else {
                                            build_bgm_and_audio_args(
                                                &mut args,
                                                bgm_path.as_deref(),
                                                bgm_volume,
                                                total_secs,
                                                1,
                                                "256k",
                                                "0:v:0",
                                                None,
                                            );
                                            args.extend(["-c:v".into(), "copy".into()]);
                                        }
                                        args.extend([
                                            "-c:a".into(), "aac".into(),
                                            "-ar".into(), "48000".into(),
                                            "-ac".into(), "2".into(),
                                            "-b:a".into(), "256k".into(),
                                            "-t".into(), total_secs_str,
                                            "-movflags".into(), "+faststart".into(),
                                            tmp_mp4.display().to_string(),
                                        ]);
                                        let run_res = run_ffmpeg_with_progress(&ffmpeg, &args, item.total_ms * 1000, &engine, &job_id, &chapter_id, &item_key).await;
                                        let _ = std::fs::remove_file(&ass_path);
                                        for c in clip_mp4s {
                                            let _ = std::fs::remove_file(c);
                                        }
                                        let _ = std::fs::remove_file(&video_only);
                                        run_res?;
                                    }

                                    std::fs::rename(&tmp_mp4, &item.out_mp4)?;
                                    write_atomic(&item.hash_file, item.short_hash.as_bytes())?;
                                    let _ = std::fs::remove_file(&master_wav);
                                    Ok(item.out_mp4.display().to_string())
                                }
                                .await;
                                let _ = std::fs::remove_file(item.out_mp4.with_extension("tmp.mp4"));
                                let _ = std::fs::remove_file(work_dir.join(format!("{item_key}_master.wav")));
                                res.map_err(|e| JobError::Permanent(e.to_string()))
                            }
                        },
                    )
                    .await
                    .map_err(|e| anyhow!(e.to_string()))?;
                Ok((
                    clip_idx,
                    out_path_str,
                    item.out_srt.display().to_string(),
                    total_ms,
                ))
            }
        }),
    )
    .buffer_unordered(parallel_workers)
    .collect()
    .await;

    let now_ts: String = sqlx::query_scalar("SELECT datetime('now')")
        .fetch_one(pool)
        .await
        .unwrap_or_else(|_| String::new());
    for res in clip_results {
        let (clip_idx, mp4_path, srt_path, dur_ms) = res?;
        let clip_ref = &mut plan.clips[clip_idx];
        clip_ref.output_abs_path = Some(mp4_path);
        clip_ref.srt_abs_path = Some(srt_path);
        clip_ref.rendered_duration_ms = Some(dur_ms);
        clip_ref.rendered_at = Some(now_ts.clone());
    }

    let saved = save_chapter_shorts_plan(pool, ws, &plan).await?;
    Ok(RenderShortsResult {
        chapter_id: chapter_id.to_string(),
        shorts_dir: shorts_dir.display().to_string(),
        rendered_count,
        reused_count,
        encoder_used: encoder_label,
        clips: saved.clips,
    })
}

/// Ensures the chapter's Shorts plan exists and matches the current timeline (without rendering MP4s yet).
pub async fn ensure_chapter_shorts_plan(
    pool: &Pool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<()> {
    let timeline = load_chapter_timeline(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có timeline.json để tạo Video Short."))?;
    let tl_hash = timeline_segments_hash(&timeline);
    let has_fresh_plan = load_chapter_shorts_plan(pool, ws, chapter_id)
        .await?
        .is_some_and(|p| p.source_timeline_hash == tl_hash && !p.clips.is_empty());
    if !has_fresh_plan {
        plan_chapter_shorts(pool, ws, engine, chapter_id, None, false).await?;
    }
    Ok(())
}

/// Plans (if missing or stale) and renders all enabled Video Shorts for a chapter.
pub async fn auto_generate_chapter_shorts(
    pool: &Pool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
) -> Result<RenderShortsResult> {
    ensure_chapter_shorts_plan(pool, ws, engine, chapter_id).await?;
    render_chapter_shorts(pool, ws, engine, chapter_id, None).await
}

/// Removes a single Short's rendered files and clears its rendered status in `shorts_plan.json`.
pub async fn delete_short_clip_video(
    pool: &Pool,
    ws: &Workspace,
    chapter_id: &str,
    clip_id: &str,
) -> Result<ShortsPlanDocument> {
    let mut plan = load_chapter_shorts_plan(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có phương án Video Short."))?;
    let shorts_dir = chapter_shorts_dir(pool, ws, chapter_id).await?;
    let clip = plan
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| anyhow!("Không tìm thấy phân đoạn Short: {clip_id}"))?;
    if let Some(ref p) = clip.output_abs_path {
        let _ = std::fs::remove_file(p);
    }
    if let Some(ref p) = clip.srt_abs_path {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_file(shorts_dir.join(format!("short_{:02}.mp4", clip.index)));
    let _ = std::fs::remove_file(shorts_dir.join(format!("short_{:02}.srt", clip.index)));
    let _ = std::fs::remove_file(shorts_dir.join(format!("short_{:02}.hash", clip.index)));
    clip.output_abs_path = None;
    clip.srt_abs_path = None;
    clip.rendered_duration_ms = None;
    clip.rendered_at = None;
    save_chapter_shorts_plan(pool, ws, &plan).await
}
