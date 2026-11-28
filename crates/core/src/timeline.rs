use crate::db::{
    get_chapter_by_id, get_series_by_id, list_chapter_panels, list_pages, list_script_segments,
    slugify, SqlitePool,
};
use crate::image_ops::page_artifact_paths;
use crate::models::{
    MotionPreset, Page, PanelBbox, PanelRecord, TimelineClip, TimelineDocument, TimelineSegment,
};
use crate::workspace::{write_atomic, Workspace};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DEFAULT_PAUSE_MS: u64 = 300;
const LANDSCAPE_MOTION_CYCLE: [MotionPreset; 4] = [
    MotionPreset::ZoomIn,
    MotionPreset::PanRight,
    MotionPreset::ZoomOut,
    MotionPreset::PanLeft,
];

fn pick_motion_for_aspect(w: i64, h: i64, fallback_idx: usize) -> MotionPreset {
    // Tall panels or vertical manhua/webtoon strips should scroll smoothly top-to-bottom
    if w > 0 && (h as f64 / w as f64) >= 0.92 {
        MotionPreset::ScrollDown
    } else {
        LANDSCAPE_MOTION_CYCLE[fallback_idx % LANDSCAPE_MOTION_CYCLE.len()]
    }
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
    let segments = list_script_segments(pool, chapter_id).await?;
    if segments.is_empty() {
        return Err(anyhow!("Chưa có đoạn kịch bản nào để dựng timeline."));
    }
    let pages = list_pages(pool, chapter_id, ws.root()).await?;
    if pages.is_empty() {
        return Err(anyhow!("Chương chưa có trang ảnh nào."));
    }
    let panels = list_chapter_panels(pool, chapter_id).await?;

    let page_map: HashMap<String, &Page> = pages.iter().map(|p| (p.id.clone(), p)).collect();
    let panel_map: HashMap<String, &PanelRecord> =
        panels.iter().map(|p| (p.id.clone(), p)).collect();

    let best_image_for_page = |page: &Page| -> String {
        let paths = page_artifact_paths(ws, page);
        if paths.clean_path.exists() {
            paths.clean_path.display().to_string()
        } else {
            paths.original_path.display().to_string()
        }
    };

    // Build unified ordered visual units (panels if split, otherwise whole pages)
    struct VisualUnit {
        id: String,
        image_abs_path: String,
        bbox: Option<PanelBbox>,
        w: i64,
        h: i64,
    }

    let all_units: Vec<VisualUnit> = if !panels.is_empty() {
        panels
            .iter()
            .filter_map(|p| {
                let page = page_map.get(&p.page_id)?;
                Some(VisualUnit {
                    id: p.id.clone(),
                    image_abs_path: best_image_for_page(page),
                    bbox: Some(p.bbox.clone()),
                    w: p.bbox.w as i64,
                    h: p.bbox.h as i64,
                })
            })
            .collect()
    } else {
        pages
            .iter()
            .map(|pg| VisualUnit {
                id: pg.id.clone(),
                image_abs_path: best_image_for_page(pg),
                bbox: None,
                w: pg.width,
                h: pg.height,
            })
            .collect()
    };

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
        let total_seg_ms = duration_ms + DEFAULT_PAUSE_MS;

        let mut clips = Vec::new();
        let attached: Vec<&PanelRecord> = seg
            .panel_ids
            .iter()
            .filter_map(|pid| panel_map.get(pid).copied())
            .collect();

        if !attached.is_empty() {
            let per_clip = (total_seg_ms / attached.len() as u64).max(500);
            for (ci, p) in attached.iter().enumerate() {
                if let Some(page) = page_map.get(&p.page_id) {
                    let clip_dur = if ci == attached.len() - 1 {
                        total_seg_ms.saturating_sub(per_clip * ci as u64).max(500)
                    } else {
                        per_clip
                    };
                    clips.push(TimelineClip {
                        panel_id: p.id.clone(),
                        image_abs_path: best_image_for_page(page),
                        bbox: Some(p.bbox.clone()),
                        duration_ms: clip_dur,
                        motion: pick_motion_for_aspect(
                            p.bbox.w as i64,
                            p.bbox.h as i64,
                            seg_pos + ci,
                        ),
                    });
                }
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
            let total_h: f64 = slice.iter().map(|u| (u.h.max(1)) as f64).sum::<f64>().max(1.0);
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
                    motion: pick_motion_for_aspect(unit.w, unit.h, seg_pos + ci),
                });
            }
        }

        let seg_motion = clips
            .first()
            .map(|c| c.motion)
            .unwrap_or(MotionPreset::ScrollDown);

        tl_segments.push(TimelineSegment {
            segment_id: seg.id.clone(),
            idx: seg.idx,
            text: seg.text.clone(),
            audio_abs_path: audio_abs,
            duration_ms,
            pause_ms: DEFAULT_PAUSE_MS,
            motion: seg_motion,
            clips,
        });

        cumulative_ms += duration_ms;
    }

    let doc = TimelineDocument {
        chapter_id: chapter_id.to_string(),
        fps: 30,
        width: 1920,
        height: 1080,
        bgm_path: None,
        bgm_volume: 0.12,
        burn_subtitles: true,
        logo_path: None,
        logo_position: crate::models::LogoPosition::TopRight,
        logo_opacity: 0.85,
        segments: tl_segments,
    };

    save_chapter_timeline(pool, ws, &doc).await?;
    Ok(doc)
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
    let mut out = String::new();
    let mut cue_index = 1usize;
    let mut cursor_ms: u64 = 0;

    for seg in &timeline.segments {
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

                out.push_str(&format!(
                    "{cue_index}\n{} --> {}\n{cue}\n\n",
                    format_srt_timestamp(local_start),
                    format_srt_timestamp(local_end.max(local_start + 100))
                ));
                cue_index += 1;
                local_start = local_end;
            }
        }

        cursor_ms += seg_speech_ms + seg.pause_ms;
    }

    out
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
    fn picks_scroll_down_for_vertical_panels() {
        assert_eq!(pick_motion_for_aspect(800, 1400, 0), MotionPreset::ScrollDown);
        assert_ne!(pick_motion_for_aspect(1600, 900, 0), MotionPreset::ScrollDown);
    }
}
