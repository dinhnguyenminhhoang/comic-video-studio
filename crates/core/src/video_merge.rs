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

#[derive(Debug, Clone)]
pub struct MergePart {
    pub label: String,
    pub video: PathBuf,
    /// Exact pre-rendered segment files to concatenate instead of `video` (lossless no-BGM path).
    pub source_files: Option<Vec<PathBuf>>,
    /// Milliseconds to trim from the start of `video` when `source_files` is `None`.
    pub trim_start_ms: u64,
    /// Milliseconds to trim from the end of `video` when `source_files` is `None`.
    pub trim_end_ms: u64,
    /// SRT window start (ms) in `subs.srt` to keep and rebase to 0.
    pub srt_start_ms: u64,
    /// Optional SRT window end (ms) in `subs.srt`; cues at or after this are dropped.
    pub srt_end_ms: Option<u64>,
    /// Optional sanity-check duration for legacy fallback trimming; if `video` differs from
    /// this by more than 1500 ms, trimming and SRT slicing are skipped for this part.
    pub expected_untrimmed_ms: Option<u64>,
}

impl MergePart {
    pub fn full(label: impl Into<String>, video: PathBuf) -> Self {
        Self {
            label: label.into(),
            video,
            source_files: None,
            trim_start_ms: 0,
            trim_end_ms: 0,
            srt_start_ms: 0,
            srt_end_ms: None,
            expected_untrimmed_ms: None,
        }
    }
}

struct Probe {
    /// Everything that must be equal for the parts to be joined without re-encoding.
    signature: String,
    duration_ms: u64,
    width: u64,
    height: u64,
    frame_rate: String,
}

struct ResolvedInput {
    path: PathBuf,
    probe: Probe,
    trim_start_ms: u64,
    keep_duration_ms: u64,
    is_trimmed: bool,
}

