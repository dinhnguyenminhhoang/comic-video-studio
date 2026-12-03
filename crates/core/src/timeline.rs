use crate::db::{SqlitePool, get_chapter_by_id, get_series_by_id, list_script_segments, slugify};
use crate::image_ops::page_artifact_paths;
use crate::models::{
    ChapterCoverage, MotionPreset, Page, PanelBbox, SkippedPage, TimelineClip, TimelineDocument,
    TimelineSegment, VideoCard,
};
use crate::workspace::{Workspace, write_atomic};
use anyhow::{Result, anyhow};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Computes natural inter-segment pause duration based on punctuation and emotional tone.
pub fn smart_segment_pause_ms(text: &str, emotion: &str) -> u64 {
    let trimmed = text.trim();
    let emo = emotion.trim().to_lowercase();
    let high_drama = matches!(
        emo.as_str(),
        "hồi hộp" | "kinh ngạc" | "giận" | "buồn" | "suspense" | "tense" | "fear" | "surprised" | "angry" | "sad"
    );
    let _is_calm = matches!(emo.as_str(), "trung tính" | "neutral" | "dịu dàng" | "gentle" | "vui" | "happy" | "joy");
    if high_drama
        || trimmed.ends_with('?')
        || trimmed.ends_with('!')
        || trimmed.ends_with('…')
        || trimmed.ends_with("...")
    {
        420
    } else {
        240
    }
}

fn default_clip_motion() -> MotionPreset {
    // Hold each panel cleanly on a blurred 16:9 backdrop by default (zero shake/jitter).
    // Users can opt into ScrollDown or smooth Zoom/Pan per segment or for the whole chapter.
    MotionPreset::Static
}

fn chapter_card_from_series(card: &VideoCard, series_name: &str, chapter_number: &str) -> VideoCard {
    let image_path = card
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(String::from);
    VideoCard {
        enabled: card.enabled,
        text: card.expanded_text(series_name, chapter_number),
        image_path,
        pause_ms: card.pause_ms,
    }
}

pub fn estimate_card_duration_ms(card: &VideoCard) -> u64 {
    let trimmed = card.text.trim();
    if trimmed.is_empty() {
        card.pause_ms.max(1_000)
    } else {
        ((trimmed.chars().count() as f64 / 13.0) * 1000.0)
            .round()
            .clamp(1_200.0, 30_000.0) as u64
    }
}

fn preview_card_segment(kind: &str, card: &VideoCard) -> Option<TimelineSegment> {
    if !card.is_active() {
        return None;
    }
    let trimmed = card.text.trim();
    let (duration_ms, pause_ms) = if trimmed.is_empty() {
        (card.pause_ms.max(1_000), 0)
    } else {
        (estimate_card_duration_ms(card), card.pause_ms)
    };
    Some(TimelineSegment {
        segment_id: format!("__{kind}__"),
        idx: 0,
        text: trimmed.to_string(),
        audio_abs_path: None,
        duration_ms,
        pause_ms,
        motion: MotionPreset::Static,
        clips: Vec::new(),
    })
}

pub async fn chapter_render_dir(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<PathBuf> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
    let dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    Ok(dir.join("render"))
}

