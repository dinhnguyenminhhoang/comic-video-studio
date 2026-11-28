use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    FfmpegCapabilities, JobStatus, MotionPreset, PanelBbox, PipelineStep, RenderResult,
    TimelineClip, TimelineDocument,
};
use crate::process_group::ProcessGroup;
use crate::timeline::{chapter_render_dir, load_chapter_timeline, write_chapter_srt};
use crate::workspace::{sha256_hex, Workspace};
use anyhow::{anyhow, Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GenericImageView, RgbaImage};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

/// Resolves FFmpeg and ffprobe executables (bundled sidecar -> env var -> system PATH).
pub fn resolve_ffmpeg_binaries() -> (Option<PathBuf>, Option<PathBuf>) {
    let find_bin = |env_key: &str, sidecar_name: &str, exe_name: &str| -> Option<PathBuf> {
        if let Ok(p) = std::env::var(env_key) {
            let pb = PathBuf::from(p);
            if pb.exists() {
                return Some(pb);
            }
        }
        let sidecar_candidates = [
            PathBuf::from(format!("src-tauri/binaries/{sidecar_name}")),
            PathBuf::from(format!("binaries/{sidecar_name}")),
            PathBuf::from(format!("../src-tauri/binaries/{sidecar_name}")),
        ];
        for c in sidecar_candidates {
            if c.exists() {
                return Some(c);
            }
        }
        // Check PATH via `where` on Windows or `which` on Unix
        let finder = if cfg!(windows) { "where" } else { "which" };
        if let Ok(out) = std::process::Command::new(finder).arg(exe_name).output() {
            if out.status.success() {
                let first = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !first.is_empty() {
                    let pb = PathBuf::from(first);
                    if pb.exists() {
                        return Some(pb);
                    }
                }
            }
        }
        None
    };

    let ffmpeg = find_bin("FFMPEG_PATH", "ffmpeg-x86_64-pc-windows-msvc.exe", "ffmpeg");
    let ffprobe = find_bin(
        "FFPROBE_PATH",
        "ffprobe-x86_64-pc-windows-msvc.exe",
        "ffprobe",
    );
    (ffmpeg, ffprobe)
}

pub async fn detect_ffmpeg_capabilities() -> FfmpegCapabilities {
    let (ffmpeg, ffprobe) = resolve_ffmpeg_binaries();
    let mut has_nvenc = false;

    if let Some(ref ff) = ffmpeg {
        if let Ok(out) = Command::new(ff)
            .args(["-hide_banner", "-encoders"])
            .output()
            .await
        {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                has_nvenc = txt.contains("h264_nvenc");
            }
        }
    }

    FfmpegCapabilities {
        ffmpeg_path: ffmpeg.map(|p| p.display().to_string()),
        ffprobe_path: ffprobe.map(|p| p.display().to_string()),
        has_nvenc,
        recommended_encoder: if has_nvenc {
            "h264_nvenc".into()
        } else {
            "libx264".into()
        },
    }
}

