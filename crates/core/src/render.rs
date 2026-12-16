use crate::db::{get_chapter_by_id, get_series_by_id};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    Chapter, FfmpegCapabilities, JobStatus, LogoPosition, MotionPreset, PanelBbox, PipelineStep,
    RenderResult, Series, TimelineClip, TimelineDocument, TimelineSegment, VideoCard,
};
use crate::process_group::{HideWindow, ProcessGroup};
use crate::timeline::{
    build_srt_cues_window, chapter_render_dir, load_chapter_timeline, validate_timeline_sources,
    write_chapter_srt_segments,
};
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow};
use futures_util::stream::{self, StreamExt};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, RgbaImage};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::UNIX_EPOCH;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

pub const RENDER_META_FILENAME: &str = "render_meta.json";

/// Sidecar manifest describing the rendered `final_1080p.mp4` segments so multi-chapter
/// compilations can omit intermediate intro/outro cards without re-rendering chapters.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RenderMeta {
    #[serde(default)]
    pub intro_ms: u64,
    #[serde(default)]
    pub body_ms: u64,
    #[serde(default)]
    pub outro_ms: u64,
    #[serde(default)]
    pub total_ms: u64,
    #[serde(default)]
    pub intro_video_ms: Option<u64>,
    #[serde(default)]
    pub outro_video_ms: Option<u64>,
    #[serde(default)]
    pub intro_part: Option<String>,
    #[serde(default)]
    pub body_parts: Vec<String>,
    #[serde(default)]
    pub outro_part: Option<String>,
    #[serde(default)]
    pub has_bgm: bool,
}

/// Loads `render_meta.json` from a chapter's render directory if present and valid.
pub fn load_render_meta(render_dir: &Path) -> Option<RenderMeta> {
    let bytes = std::fs::read(render_dir.join(RENDER_META_FILENAME)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn probe_duration_ms(ffprobe: &Path, video: &Path) -> Option<u64> {
    let out = Command::new(ffprobe)
        .hide_window()
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(video)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let secs: f64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .ok()?;
    (secs.is_finite() && secs > 0.0).then_some((secs * 1000.0).round() as u64)
}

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
    static FFMPEG_CAPS_CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(Option<PathBuf>, Option<PathBuf>), FfmpegCapabilities>>,
    > = std::sync::OnceLock::new();

    let (ffmpeg, ffprobe) = resolve_ffmpeg_binaries();
    let cache_key = (ffmpeg.clone(), ffprobe.clone());
    if let Some(cached) = FFMPEG_CAPS_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .get(&cache_key)
        .cloned()
    {
        return cached;
    }

    let mut encoder = "libx264";
    if let Some(ff) = &ffmpeg {
        // Probe actual encoding; an advertised encoder can still reject the installed driver.
        for candidate in ["h264_nvenc", "h264_qsv", "h264_mf"] {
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
    let caps = FfmpegCapabilities {
        ffmpeg_path: ffmpeg.map(|p| p.display().to_string()),
        ffprobe_path: ffprobe.map(|p| p.display().to_string()),
        has_nvenc: encoder == "h264_nvenc",
        recommended_encoder: encoder.into(),
    };
    FFMPEG_CAPS_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(cache_key, caps.clone());
    caps
}

pub(crate) fn save_jpeg_quality(rgb: &image::RgbImage, out_path: &Path, quality: u8) -> Result<()> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = out_path.with_extension(format!("tmp.{}.jpg", uuid::Uuid::new_v4().simple()));
    {
        let file = std::fs::File::create(&tmp)?;
        let mut writer = std::io::BufWriter::new(file);
        let mut enc = JpegEncoder::new_with_quality(&mut writer, quality);
        enc.encode_image(rgb)?;
    }
    if let Err(err) = std::fs::rename(&tmp, out_path) {
        let _ = std::fs::remove_file(&tmp);
        if !out_path.is_file() {
            return Err(err.into());
        }
    }
    Ok(())
}

/// Crops an optional panel bounding box from `image_path`.
pub(crate) fn load_cropped_source(image_path: &Path, bbox: Option<&PanelBbox>) -> Result<DynamicImage> {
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

#[derive(Clone)]
pub(crate) struct PrebakedLogo {
    pub(crate) image: std::sync::Arc<RgbaImage>,
    pub(crate) cache_key: String,
    pub(crate) position: LogoPosition,
    pub(crate) margin: u32,
}

pub(crate) fn prepare_prebaked_logo(
    timeline: &TimelineDocument,
    out_w: u32,
    preview: bool,
    logo_identity: Option<&str>,
) -> Option<PrebakedLogo> {
    let path_str = timeline.logo_path.as_deref().filter(|p| !p.is_empty())?;
    let path = Path::new(path_str);
    if !path.is_file() {
        return None;
    }
    // Leave unreadable/corrupt logos for FFmpeg so failed-decoration semantics remain consistent.
    let img = image::open(path).ok()?;
    let target_w = (out_w / 5).max(160);
    let opacity = timeline.logo_opacity.clamp(0.1, 1.0);
    let margin = if preview { 14 } else { 24 };

    let resized = img.resize(target_w, u32::MAX, FilterType::Lanczos3);
    let mut rgba = resized.to_rgba8();
    if (opacity - 1.0).abs() > f32::EPSILON {
        for px in rgba.pixels_mut() {
            px[3] = ((px[3] as f32 * opacity).round().clamp(0.0, 255.0)) as u8;
        }
    }
    let cache_key = format!(
        "{}:{:?}:{:.2}:{margin}:{out_w}",
        logo_identity.unwrap_or(path_str),
        timeline.logo_position,
        opacity
    );
    Some(PrebakedLogo {
        image: std::sync::Arc::new(rgba),
        cache_key,
        position: timeline.logo_position.clone(),
        margin,
    })
}

/// Composes a single comic panel centered inside a 16:9 canvas over a zoomed, Gaussian-blurred
/// copy of itself (Plan Section 8: no black bars!). Uses Lanczos3 + Q92 JPEG on direct RgbImage.
fn compose_blurred_frame(
    src: &DynamicImage,
    out_w: u32,
    out_h: u32,
    logo: Option<&PrebakedLogo>,
    out_path: &Path,
) -> Result<()> {
    let bg_w = (out_w / 8).max(16);
    let bg_h = (out_h / 8).max(16);
    let bg_small = src
        .resize_to_fill(bg_w, bg_h, FilterType::Triangle)
        .blur(4.5)
        .brighten(-36);
    let mut canvas: image::RgbImage = bg_small
        .resize_exact(out_w, out_h, FilterType::Triangle)
        .to_rgb8();

    // Fit foreground cleanly to full frame height/width with Lanczos3 crisp scaling.
    let fg_rgb: image::RgbImage = src.resize(out_w, out_h, FilterType::Lanczos3).to_rgb8();
    let (fw, fh) = fg_rgb.dimensions();
    let ox = (out_w.saturating_sub(fw)) / 2;
    let oy = (out_h.saturating_sub(fh)) / 2;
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
        let (lx, ly) = match lg.position {
            LogoPosition::TopLeft => (lg.margin, lg.margin),
            LogoPosition::TopRight => (out_w.saturating_sub(lw + lg.margin), lg.margin),
            LogoPosition::BottomLeft => (lg.margin, out_h.saturating_sub(lh + lg.margin)),
            LogoPosition::BottomRight => (
                out_w.saturating_sub(lw + lg.margin),
                out_h.saturating_sub(lh + lg.margin),
            ),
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
                    dst_px[0] = ((src_px[0] as u32 * alpha + dst_px[0] as u32 * inv + 127) / 255) as u8;
                    dst_px[1] = ((src_px[1] as u32 * alpha + dst_px[1] as u32 * inv + 127) / 255) as u8;
                    dst_px[2] = ((src_px[2] as u32 * alpha + dst_px[2] as u32 * inv + 127) / 255) as u8;
                }
            }
        }
    }

    save_jpeg_quality(&canvas, out_path, 90)?;
    Ok(())
}