/// Builds a fresh timeline from `script_segments`, `panels`, and `clean/` (or `pages/`) images.
/// - Tall panels / webtoon strips automatically default to `ScrollDown` (smooth vertical reading scroll).
/// - If a segment's `panel_ids` are missing or unmapped, slices all chapter panels/pages proportionally
///   in reading order across segments so the visual flow matches narration from start to finish.
pub async fn build_chapter_timeline(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<TimelineDocument> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương."))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện."))?;
    if chapter.audio_mode.unwrap_or(series.audio_mode) != chapter.script_audio_mode
        || chapter.story_revision != chapter.script_story_revision
    {
        return Err(anyhow!(
            "Chế độ audio đã đổi. Hãy tạo lại kịch bản và audio trước khi dựng timeline."
        ));
    }
    let segments = list_script_segments(pool, chapter_id).await?;
    if segments.is_empty() {
        return Err(anyhow!("Chưa có đoạn kịch bản nào để dựng timeline."));
    }
    let story = crate::story::load_story_material(pool, ws, chapter_id).await?;
    let pages = story.pages;
    if pages.is_empty() {
        return Err(anyhow!("Chương chưa có trang ảnh nào."));
    }
    let panels = story.panels;
    let mut panel_dialogue_chars: HashMap<&str, usize> = HashMap::new();
    for r in &story.regions {
        let text = if !r.translation.trim().is_empty() {
            r.translation.trim()
        } else {
            r.src_text.trim()
        };
        let chars = text.chars().count();
        if chars == 0 {
            continue;
        }
        let target = r.panel_id.as_deref().unwrap_or(r.page_id.as_str());
        *panel_dialogue_chars.entry(target).or_insert(0) += chars;
    }

    let best_image_for_page = |page: &Page| -> String {
        let paths = page_artifact_paths(ws, page);
        if paths.clean_path.exists() {
            paths.clean_path.display().to_string()
        } else {
            paths.original_path.display().to_string()
        }
    };

    // Build unified ordered visual units page-by-page: use split panels for each page if present,
    // otherwise fall back to the whole page so unsplit pages are never skipped.
    struct VisualUnit {
        id: String,
        image_abs_path: String,
        bbox: Option<PanelBbox>,
        h: i64,
    }

    let mut all_units: Vec<VisualUnit> = Vec::new();
    for pg in &pages {
        let pg_panels: Vec<_> = panels.iter().filter(|p| p.page_id == pg.id).collect();
        if pg_panels.is_empty() {
            all_units.push(VisualUnit {
                id: pg.id.clone(),
                image_abs_path: best_image_for_page(pg),
                bbox: None,
                h: pg.height,
            });
        } else {
            for p in pg_panels {
                all_units.push(VisualUnit {
                    id: p.id.clone(),
                    image_abs_path: best_image_for_page(pg),
                    bbox: Some(p.bbox.clone()),
                    h: p.bbox.h as i64,
                });
            }
        }
    }

    // Precompute segment spoken durations so proportional unit slicing matches narration length
    let seg_durations: Vec<u64> = segments
        .iter()
        .map(|seg| {
            seg.duration_ms
                .map(|d| d.max(600) as u64)
                .unwrap_or_else(|| {
                    let words = seg.text.split_whitespace().count().max(1);
                    ((words as f64 / 2.6) * 1000.0).round() as u64
                })
        })
        .collect();
    let total_chapter_ms: u64 = seg_durations.iter().sum::<u64>().max(1);

    let mut tl_segments = Vec::with_capacity(segments.len());
    let mut cumulative_ms: u64 = 0;

    for (seg_pos, seg) in segments.iter().enumerate() {
        let audio_abs = seg
            .audio_file
            .as_ref()
            .map(|rel| ws.root().join(rel).display().to_string());
        let duration_ms = seg_durations[seg_pos];
        let pause_ms = smart_segment_pause_ms(&seg.text, &seg.emotion);
        let total_seg_ms = duration_ms + pause_ms;

        let mut clips = Vec::new();
        let unit_map: HashMap<&str, &VisualUnit> =
            all_units.iter().map(|u| (u.id.as_str(), u)).collect();
        let attached: Vec<&VisualUnit> = seg
            .panel_ids
            .iter()
            .filter_map(|pid| unit_map.get(pid.as_str()).copied())
            .collect();

        if !attached.is_empty() {
            let weights: Vec<f64> = attached
                .iter()
                .map(|u| {
                    let chars = panel_dialogue_chars.get(u.id.as_str()).copied().unwrap_or(0);
                    1.0 + (chars as f64 / 45.0).min(1.5)
                })
                .collect();
            let total_w: f64 = weights.iter().sum::<f64>().max(1.0);
            let mut assigned_ms = 0u64;
            for (ci, (u, w)) in attached.iter().zip(&weights).enumerate() {
                let clip_dur = if ci == attached.len() - 1 {
                    total_seg_ms.saturating_sub(assigned_ms).max(500)
                } else {
                    ((total_seg_ms as f64 * (*w / total_w)).round() as u64).max(500)
                };
                assigned_ms += clip_dur;
                clips.push(TimelineClip {
                    panel_id: u.id.clone(),
                    image_abs_path: u.image_abs_path.clone(),
                    bbox: u.bbox.clone(),
                    duration_ms: clip_dur,
                    motion: default_clip_motion(),
                });
            }
        }

        // Proportional slice across `all_units` in reading order when no explicit panel UUIDs matched
        if clips.is_empty() && !all_units.is_empty() {
            let n = all_units.len();
            let start_frac = cumulative_ms as f64 / total_chapter_ms as f64;
            let end_frac = (cumulative_ms + duration_ms) as f64 / total_chapter_ms as f64;
            let start_idx = ((start_frac * n as f64).floor() as usize).min(n - 1);
            let end_idx = ((end_frac * n as f64).ceil() as usize).clamp(start_idx + 1, n);
            let slice = &all_units[start_idx..end_idx];

            // Distribute segment time proportionally to each unit's height so scroll speed stays consistent
            let total_h: f64 = slice
                .iter()
                .map(|u| (u.h.max(1)) as f64)
                .sum::<f64>()
                .max(1.0);
            let mut assigned_ms = 0u64;
            for (ci, unit) in slice.iter().enumerate() {
                let clip_dur = if ci == slice.len() - 1 {
                    total_seg_ms.saturating_sub(assigned_ms).max(500)
                } else {
                    ((total_seg_ms as f64 * (unit.h.max(1) as f64 / total_h)).round() as u64)
                        .max(500)
                };
                assigned_ms += clip_dur;
                clips.push(TimelineClip {
                    panel_id: unit.id.clone(),
                    image_abs_path: unit.image_abs_path.clone(),
                    bbox: unit.bbox.clone(),
                    duration_ms: clip_dur,
                    motion: default_clip_motion(),
                });
            }
        }

        let seg_motion = clips
            .first()
            .map(|c| c.motion)
            .unwrap_or(MotionPreset::Static);

        tl_segments.push(TimelineSegment {
            segment_id: seg.id.clone(),
            idx: seg.idx,
            text: seg.text.clone(),
            audio_abs_path: audio_abs,
            duration_ms,
            pause_ms,
            motion: seg_motion,
            clips,
        });

        cumulative_ms += duration_ms;
    }

    let (out_w, out_h) = series.project_settings.automation.resolution.dimensions();
    let doc = TimelineDocument {
        chapter_id: chapter_id.to_string(),
        fps: 30,
        width: out_w,
        height: out_h,
        bgm_path: None,
        bgm_volume: 0.12,
        burn_subtitles: true,
        logo_path: None,
        logo_position: crate::models::LogoPosition::TopRight,
        logo_opacity: 0.85,
        intro: chapter_card_from_series(
            &series.project_settings.intro,
            &series.name,
            &chapter.number,
        ),
        outro: chapter_card_from_series(
            &series.project_settings.outro,
            &series.name,
            &chapter.number,
        ),
        segments: tl_segments,
    };

    save_chapter_timeline(pool, ws, &doc).await?;
    Ok(doc)
}

