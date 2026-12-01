use crate::db::{get_chapter_by_id, get_series_by_id};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    Chapter, FfmpegCapabilities, JobStatus, LogoPosition, MotionPreset, PanelBbox, PipelineStep,
    RenderResult, Series, TimelineClip, TimelineDocument, TimelineSegment, VideoCard,
};
use crate::process_group::{HideWindow, ProcessGroup};
use crate::timeline::{
    chapter_render_dir, load_chapter_timeline, validate_timeline_sources,
    write_chapter_srt_segments,
};
use crate::workspace::{Workspace, sha256_hex};
use anyhow::{Context, Result, anyhow};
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
        if let Ok(out) = std::process::Command::new(finder)
            .hide_window()
            .arg(exe_name)
            .output()
        {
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
    let mut encoder = "libx264";
    if let Some(ff) = &ffmpeg {
        // Probe actual encoding; an advertised encoder can still reject the installed driver.
        for candidate in ["h264_nvenc", "h264_qsv"] {
            if let Ok(out) = Command::new(ff)
                .hide_window()
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=black:s=256x256:d=0.04",
                    "-frames:v",
                    "1",
                    "-c:v",
                    candidate,
                    "-f",
                    "null",
                    "-",
                ])
                .output()
                .await
                && out.status.success()
            {
                encoder = candidate;
                break;
            }
        }
    }
    FfmpegCapabilities {
        ffmpeg_path: ffmpeg.map(|p| p.display().to_string()),
        ffprobe_path: ffprobe.map(|p| p.display().to_string()),
        has_nvenc: encoder == "h264_nvenc",
        recommended_encoder: encoder.into(),
    }
}

/// Crops an optional panel bounding box from `image_path`.
fn load_cropped_source(image_path: &Path, bbox: Option<&PanelBbox>) -> Result<DynamicImage> {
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
    Ok(src)
}

/// Composes a single comic panel centered inside a 16:9 canvas over a zoomed, Gaussian-blurred
/// copy of itself (Plan Section 8: no black bars!).
fn compose_blurred_frame(
    src: &DynamicImage,
    out_w: u32,
    out_h: u32,
    out_path: &Path,
) -> Result<()> {
    let bg_small = src
        .resize_to_fill(
            (out_w / 4).max(16),
            (out_h / 4).max(16),
            FilterType::Triangle,
        )
        .blur(8.0)
        .brighten(-32);
    let mut canvas: RgbaImage = bg_small
        .resize_exact(out_w, out_h, FilterType::Triangle)
        .to_rgba8();

    // Fit foreground cleanly to full frame height/width (edge-to-edge vertically, no awkward top/bottom gap)
    let fg: DynamicImage = src.resize(out_w, out_h, FilterType::CatmullRom);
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

/// Prepares a dark blurred 16:9 backdrop AND a crisp readable-width vertical foreground strip
/// for smooth top-to-bottom comic scrolling (`MotionPreset::ScrollDown`).
/// Returns `Ok(true)` if the scaled strip is taller than `out_h` (scroll needed), or `Ok(false)`
/// if it already fits inside `out_h` (caller should use standard framed zoom/pan).
fn prepare_scroll_assets(
    src: &DynamicImage,
    out_w: u32,
    out_h: u32,
    bg_path: &Path,
    fg_path: &Path,
) -> Result<bool> {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return Ok(false);
    }

    // Readable centered strip width (~68% of 16:9 frame width, e.g., ~1306px on 1080p)
    let fg_w = (((out_w as f64) * 0.68).round() as u32).max(64) & !1;
    let raw_fg_h = ((sh as f64) * (fg_w as f64) / (sw as f64)).round() as u32;
    if raw_fg_h <= out_h + 24 {
        return Ok(false);
    }
    let fg_h = raw_fg_h.min(16_000) & !1;

    if let Some(parent) = bg_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // 1. Blurred dark backdrop
    let bg = src
        .resize_to_fill(
            (out_w / 4).max(16),
            (out_h / 4).max(16),
            FilterType::Triangle,
        )
        .blur(10.0)
        .brighten(-44)
        .resize_exact(out_w, out_h, FilterType::Triangle);
    let tmp_bg = bg_path.with_extension("tmp.jpg");
    bg.to_rgb8().save(&tmp_bg)?;
    std::fs::rename(&tmp_bg, bg_path)?;

    // 2. Crisp full-height readable foreground strip
    let fg = src.resize_exact(fg_w, fg_h, FilterType::CatmullRom);
    let tmp_fg = fg_path.with_extension("tmp.jpg");
    fg.to_rgb8().save(&tmp_fg)?;
    std::fs::rename(&tmp_fg, fg_path)?;

    Ok(true)
}