/// Disk-cached 4K-crisp frame composer keyed by source metadata + bbox + output dimensions.
pub(crate) fn compose_blurred_frame_cached(
    image_path: &Path,
    bbox: Option<&PanelBbox>,
    out_w: u32,
    out_h: u32,
    frames_dir: &Path,
    logo: Option<&PrebakedLogo>,
) -> Result<PathBuf> {
    static FRAME_LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<std::sync::Mutex<()>>>>,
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
            "v": "v5_4k_lanczos_q90",
            "path": image_path.display().to_string(),
            "len": meta.len(),
            "mtime": mtime_secs,
            "bbox": bbox,
            "w": out_w,
            "h": out_h,
            "logo": logo.map(|l| l.cache_key.as_str()),
        })
        .to_string()
        .as_bytes(),
    );
    let cache_path = frames_dir.join(format!("cache_{}.jpg", &key[..16]));
    if cache_path.is_file()
        && cache_path
            .metadata()
            .map(|m| m.len() > 512)
            .unwrap_or(false)
    {
        return Ok(cache_path);
    }
    let lock = {
        let mut map = FRAME_LOCKS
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
    compose_blurred_frame(&source, out_w, out_h, logo, &cache_path)?;
    Ok(cache_path)
}

/// Prepares a dark blurred 16:9 backdrop AND a crisp readable-width vertical foreground strip
/// for smooth top-to-bottom comic scrolling (`MotionPreset::ScrollDown`).
/// Returns `Ok(true)` if the scaled strip is taller than `out_h` (scroll needed), or `Ok(false)`
/// if it already fits inside `out_h` (caller should use standard framed zoom/pan).
pub(crate) fn prepare_scroll_assets(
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

    // Readable centered strip width (~68% of 16:9 frame width)
    let fg_w = (((out_w as f64) * 0.68).round() as u32).max(64) & !1;
    let raw_fg_h = ((sh as f64) * (fg_w as f64) / (sw as f64)).round() as u32;
    if raw_fg_h <= out_h + 24 {
        return Ok(false);
    }
    let fg_h = raw_fg_h.min(16_000) & !1;

    // 1. Blurred dark backdrop
    let bg = src
        .resize_to_fill(
            (out_w / 8).max(16),
            (out_h / 8).max(16),
            FilterType::Triangle,
        )
        .blur(5.0)
        .brighten(-44)
        .resize_exact(out_w, out_h, FilterType::CatmullRom);
    save_jpeg_quality(&bg.to_rgb8(), bg_path, 95)?;

    // 2. Crisp full-height readable foreground strip
    let fg = src.resize_exact(fg_w, fg_h, FilterType::Lanczos3);
    save_jpeg_quality(&fg.to_rgb8(), fg_path, 95)?;

    Ok(true)
}

pub(crate) fn motion_vf_filter(motion: MotionPreset, out_w: u32, out_h: u32, fps: u32, frames: u64) -> String {
    let f = frames.max(2);
    let denom = f - 1;
    // Cap supersampling at higher resolutions so 4K zoompan stays fast and bounded in RAM.
    let mult = if out_w >= 2560 {
        1
    } else if out_w >= 1280 {
        2
    } else {
        4
    };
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
            if preview_540p { "veryfast" } else { "fast" },
            "-global_quality",
            if preview_540p { "26" } else { "18" },
        ]
    } else if encoder == "h264_nvenc" {
        if preview_540p {
            vec!["-c:v", "h264_nvenc", "-preset", "p1", "-cq", "26"]
        } else {
            vec![
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "18",
                "-spatial-aq",
                "1",
                "-temporal-aq",
                "1",
            ]
        }
    } else if encoder == "h264_mf" {
        vec![
            "-c:v",
            "h264_mf",
            "-rate_control",
            "quality",
            "-quality",
            if preview_540p { "70" } else { "92" },
        ]
    } else if preview_540p {
        vec!["-c:v", "libx264", "-preset", "ultrafast", "-crf", "26"]
    } else {
        vec!["-c:v", "libx264", "-preset", "veryfast", "-crf", "18"]
    }
}

/// Escapes a Windows path for FFmpeg's `subtitles` filter (libass).
pub(crate) fn escape_ffmpeg_subtitle_path(path: &Path) -> String {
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
        graph.push_str(&format!(";[{label}]subtitles='{}':force_style='FontName=Segoe UI,FontSize=22,Bold=1,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,BackColour=&H96000000,BorderStyle=1,Outline=2.5,Shadow=1.5,MarginV=24'[vsub]", escape_ffmpeg_subtitle_path(path)));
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

pub(crate) fn escape_concat_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/").replace('\'', "'\\''")
}

fn format_srt_timestamp_ms(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let mins = (ms % 3_600_000) / 60_000;
    let secs = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{hours:02}:{mins:02}:{secs:02},{millis:03}")
}

fn collect_static_segment_intervals(
    seg: &TimelineSegment,
    (width, height): (u32, u32),
    frames_dir: &Path,
    prebaked_logo: Option<&PrebakedLogo>,
    burn_subtitles: bool,
    offset_ms: u64,
    concat_lines: &mut String,
    last_frame: &mut Option<PathBuf>,
    srt_cues_out: &mut Vec<(u64, u64, String)>,
) -> Result<u64> {
    let total_ms = (seg.duration_ms + seg.pause_ms).max(400);

    // Prepare each clip's 4K Lanczos composed frame once (cached across segments/clips).
    let mut clip_frames: Vec<PathBuf> = Vec::with_capacity(seg.clips.len());
    let mut clip_windows: Vec<(usize, u64, u64)> = Vec::with_capacity(seg.clips.len());
    let mut cursor_ms = 0u64;
    for (i, clip) in seg.clips.iter().enumerate() {
        let frame = compose_blurred_frame_cached(
            Path::new(&clip.image_abs_path),
            clip.bbox.as_ref(),
            width,
            height,
            frames_dir,
            prebaked_logo,
        )?;
        clip_frames.push(frame);
        let start = cursor_ms.min(total_ms);
        let end = if i + 1 == seg.clips.len() {
            total_ms
        } else {
            (start + clip.duration_ms.max(400)).min(total_ms)
        };
        if end > start {
            clip_windows.push((i, start, end));
        }
        cursor_ms = end;
    }
    if clip_windows.is_empty() {
        clip_windows.push((0, 0, total_ms));
    }

    let mut boundaries: Vec<u64> = vec![0, total_ms];
    for &(_, start, end) in &clip_windows {
        boundaries.push(start);
        boundaries.push(end);
    }

    if burn_subtitles {
        let cues = build_srt_cues_window(std::slice::from_ref(seg), 0, total_ms);
        for cue in cues {
            // Step 5ms past ASS centisecond ceiling so libass always activates/clears cleanly.
            let on_ms = if cue.start_ms == 0 {
                0
            } else {
                (((cue.start_ms + 9) / 10) * 10 + 5).min(total_ms)
            };
            let off_ms = (((cue.end_ms + 9) / 10) * 10 + 5).min(total_ms);
            boundaries.push(on_ms);
            boundaries.push(off_ms);
            srt_cues_out.push((offset_ms + cue.start_ms, offset_ms + cue.end_ms, cue.text));
        }
    }

    boundaries.sort_unstable();
    boundaries.dedup();
    let mut clean_bounds: Vec<u64> = Vec::with_capacity(boundaries.len());
    for b in boundaries {
        if let Some(&prev) = clean_bounds.last() {
            if b.saturating_sub(prev) < 20 && b != total_ms {
                continue;
            }
            if b == total_ms && b.saturating_sub(prev) < 20 && clean_bounds.len() > 1 {
                *clean_bounds.last_mut().unwrap() = total_ms;
                continue;
            }
        }
        clean_bounds.push(b);
    }
    if clean_bounds.len() < 2 {
        clean_bounds = vec![0, total_ms];
    }

    // Subdivide long static spans (<= 2000ms) for smooth player seeking.
    for pair in clean_bounds.windows(2) {
        let (mut t0, t1) = (pair[0], pair[1]);
        while t1.saturating_sub(t0) > 2_000 {
            let frame = &clip_frames[clip_windows
                .iter()
                .find(|&&(_, s, e)| t0 + 1_000 >= s && t0 + 1_000 < e)
                .or_else(|| clip_windows.last())
                .map(|&(i, _, _)| i)
                .unwrap_or(0)];
            *last_frame = Some(frame.clone());
            concat_lines.push_str(&format!("file '{}'\nduration 2.000\n", escape_concat_path(frame)));
            t0 += 2_000;
        }
        if t1 > t0 {
            let mid = t0 + (t1 - t0) / 2;
            let clip_idx = clip_windows
                .iter()
                .find(|&&(_, s, e)| mid >= s && mid < e)
                .or_else(|| clip_windows.last())
                .map(|&(i, _, _)| i)
                .unwrap_or(0);
            let frame = &clip_frames[clip_idx];
            *last_frame = Some(frame.clone());
            concat_lines.push_str(&format!(
                "file '{}'\nduration {:.3}\n",
                escape_concat_path(frame),
                (t1 - t0) as f64 / 1000.0
            ));
        }
    }

    Ok(total_ms)
}