struct ResolvedChapter {
    duration_ms: u64,
    srt_start_ms: u64,
    srt_end_ms: Option<u64>,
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

/// Picture height of a finished video (2160 for 4K), used to name output files.
pub async fn video_height(video: &Path) -> Result<u64> {
    let ffprobe = resolve_ffmpeg_binaries()
        .1
        .ok_or_else(|| anyhow!("Không tìm thấy ffprobe."))?;
    Ok(probe(&ffprobe, video).await?.height)
}

/// Quality tag for a file name, e.g. `2160p`; `fallback` when the video cannot be read.
pub async fn quality_tag(video: &Path, fallback: &str) -> String {
    match video_height(video).await {
        Ok(height) => format!("{height}p"),
        Err(_) => fallback.to_string(),
    }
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

fn concat_entry(path: &Path, duration_ms: u64) -> String {
    format!(
        "file '{}'\nduration {:.3}",
        path.display().to_string().replace('\'', "'\\''"),
        duration_ms.max(40) as f64 / 1000.0
    )
}

fn safe_fps(rate: &str) -> &str {
    let valid = if let Some((num, den)) = rate.split_once('/') {
        match (num.trim().parse::<f64>(), den.trim().parse::<f64>()) {
            (Ok(n), Ok(d)) if d > 0.0 => {
                let fps = n / d;
                fps.is_finite() && (1.0..=60.0).contains(&fps)
            }
            _ => false,
        }
    } else {
        rate.trim()
            .parse::<f64>()
            .is_ok_and(|fps| fps.is_finite() && (1.0..=60.0).contains(&fps))
    };
    if valid { rate } else { "30" }
}

/// Re-encodes everything to the first input's picture format, applying any `-ss`/`-t` trims.
async fn reencode_args(inputs: &[ResolvedInput], first: &Probe, output: &Path) -> Vec<String> {
    let (width, height, rate) = (first.width, first.height, safe_fps(&first.frame_rate));
    let mut args = Vec::new();
    let mut filters = String::new();
    let mut concat_inputs = String::new();
    for (n, input) in inputs.iter().enumerate() {
        if input.trim_start_ms > 0 {
            args.push("-ss".to_string());
            args.push(format!("{:.3}", input.trim_start_ms as f64 / 1000.0));
        }
        if input.is_trimmed {
            args.push("-t".to_string());
            args.push(format!("{:.3}", input.keep_duration_ms as f64 / 1000.0));
        }
        args.push("-i".to_string());
        args.push(input.path.display().to_string());
        let audio_fade = if input.is_trimmed {
            ",afade=t=in:st=0:d=0.012,areverse,afade=t=in:st=0:d=0.012,areverse"
        } else {
            ""
        };
        filters.push_str(&format!(
            "[{n}:v:0]scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={rate},setpts=PTS-STARTPTS,format=yuv420p[v{n}];[{n}:a:0]aresample=48000,aformat=channel_layouts=stereo{audio_fade},asetpts=PTS-STARTPTS[a{n}];"
        ));
        concat_inputs.push_str(&format!("[v{n}][a{n}]"));
    }
    filters.push_str(&format!(
        "{concat_inputs}concat=n={}:v=1:a=1[v][a]",
        inputs.len()
    ));
    args.extend(["-filter_complex".into(), filters]);
    args.extend(["-map", "[v]", "-map", "[a]"].map(String::from));
    let encoder = detect_ffmpeg_capabilities().await.recommended_encoder;
    args.extend(video_codec_args(&encoder, false).into_iter().map(String::from));
    args.extend(
        [
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-b:a",
            "256k",
            "-movflags",
            "+faststart",
        ]
        .map(String::from),
    );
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

/// Keeps subtitle cues overlapping `[start_ms, end_ms)` and rebases them to start at `00:00:00,000`.
pub fn slice_srt(content: &str, start_ms: u64, end_ms: Option<u64>) -> String {
    let mut out = String::new();
    let mut index = 1usize;
    let normalized = content.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let mut lines = block.lines().skip_while(|line| !line.contains("-->"));
        let Some((start, end)) = lines.next().and_then(|line| line.split_once("-->")) else {
            continue;
        };
        let (Some(start), Some(end)) = (parse_srt_time(start), parse_srt_time(end)) else {
            continue;
        };
        if end <= start_ms || end_ms.is_some_and(|limit| start >= limit) {
            continue;
        }
        let new_start = start.saturating_sub(start_ms);
        let clamped_end = match end_ms {
            Some(limit) => end.min(limit),
            None => end,
        };
        let new_end = clamped_end.saturating_sub(start_ms);
        if new_end <= new_start {
            continue;
        }
        let text = lines.collect::<Vec<_>>().join("\n");
        out.push_str(&format!(
            "{index}\n{} --> {}\n{text}\n\n",
            format_srt_time(new_start),
            format_srt_time(new_end)
        ));
        index += 1;
    }
    out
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
/// formats and no trimming are copied without quality loss; otherwise inputs are re-encoded.
pub async fn merge_videos(parts: &[MergePart], output: &Path) -> Result<()> {
    ensure!(!parts.is_empty(), "Không có video để ghép.");
    let (ffmpeg, ffprobe) = resolve_ffmpeg_binaries();
    let ffmpeg = ffmpeg.ok_or_else(|| anyhow!("Không tìm thấy FFmpeg."))?;
    let ffprobe = ffprobe.ok_or_else(|| anyhow!("Không tìm thấy ffprobe."))?;
    let folder = output.parent().context("Đường dẫn xuất không hợp lệ.")?;
    std::fs::create_dir_all(folder)?;

    let mut inputs: Vec<ResolvedInput> = Vec::with_capacity(parts.len());
    let mut chapters: Vec<ResolvedChapter> = Vec::with_capacity(parts.len());

    for part in parts {
        if let Some(files) = part.source_files.as_ref().filter(|f| !f.is_empty()) {
            let mut chapter_ms = 0u64;
            for file in files {
                let p = probe(&ffprobe, file).await?;
                chapter_ms += p.duration_ms;
                inputs.push(ResolvedInput {
                    path: file.clone(),
                    keep_duration_ms: p.duration_ms,
                    probe: p,
                    trim_start_ms: 0,
                    is_trimmed: false,
                });
            }
            chapters.push(ResolvedChapter {
                duration_ms: chapter_ms,
                srt_start_ms: part.srt_start_ms,
                srt_end_ms: part.srt_end_ms,
            });
        } else {
            let p = probe(&ffprobe, &part.video).await?;
            let full_ms = p.duration_ms;
            let legacy_mismatch = part
                .expected_untrimmed_ms
                .is_some_and(|exp| full_ms.abs_diff(exp) > 1_500);
            if legacy_mismatch {
                tracing::warn!(
                    video = %part.video.display(),
                    actual_ms = full_ms,
                    expected_ms = part.expected_untrimmed_ms.unwrap_or_default(),
                    "Skipping legacy intro/outro trim because video duration does not match timeline.json"
                );
                inputs.push(ResolvedInput {
                    path: part.video.clone(),
                    keep_duration_ms: full_ms,
                    probe: p,
                    trim_start_ms: 0,
                    is_trimmed: false,
                });
                chapters.push(ResolvedChapter {
                    duration_ms: full_ms,
                    srt_start_ms: 0,
                    srt_end_ms: None,
                });
            } else if (part.trim_start_ms > 0 || part.trim_end_ms > 0)
                && part.trim_start_ms + part.trim_end_ms + 100 < full_ms
            {
                let keep_duration_ms = full_ms - part.trim_start_ms - part.trim_end_ms;
                inputs.push(ResolvedInput {
                    path: part.video.clone(),
                    keep_duration_ms,
                    probe: p,
                    trim_start_ms: part.trim_start_ms,
                    is_trimmed: true,
                });
                chapters.push(ResolvedChapter {
                    duration_ms: keep_duration_ms,
                    srt_start_ms: part.srt_start_ms,
                    srt_end_ms: part.srt_end_ms,
                });
            } else {
                inputs.push(ResolvedInput {
                    path: part.video.clone(),
                    keep_duration_ms: full_ms,
                    probe: p,
                    trim_start_ms: 0,
                    is_trimmed: false,
                });
                chapters.push(ResolvedChapter {
                    duration_ms: full_ms,
                    srt_start_ms: 0,
                    srt_end_ms: None,
                });
            }
        }
    }

    let temporary = output.with_extension("tmp.mp4");
    let list = folder.join("concat.txt");
    let any_trimmed = inputs.iter().any(|i| i.is_trimmed);
    let same_format = inputs
        .iter()
        .all(|i| i.probe.signature == inputs[0].probe.signature);
    let mut args: Vec<String> = ["-y", "-hide_banner", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    if !any_trimmed && same_format {
        let body = inputs
            .iter()
            .map(|i| concat_entry(&i.path, i.keep_duration_ms))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&list, body)?;
        args.extend(["-f", "concat", "-safe", "0", "-i"].map(String::from));
        args.push(list.display().to_string());

        if inputs.len() <= 48 {
            for input in &inputs {
                args.push("-i".into());
                args.push(input.path.display().to_string());
            }
            let filter = if inputs.len() == 1 {
                "[1:a:0]aresample=48000,aformat=channel_layouts=stereo,asetpts=PTS-STARTPTS[aout]".to_string()
            } else {
                let mut f = String::new();
                let mut labels = String::new();
                for j in 0..inputs.len() {
                    let in_idx = j + 1;
                    f.push_str(&format!(
                        "[{in_idx}:a:0]aresample=48000,aformat=channel_layouts=stereo,asetpts=PTS-STARTPTS[a{j}];"
                    ));
                    labels.push_str(&format!("[a{j}]"));
                }
                f.push_str(&format!("{labels}concat=n={}:v=0:a=1[aout]", inputs.len()));
                f
            };
            args.extend([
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
                "256k".into(),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        } else {
            args.extend(
                [
                    "-c:v",
                    "copy",
                    "-af",
                    "aresample=48000:async=1:first_pts=0",
                    "-c:a",
                    "aac",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-b:a",
                    "256k",
                    "-movflags",
                    "+faststart",
                ]
                .map(String::from),
            );
        }
        args.push(temporary.display().to_string());
    } else {
        args.extend(reencode_args(&inputs, &inputs[0].probe, &temporary).await);
    }

    let run_result: Result<()> = async {
        run(&ffmpeg, &args).await?;
        let expected: u64 = chapters.iter().map(|c| c.duration_ms).sum();
        let actual = probe(&ffprobe, &temporary).await?.duration_ms;
        ensure!(
            actual.abs_diff(expected) <= DURATION_TOLERANCE_MS * parts.len() as u64,
            "Video ghép dài {} giây, khác tổng các chương ({} giây).",
            actual / 1000,
            expected / 1000
        );
        Ok(())
    }
    .await;

    if let Err(err) = run_result {
        let _ = std::fs::remove_file(&temporary);
        let _ = std::fs::remove_file(&list);
        return Err(err);
    }

    let subtitles: Vec<(String, u64)> = parts
        .iter()
        .zip(&chapters)
        .map(|(part, ch)| {
            let srt = part.video.with_file_name("subs.srt");
            let raw = std::fs::read_to_string(srt).unwrap_or_default();
            let content = if ch.srt_start_ms > 0 || ch.srt_end_ms.is_some() {
                slice_srt(&raw, ch.srt_start_ms, ch.srt_end_ms)
            } else {
                raw
            };
            (content, ch.duration_ms)
        })
        .collect();
    write_atomic(
        &output.with_extension("srt"),
        merge_srt(&subtitles).as_bytes(),
    )?;
    let markers: Vec<(String, u64)> = parts
        .iter()
        .zip(&chapters)
        .map(|(part, ch)| (part.label.clone(), ch.duration_ms))
        .collect();
    write_atomic(
        &folder.join("chapters.txt"),
        time_markers(&markers).as_bytes(),
    )?;
    std::fs::rename(&temporary, output)?;
    let _ = std::fs::remove_file(list);
    Ok(())
}