fn motion_vf_filter(motion: MotionPreset, out_w: u32, out_h: u32, fps: u32, frames: u64) -> String {
    let f = frames.max(2);
    let denom = f - 1;
    // High supersampling (6x for 540p -> 5760x3240, 4x for 1080p -> 7680x4320) eliminates
    // FFmpeg zoompan's integer-pixel quantization jitter/vibration. Runs ONCE on single-frame input.
    let mult = if out_w < 1280 { 6 } else { 4 };
    let up_w = out_w * mult;
    let up_h = out_h * mult;
    match motion {
        MotionPreset::Static => format!("scale={out_w}:{out_h},format=yuv420p"),
        MotionPreset::ScrollDown | MotionPreset::ZoomIn => format!(
            "scale={up_w}:{up_h}:flags=bicubic,zoompan=z='1+0.06*on/{denom}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::ZoomOut => format!(
            "scale={up_w}:{up_h}:flags=bicubic,zoompan=z='1.06-0.06*on/{denom}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanRight => format!(
            "scale={up_w}:{up_h}:flags=bicubic,zoompan=z='1.06':x='(iw-iw/zoom)*on/{denom}':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanLeft => format!(
            "scale={up_w}:{up_h}:flags=bicubic,zoompan=z='1.06':x='(iw-iw/zoom)*(1-on/{denom})':y='ih/2-(ih/zoom/2)':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
        MotionPreset::PanDown => format!(
            "scale={up_w}:{up_h}:flags=bicubic,zoompan=z='1.06':x='iw/2-(iw/zoom/2)':y='(ih-ih/zoom)*on/{denom}':d={f}:s={out_w}x{out_h}:fps={fps},format=yuv420p"
        ),
    }
}

pub(crate) fn video_codec_args(encoder: &str, preview_540p: bool) -> Vec<&'static str> {
    if encoder == "h264_qsv" {
        vec![
            "-c:v",
            "h264_qsv",
            "-preset",
            "veryfast",
            "-global_quality",
            if preview_540p { "26" } else { "20" },
        ]
    } else if encoder == "h264_nvenc" {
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

/// Apply decorations before the clip's only video encode. Input ordering matters:
/// a logo must be inserted before output options such as -t and -vf.
fn decorate_clip_args(
    args: &mut Vec<String>,
    subtitles: Option<&Path>,
    timeline: &TimelineDocument,
    width: u32,
    preview: bool,
) {
    let logo = timeline
        .logo_path
        .as_deref()
        .filter(|p| !p.is_empty() && Path::new(p).is_file());
    if subtitles.is_none() && logo.is_none() {
        return;
    }
    fn take(args: &mut Vec<String>, flag: &str) -> Option<String> {
        let index = args.iter().position(|a| a == flag)?;
        args.remove(index);
        Some(args.remove(index))
    }
    let (mut graph, mut label) = if let Some(graph) = take(args, "-filter_complex") {
        let label = take(args, "-map").unwrap_or_else(|| "[vout]".into());
        (graph, label.trim_matches(['[', ']']).to_string())
    } else {
        let filter = take(args, "-vf").unwrap_or_else(|| "null".into());
        (format!("[0:v]{filter}[vbase]"), "vbase".into())
    };
    if let Some(path) = subtitles {
        graph.push_str(&format!(";[{label}]subtitles='{}':force_style='FontName=Arial,FontSize=22,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,Outline=2'[vsub]", escape_ffmpeg_subtitle_path(path)));
        label = "vsub".into();
    }
    if let Some(logo) = logo {
        let input = args.iter().filter(|a| a.as_str() == "-i").count();
        let index = args.iter().rposition(|a| a == "-i").unwrap() + 2;
        args.splice(index..index, ["-i".into(), logo.into()]);
        let margin = if preview { 14 } else { 24 };
        let pos = match timeline.logo_position {
            LogoPosition::TopLeft => format!("{margin}:{margin}"),
            LogoPosition::TopRight => format!("W-w-{margin}:{margin}"),
            LogoPosition::BottomLeft => format!("{margin}:H-h-{margin}"),
            LogoPosition::BottomRight => format!("W-w-{margin}:H-h-{margin}"),
        };
        graph.push_str(&format!(";[{input}:v]scale={}:-1,format=rgba,colorchannelmixer=aa={:.2}[lg];[{label}][lg]overlay={pos}[vlogo]", (width / 5).max(160), timeline.logo_opacity.clamp(0.1, 1.0)));
        label = "vlogo".into();
    }
    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        format!("[{label}]"),
    ]);
}