/// Composes a single comic panel centered inside a 16:9 canvas over a zoomed, Gaussian-blurred
/// copy of itself (Plan Section 8: no black bars!).
fn compose_blurred_frame(
    image_path: &Path,
    bbox: Option<&PanelBbox>,
    out_w: u32,
    out_h: u32,
    out_path: &Path,
) -> Result<()> {
    let mut src = image::open(image_path)
        .with_context(|| format!("Cannot open clip image {}", image_path.display()))?;

    if let Some(b) = bbox {
        let (iw, ih) = src.dimensions();
        let x = (b.x.max(0) as u32).min(iw.saturating_sub(1));
        let y = (b.y.max(0) as u32).min(ih.saturating_sub(1));
        let w = (b.w.max(1) as u32).min(iw.saturating_sub(x));
        let h = (b.h.max(1) as u32).min(ih.saturating_sub(y));
        if w > 0 && h > 0 {
            src = src.crop_imm(x, y, w, h);
        }
    }

    // 1. Blurred background covering full 16:9 frame (computed at 1/4 res for speed)
    let bg_small = src
        .resize_to_fill((out_w / 4).max(16), (out_h / 4).max(16), FilterType::Triangle)
        .blur(8.0)
        .brighten(-32);
    let mut canvas: RgbaImage = bg_small
        .resize_exact(out_w, out_h, FilterType::Triangle)
        .to_rgba8();

    // 2. Sharp foreground panel fitted inside 92% of target frame
    let max_fg_w = (out_w as f32 * 0.92).round() as u32;
    let max_fg_h = (out_h as f32 * 0.92).round() as u32;
    let fg: DynamicImage = src.resize(max_fg_w, max_fg_h, FilterType::CatmullRom);
    let (fw, fh) = fg.dimensions();
    let ox = ((out_w.saturating_sub(fw)) / 2) as i64;
    let oy = ((out_h.saturating_sub(fh)) / 2) as i64;
    imageops::overlay(&mut canvas, &fg.to_rgba8(), ox, oy);

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = out_path.with_extension("tmp.jpg");
    DynamicImage::ImageRgba8(canvas).to_rgb8().save(&tmp)?;
    std::fs::rename(&tmp, out_path)?;
    Ok(())
}

fn motion_vf_filter(motion: MotionPreset, out_w: u32, out_h: u32, fps: u32, frames: u64) -> String {
    let f = frames.max(1);
    // Upscale 2x before zoompan to prevent sub-pixel jitter (Plan Section 8)
    let up_w = out_w * 2;
    let up_h = out_h * 2;
    match motion {
        MotionPreset::Static => format!("scale={out_w}:{out_h},fps={fps},format=yuv420p"),
        MotionPreset::ZoomIn => format!(
            "scale={up_w}:{up_h},zoompan=z='1+0.08*on/{f}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::ZoomOut => format!(
            "scale={up_w}:{up_h},zoompan=z='1.08-0.08*on/{f}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanRight => format!(
            "scale={up_w}:{up_h},zoompan=z='1.08':x='(iw-iw/zoom)*on/{f}':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanLeft => format!(
            "scale={up_w}:{up_h},zoompan=z='1.08':x='(iw-iw/zoom)*(1-on/{f})':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanDown => format!(
            "scale={up_w}:{up_h},zoompan=z='1.08':x='iw/2-(iw/zoom/2)':y='(ih-ih/zoom)*on/{f}':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
    }
}

fn video_codec_args(has_nvenc: bool, preview_540p: bool) -> Vec<&'static str> {
    if has_nvenc {
        if preview_540p {
            vec!["-c:v", "h264_nvenc", "-preset", "p1", "-cq", "26"]
        } else {
            vec!["-c:v", "h264_nvenc", "-preset", "p4", "-cq", "20"]
        }
    } else if preview_540p {
        vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "26"]
    } else {
        vec!["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"]
    }
}

/// Escapes a Windows path for FFmpeg's `subtitles` filter (libass).
fn escape_ffmpeg_subtitle_path(path: &Path) -> String {
    path.display()
        .to_string()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "\\'")
}

async fn run_ffmpeg_with_progress(
    ffmpeg: &Path,
    args: &[String],
    total_duration_us: u64,
    engine: &JobEngine,
    job_id: &str,
    chapter_id: &str,
    item_key: &str,
) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("Failed to spawn FFmpeg")?;
    let _pg = ProcessGroup::new().ok().inspect(|pg| {
        if let Some(pid) = child.id() {
            let _ = pg.assign_pid(pid);
        }
    });

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(val) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = val.trim().parse::<u64>() {
                    let pct = if total_duration_us > 0 {
                        ((us.min(total_duration_us) * 95) / total_duration_us) as u8
                    } else {
                        50
                    };
                    engine.emit_progress(
                        job_id,
                        chapter_id,
                        PipelineStep::TimelineRender.as_str(),
                        item_key,
                        JobStatus::Running,
                        pct,
                        None,
                        false,
                    );
                }
            }
        }
    }

    let output = child.wait_with_output().await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("FFmpeg exited with {}: {}", output.status, stderr.trim()));
    }
    Ok(())
}