pub(crate) fn finalize_vfr_concat_lines(concat_lines: &mut String, last_frame: Option<PathBuf>) {
    let Some(frame) = last_frame else {
        return;
    };
    let escaped = escape_concat_path(&frame);
    let trimmed = concat_lines.trim_end_matches('\n');
    if let Some(pos) = trimmed.rfind("\nduration ") {
        let dur_str = &trimmed[pos + "\nduration ".len()..];
        if let Ok(secs) = dur_str.trim().parse::<f64>() {
            let dur_ms = (secs * 1000.0).round() as u64;
            if dur_ms > 80 {
                let prefix = &trimmed[..pos];
                let head_secs = (dur_ms - 40) as f64 / 1000.0;
                *concat_lines = format!(
                    "{prefix}\nduration {head_secs:.3}\nfile '{escaped}'\nduration 0.040\nfile '{escaped}'\n"
                );
                return;
            }
        }
    }
    concat_lines.push_str(&format!("file '{escaped}'\n"));
}

fn write_srt_cues_file(path: &Path, cues: &[(u64, u64, String)]) -> Result<()> {
    let mut out = String::new();
    for (idx, (start_ms, end_ms, text)) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_srt_timestamp_ms(*start_ms),
            format_srt_timestamp_ms(*end_ms),
            text
        ));
    }
    std::fs::write(path, out)?;
    Ok(())
}

/// Static panels use a VFR keyframe-per-visual-change concat demuxer so 4K rendering stays
/// sub-10s for 5-minute chapters while keeping burned subtitles, logo and audio frame-accurate.
fn static_segment_args(
    seg: &TimelineSegment,
    prefix: &str,
    timeline: &TimelineDocument,
    format: (u32, u32, u32),
    preview: bool,
    frames_dir: &Path,
    prebaked_logo: Option<&PrebakedLogo>,
    output: &Path,
) -> Result<Option<Vec<String>>> {
    if seg.clips.is_empty() || seg.clips.iter().any(|c| c.motion != MotionPreset::Static) {
        return Ok(None);
    }
    let (width, height, _fps) = format;
    let mut concat_lines = String::new();
    let mut last_frame: Option<PathBuf> = None;
    let mut srt_cues: Vec<(u64, u64, String)> = Vec::new();
    let total_ms = collect_static_segment_intervals(
        seg,
        (width, height),
        frames_dir,
        prebaked_logo,
        timeline.burn_subtitles,
        0,
        &mut concat_lines,
        &mut last_frame,
        &mut srt_cues,
    )?;
    finalize_vfr_concat_lines(&mut concat_lines, last_frame);

    let subtitles = if !srt_cues.is_empty() {
        let path = frames_dir.join(format!("{prefix}_static.srt"));
        write_srt_cues_file(&path, &srt_cues)?;
        Some(path)
    } else {
        None
    };

    let vfr_list_path = frames_dir.join(format!("{prefix}_static_vfr.txt"));
    std::fs::write(&vfr_list_path, concat_lines)?;

    let mut args = vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        vfr_list_path.display().to_string(),
        "-vf".into(),
        "setpts=PTS-STARTPTS,setsar=1".into(),
    ];

    if prebaked_logo.is_some() {
        let mut without_logo = timeline.clone();
        without_logo.logo_path = None;
        decorate_clip_args(&mut args, subtitles.as_deref(), &without_logo, width, preview);
    } else {
        decorate_clip_args(&mut args, subtitles.as_deref(), timeline, width, preview);
    }
    if !args.iter().any(|a| a == "-map") {
        args.extend(["-map".into(), "0:v".into()]);
    }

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
    let x264_preset = if width >= 2560 { "ultrafast" } else { "superfast" };
    let qp = if preview { "24" } else { "18" };
    let audio_bitrate = if preview { "192k" } else { "256k" };

    args.extend([
        "-map".into(),
        format!("{audio_index}:a"),
        "-af".into(),
        format!("apad=whole_dur={seconds}"),
        "-fps_mode".into(),
        "vfr".into(),
        "-video_track_timescale".into(),
        "30000".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        x264_preset.into(),
        "-qp".into(),
        qp.into(),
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
        audio_bitrate.into(),
        "-t".into(),
        seconds,
        output.display().to_string(),
    ]);
    Ok(Some(args))
}

pub(crate) fn parse_pcm16_wav(bytes: &[u8]) -> Option<(u32, u16, &[u8])> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut fmt_info: Option<(u32, u16)> = None;
    let mut data_slice: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(sz) else {
            return None;
        };
        if data_end > bytes.len() {
            return None;
        }
        if id == b"fmt " && sz >= 16 {
            let chunk = &bytes[data_start..data_end];
            let audio_fmt = u16::from_le_bytes([chunk[0], chunk[1]]);
            let channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            let sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            let bits = u16::from_le_bytes([chunk[14], chunk[15]]);
            if audio_fmt == 1 && bits == 16 && (channels == 1 || channels == 2) && sample_rate > 0 {
                fmt_info = Some((sample_rate, channels));
            } else {
                return None;
            }
        } else if id == b"data" {
            data_slice = Some(&bytes[data_start..data_end]);
        }
        pos = data_end.saturating_add(sz & 1);
    }
    let (sample_rate, channels) = fmt_info?;
    let data = data_slice?;
    Some((sample_rate, channels, data))
}

pub(crate) fn apply_pcm16_micro_fade(samples: &mut [i16], channels: usize, fade_frames: usize) {
    if channels == 0 || samples.is_empty() {
        return;
    }
    let total_frames = samples.len() / channels;
    let fade = fade_frames.min(total_frames / 4);
    if fade == 0 {
        return;
    }
    for f in 0..fade {
        let t = (f as f64 + 0.5) / fade as f64;
        let gain_in = 0.5 * (1.0 - (std::f64::consts::PI * t).cos());
        let gain_out = 0.5 * (1.0 + (std::f64::consts::PI * t).cos());
        let out_frame = total_frames - fade + f;
        for c in 0..channels {
            samples[f * channels + c] =
                (samples[f * channels + c] as f64 * gain_in).round() as i16;
            samples[out_frame * channels + c] =
                (samples[out_frame * channels + c] as f64 * gain_out).round() as i16;
        }
    }
}