/// Static panels share an encoder session and audio mux. Limit simultaneous inputs
/// so unusually large segments retain the bounded-memory clip-by-clip fallback.
fn static_segment_args(
    seg: &TimelineSegment,
    prefix: &str,
    timeline: &TimelineDocument,
    format: (u32, u32, u32),
    encoder: &str,
    preview: bool,
    frames_dir: &Path,
    output: &Path,
) -> Result<Option<Vec<String>>> {
    if seg.clips.is_empty()
        || seg.clips.len() > 8
        || seg.clips.iter().any(|c| c.motion != MotionPreset::Static)
    {
        return Ok(None);
    }
    let (width, height, fps) = format;
    let mut args = Vec::new();
    let mut graph = Vec::new();
    let mut labels = String::new();
    for (i, clip) in seg.clips.iter().enumerate() {
        let source = load_cropped_source(Path::new(&clip.image_abs_path), clip.bbox.as_ref())?;
        let frame = frames_dir.join(format!("{prefix}_clip_{i:02}.jpg"));
        compose_blurred_frame(&source, width, height, &frame)?;
        args.extend([
            "-loop".into(),
            "1".into(),
            "-framerate".into(),
            fps.to_string(),
            "-t".into(),
            format!("{:.3}", (clip.duration_ms as f64 / 1000.0).max(0.4)),
            "-i".into(),
            frame.display().to_string(),
        ]);
        graph.push(format!(
            "[{i}:v]setpts=PTS-STARTPTS,setsar=1,format=yuv420p[vs{i}]"
        ));
        labels.push_str(&format!("[vs{i}]"));
    }
    graph.push(format!(
        "{labels}concat=n={}:v=1:a=0[vout]",
        seg.clips.len()
    ));
    args.extend([
        "-filter_complex".into(),
        graph.join(";"),
        "-map".into(),
        "[vout]".into(),
    ]);
    let total_ms = seg.duration_ms + seg.pause_ms;
    let subtitles = if timeline.burn_subtitles {
        let content = crate::timeline::build_srt_window(std::slice::from_ref(seg), 0, total_ms);
        if content.is_empty() {
            None
        } else {
            let path = frames_dir.join(format!("{prefix}_static.srt"));
            std::fs::write(&path, content)?;
            Some(path)
        }
    } else {
        None
    };
    decorate_clip_args(&mut args, subtitles.as_deref(), timeline, width, preview);
    let audio_index = args.iter().filter(|a| a.as_str() == "-i").count();
    let index = args.iter().rposition(|a| a == "-i").unwrap() + 2;
    let audio = match seg
        .audio_abs_path
        .as_deref()
        .filter(|p| Path::new(p).is_file())
    {
        Some(path) => vec!["-i".into(), path.into()],
        None => vec![
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
        ],
    };
    args.splice(index..index, audio);
    let seconds = format!("{:.3}", total_ms as f64 / 1000.0);
    args.extend([
        "-map".into(),
        format!("{audio_index}:a"),
        "-af".into(),
        format!("apad=whole_dur={seconds}"),
    ]);
    args.extend(
        video_codec_args(encoder, preview)
            .into_iter()
            .map(String::from),
    );
    args.extend([
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-ar".into(),
        "48000".into(),
        "-ac".into(),
        "2".into(),
        "-b:a".into(),
        "192k".into(),
        "-t".into(),
        seconds,
        output.display().to_string(),
    ]);
    Ok(Some(args))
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
    cmd.hide_window();
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
    ])
    .args(args)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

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
        return Err(anyhow!(
            "FFmpeg exited with {}: {}",
            output.status,
            stderr.trim()
        ));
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
    decorations: &serde_json::Value,
) -> String {
    let payload = serde_json::json!({
        "renderer": "v4_decorated",
        "clips": clips,
        "audio": audio_path,
        "total_ms": total_ms,
        "w": w,
        "h": h,
        "fps": fps,
        "encoder": encoder,
        "decorations": decorations,
    });
    sha256_hex(payload.to_string().as_bytes())[..12].to_string()
}