/// Which pages the video would be missing, and whether the timeline still matches.
pub async fn chapter_coverage(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<ChapterCoverage> {
    let pages = crate::db::list_pages(pool, chapter_id, ws.root()).await?;
    let story = crate::story::load_story_material(pool, ws, chapter_id).await?;
    let segments = list_script_segments(pool, chapter_id).await?;
    let narrated: HashSet<&str> = segments
        .iter()
        .flat_map(|s| s.panel_ids.iter().map(String::as_str))
        .collect();

    let mut unnarrated_pages = Vec::new();
    let mut skipped_pages = Vec::new();
    for (position, page) in pages.iter().enumerate() {
        if !story.pages.iter().any(|p| p.id == page.id) {
            let reasons: BTreeSet<&str> = story
                .decisions
                .iter()
                .filter(|d| d.excluded && d.page_id == page.id)
                .map(|d| d.reason.trim())
                .filter(|r| !r.is_empty())
                .collect();
            let reason = if reasons.is_empty() {
                "Phần không thuộc diễn biến truyện".to_string()
            } else {
                reasons.into_iter().collect::<Vec<_>>().join("; ")
            };
            skipped_pages.push(SkippedPage {
                page: position + 1,
                reason,
            });
            continue;
        }
        let mut panels = story
            .panels
            .iter()
            .filter(|p| p.page_id == page.id)
            .peekable();
        let covered = if panels.peek().is_none() {
            narrated.contains(page.id.as_str())
        } else {
            panels.all(|p| narrated.contains(p.id.as_str()))
        };
        if !covered {
            unnarrated_pages.push(position + 1);
        }
    }

    let timeline_outdated = match load_chapter_timeline(pool, ws, chapter_id).await? {
        Some(timeline) => validate_timeline_sources(pool, ws, &timeline)
            .await
            .is_err(),
        None => false,
    };
    Ok(ChapterCoverage {
        total_pages: pages.len(),
        unnarrated_pages,
        skipped_pages,
        segments_without_audio: segments.iter().filter(|s| s.audio_file.is_none()).count(),
        timeline_outdated,
    })
}

/// A saved timeline must never render an obsolete script or a superseded audio file.
pub async fn validate_timeline_sources(
    pool: &SqlitePool,
    ws: &Workspace,
    timeline: &TimelineDocument,
) -> Result<()> {
    let chapter = get_chapter_by_id(pool, &timeline.chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương."))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện."))?;
    let rows = list_script_segments(pool, &timeline.chapter_id).await?;
    let matches = chapter.audio_mode.unwrap_or(series.audio_mode) == chapter.script_audio_mode
        && chapter.story_revision == chapter.script_story_revision
        && rows.len() == timeline.segments.len()
        && rows.iter().zip(&timeline.segments).all(|(row, seg)| {
            let audio = row
                .audio_file
                .as_ref()
                .map(|file| ws.root().join(file).display().to_string());
            row.id == seg.segment_id
                && row.text == seg.text
                && row.idx == seg.idx
                && audio == seg.audio_abs_path
        });
    if !matches {
        return Err(anyhow!(
            "Kịch bản hoặc audio đã thay đổi. Hãy tạo audio cần thiết và dựng lại Timeline trước khi render."
        ));
    }
    Ok(())
}