fn segment_render_hash(
    clips: &[TimelineClip],
    audio_path: Option<&str>,
    total_ms: u64,
    w: u32,
    h: u32,
    fps: u32,
    encoder: &str,
) -> String {
    let payload = serde_json::json!({
        "clips": clips,
        "audio": audio_path,
        "total_ms": total_ms,
        "w": w,
        "h": h,
        "fps": fps,
        "encoder": encoder,
    });
    sha256_hex(payload.to_string().as_bytes())[..12].to_string()
}

/// Renders a chapter timeline segment-by-segment into `render/parts/seg_XXXX_<hash>.mp4`
/// (reusing unchanged segments cleanly), then concatenates into `preview_540p.mp4` or `final_1080p.mp4`.
pub async fn render_chapter_video(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    preview_540p: bool,
) -> Result<RenderResult> {
    let caps = detect_ffmpeg_capabilities().await;
    let ffmpeg = PathBuf::from(caps.ffmpeg_path.ok_or_else(|| {
        anyhow!(
            "Không tìm thấy FFmpeg. Tải bản Windows từ BtbN/FFmpeg-Builds và đặt vào src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe hoặc thêm vào PATH."
        )
    })?);

    let timeline: TimelineDocument = load_chapter_timeline(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chưa có timeline.json. Hãy bấm 'Tạo Timeline' trước."))?;

    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let parts_dir = render_dir.join("parts");
    let frames_dir = render_dir.join("frames");
    std::fs::create_dir_all(&parts_dir)?;
    std::fs::create_dir_all(&frames_dir)?;

    let srt_path = write_chapter_srt(&render_dir, &timeline)?;
    let (out_w, out_h) = if preview_540p {
        (960u32, 540u32)
    } else {
        (timeline.width, timeline.height)
    };
    let fps = timeline.fps.max(24);
    let encoder_label = caps.recommended_encoder.clone();

    let mut part_files: Vec<PathBuf> = Vec::with_capacity(timeline.segments.len());
    let mut rendered_count = 0usize;
    let mut reused_count = 0usize;
    let mut total_duration_ms = 0u64;

    for seg in &timeline.segments {
        let seg_total_ms = seg.duration_ms + seg.pause_ms;
        total_duration_ms += seg_total_ms;

        let part_hash = segment_render_hash(
            &seg.clips,
            seg.audio_abs_path.as_deref(),
            seg_total_ms,
            out_w,
            out_h,
            fps,
            &encoder_label,
        );
        let part_path = parts_dir.join(format!("seg_{:04}_{part_hash}.mp4", seg.idx + 1));
        if part_path.exists() && part_path.metadata().map(|m| m.len() > 1024).unwrap_or(false) {
            reused_count += 1;
            part_files.push(part_path);
            continue;
        }

        let item_key = format!("part_{:04}", seg.idx + 1);
        let job_id = engine
            .enqueue_job(chapter_id, PipelineStep::TimelineRender, &item_key, &part_hash)
            .await?;

        // Render each clip in the segment (usually 1-3 panels), then concat if >1
        let mut clip_mp4s: Vec<PathBuf> = Vec::new();
        for (ci, clip) in seg.clips.iter().enumerate() {
            let frame_jpg = frames_dir.join(format!("seg_{:04}_clip_{:02}.jpg", seg.idx + 1, ci));
            compose_blurred_frame(
                Path::new(&clip.image_abs_path),
                clip.bbox.as_ref(),
                out_w,
                out_h,
                &frame_jpg,
            )?;

            let clip_frames = ((clip.duration_ms as f64 / 1000.0) * fps as f64)
                .round()
                .max(1.0) as u64;
            let vf = motion_vf_filter(clip.motion, out_w, out_h, fps, clip_frames);
            let clip_mp4 = parts_dir.join(format!("tmp_seg_{:04}_c{:02}.mp4", seg.idx + 1, ci));

            let mut args = vec![
                "-loop".to_string(),
                "1".to_string(),
                "-i".to_string(),
                frame_jpg.display().to_string(),
                "-vf".to_string(),
                vf,
                "-t".to_string(),
                format!("{:.3}", clip.duration_ms as f64 / 1000.0),
                "-an".to_string(),
            ];
            for a in video_codec_args(caps.has_nvenc, preview_540p) {
                args.push(a.to_string());
            }
            args.push("-pix_fmt".to_string());
            args.push("yuv420p".to_string());
            args.push(clip_mp4.display().to_string());

            let ff_clone = ffmpeg.clone();
            let engine_clone = engine.clone();
            let jid = job_id.clone();
            let cid = chapter_id.to_string();
            let ik = item_key.clone();
            let dur_us = clip.duration_ms * 1000;

            engine
                .execute_job(
                    &job_id,
                    chapter_id,
                    PipelineStep::TimelineRender,
                    &item_key,
                    ResourceKind::Ffmpeg,
                    move |_token| {
                        let ff = ff_clone.clone();
                        let args = args.clone();
                        let eng = engine_clone.clone();
                        let jid = jid.clone();
                        let cid = cid.clone();
                        let ik = ik.clone();
                        async move {
                            run_ffmpeg_with_progress(&ff, &args, dur_us, &eng, &jid, &cid, &ik)
                                .await
                                .map_err(|e| JobError::Permanent(e.to_string()))?;
                            Ok("ok".into())
                        }
                    },
                )
                .await
                .map_err(|e| anyhow!(e.to_string()))?;

            clip_mp4s.push(clip_mp4);
        }

        // Combine clip video(s) + segment audio (or silence if no TTS yet) into final part_path
        let video_only = if clip_mp4s.len() == 1 {
            clip_mp4s[0].clone()
        } else {
            let list_txt = parts_dir.join(format!("tmp_seg_{:04}_clips.txt", seg.idx + 1));
            let list_body = clip_mp4s
                .iter()
                .map(|p| format!("file '{}'", p.display().to_string().replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(&list_txt, list_body)?;
            let merged = parts_dir.join(format!("tmp_seg_{:04}_v.mp4", seg.idx + 1));
            let args = vec![
                "-f".into(),
                "concat".into(),
                "-safe".into(),
                "0".into(),
                "-i".into(),
                list_txt.display().to_string(),
                "-c".into(),
                "copy".into(),
                merged.display().to_string(),
            ];
            run_ffmpeg_with_progress(&ffmpeg, &args, seg_total_ms * 1000, engine, &job_id, chapter_id, &item_key).await?;
            let _ = std::fs::remove_file(&list_txt);
            merged
        };

        let tmp_part = part_path.with_extension("tmp.mp4");
        let seg_secs = format!("{:.3}", seg_total_ms as f64 / 1000.0);
        let mux_args: Vec<String> = match &seg.audio_abs_path {
            Some(audio_p) if Path::new(audio_p).exists() => vec![
                "-i".into(),
                video_only.display().to_string(),
                "-i".into(),
                audio_p.clone(),
                "-c:v".into(),
                "copy".into(),
                "-af".into(),
                format!("apad=whole_dur={seg_secs}"),
                "-c:a".into(),
                "aac".into(),
                "-ar".into(),
                "48000".into(),
                "-ac".into(),
                "2".into(),
                "-b:a".into(),
                "192k".into(),
                "-t".into(),
                seg_secs,
                tmp_part.display().to_string(),
            ],
            _ => vec![
                "-i".into(),
                video_only.display().to_string(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
                "-c:v".into(),
                "copy".into(),
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                "192k".into(),
                "-t".into(),
                seg_secs,
                tmp_part.display().to_string(),
            ],
        };

        run_ffmpeg_with_progress(
            &ffmpeg,
            &mux_args,
            seg_total_ms * 1000,
            engine,
            &job_id,
            chapter_id,
            &item_key,
        )
        .await?;
        std::fs::rename(&tmp_part, &part_path)?;

        for c in clip_mp4s {
            let _ = std::fs::remove_file(c);
        }
        if video_only.exists() && video_only != part_path {
            let _ = std::fs::remove_file(video_only);
        }

        rendered_count += 1;
        part_files.push(part_path);
    }

    // Final concat demuxer (-c copy) into intermediate joined MP4
    let concat_list = render_dir.join("parts_concat.txt");
    let concat_body = part_files
        .iter()
        .map(|p| format!("file '{}'", p.display().to_string().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&concat_list, &concat_body)?;

    let joined_mp4 = render_dir.join("tmp_joined.mp4");
    let final_name = if preview_540p {
        "preview_540p.mp4"
    } else {
        "final_1080p.mp4"
    };
    let final_output = render_dir.join(final_name);
    let final_job = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::TimelineRender,
            final_name,
            &sha256_hex(concat_body.as_bytes()),
        )
        .await?;

    let concat_args = vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        concat_list.display().to_string(),
        "-c".into(),
        "copy".into(),
        "-movflags".into(),
        "+faststart".into(),
        joined_mp4.display().to_string(),
    ];
    run_ffmpeg_with_progress(
        &ffmpeg,
        &concat_args,
        total_duration_ms * 1000,
        engine,
        &final_job,
        chapter_id,
        final_name,
    )
    .await?;

    let has_bgm = timeline
        .bgm_path
        .as_deref()
        .map(|p| !p.trim().is_empty() && Path::new(p).exists())
        .unwrap_or(false);
    let need_burn = timeline.burn_subtitles && srt_path.exists() && std::fs::metadata(&srt_path).map(|m| m.len() > 0).unwrap_or(false);

    if !has_bgm && !need_burn {
        std::fs::rename(&joined_mp4, &final_output)?;
    } else {
        let tmp_final = final_output.with_extension("tmp.mp4");
        let mut final_args = vec!["-i".to_string(), joined_mp4.display().to_string()];
        if has_bgm {
            final_args.push("-stream_loop".into());
            final_args.push("-1".into());
            final_args.push("-i".into());
            final_args.push(timeline.bgm_path.clone().unwrap_or_default());
        }

        if need_burn {
            let escaped_srt = escape_ffmpeg_subtitle_path(&srt_path);
            final_args.push("-vf".into());
            final_args.push(format!(
                "subtitles='{escaped_srt}':force_style='FontName=Arial,FontSize=22,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,Outline=2'"
            ));
            for a in video_codec_args(caps.has_nvenc, preview_540p) {
                final_args.push(a.to_string());
            }
            final_args.push("-pix_fmt".into());
            final_args.push("yuv420p".into());
        } else {
            final_args.push("-c:v".into());
            final_args.push("copy".into());
        }

        if has_bgm {
            let vol = timeline.bgm_volume.clamp(0.0, 1.0);
            final_args.push("-filter_complex".into());
            final_args.push(format!(
                "[1:a]volume={vol:.2}[bgm];[0:a][bgm]amix=inputs=2:duration=first:dropout_transition=2[aout]"
            ));
            final_args.push("-map".into());
            final_args.push("0:v".into());
            final_args.push("-map".into());
            final_args.push("[aout]".into());
            final_args.push("-c:a".into());
            final_args.push("aac".into());
            final_args.push("-b:a".into());
            final_args.push("192k".into());
        } else {
            final_args.push("-c:a".into());
            final_args.push("copy".into());
        }

        final_args.push("-movflags".into());
        final_args.push("+faststart".into());
        final_args.push(tmp_final.display().to_string());

        run_ffmpeg_with_progress(
            &ffmpeg,
            &final_args,
            total_duration_ms * 1000,
            engine,
            &final_job,
            chapter_id,
            final_name,
        )
        .await?;
        std::fs::rename(&tmp_final, &final_output)?;
        let _ = std::fs::remove_file(&joined_mp4);
    }

    let _ = std::fs::remove_file(&concat_list);

    Ok(RenderResult {
        output_abs_path: final_output.display().to_string(),
        srt_abs_path: srt_path.display().to_string(),
        encoder_used: encoder_label,
        segments_rendered: rendered_count,
        segments_reused_from_cache: reused_count,
        total_duration_ms,
    })
}