struct RenderEntry {
    prefix: String,
    item_key: String,
    segment: TimelineSegment,
    extra_identity: Option<String>,
}

async fn resolve_video_card_segment(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter: &Chapter,
    series: &Series,
    timeline: &TimelineDocument,
    kind: &str,
    card: &VideoCard,
) -> Result<Option<(TimelineSegment, Option<String>)>> {
    if !card.is_active() {
        return Ok(None);
    }
    let label = if kind == "intro" { "mở đầu" } else { "kết thúc" };
    let expanded_text = card.expanded_text(&series.name, &chapter.number);
    let custom_path = card
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());

    let ((image_abs_path, bbox), extra_identity) = match custom_path {
        Some(path) => {
            if !Path::new(path).is_file() {
                return Err(anyhow!("Không tìm thấy ảnh {label}: {path}"));
            }
            let identity = sha256_hex(&std::fs::read(path)?);
            ((path.to_string(), None), Some(identity))
        }
        None => {
            if expanded_text.is_empty() {
                return Ok(None);
            }
            let fallback_clip = if kind == "intro" {
                timeline.segments.first().and_then(|s| s.clips.first())
            } else {
                timeline.segments.last().and_then(|s| s.clips.last())
            }
            .ok_or_else(|| anyhow!("Chưa có ảnh nào để làm khung nền cho phần {label}."))?;
            (
                (fallback_clip.image_abs_path.clone(), fallback_clip.bbox.clone()),
                None,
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
        segment_id: format!("__{kind}__"),
        idx: 0,
        text: expanded_text,
        audio_abs_path,
        duration_ms,
        pause_ms,
        motion: MotionPreset::Static,
        clips: vec![TimelineClip {
            panel_id: format!("__{kind}__"),
            image_abs_path,
            bbox,
            duration_ms: total_ms,
            motion: MotionPreset::Static,
        }],
    };
    Ok(Some((segment, extra_identity)))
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
    validate_timeline_sources(pool, ws, &timeline).await?;

    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let parts_dir = render_dir.join("parts");
    let frames_dir = render_dir.join("frames");
    std::fs::create_dir_all(&parts_dir)?;
    std::fs::create_dir_all(&frames_dir)?;

    let intro_entry = resolve_video_card_segment(
        pool,
        ws,
        engine,
        &chapter,
        &series,
        &timeline,
        "intro",
        &timeline.intro,
    )
    .await?;
    let outro_entry = resolve_video_card_segment(
        pool,
        ws,
        engine,
        &chapter,
        &series,
        &timeline,
        "outro",
        &timeline.outro,
    )
    .await?;

    let mut entries: Vec<RenderEntry> = Vec::with_capacity(
        timeline.segments.len()
            + usize::from(intro_entry.is_some())
            + usize::from(outro_entry.is_some()),
    );
    if let Some((segment, extra_identity)) = intro_entry {
        entries.push(RenderEntry {
            prefix: "intro".into(),
            item_key: "part_intro".into(),
            segment,
            extra_identity,
        });
    }
    for seg in &timeline.segments {
        entries.push(RenderEntry {
            prefix: format!("seg_{:04}", seg.idx + 1),
            item_key: format!("part_{:04}", seg.idx + 1),
            segment: seg.clone(),
            extra_identity: None,
        });
    }
    if let Some((segment, extra_identity)) = outro_entry {
        entries.push(RenderEntry {
            prefix: "outro".into(),
            item_key: "part_outro".into(),
            segment,
            extra_identity,
        });
    }

    let effective_segments: Vec<TimelineSegment> =
        entries.iter().map(|e| e.segment.clone()).collect();
    let srt_path = write_chapter_srt_segments(&render_dir, &effective_segments)?;
    let (out_w, out_h) = if preview_540p {
        (960u32, 540u32)
    } else {
        (timeline.width, timeline.height)
    };
    let fps = timeline.fps.max(24);
    let encoder_label = caps.recommended_encoder.clone();
    let logo_identity = timeline
        .logo_path
        .as_ref()
        .filter(|p| Path::new(p).is_file())
        .map(|path| std::fs::read(path).map(|bytes| sha256_hex(&bytes)))
        .transpose()?;

    let mut part_files: Vec<PathBuf> = Vec::with_capacity(entries.len());
    let mut rendered_count = 0usize;
    let mut reused_count = 0usize;
    let mut total_duration_ms = 0u64;

    for entry in &entries {
        let seg = &entry.segment;
        let prefix = entry.prefix.as_str();
        let item_key = entry.item_key.as_str();
        let seg_total_ms = seg.duration_ms + seg.pause_ms;
        total_duration_ms += seg_total_ms;

        let mut decorations = serde_json::json!({
            "subtitles": timeline.burn_subtitles.then_some(&seg.text),
            "logo": logo_identity, "position": timeline.logo_position, "opacity": timeline.logo_opacity,
        });
        if let Some(card_img) = &entry.extra_identity {
            decorations["card_image"] = serde_json::json!(card_img);
        }

        let part_hash = segment_render_hash(
            &seg.clips,
            seg.audio_abs_path.as_deref(),
            seg_total_ms,
            out_w,
            out_h,
            fps,
            &encoder_label,
            &decorations,
        );
        let part_path = parts_dir.join(format!("{prefix}_{part_hash}.mp4"));
        if part_path.exists()
            && part_path
                .metadata()
                .map(|m| m.len() > 1024)
                .unwrap_or(false)
        {
            reused_count += 1;
            part_files.push(part_path);
            continue;
        }

        let job_id = engine
            .enqueue_job(
                chapter_id,
                PipelineStep::TimelineRender,
                item_key,
                &part_hash,
            )
            .await?;

        // One job owns every clip, concatenation and audio mux for this segment.
        // Completing it after the first clip makes a second clip look like a cancelled job.
        engine
            .execute_job(
                &job_id,
                chapter_id,
                PipelineStep::TimelineRender,
                item_key,
                ResourceKind::Ffmpeg,
                |_token| async {
                    let result: Result<String> = async {
                        let tmp_part = part_path.with_extension("tmp.mp4");
                        if let Some(args) = static_segment_args(seg, prefix, &timeline, (out_w, out_h, fps), &encoder_label, preview_540p, &frames_dir, &tmp_part)? {
                            run_ffmpeg_with_progress(&ffmpeg, &args, seg_total_ms * 1000, engine, &job_id, chapter_id, item_key).await?;
                            std::fs::rename(&tmp_part, &part_path)?;
                            return Ok(part_path.display().to_string());
                        }
                        // Render each clip in the segment (usually 1-3 panels), then concat if >1
                        let mut clip_mp4s: Vec<PathBuf> = Vec::new();
                        let mut clip_start_ms = 0;
                        for (ci, clip) in seg.clips.iter().enumerate() {
                            let src_img = load_cropped_source(Path::new(&clip.image_abs_path), clip.bbox.as_ref())?;
                            let clip_secs = (clip.duration_ms as f64 / 1000.0).max(0.4);
                            let clip_secs_str = format!("{clip_secs:.3}");
                            let clip_mp4 = parts_dir.join(format!("tmp_{prefix}_c{ci:02}.mp4"));

                            // ScrollDown is strictly opt-in — never force scroll when user chooses Static/Zoom/Pan
                            let wants_scroll = matches!(clip.motion, MotionPreset::ScrollDown);

                            let bg_jpg = frames_dir.join(format!("{prefix}_clip_{ci:02}_bg.jpg"));
                            let fg_jpg = frames_dir.join(format!("{prefix}_clip_{ci:02}_fg.jpg"));
                            let use_scroll = wants_scroll
                                && prepare_scroll_assets(&src_img, out_w, out_h, &bg_jpg, &fg_jpg)?;

                            let mut args: Vec<String> = if use_scroll {
                                vec![
                                    "-loop".into(),
                                    "1".into(),
                                    "-framerate".into(),
                                    fps.to_string(),
                                    "-t".into(),
                                    clip_secs_str.clone(),
                                    "-i".into(),
                                    bg_jpg.display().to_string(),
                                    "-loop".into(),
                                    "1".into(),
                                    "-framerate".into(),
                                    fps.to_string(),
                                    "-t".into(),
                                    clip_secs_str.clone(),
                                    "-i".into(),
                                    fg_jpg.display().to_string(),
                                    "-filter_complex".into(),
                                    format!(
                                        "[0:v][1:v]overlay=x=(W-w)/2:y='max(H-h\\,-(h-H)*t/{clip_secs_str})':shortest=1,format=yuv420p[vout]"
                                    ),
                                    "-map".into(),
                                    "[vout]".into(),
                                    "-an".into(),
                                ]
                            } else if matches!(clip.motion, MotionPreset::Static) {
                                // Rock-solid static frame: zero zoompan, zero vibration, super fast encode
                                let frame_jpg =
                                    frames_dir.join(format!("{prefix}_clip_{ci:02}.jpg"));
                                compose_blurred_frame(&src_img, out_w, out_h, &frame_jpg)?;
                                vec![
                                    "-loop".into(),
                                    "1".into(),
                                    "-framerate".into(),
                                    fps.to_string(),
                                    "-i".into(),
                                    frame_jpg.display().to_string(),
                                    "-t".into(),
                                    clip_secs_str,
                                    "-vf".into(),
                                    "format=yuv420p".into(),
                                    "-r".into(),
                                    fps.to_string(),
                                    "-an".into(),
                                ]
                            } else {
                                // Single-frame input (NO `-loop 1`) into supersampled zoompan for jitter-free motion
                                let frame_jpg =
                                    frames_dir.join(format!("{prefix}_clip_{ci:02}.jpg"));
                                compose_blurred_frame(&src_img, out_w, out_h, &frame_jpg)?;
                                let clip_frames = (clip_secs * fps as f64).round().max(2.0) as u64;
                                let vf = motion_vf_filter(clip.motion, out_w, out_h, fps, clip_frames);
                                vec![
                                    "-i".into(),
                                    frame_jpg.display().to_string(),
                                    "-vf".into(),
                                    vf,
                                    "-t".into(),
                                    clip_secs_str,
                                    "-an".into(),
                                ]
                            };

                            let clip_srt = if timeline.burn_subtitles {
                                let content = crate::timeline::build_srt_window(std::slice::from_ref(seg), clip_start_ms, clip_start_ms + clip.duration_ms);
                                if content.is_empty() { None } else {
                                    let path = frames_dir.join(format!("{prefix}_clip_{ci:02}.srt"));
                                    std::fs::write(&path, content)?;
                                    Some(path)
                                }
                            } else { None };
                            decorate_clip_args(&mut args, clip_srt.as_deref(), &timeline, out_w, preview_540p);
                            clip_start_ms += clip.duration_ms;
                            for a in video_codec_args(&encoder_label, preview_540p) {
                                args.push(a.to_string());
                            }
                            args.push("-pix_fmt".to_string());
                            args.push("yuv420p".to_string());
                            args.push(clip_mp4.display().to_string());

                            run_ffmpeg_with_progress(
                                &ffmpeg,
                                &args,
                                clip.duration_ms * 1000,
                                engine,
                                &job_id,
                                chapter_id,
                                item_key,
                            )
                            .await?;

                            clip_mp4s.push(clip_mp4);
                        }

                        // Combine clip video(s) + segment audio (or silence if no TTS yet) into final part_path
                        let video_only = if clip_mp4s.len() == 1 {
                            clip_mp4s[0].clone()
                        } else {
                            let list_txt = parts_dir.join(format!("tmp_{prefix}_clips.txt"));
                            let list_body = clip_mp4s
                                .iter()
                                .map(|p| format!("file '{}'", p.display().to_string().replace('\'', "'\\''")))
                                .collect::<Vec<_>>()
                                .join("\n");
                            std::fs::write(&list_txt, list_body)?;
                            let merged = parts_dir.join(format!("tmp_{prefix}_v.mp4"));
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
                            run_ffmpeg_with_progress(&ffmpeg, &args, seg_total_ms * 1000, engine, &job_id, chapter_id, item_key).await?;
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
                            item_key,
                        )
                        .await?;
                        std::fs::rename(&tmp_part, &part_path)?;

                        for c in clip_mp4s {
                            let _ = std::fs::remove_file(c);
                        }
                        if video_only.exists() && video_only != part_path {
                            let _ = std::fs::remove_file(video_only);
                        }

                        Ok(part_path.display().to_string())
                    }
                    .await;
                    result.map_err(|error| JobError::Permanent(error.to_string()))
                },
            )
            .await
            .map_err(|error| anyhow!(error.to_string()))?;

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

    engine
        .execute_job(
            &final_job,
            chapter_id,
            PipelineStep::TimelineRender,
            final_name,
            ResourceKind::Ffmpeg,
            |_token| async {
                let result: Result<String> = async {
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
                    if !has_bgm {
                        std::fs::rename(&joined_mp4, &final_output)?;
                    } else {
                        // Only the audio is mixed here. Logo and subtitles are already in the
                        // cached parts, so the complete chapter never needs a second video encode.
                        let tmp_final = final_output.with_extension("tmp.mp4");
                        let args = vec![
                            "-i".into(), joined_mp4.display().to_string(),
                            "-stream_loop".into(), "-1".into(), "-i".into(), timeline.bgm_path.clone().unwrap(),
                            "-filter_complex".into(), format!("[1:a]volume={:.2}[bgm];[0:a][bgm]amix=inputs=2:duration=first:dropout_transition=2[aout]", timeline.bgm_volume.clamp(0.0, 1.0)),
                            "-map".into(), "0:v".into(), "-map".into(), "[aout]".into(),
                            "-c:v".into(), "copy".into(), "-c:a".into(), "aac".into(),
                            "-b:a".into(), "192k".into(), "-movflags".into(), "+faststart".into(),
                            tmp_final.display().to_string(),
                        ];
                        run_ffmpeg_with_progress(&ffmpeg, &args, total_duration_ms * 1000, engine, &final_job, chapter_id, final_name).await?;
                        std::fs::rename(&tmp_final, &final_output)?;
                        let _ = std::fs::remove_file(&joined_mp4);
                    }

                    let _ = std::fs::remove_file(&concat_list);
                    Ok(final_output.display().to_string())
                }
                .await;
                result.map_err(|error| JobError::Permanent(error.to_string()))
            },
        )
        .await
        .map_err(|error| anyhow!(error.to_string()))?;

    let thumbnail_warning = if preview_540p {
        None
    } else {
        crate::thumbnails::ensure_chapter_thumbnails(pool, ws, engine, chapter_id)
            .await
            .err()
            .map(|error| format!("Video đã xuất, nhưng chưa tạo được thumbnail: {error}"))
    };
    Ok(RenderResult {
        output_abs_path: final_output.display().to_string(),
        srt_abs_path: srt_path.display().to_string(),
        encoder_used: encoder_label,
        segments_rendered: rendered_count,
        segments_reused_from_cache: reused_count,
        total_duration_ms,
        thumbnail_warning,
    })
}
