//! Joins finished chapter videos into one, with matching subtitles and YouTube time markers.
use crate::process_group::{HideWindow, ProcessGroup};
use crate::render::{detect_ffmpeg_capabilities, resolve_ffmpeg_binaries, video_codec_args};
use crate::workspace::write_atomic;
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

/// How far the joined video may drift from the sum of its parts, per part.
const DURATION_TOLERANCE_MS: u64 = 1_000;

pub struct MergePart {
    pub label: String,
    pub video: PathBuf,
}

struct Probe {
    /// Everything that must be equal for the parts to be joined without re-encoding.
    signature: String,
    duration_ms: u64,
    width: u64,
    height: u64,
    frame_rate: String,
}

/// Runs a tool, killing it (and its children) if the caller is cancelled.
async fn run(program: &Path, args: &[String]) -> Result<Vec<u8>> {
    let child = Command::new(program)
        .hide_window()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("Không chạy được {}", program.display()))?;
    let _group = ProcessGroup::new().ok().inspect(|group| {
        if let Some(pid) = child.id() {
            let _ = group.assign_pid(pid);
        }
    });
    let output = child.wait_with_output().await?;
    ensure!(
        output.status.success(),
        "{} lỗi: {}",
        program
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("FFmpeg"),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

async fn probe(ffprobe: &Path, video: &Path) -> Result<Probe> {
    let args: Vec<String> = [
        "-v",
        "error",
        "-show_data_hash",
        "sha256",
        "-show_entries",
        "stream=codec_type,codec_name,profile,level,width,height,pix_fmt,r_frame_rate,time_base,sample_rate,channels,extradata_hash:format=duration",
        "-of",
        "json",
    ]
    .into_iter()
    .map(String::from)
    .chain([video.display().to_string()])
    .collect();
    let raw = run(ffprobe, &args).await?;
    let value: Value = serde_json::from_slice(&raw).context("ffprobe trả dữ liệu không hợp lệ")?;
    let streams = value["streams"]
        .as_array()
        .context("Video không có luồng hình/tiếng.")?;
    let stream = |kind: &str| streams.iter().find(|s| s["codec_type"] == kind);
    let picture = stream("video").with_context(|| format!("{} thiếu hình.", video.display()))?;
    ensure!(
        stream("audio").is_some(),
        "{} thiếu tiếng.",
        video.display()
    );
    let seconds: f64 = value["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .filter(|d: &f64| d.is_finite() && *d > 0.0)
        .with_context(|| format!("Không đọc được thời lượng của {}", video.display()))?;
    // VFR still-image streams carry an estimated r_frame_rate that varies per chapter even though
    // codec parameters and time_base match for lossless `-c copy` concatenation.
    let mut sig_streams = streams.clone();
    for s in &mut sig_streams {
        if let Some(obj) = s.as_object_mut() {
            obj.remove("r_frame_rate");
        }
    }
    Ok(Probe {
        signature: serde_json::Value::Array(sig_streams).to_string(),
        duration_ms: (seconds * 1000.0).round() as u64,
        width: picture["width"].as_u64().context("Thiếu chiều rộng.")?,
        height: picture["height"].as_u64().context("Thiếu chiều cao.")?,
        frame_rate: picture["r_frame_rate"]
            .as_str()
            .context("Thiếu tốc độ khung hình.")?
            .to_string(),
    })
}

fn concat_line(path: &Path) -> String {
    format!(
        "file '{}'",
        path.display().to_string().replace('\'', "'\\''")
    )
}

/// Re-encodes everything to the first part's picture format.
async fn reencode_args(parts: &[MergePart], first: &Probe, output: &Path) -> Vec<String> {
    let (width, height, rate) = (first.width, first.height, &first.frame_rate);
    let mut args = Vec::new();
    let mut filters = String::new();
    let mut inputs = String::new();
    for (n, part) in parts.iter().enumerate() {
        args.push("-i".to_string());
        args.push(part.video.display().to_string());
        filters.push_str(&format!(
            "[{n}:v:0]scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={rate},format=yuv420p[v{n}];[{n}:a:0]aresample=48000,aformat=channel_layouts=stereo[a{n}];"
        ));
        inputs.push_str(&format!("[v{n}][a{n}]"));
    }
    filters.push_str(&format!("{inputs}concat=n={}:v=1:a=1[v][a]", parts.len()));
    args.extend(["-filter_complex".into(), filters]);
    args.extend(["-map", "[v]", "-map", "[a]"].map(String::from));
    let encoder = detect_ffmpeg_capabilities().await.recommended_encoder;
    args.extend(video_codec_args(&encoder, false).into_iter().map(String::from));
    args.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
    args.push(output.display().to_string());
    args
}

fn parse_srt_time(text: &str) -> Option<u64> {
    let (clock, millis) = text.trim().split_once(',')?;
    let mut fields = clock.split(':').map(|f| f.parse::<u64>().ok());
    let (hours, minutes, seconds) = (fields.next()??, fields.next()??, fields.next()??);
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis.parse::<u64>().ok()?)
}

fn format_srt_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Joins subtitle files, moving each one to where its video starts. Cues are renumbered.
pub fn merge_srt(parts: &[(String, u64)]) -> String {
    let mut out = String::new();
    let mut index = 1usize;
    let mut offset = 0u64;
    for (content, duration_ms) in parts {
        let content = content.replace("\r\n", "\n");
        for block in content.split("\n\n") {
            let mut lines = block.lines().skip_while(|line| !line.contains("-->"));
            let Some((start, end)) = lines.next().and_then(|line| line.split_once("-->")) else {
                continue;
            };
            let (Some(start), Some(end)) = (parse_srt_time(start), parse_srt_time(end)) else {
                continue;
            };
            let text = lines.collect::<Vec<_>>().join("\n");
            out.push_str(&format!(
                "{index}\n{} --> {}\n{text}\n\n",
                format_srt_time(start + offset),
                format_srt_time(end + offset)
            ));
            index += 1;
        }
        offset += duration_ms;
    }
    out
}

/// `00:00 Chương 1` lines that YouTube turns into video chapters.
pub fn time_markers(parts: &[(String, u64)]) -> String {
    let mut out = String::new();
    let mut offset = 0u64;
    for (label, duration_ms) in parts {
        let seconds = offset / 1000;
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        if hours > 0 {
            out.push_str(&format!("{hours}:{minutes:02}:{seconds:02} {label}\n"));
        } else {
            out.push_str(&format!("{minutes:02}:{seconds:02} {label}\n"));
        }
        offset += duration_ms;
    }
    out
}

/// Writes `output`, plus a `.srt` and a `chapters.txt` beside it. Parts with identical stream
/// formats are copied without quality loss; otherwise the whole video is encoded again.
pub async fn merge_videos(parts: &[MergePart], output: &Path) -> Result<()> {
    ensure!(!parts.is_empty(), "Không có video để ghép.");
    let (ffmpeg, ffprobe) = resolve_ffmpeg_binaries();
    let ffmpeg = ffmpeg.ok_or_else(|| anyhow!("Không tìm thấy FFmpeg."))?;
    let ffprobe = ffprobe.ok_or_else(|| anyhow!("Không tìm thấy ffprobe."))?;
    let folder = output.parent().context("Đường dẫn xuất không hợp lệ.")?;
    std::fs::create_dir_all(folder)?;

    let mut probes = Vec::with_capacity(parts.len());
    for part in parts {
        probes.push(probe(&ffprobe, &part.video).await?);
    }
    let temporary = output.with_extension("tmp.mp4");
    let list = folder.join("concat.txt");
    let same_format = probes.iter().all(|p| p.signature == probes[0].signature);
    let mut args: Vec<String> = ["-y", "-hide_banner", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    if same_format {
        let body = parts
            .iter()
            .map(|p| concat_line(&p.video))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&list, body)?;
        args.extend(["-f", "concat", "-safe", "0", "-i"].map(String::from));
        args.push(list.display().to_string());
        args.extend(["-c", "copy", "-movflags", "+faststart"].map(String::from));
        args.push(temporary.display().to_string());
    } else {
        args.extend(reencode_args(parts, &probes[0], &temporary).await);
    }
    run(&ffmpeg, &args).await?;

    let expected: u64 = probes.iter().map(|p| p.duration_ms).sum();
    let actual = probe(&ffprobe, &temporary).await?.duration_ms;
    ensure!(
        actual.abs_diff(expected) <= DURATION_TOLERANCE_MS * parts.len() as u64,
        "Video ghép dài {} giây, khác tổng các chương ({} giây).",
        actual / 1000,
        expected / 1000
    );

    let subtitles: Vec<(String, u64)> = parts
        .iter()
        .zip(&probes)
        .map(|(part, probe)| {
            let srt = part.video.with_file_name("subs.srt");
            (
                std::fs::read_to_string(srt).unwrap_or_default(),
                probe.duration_ms,
            )
        })
        .collect();
    write_atomic(
        &output.with_extension("srt"),
        merge_srt(&subtitles).as_bytes(),
    )?;
    let markers: Vec<(String, u64)> = parts
        .iter()
        .zip(&probes)
        .map(|(part, probe)| (part.label.clone(), probe.duration_ms))
        .collect();
    write_atomic(
        &folder.join("chapters.txt"),
        time_markers(&markers).as_bytes(),
    )?;
    std::fs::rename(&temporary, output)?;
    let _ = std::fs::remove_file(list);
    Ok(())
}