pub async fn load_chapter_timeline(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<Option<TimelineDocument>> {
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let path = render_dir.join("timeline.json");
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let doc: TimelineDocument = serde_json::from_str(&raw)?;
    Ok(Some(doc))
}

pub async fn save_chapter_timeline(
    pool: &SqlitePool,
    ws: &Workspace,
    timeline: &TimelineDocument,
) -> Result<PathBuf> {
    crate::project::validate_video_card("Mở đầu video", &timeline.intro)?;
    crate::project::validate_video_card("Kết thúc video", &timeline.outro)?;
    let render_dir = chapter_render_dir(pool, ws, &timeline.chapter_id).await?;
    let path = render_dir.join("timeline.json");
    write_atomic(&path, serde_json::to_string_pretty(timeline)?.as_bytes())?;
    Ok(path)
}

/// Formats milliseconds into standard SRT timestamp `HH:MM:SS,mmm`.
pub fn format_srt_timestamp(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

/// Splits text into cues wrapped to at most `max_chars` per line and `max_lines` lines per cue
/// (Plan Section 8: ~42 chars/line, 2 lines max).
pub fn split_into_subtitle_cues(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let cleaned: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return vec![];
    }

    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in cleaned.chars() {
        cur.push(ch);
        if matches!(ch, '.' | '!' | '?' | '…' | ';') {
            let trimmed = cur.trim().to_string();
            if !trimmed.is_empty() {
                sentences.push(trimmed);
            }
            cur.clear();
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_string());
    }

    let mut cues: Vec<String> = Vec::new();
    for sentence in sentences {
        let mut lines: Vec<String> = Vec::new();
        let mut current_line = String::new();

        for word in sentence.split_whitespace() {
            let candidate_len = if current_line.is_empty() {
                word.chars().count()
            } else {
                current_line.chars().count() + 1 + word.chars().count()
            };

            if candidate_len <= max_chars || current_line.is_empty() {
                if !current_line.is_empty() {
                    current_line.push(' ');
                }
                current_line.push_str(word);
            } else {
                lines.push(current_line);
                current_line = word.to_string();
            }
        }
        if !current_line.is_empty() {
            lines.push(current_line);
        }

        for chunk in lines.chunks(max_lines.max(1)) {
            cues.push(chunk.join("\n"));
        }
    }

    cues
}

/// Generates an SRT subtitle file from a TimelineDocument, allocating timing proportionally
/// by character length across each segment's actual spoken `duration_ms`.
pub fn build_srt_content(timeline: &TimelineDocument) -> String {
    let intro = preview_card_segment("intro", &timeline.intro);
    let outro = preview_card_segment("outro", &timeline.outro);
    if intro.is_none() && outro.is_none() {
        return build_srt_window(&timeline.segments, 0, u64::MAX);
    }
    let mut all = Vec::with_capacity(
        timeline.segments.len() + usize::from(intro.is_some()) + usize::from(outro.is_some()),
    );
    if let Some(seg) = intro {
        all.push(seg);
    }
    all.extend(timeline.segments.iter().cloned());
    if let Some(seg) = outro {
        all.push(seg);
    }
    build_srt_window(&all, 0, u64::MAX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Subtitle cue timings relative to a clip window. Cues crossing a clip boundary are clipped,
/// preserving exact chapter timing when each rendered clip is concatenated.
pub fn build_srt_cues_window(
    segments: &[TimelineSegment],
    window_start: u64,
    window_end: u64,
) -> Vec<SubtitleCue> {
    let mut cues_out = Vec::new();
    let mut cursor_ms: u64 = 0;

    for seg in segments {
        let cues = split_into_subtitle_cues(&seg.text, 42, 2);
        let seg_speech_ms = seg.duration_ms.max(400);

        if !cues.is_empty() {
            let total_chars: usize = cues.iter().map(|c| c.chars().count().max(1)).sum();
            let mut local_start = cursor_ms;

            for (i, cue) in cues.iter().enumerate() {
                let cue_chars = cue.chars().count().max(1);
                let local_end = if i == cues.len() - 1 {
                    cursor_ms + seg_speech_ms
                } else {
                    let frac = cue_chars as f64 / total_chars as f64;
                    (local_start + (seg_speech_ms as f64 * frac).round() as u64)
                        .min(cursor_ms + seg_speech_ms)
                };

                let start = local_start.max(window_start);
                let end = local_end.max(local_start + 100).min(window_end);
                if start < end {
                    cues_out.push(SubtitleCue {
                        start_ms: start - window_start,
                        end_ms: end - window_start,
                        text: cue.clone(),
                    });
                }
                local_start = local_end;
            }
        }

        cursor_ms += seg_speech_ms + seg.pause_ms;
    }

    cues_out
}

/// Subtitle times relative to a clip window. Cues crossing a clip boundary are split,
/// preserving the same chapter timing when each rendered clip is concatenated.
pub fn build_srt_window(segments: &[TimelineSegment], window_start: u64, window_end: u64) -> String {
    let mut out = String::new();
    for (idx, cue) in build_srt_cues_window(segments, window_start, window_end)
        .into_iter()
        .enumerate()
    {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_srt_timestamp(cue.start_ms),
            format_srt_timestamp(cue.end_ms),
            cue.text
        ));
    }
    out
}

pub fn write_chapter_srt_segments(render_dir: &Path, segments: &[TimelineSegment]) -> Result<PathBuf> {
    let srt_path = render_dir.join("subs.srt");
    let content = build_srt_window(segments, 0, u64::MAX);
    write_atomic(&srt_path, content.as_bytes())?;
    Ok(srt_path)
}

pub fn write_chapter_srt(render_dir: &Path, timeline: &TimelineDocument) -> Result<PathBuf> {
    let srt_path = render_dir.join("subs.srt");
    let content = build_srt_content(timeline);
    write_atomic(&srt_path, content.as_bytes())?;
    Ok(srt_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_srt_timestamps_correctly() {
        assert_eq!(format_srt_timestamp(0), "00:00:00,000");
        assert_eq!(format_srt_timestamp(3_661_045), "01:01:01,045");
    }

    #[test]
    fn wraps_vietnamese_subtitles_within_42_chars_two_lines() {
        let text = "Nhân vật chính bước vào hang động cổ đại đầy cạm bẫy nguy hiểm và phát hiện ra thanh kiếm huyền thoại bị phong ấn suốt nghìn năm.";
        let cues = split_into_subtitle_cues(text, 42, 2);
        assert!(cues.len() >= 2);
        for cue in cues {
            let lines: Vec<&str> = cue.lines().collect();
            assert!(lines.len() <= 2);
            for line in lines {
                assert!(line.chars().count() <= 42, "line too long: {line}");
            }
        }
    }

    #[test]
    fn defaults_to_static_without_auto_scroll() {
        assert_eq!(default_clip_motion(), MotionPreset::Static);
    }

    #[test]
    fn build_srt_content_includes_intro_and_outro_when_active() {
        let base = TimelineDocument {
            chapter_id: "ch1".into(),
            fps: 30,
            width: 1920,
            height: 1080,
            bgm_path: None,
            bgm_volume: 0.12,
            burn_subtitles: true,
            logo_path: None,
            logo_position: crate::models::LogoPosition::TopRight,
            logo_opacity: 0.85,
            intro: VideoCard::default(),
            outro: VideoCard::default(),
            segments: vec![TimelineSegment {
                segment_id: "s1".into(),
                idx: 0,
                text: "Nội dung chính.".into(),
                audio_abs_path: None,
                duration_ms: 2000,
                pause_ms: 0,
                motion: MotionPreset::Static,
                clips: Vec::new(),
            }],
        };
        let without_cards = build_srt_content(&base);
        assert!(without_cards.starts_with("1\n00:00:00,000 --> 00:00:02,000\nNội dung chính."));

        let mut with_cards = base.clone();
        with_cards.intro = VideoCard {
            enabled: true,
            text: String::new(),
            image_path: Some("intro.png".into()),
            pause_ms: 1500,
        };
        with_cards.outro = VideoCard {
            enabled: true,
            text: "Cảm ơn bạn đã xem!".into(),
            image_path: None,
            pause_ms: 500,
        };
        let shifted = build_srt_content(&with_cards);
        assert!(shifted.contains("00:00:01,500 --> 00:00:03,500\nNội dung chính."));
        assert!(shifted.contains("00:00:03,500 -->"));
        assert!(shifted.contains("Cảm ơn bạn đã xem!"));
    }

    #[test]
    fn video_resolution_dimensions_and_smart_pauses_work() {
        assert_eq!(crate::models::VideoResolution::Uhd4k.dimensions(), (3840, 2160));
        assert_eq!(crate::models::VideoResolution::Qhd2k.dimensions(), (2560, 1440));
        assert_eq!(crate::models::VideoResolution::Fhd1080p.dimensions(), (1920, 1080));

        assert_eq!(smart_segment_pause_ms("Chuyện gì thế?", "trung tính"), 420);
        assert_eq!(smart_segment_pause_ms("Hắn bước vào.", "hồi hộp"), 420);
        assert_eq!(smart_segment_pause_ms("Hắn bước vào.", "trung tính"), 240);
    }

    #[tokio::test]
    async fn build_chapter_timeline_defaults_to_4k_and_weights_multi_panel_durations() {
        let root = std::env::temp_dir().join(format!("tl-4k-test-{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&root);
        ws.ensure_initialized().unwrap();
        let pool = crate::db::connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = crate::db::create_series(
            &pool,
            "TL Test",
            "ja",
            crate::models::ReadingDirection::Rtl,
            "",
        )
        .await
        .unwrap();
        let chapter = crate::db::upsert_chapter(&pool, &series.id, "1", "")
            .await
            .unwrap();

        let page_rel = format!("series/{}/chapters/1/pages/0001.png", series.slug);
        let page_abs = ws.root().join(&page_rel);
        std::fs::create_dir_all(page_abs.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(400, 600, image::Rgb([100, 100, 100]))
            .save(&page_abs)
            .unwrap();

        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('pg1', ?, 0, ?, 'h1', 400, 600)")
            .bind(&chapter.id)
            .bind(&page_rel)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO panels (id, page_id, idx, bbox_json) VALUES ('p1', 'pg1', 0, '{\"x\":0,\"y\":0,\"w\":400,\"h\":300}'), ('p2', 'pg1', 1, '{\"x\":0,\"y\":300,\"w\":400,\"h\":300}')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO text_regions (id, page_id, panel_id, polygon_json, src_text, translation, edited) VALUES ('r1', 'pg1', 'p1', '[]', 'src', 'Đây là một câu thoại rất dài để kiểm tra cách chia thời lượng theo độ nặng của khung thoại trong timeline!', 1)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text, panel_ids_json, emotion, duration_ms) VALUES ('s1', ?, 0, 'Lời kể nối tiếp.', '[\"p1\",\"p2\"]', 'hồi hộp', 4000)")
            .bind(&chapter.id)
            .execute(&pool)
            .await
            .unwrap();

        let doc = build_chapter_timeline(&pool, &ws, &chapter.id).await.unwrap();
        assert_eq!((doc.width, doc.height), (3840, 2160));
        assert_eq!(doc.segments[0].pause_ms, 420);
        assert_eq!(doc.segments[0].clips.len(), 2);
        assert!(
            doc.segments[0].clips[0].duration_ms > doc.segments[0].clips[1].duration_ms,
            "dialogue-heavy panel must receive more screen time: {:?}",
            doc.segments[0].clips
        );

        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