fn try_assemble_batch_pcm_wav(
    batch_segs: &[&TimelineSegment],
    seg_durations: &[u64],
    out_wav: &Path,
) -> Result<bool> {
    use std::io::Write;

    let mut file_cache: std::collections::HashMap<&str, Vec<u8>> = std::collections::HashMap::new();
    let mut common_format: Option<(u32, u16)> = None;
    let mut seg_refs: Vec<Option<&str>> = Vec::with_capacity(batch_segs.len());

    for seg in batch_segs {
        let Some(path_str) = seg.audio_abs_path.as_deref().filter(|p| Path::new(p).is_file()) else {
            seg_refs.push(None);
            continue;
        };
        if !file_cache.contains_key(path_str) {
            let bytes = std::fs::read(path_str)?;
            file_cache.insert(path_str, bytes);
        }
        let Some((sr, ch, _)) = parse_pcm16_wav(&file_cache[path_str]) else {
            return Ok(false);
        };
        if let Some((expected_sr, expected_ch)) = common_format {
            if sr != expected_sr || ch != expected_ch {
                return Ok(false);
            }
        } else {
            common_format = Some((sr, ch));
        }
        seg_refs.push(Some(path_str));
    }

    let Some((sample_rate, channels)) = common_format else {
        return Ok(false);
    };
    let block_align = channels as usize * 2;
    let mut target_bytes_per_seg: Vec<usize> = Vec::with_capacity(seg_durations.len());
    let mut cum_ms = 0u64;
    let mut prev_bytes = 0usize;
    for &ms in seg_durations {
        cum_ms += ms;
        let end_bytes = ((cum_ms as u128 * sample_rate as u128) / 1000) as usize * block_align;
        target_bytes_per_seg.push(end_bytes.saturating_sub(prev_bytes));
        prev_bytes = end_bytes;
    }
    let total_payload = prev_bytes;
    if total_payload > (u32::MAX as usize).saturating_sub(44) {
        return Ok(false);
    }

    let file = std::fs::File::create(out_wav)?;
    let mut w = std::io::BufWriter::with_capacity(256 * 1024, file);
    let data_u32 = total_payload as u32;
    let riff_u32 = data_u32 + 36;
    let byte_rate = sample_rate * block_align as u32;
    w.write_all(b"RIFF")?;
    w.write_all(&riff_u32.to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&(block_align as u16).to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_u32.to_le_bytes())?;

    let zeros = [0u8; 32 * 1024];
    let fade_frames = ((sample_rate as usize * 8) / 1000).max(1);
    for (idx, path_opt) in seg_refs.into_iter().enumerate() {
        let target = target_bytes_per_seg[idx];
        let written = if let Some(path_str) = path_opt {
            let (_, _, data) = parse_pcm16_wav(&file_cache[path_str]).unwrap();
            let aligned_len = (data.len() / block_align) * block_align;
            let copy_len = aligned_len.min(target);
            let mut samples: Vec<i16> = data[..copy_len]
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            apply_pcm16_micro_fade(&mut samples, channels as usize, fade_frames);
            let mut out_bytes = Vec::with_capacity(samples.len() * 2);
            for s in samples {
                out_bytes.extend_from_slice(&s.to_le_bytes());
            }
            w.write_all(&out_bytes)?;
            copy_len
        } else {
            0
        };
        let mut rem = target.saturating_sub(written);
        while rem > 0 {
            let chunk = rem.min(zeros.len());
            w.write_all(&zeros[..chunk])?;
            rem -= chunk;
        }
    }
    w.flush()?;
    Ok(true)
}

/// Renders a contiguous batch of static segments in a single FFmpeg invocation to eliminate
/// per-segment process spawn, libass fontconfig setup, and small-part concat overhead.
fn static_batch_args(
    batch_segs: &[&TimelineSegment],
    batch_prefix: &str,
    timeline: &TimelineDocument,
    format: (u32, u32, u32),
    preview: bool,
    frames_dir: &Path,
    prebaked_logo: Option<&PrebakedLogo>,
    output: &Path,
) -> Result<Vec<String>> {
    let (width, height, _fps) = format;
    let mut concat_lines = String::new();
    let mut last_frame: Option<PathBuf> = None;
    let mut srt_cues: Vec<(u64, u64, String)> = Vec::new();
    let mut batch_offset_ms = 0u64;
    let mut seg_durations: Vec<u64> = Vec::with_capacity(batch_segs.len());

    for seg in batch_segs {
        let seg_ms = collect_static_segment_intervals(
            seg,
            (width, height),
            frames_dir,
            prebaked_logo,
            timeline.burn_subtitles,
            batch_offset_ms,
            &mut concat_lines,
            &mut last_frame,
            &mut srt_cues,
        )?;
        seg_durations.push(seg_ms);
        batch_offset_ms += seg_ms;
    }
    finalize_vfr_concat_lines(&mut concat_lines, last_frame);

    let vfr_list_path = frames_dir.join(format!("{batch_prefix}_static_vfr.txt"));
    std::fs::write(&vfr_list_path, concat_lines)?;

    let subtitles = if !srt_cues.is_empty() {
        let path = frames_dir.join(format!("{batch_prefix}_static.srt"));
        write_srt_cues_file(&path, &srt_cues)?;
        Some(path)
    } else {
        None
    };

    let batch_secs = format!("{:.3}", batch_offset_ms.max(400) as f64 / 1000.0);
    let x264_preset = if width >= 2560 { "ultrafast" } else { "superfast" };
    let qp = if preview { "24" } else { "18" };
    let audio_bitrate = if preview { "192k" } else { "256k" };

    let batch_wav_path = frames_dir.join(format!("{batch_prefix}_audio.wav"));
    if try_assemble_batch_pcm_wav(batch_segs, &seg_durations, &batch_wav_path)? {
        let vf = if let Some(srt_path) = &subtitles {
            format!(
                "setpts=PTS-STARTPTS,setsar=1,format=yuv420p,subtitles='{}':force_style='FontName=Segoe UI,FontSize=22,Bold=1,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,BackColour=&H96000000,BorderStyle=1,Outline=2.5,Shadow=1.5,MarginV=24'",
                escape_ffmpeg_subtitle_path(srt_path)
            )
        } else {
            "setpts=PTS-STARTPTS,setsar=1,format=yuv420p".into()
        };
        return Ok(vec![
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            vfr_list_path.display().to_string(),
            "-i".into(),
            batch_wav_path.display().to_string(),
            "-vf".into(),
            vf,
            "-map".into(),
            "0:v".into(),
            "-map".into(),
            "1:a".into(),
            "-fps_mode".into(),
            "vfr".into(),
            "-video_track_timescale".into(),
            "30000".into(),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            x264_preset.into(),
            "-qp".into(),
            qp.into(),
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
            audio_bitrate.into(),
            "-t".into(),
            batch_secs,
            output.display().to_string(),
        ]);
    }

    let mut args = vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        vfr_list_path.display().to_string(),
    ];
    for seg in batch_segs {
        match seg.audio_abs_path.as_deref().filter(|p| Path::new(p).is_file()) {
            Some(path) => args.extend(["-i".into(), path.into()]),
            None => args.extend([
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
            ]),
        }
    }

    let mut graph = if let Some(srt_path) = &subtitles {
        format!(
            "[0:v]setpts=PTS-STARTPTS,setsar=1,format=yuv420p[vbase];[vbase]subtitles='{}':force_style='FontName=Segoe UI,FontSize=22,Bold=1,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,BackColour=&H96000000,BorderStyle=1,Outline=2.5,Shadow=1.5,MarginV=24'[vout]",
            escape_ffmpeg_subtitle_path(srt_path)
        )
    } else {
        "[0:v]setpts=PTS-STARTPTS,setsar=1,format=yuv420p[vout]".into()
    };

    for (j, &seg_ms) in seg_durations.iter().enumerate() {
        let seg_secs = seg_ms as f64 / 1000.0;
        let input_idx = j + 1;
        graph.push_str(&format!(
            ";[{input_idx}:a]aresample=48000,aformat=channel_layouts=stereo,apad=whole_dur={seg_secs:.3},atrim=0:{seg_secs:.3},asetpts=PTS-STARTPTS[a{j}]"
        ));
    }
    let audio_out_label = if seg_durations.len() == 1 {
        "[a0]".to_string()
    } else {
        let mut concat_inputs = String::from(";");
        for j in 0..seg_durations.len() {
            concat_inputs.push_str(&format!("[a{j}]"));
        }
        concat_inputs.push_str(&format!("concat=n={}:v=0:a=1[aout]", seg_durations.len()));
        graph.push_str(&concat_inputs);
        "[aout]".to_string()
    };

    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        audio_out_label,
        "-fps_mode".into(),
        "vfr".into(),
        "-video_track_timescale".into(),
        "30000".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        x264_preset.into(),
        "-qp".into(),
        qp.into(),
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
        audio_bitrate.into(),
        "-t".into(),
        batch_secs,
        output.display().to_string(),
    ]);
    Ok(args)
}

async fn assemble_master_chapter_wav(
    entries: &[RenderEntry],
    out_wav: &Path,
    ffmpeg: &Path,
) -> Result<u64> {
    use std::io::Write;

    const SAMPLE_RATE: u32 = 48_000;
    const CHANNELS: u16 = 2;
    const BLOCK_ALIGN: usize = 4; // 2 channels * 2 bytes

    let total_ms: u64 = entries
        .iter()
        .map(|e| e.segment.duration_ms + e.segment.pause_ms)
        .sum();
    let total_frames = ((total_ms as u128 * SAMPLE_RATE as u128) / 1000) as usize;
    let total_payload = total_frames
        .checked_mul(BLOCK_ALIGN)
        .ok_or_else(|| anyhow!("Thời lượng audio chương vượt quá giới hạn."))?;
    if total_payload > (u32::MAX as usize).saturating_sub(44) {
        anyhow::bail!("File WAV tổng hợp vượt quá giới hạn 4 GB.");
    }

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
    w.write_all(&(BLOCK_ALIGN as u16).to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_u32.to_le_bytes())?;

    let zeros = [0u8; 32 * 1024];
    let fade_frames = ((SAMPLE_RATE as usize * 8) / 1000).max(1);
    let mut written_frames = 0usize;
    let mut cum_ms = 0u64;

    for entry in entries {
        let seg_ms = entry.segment.duration_ms + entry.segment.pause_ms;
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

pub(crate) async fn run_ffmpeg_with_progress(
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

pub(crate) fn segment_render_hash(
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
        "renderer": "v6_clean_audio_vfr",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryRole {
    Intro,
    Body,
    Outro,
}

struct RenderEntry {
    role: EntryRole,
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
    let ffmpeg = resolve_ffmpeg_binaries().0.ok_or_else(|| {
        anyhow!(
            "Không tìm thấy FFmpeg. Tải bản Windows từ BtbN/FFmpeg-Builds và đặt vào src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe hoặc thêm vào PATH."
        )
    })?;

    crate::ai::character_guard::check_production_cast(pool, chapter_id).await?;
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
            role: EntryRole::Intro,
            prefix: "intro".into(),
            item_key: "part_intro".into(),
            segment,
            extra_identity,
        });
    }
    for seg in &timeline.segments {
        entries.push(RenderEntry {
            role: EntryRole::Body,
            prefix: format!("seg_{:04}", seg.idx + 1),
            item_key: format!("part_{:04}", seg.idx + 1),
            segment: seg.clone(),
            extra_identity: None,
        });
    }
    if let Some((segment, extra_identity)) = outro_entry {
        entries.push(RenderEntry {
            role: EntryRole::Outro,
            prefix: "outro".into(),
            item_key: "part_outro".into(),
            segment,
            extra_identity,
        });
    }

    // Never truncate spoken audio: if a WAV on disk exceeds segment.duration_ms, extend the segment & last clip.
    for entry in &mut entries {
        if let Some(audio_p) = entry
            .segment
            .audio_abs_path
            .as_deref()
            .filter(|p| Path::new(p).is_file())
        {
            if let Ok(bytes) = std::fs::read(audio_p)
                && let Some(actual_ms) = crate::tts::parse_wav_duration_ms(&bytes)
                && actual_ms > entry.segment.duration_ms
            {
                let delta = actual_ms - entry.segment.duration_ms;
                entry.segment.duration_ms = actual_ms;
                if let Some(last_clip) = entry.segment.clips.last_mut() {
                    last_clip.duration_ms = last_clip.duration_ms.saturating_add(delta);
                }
            }
        }
    }

    let mut intro_ms = 0u64;
    let mut body_ms = 0u64;
    let mut outro_ms = 0u64;
    for entry in &entries {
        let seg_ms = entry.segment.duration_ms + entry.segment.pause_ms;
        match entry.role {
            EntryRole::Intro => intro_ms += seg_ms,
            EntryRole::Body => body_ms += seg_ms,
            EntryRole::Outro => outro_ms += seg_ms,
        }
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
    let needs_hw_encoder = preview_540p
        || entries
            .iter()
            .any(|e| e.segment.clips.iter().any(|c| c.motion != MotionPreset::Static));
    let encoder_label = if needs_hw_encoder {
        detect_ffmpeg_capabilities().await.recommended_encoder
    } else {
        "libx264".to_string()
    };
    let logo_identity = timeline
        .logo_path
        .as_ref()
        .filter(|p| Path::new(p).is_file())
        .map(|path| std::fs::read(path).map(|bytes| sha256_hex(&bytes)))
        .transpose()?;
    let prebaked_logo = prepare_prebaked_logo(&timeline, out_w, preview_540p, logo_identity.as_deref())
        .map(std::sync::Arc::new);

    struct ComputedEntry {
        entry_idx: usize,
        part_hash: String,
        part_path: PathBuf,
        is_static: bool,
        single_cached: bool,
        seg_total_ms: u64,
    }

    let mut computed: Vec<ComputedEntry> = Vec::with_capacity(entries.len());
    let mut total_duration_ms = 0u64;

    for (entry_idx, entry) in entries.iter().enumerate() {
        let seg = &entry.segment;
        let prefix = entry.prefix.as_str();
        let seg_total_ms = seg.duration_ms + seg.pause_ms;
        total_duration_ms += seg_total_ms;

        let mut decorations = serde_json::json!({
            "subtitles": timeline.burn_subtitles.then_some(&seg.text),
            "logo": logo_identity, "position": timeline.logo_position, "opacity": timeline.logo_opacity,
        });
        if let Some(card_img) = &entry.extra_identity {
            decorations["card_image"] = serde_json::json!(card_img);
        }

        let is_static = !seg.clips.is_empty()
            && seg.clips.iter().all(|c| c.motion == MotionPreset::Static);
        let effective_encoder = if is_static {
            "libx264_still_vfr"
        } else {
            encoder_label.as_str()
        };
        let part_hash = segment_render_hash(
            &seg.clips,
            seg.audio_abs_path.as_deref(),
            seg_total_ms,
            out_w,
            out_h,
            fps,
            effective_encoder,
            &decorations,
        );
        let part_path = parts_dir.join(format!("{prefix}_{part_hash}.mp4"));
        let single_cached = part_path.exists()
            && part_path
                .metadata()
                .map(|m| m.len() > 1024)
                .unwrap_or(false);
        computed.push(ComputedEntry {
            entry_idx,
            part_hash,
            part_path,
            is_static,
            single_cached,
            seg_total_ms,
        });
    }

    let parallel_workers = std::thread::available_parallelism()
        .map(|n| (n.get() * 2 / 3).clamp(2, 8))
        .unwrap_or(4);
    let can_batch_static = timeline
        .logo_path
        .as_deref()
        .filter(|p| !p.is_empty() && Path::new(p).is_file())
        .is_none()
        || prebaked_logo.is_some();

    enum RenderUnit {
        Single {
            order_idx: usize,
            entry_idx: usize,
            part_path: PathBuf,
            job_id: Option<String>,
        },
        StaticBatch {
            order_idx: usize,
            entry_indices: Vec<usize>,
            batch_path: PathBuf,
            batch_prefix: String,
            item_key: String,
            job_id: Option<String>,
            total_ms: u64,
        },
    }

    let mut units: Vec<RenderUnit> = Vec::with_capacity(entries.len());
    let mut rendered_count = 0usize;
    let mut reused_count = 0usize;
    let is_batchable = |idx: usize| -> bool {
        !computed[idx].single_cached
            && computed[idx].is_static
            && entries[computed[idx].entry_idx].role == EntryRole::Body
    };
    let mut i = 0usize;
    while i < computed.len() {
        if is_batchable(i) && can_batch_static {
            let mut run_end = i;
            while run_end < computed.len() && is_batchable(run_end) {
                run_end += 1;
            }
            let run_len = run_end - i;
            if run_len >= 6 {
                let num_batches = parallel_workers.min(run_len);
                let chunk_size = run_len.div_ceil(num_batches);
                for chunk in computed[i..run_end].chunks(chunk_size) {
                    let first_idx = chunk.first().unwrap().entry_idx;
                    let last_idx = chunk.last().unwrap().entry_idx;
                    let batch_prefix = format!("batch_{:04}_{:04}", first_idx + 1, last_idx + 1);
                    let joined_hashes = chunk
                        .iter()
                        .map(|c| c.part_hash.as_str())
                        .collect::<Vec<_>>()
                        .join(":");
                    let batch_hash_full = sha256_hex(joined_hashes.as_bytes());
                    let batch_hash = &batch_hash_full[..16];
                    let batch_path = parts_dir.join(format!("{batch_prefix}_{batch_hash}.mp4"));
                    let batch_total_ms: u64 = chunk.iter().map(|c| c.seg_total_ms).sum();
                    let batch_cached = batch_path.exists()
                        && batch_path
                            .metadata()
                            .map(|m| m.len() > 1024)
                            .unwrap_or(false);
                    let job_id = if batch_cached {
                        reused_count += chunk.len();
                        None
                    } else {
                        rendered_count += chunk.len();
                        Some(
                            engine
                                .enqueue_job(
                                    chapter_id,
                                    PipelineStep::TimelineRender,
                                    &batch_prefix,
                                    batch_hash,
                                )
                                .await?,
                        )
                    };
                    let order_idx = units.len();
                    units.push(RenderUnit::StaticBatch {
                        order_idx,
                        entry_indices: chunk.iter().map(|c| c.entry_idx).collect(),
                        batch_path,
                        batch_prefix: batch_prefix.clone(),
                        item_key: batch_prefix,
                        job_id,
                        total_ms: batch_total_ms,
                    });
                }
                i = run_end;
                continue;
            }
        }

        let c = &computed[i];
        let job_id = if c.single_cached {
            reused_count += 1;
            None
        } else {
            rendered_count += 1;
            Some(
                engine
                    .enqueue_job(
                        chapter_id,
                        PipelineStep::TimelineRender,
                        entries[c.entry_idx].item_key.as_str(),
                        &c.part_hash,
                    )
                    .await?,
            )
        };
        let order_idx = units.len();
        units.push(RenderUnit::Single {
            order_idx,
            entry_idx: c.entry_idx,
            part_path: c.part_path.clone(),
            job_id,
        });
        i += 1;
    }

    let motion_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));

    // Hold the shared chapter FFmpeg slot across parallel segment encoding so other chapters'
    // renders/compilations wait cleanly, while releasing it before the final concat job.
    let chapter_ffmpeg = engine.acquire_resource(ResourceKind::Ffmpeg).await?;

    // Collect unique static source frames for uncached entries so parallel FFmpeg jobs hit warm cache without lock contention.
    let mut static_frame_keys: Vec<(PathBuf, Option<PanelBbox>)> = Vec::new();
    let mut seen_frame_keys = std::collections::HashSet::new();
    for u in &units {
        match u {
            RenderUnit::Single { entry_idx, job_id: Some(_), .. } => {
                let seg = &entries[*entry_idx].segment;
                if !seg.clips.is_empty() && seg.clips.iter().all(|c| c.motion == MotionPreset::Static) {
                    for clip in &seg.clips {
                        let dedup_key = (
                            clip.image_abs_path.clone(),
                            serde_json::to_string(&clip.bbox).unwrap_or_default(),
                        );
                        if seen_frame_keys.insert(dedup_key) {
                            static_frame_keys.push((PathBuf::from(&clip.image_abs_path), clip.bbox.clone()));
                        }
                    }
                }
            }
            RenderUnit::StaticBatch { entry_indices, job_id: Some(_), .. } => {
                for &entry_idx in entry_indices {
                    for clip in &entries[entry_idx].segment.clips {
                        let dedup_key = (
                            clip.image_abs_path.clone(),
                            serde_json::to_string(&clip.bbox).unwrap_or_default(),
                        );
                        if seen_frame_keys.insert(dedup_key) {
                            static_frame_keys.push((PathBuf::from(&clip.image_abs_path), clip.bbox.clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    enum TaskKind {
        Single {
            entry_idx: usize,
            part_path: PathBuf,
            job_id: String,
        },
        StaticBatch {
            entry_indices: Vec<usize>,
            batch_path: PathBuf,
            batch_prefix: String,
            item_key: String,
            job_id: String,
            total_ms: u64,
        },
    }

    let uncached_specs: Vec<TaskKind> = units
        .iter()
        .filter_map(|u| match u {
            RenderUnit::Single {
                entry_idx,
                part_path,
                job_id: Some(job_id),
                ..
            } => Some(TaskKind::Single {
                entry_idx: *entry_idx,
                part_path: part_path.clone(),
                job_id: job_id.clone(),
            }),
            RenderUnit::StaticBatch {
                entry_indices,
                batch_path,
                batch_prefix,
                item_key,
                job_id: Some(job_id),
                total_ms,
                ..
            } => Some(TaskKind::StaticBatch {
                entry_indices: entry_indices.clone(),
                batch_path: batch_path.clone(),
                batch_prefix: batch_prefix.clone(),
                item_key: item_key.clone(),
                job_id: job_id.clone(),
                total_ms: *total_ms,
            }),
            _ => None,
        })
        .collect();

    let uncached_tasks: Vec<_> = uncached_specs
        .into_iter()
        .map(|spec| match spec {
            TaskKind::StaticBatch {
                entry_indices,
                batch_path,
                batch_prefix,
                item_key,
                job_id,
                total_ms,
            } => {
                let batch_segs_owned: Vec<TimelineSegment> = entry_indices
                    .iter()
                    .map(|&idx| entries[idx].segment.clone())
                    .collect();
                let ffmpeg = ffmpeg.clone();
                let timeline = timeline.clone();
                let frames_dir = frames_dir.clone();
                let prebaked_logo = prebaked_logo.clone();
                let engine = engine.clone();
                let chapter_id = chapter_id.to_string();
                futures_util::future::Either::Left(async move {
                    engine
                        .execute_job(
                            &job_id,
                            &chapter_id,
                            PipelineStep::TimelineRender,
                            &item_key,
                            ResourceKind::Cpu,
                            |_token| {
                                let batch_segs_owned = batch_segs_owned.clone();
                                let batch_prefix = batch_prefix.clone();
                                let item_key = item_key.clone();
                                let batch_path = batch_path.clone();
                                let ffmpeg = ffmpeg.clone();
                                let timeline = timeline.clone();
                                let frames_dir = frames_dir.clone();
                                let prebaked_logo = prebaked_logo.clone();
                                let engine = engine.clone();
                                let chapter_id = chapter_id.clone();
                                let job_id = job_id.clone();
                                async move {
                                    let result: Result<String> = async {
                                        let tmp_part = batch_path.with_extension("tmp.mp4");
                                        let batch_args = tokio::task::spawn_blocking({
                                            let batch_segs_owned = batch_segs_owned.clone();
                                            let batch_prefix = batch_prefix.clone();
                                            let timeline = timeline.clone();
                                            let frames_dir = frames_dir.clone();
                                            let prebaked_logo = prebaked_logo.clone();
                                            let tmp_part = tmp_part.clone();
                                            move || {
                                                let refs: Vec<&TimelineSegment> =
                                                    batch_segs_owned.iter().collect();
                                                static_batch_args(
                                                    &refs,
                                                    &batch_prefix,
                                                    &timeline,
                                                    (out_w, out_h, fps),
                                                    preview_540p,
                                                    &frames_dir,
                                                    prebaked_logo.as_deref(),
                                                    &tmp_part,
                                                )
                                            }
                                        })
                                        .await
                                        .map_err(|e| anyhow!(e.to_string()))??;
                                        run_ffmpeg_with_progress(
                                            &ffmpeg,
                                            &batch_args,
                                            total_ms * 1000,
                                            &engine,
                                            &job_id,
                                            &chapter_id,
                                            &item_key,
                                        )
                                        .await?;
                                        std::fs::rename(&tmp_part, &batch_path)?;
                                        Ok(batch_path.display().to_string())
                                    }
                                    .await;
                                    result.map_err(|error| JobError::Permanent(error.to_string()))
                                }
                            },
                        )
                        .await
                        .map_err(|error| anyhow!(error.to_string()))
                })
            }
            TaskKind::Single {
                entry_idx,
                part_path,
                job_id,
            } => {
                let entry = &entries[entry_idx];
                let seg = entry.segment.clone();
                let prefix = entry.prefix.clone();
                let item_key = entry.item_key.clone();
                let ffmpeg = ffmpeg.clone();
                let timeline = timeline.clone();
                let frames_dir = frames_dir.clone();
                let parts_dir = parts_dir.clone();
                let encoder_label = encoder_label.clone();
                let motion_sem = motion_sem.clone();
                let prebaked_logo = prebaked_logo.clone();
                let engine = engine.clone();
                let chapter_id = chapter_id.to_string();
                futures_util::future::Either::Right(async move {
                    let seg_total_ms = seg.duration_ms + seg.pause_ms;
                    let is_static = !seg.clips.is_empty()
                        && seg.clips.iter().all(|c| c.motion == MotionPreset::Static);
                    engine
                        .execute_job(
                            &job_id,
                            &chapter_id,
                            PipelineStep::TimelineRender,
                            &item_key,
                            ResourceKind::Cpu,
                            |_token| {
                                let seg = seg.clone();
                                let prefix = prefix.clone();
                                let item_key = item_key.clone();
                                let part_path = part_path.clone();
                                let ffmpeg = ffmpeg.clone();
                                let timeline = timeline.clone();
                                let frames_dir = frames_dir.clone();
                                let parts_dir = parts_dir.clone();
                                let encoder_label = encoder_label.clone();
                                let motion_sem = motion_sem.clone();
                                let prebaked_logo = prebaked_logo.clone();
                                let engine = engine.clone();
                                let chapter_id = chapter_id.clone();
                                let job_id = job_id.clone();
                                async move {
                                    let result: Result<String> = async {
                                        let tmp_part = part_path.with_extension("tmp.mp4");
                                        if is_static {
                                            let static_args = tokio::task::spawn_blocking({
                                                let seg = seg.clone();
                                                let prefix = prefix.clone();
                                                let timeline = timeline.clone();
                                                let frames_dir = frames_dir.clone();
                                                let prebaked_logo = prebaked_logo.clone();
                                                let tmp_part = tmp_part.clone();
                                                move || {
                                                    static_segment_args(
                                                        &seg,
                                                        &prefix,
                                                        &timeline,
                                                        (out_w, out_h, fps),
                                                        preview_540p,
                                                        &frames_dir,
                                                        prebaked_logo.as_deref(),
                                                        &tmp_part,
                                                    )
                                                }
                                            })
                                            .await
                                            .map_err(|e| anyhow!(e.to_string()))??;
                                            if let Some(args) = static_args {
                                                run_ffmpeg_with_progress(
                                                    &ffmpeg,
                                                    &args,
                                                    seg_total_ms * 1000,
                                                    &engine,
                                                    &job_id,
                                                    &chapter_id,
                                                    &item_key,
                                                )
                                                .await?;
                                                std::fs::rename(&tmp_part, &part_path)?;
                                                return Ok(part_path.display().to_string());
                                            }
                                        }

                                        let _motion_guard = motion_sem
                                            .acquire_owned()
                                            .await
                                            .map_err(|e| anyhow!(e.to_string()))?;

                                        // Render each clip in the motion segment, then concat if >1
                                        let mut clip_mp4s: Vec<PathBuf> = Vec::new();
                                        let mut clip_start_ms = 0;
                                        for (ci, clip) in seg.clips.iter().enumerate() {
                                            let clip_secs = (clip.duration_ms as f64 / 1000.0).max(0.4);
                                            let clip_secs_str = format!("{clip_secs:.3}");
                                            let clip_mp4 = parts_dir.join(format!("tmp_{prefix}_c{ci:02}.mp4"));

                                            let wants_scroll = matches!(clip.motion, MotionPreset::ScrollDown);
                                            let bg_jpg = frames_dir.join(format!("{prefix}_clip_{ci:02}_bg.jpg"));
                                            let fg_jpg = frames_dir.join(format!("{prefix}_clip_{ci:02}_fg.jpg"));

                                            let mut args: Vec<String> = if wants_scroll {
                                                let use_scroll = tokio::task::spawn_blocking({
                                                    let image_path = PathBuf::from(&clip.image_abs_path);
                                                    let bbox = clip.bbox.clone();
                                                    let bg_jpg = bg_jpg.clone();
                                                    let fg_jpg = fg_jpg.clone();
                                                    move || -> Result<bool> {
                                                        let src_img = load_cropped_source(&image_path, bbox.as_ref())?;
                                                        prepare_scroll_assets(&src_img, out_w, out_h, &bg_jpg, &fg_jpg)
                                                    }
                                                })
                                                .await
                                                .map_err(|e| anyhow!(e.to_string()))??;

                                                if use_scroll {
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
                                                } else {
                                                    let frame_jpg = tokio::task::spawn_blocking({
                                                        let image_path = PathBuf::from(&clip.image_abs_path);
                                                        let bbox = clip.bbox.clone();
                                                        let frames_dir = frames_dir.clone();
                                                        move || compose_blurred_frame_cached(&image_path, bbox.as_ref(), out_w, out_h, &frames_dir, None)
                                                    })
                                                    .await
                                                    .map_err(|e| anyhow!(e.to_string()))??;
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
                                                }
                                            } else if matches!(clip.motion, MotionPreset::Static) {
                                                let frame_jpg = tokio::task::spawn_blocking({
                                                    let image_path = PathBuf::from(&clip.image_abs_path);
                                                    let bbox = clip.bbox.clone();
                                                    let frames_dir = frames_dir.clone();
                                                    move || compose_blurred_frame_cached(&image_path, bbox.as_ref(), out_w, out_h, &frames_dir, None)
                                                })
                                                .await
                                                .map_err(|e| anyhow!(e.to_string()))??;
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
                                                let frame_jpg = tokio::task::spawn_blocking({
                                                    let image_path = PathBuf::from(&clip.image_abs_path);
                                                    let bbox = clip.bbox.clone();
                                                    let frames_dir = frames_dir.clone();
                                                    move || compose_blurred_frame_cached(&image_path, bbox.as_ref(), out_w, out_h, &frames_dir, None)
                                                })
                                                .await
                                                .map_err(|e| anyhow!(e.to_string()))??;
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
                                                let content = crate::timeline::build_srt_window(
                                                    std::slice::from_ref(&seg),
                                                    clip_start_ms,
                                                    clip_start_ms + clip.duration_ms,
                                                );
                                                if content.is_empty() {
                                                    None
                                                } else {
                                                    let path = frames_dir.join(format!("{prefix}_clip_{ci:02}.srt"));
                                                    std::fs::write(&path, content)?;
                                                    Some(path)
                                                }
                                            } else {
                                                None
                                            };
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
                                                &engine,
                                                &job_id,
                                                &chapter_id,
                                                &item_key,
                                            )
                                            .await?;

                                            clip_mp4s.push(clip_mp4);
                                        }

                                        let video_only = if clip_mp4s.len() == 1 {
                                            clip_mp4s[0].clone()
                                        } else {
                                            let list_txt = parts_dir.join(format!("tmp_{prefix}_clips.txt"));
                                            let list_body = clip_mp4s
                                                .iter()
                                                .map(|p| format!("file '{}'", escape_concat_path(p)))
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
                                            run_ffmpeg_with_progress(&ffmpeg, &args, seg_total_ms * 1000, &engine, &job_id, &chapter_id, &item_key).await?;
                                            let _ = std::fs::remove_file(&list_txt);
                                            merged
                                        };

                                        let seg_secs = format!("{:.3}", seg_total_ms as f64 / 1000.0);
                                        let audio_bitrate = if preview_540p { "192k" } else { "256k" };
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
                                                audio_bitrate.into(),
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
                                                audio_bitrate.into(),
                                                "-t".into(),
                                                seg_secs,
                                                tmp_part.display().to_string(),
                                            ],
                                        };

                                        run_ffmpeg_with_progress(
                                            &ffmpeg,
                                            &mux_args,
                                            seg_total_ms * 1000,
                                            &engine,
                                            &job_id,
                                            &chapter_id,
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

                                        Ok(part_path.display().to_string())
                                    }
                                    .await;
                                    result.map_err(|error| JobError::Permanent(error.to_string()))
                                }
                            },
                        )
                        .await
                        .map_err(|error| anyhow!(error.to_string()))
                })
            }
        })
        .collect();

    let has_bgm = timeline
        .bgm_path
        .as_deref()
        .map(|p| !p.trim().is_empty() && Path::new(p).exists())
        .unwrap_or(false);

    let (render_outcomes, thumbnail_warning) = tokio::join!(
        async {
            if !static_frame_keys.is_empty() {
                let mut prewarm = stream::iter(static_frame_keys.into_iter().map(|(path, bbox)| {
                    let frames_dir = frames_dir.clone();
                    let prebaked_logo = prebaked_logo.clone();
                    async move {
                        tokio::task::spawn_blocking(move || {
                            compose_blurred_frame_cached(
                                &path,
                                bbox.as_ref(),
                                out_w,
                                out_h,
                                &frames_dir,
                                prebaked_logo.as_deref(),
                            )
                        })
                        .await
                        .map_err(|e| anyhow!(e.to_string()))?
                        .map(|_| ())
                    }
                }))
                .buffer_unordered(parallel_workers);
                while let Some(res) = prewarm.next().await {
                    res?;
                }
            }

            let mut stream = stream::iter(uncached_tasks).buffer_unordered(parallel_workers);
            let mut first_err: Option<anyhow::Error> = None;
            while let Some(res) = stream.next().await {
                if let Err(err) = res
                    && first_err.is_none()
                {
                    first_err = Some(err);
                }
            }
            if let Some(err) = first_err {
                Err(err)
            } else {
                Ok(())
            }
        },
        async {
            if preview_540p {
                None
            } else {
                crate::thumbnails::ensure_chapter_thumbnails(pool, ws, engine, chapter_id)
                    .await
                    .err()
                    .map(|error| format!("Video đã xuất, nhưng chưa tạo được thumbnail: {error}"))
            }
        }
    );
    drop(chapter_ffmpeg);
    render_outcomes?;

    units.sort_by_key(|u| match u {
        RenderUnit::Single { order_idx, .. } | RenderUnit::StaticBatch { order_idx, .. } => *order_idx,
    });
    let rel_part_path = |path: &Path| -> String {
        path.strip_prefix(&render_dir)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut intro_part: Option<String> = None;
    let mut body_parts: Vec<String> = Vec::new();
    let mut outro_part: Option<String> = None;
    for u in &units {
        match u {
            RenderUnit::Single {
                entry_idx,
                part_path,
                ..
            } => {
                let rel = rel_part_path(part_path);
                match entries[*entry_idx].role {
                    EntryRole::Intro => intro_part = Some(rel),
                    EntryRole::Body => body_parts.push(rel),
                    EntryRole::Outro => outro_part = Some(rel),
                }
            }
            RenderUnit::StaticBatch { batch_path, .. } => {
                body_parts.push(rel_part_path(batch_path));
            }
        }
    }
    let part_files: Vec<(PathBuf, u64)> = units
        .into_iter()
        .map(|u| match u {
            RenderUnit::Single {
                entry_idx,
                part_path,
                ..
            } => {
                let seg = &entries[entry_idx].segment;
                (part_path, seg.duration_ms + seg.pause_ms)
            }
            RenderUnit::StaticBatch {
                batch_path,
                total_ms,
                ..
            } => (batch_path, total_ms),
        })
        .collect();

    // Final assembly: stream-copy video packets from concat demuxer + single-pass AAC encode
    // from one continuous 48 kHz stereo PCM master WAV (zero AAC boundary glitches/drift).
    let concat_list = render_dir.join("parts_concat.txt");
    let concat_body = part_files
        .iter()
        .map(|(p, ms)| {
            format!(
                "file '{}'\nduration {:.3}",
                p.display().to_string().replace('\'', "'\\''"),
                (*ms).max(40) as f64 / 1000.0
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&concat_list, &concat_body)?;

    let master_wav = render_dir.join("tmp_master_audio.wav");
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
                let tmp_final = final_output.with_extension("tmp.mp4");
                let result: Result<String> = async {
                    assemble_master_chapter_wav(&entries, &master_wav, &ffmpeg).await?;
                    let audio_bitrate = if preview_540p { "192k" } else { "256k" };
                    let total_secs = (total_duration_ms as f64 / 1000.0).max(0.5);

                    let args: Vec<String> = if !has_bgm {
                        vec![
                            "-f".into(),
                            "concat".into(),
                            "-safe".into(),
                            "0".into(),
                            "-i".into(),
                            concat_list.display().to_string(),
                            "-i".into(),
                            master_wav.display().to_string(),
                            "-map".into(),
                            "0:v:0".into(),
                            "-map".into(),
                            "1:a:0".into(),
                            "-c:v".into(),
                            "copy".into(),
                            "-c:a".into(),
                            "aac".into(),
                            "-ar".into(),
                            "48000".into(),
                            "-ac".into(),
                            "2".into(),
                            "-b:a".into(),
                            audio_bitrate.into(),
                            "-t".into(),
                            format!("{total_secs:.3}"),
                            "-movflags".into(),
                            "+faststart".into(),
                            tmp_final.display().to_string(),
                        ]
                    } else {
                        let fade_in = 1.5_f64.min(total_secs * 0.25);
                        let bgm_chain = if total_secs > 4.0 {
                            let fade_out_start = (total_secs - 2.0).max(fade_in);
                            format!(
                                "[2:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={:.3},afade=t=in:st=0:d={fade_in:.2},afade=t=out:st={fade_out_start:.2}:d=2.0,atrim=0:{total_secs:.3},asetpts=PTS-STARTPTS[bgm_raw]",
                                timeline.bgm_volume.clamp(0.0, 1.0)
                            )
                        } else {
                            format!(
                                "[2:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={:.3},afade=t=in:st=0:d={fade_in:.2},atrim=0:{total_secs:.3},asetpts=PTS-STARTPTS[bgm_raw]",
                                timeline.bgm_volume.clamp(0.0, 1.0)
                            )
                        };
                        let filter = format!(
                            "[1:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,asplit=2[voice][sc];{bgm_chain};[bgm_raw][sc]sidechaincompress=threshold=0.03:ratio=4:attack=30:release=350[bgm_duck];[voice][bgm_duck]amix=inputs=2:duration=first:dropout_transition=0:normalize=0,alimiter=limit=0.891:attack=5:release=60:level=disabled:latency=enabled[aout]"
                        );
                        vec![
                            "-f".into(),
                            "concat".into(),
                            "-safe".into(),
                            "0".into(),
                            "-i".into(),
                            concat_list.display().to_string(),
                            "-i".into(),
                            master_wav.display().to_string(),
                            "-stream_loop".into(),
                            "-1".into(),
                            "-i".into(),
                            timeline.bgm_path.clone().unwrap(),
                            "-filter_complex".into(),
                            filter,
                            "-map".into(),
                            "0:v:0".into(),
                            "-map".into(),
                            "[aout]".into(),
                            "-c:v".into(),
                            "copy".into(),
                            "-c:a".into(),
                            "aac".into(),
                            "-ar".into(),
                            "48000".into(),
                            "-ac".into(),
                            "2".into(),
                            "-b:a".into(),
                            audio_bitrate.into(),
                            "-t".into(),
                            format!("{total_secs:.3}"),
                            "-movflags".into(),
                            "+faststart".into(),
                            tmp_final.display().to_string(),
                        ]
                    };

                    run_ffmpeg_with_progress(
                        &ffmpeg,
                        &args,
                        total_duration_ms * 1000,
                        engine,
                        &final_job,
                        chapter_id,
                        final_name,
                    )
                    .await?;
                    std::fs::rename(&tmp_final, &final_output)?;
                    Ok(final_output.display().to_string())
                }
                .await;
                let _ = std::fs::remove_file(&master_wav);
                let _ = std::fs::remove_file(&tmp_final);
                let _ = std::fs::remove_file(&concat_list);
                result.map_err(|error| JobError::Permanent(error.to_string()))
            },
        )
        .await
        .map_err(|error| anyhow!(error.to_string()))?;

    if !preview_540p {
        let (intro_video_ms, outro_video_ms) = if has_bgm {
            if let Some(ffprobe) = resolve_ffmpeg_binaries().1 {
                let intro_v = match intro_part.as_deref() {
                    Some(rel) => probe_duration_ms(&ffprobe, &render_dir.join(rel)).await,
                    None => None,
                };
                let outro_v = match outro_part.as_deref() {
                    Some(rel) => probe_duration_ms(&ffprobe, &render_dir.join(rel)).await,
                    None => None,
                };
                (intro_v, outro_v)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let meta = RenderMeta {
            intro_ms,
            body_ms,
            outro_ms,
            total_ms: total_duration_ms,
            intro_video_ms,
            outro_video_ms,
            intro_part,
            body_parts,
            outro_part,
            has_bgm,
        };
        let bytes = serde_json::to_vec_pretty(&meta)?;
        write_atomic(&render_dir.join(RENDER_META_FILENAME), &bytes)?;
    }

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
