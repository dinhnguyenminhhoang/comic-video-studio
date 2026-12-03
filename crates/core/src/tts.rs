use crate::job::is_transient_error;
use crate::db::{
    SqlitePool, get_chapter_by_id, get_series_by_id, list_characters, list_script_segments,
    slugify, update_script_segment_audio_metadata,
};
use crate::image_ops::resolve_worker_python;
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    AudioMode, CharacterRecord, PipelineStep, Pronunciation, ProviderId, ScriptSegmentRecord,
    TtsBackend, TtsConfig, WorkerEvent, WorkerRequest,
};
use crate::process_group::{HideWindow, ProcessGroup};
use crate::render::resolve_ffmpeg_binaries;
use crate::secrets::{get_provider_api_key, redact_secrets};
use crate::settings::load_settings;
use crate::worker::WorkerClient;
use crate::workspace::{Workspace, sha256_hex, write_atomic};
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use futures_util::stream::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

pub const DEFAULT_VOICE_PREVIEW_SAMPLE: &str = crate::output_labels::DEFAULT_VOICE_PREVIEW_SAMPLE;

/// Deterministic cache hash for a segment's TTS audio (Plan Section 2 Step 8).
pub fn tts_cache_key(text: &str, cfg: &TtsConfig) -> String {
    if cfg.backend == TtsBackend::Local {
        let mut canonical = cfg.clone();
        canonical.voice = normalized_local_voice(&cfg.voice);
        return sha256_hex(
            json!({"version": if is_vieneu_voice(&canonical.voice) { 6 } else { 3 }, "policy": "strict-v1", "text": text.trim(), "config": canonical})
                .to_string()
                .as_bytes(),
        );
    }
    sha256_hex(
        serde_json::json!({"version": if cfg.pitch != 0.0 { 3 } else { 2 }, "text": text.trim(), "config": cfg})
            .to_string()
            .as_bytes(),
    )
}

/// Deterministic cache hash for voice preview clips in `cache/voice_previews/`.
pub fn voice_preview_cache_key(cfg: &TtsConfig, sample_text: Option<&str>) -> String {
    let mut canonical = cfg.clone();
    normalize_default_and_local_voice(&mut canonical);
    let text = sample_text
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_VOICE_PREVIEW_SAMPLE);
    sha256_hex(
        json!({
            "version": 1,
            "backend": canonical.backend,
            "model": canonical.model,
            "voice": canonical.voice,
            "speed": canonical.speed,
            "pitch": canonical.pitch,
            "volume": canonical.volume,
            "instructions": canonical.instructions,
            "text": text,
        })
        .to_string()
        .as_bytes(),
    )
}

pub fn normalized_local_voice(voice: &str) -> String {
    if let Some((engine, preset)) = voice.trim().split_once(':') {
        if engine.eq_ignore_ascii_case("vieneu") {
            return format!("vieneu:{}", preset.trim());
        }
    }
    match voice.trim().to_lowercase().as_str() {
        "" | "default" | "nam" | "namminh" | "vi-vn-namminhneural" => {
            "en-US-AndrewMultilingualNeural".into()
        }
        "nu" | "hoaimy" | "vi-vn-hoaimyneural" => "en-US-AvaMultilingualNeural".into(),
        "vieneu" => "vieneu".into(),
        _ => voice.trim().to_string(),
    }
}

fn is_vieneu_voice(voice: &str) -> bool {
    voice == "vieneu" || voice.starts_with("vieneu:")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalVoiceIdentity {
    engine: String,
    voice: String,
    engine_policy: String,
}

fn expected_local_identity(cfg: &TtsConfig) -> LocalVoiceIdentity {
    let voice = normalized_local_voice(&cfg.voice);
    LocalVoiceIdentity {
        engine: if is_vieneu_voice(&voice) {
            "vieneu_tts"
        } else {
            "edge_tts"
        }
        .into(),
        voice,
        engine_policy: "strict-v1".into(),
    }
}

fn validate_local_identity(data: &serde_json::Value, cfg: &TtsConfig) -> Result<()> {
    let identity: LocalVoiceIdentity = serde_json::from_value(data.clone()).map_err(|_| {
        anyhow!("Worker TTS chưa trả thông tin xác nhận engine/giọng. Hãy cập nhật worker.")
    })?;
    let expected = expected_local_identity(cfg);
    if identity != expected {
        return Err(anyhow!(
            "Worker trả engine/giọng khác lựa chọn: cần {} / {}, nhận {} / {}. Audio này không được lưu cache.",
            expected.engine,
            expected.voice,
            identity.engine,
            identity.voice
        ));
    }
    Ok(())
}

fn local_cache_matches(path: &Path, cfg: &TtsConfig) -> bool {
    std::fs::read(path.with_extension("json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|metadata| validate_local_identity(&metadata, cfg).is_ok())
}

pub async fn list_local_voice_catalog(engine: &str) -> Result<crate::models::LocalVoiceCatalog> {
    anyhow::ensure!(
        ["edge", "vieneu"].contains(&engine),
        "Engine local không hợp lệ."
    );
    let python = resolve_worker_python()?;
    let mut client = WorkerClient::spawn(&python, &["-m", "comic_worker"]).await?;
    let result = client
        .call(WorkerRequest {
            id: uuid::Uuid::new_v4().to_string(),
            method: "tts_list_voices".into(),
            params: json!({"engine": engine}),
        })
        .await;
    let _ = client.shutdown().await;
    match result? {
        WorkerEvent::Result { ok: true, data, .. } => Ok(serde_json::from_value(data)?),
        WorkerEvent::Error { msg, .. } => Err(anyhow!("Không tải được kho giọng: {msg}")),
        other => Err(anyhow!("Worker không trả danh sách giọng: {other:?}")),
    }
}

/// Longest literal match, once only, at word boundaries. Subtitles keep the original text.
pub fn pronunciation_text(
    text: &str,
    rules: &[Pronunciation],
    characters: &[CharacterRecord],
) -> String {
    let mut pairs: Vec<(String, String)> = rules
        .iter()
        .filter(|r| !r.written.trim().is_empty() && !r.spoken.trim().is_empty())
        .map(|r| (r.written.clone(), r.spoken.clone()))
        .collect();
    for c in characters {
        if c.profile.pronunciation.trim().is_empty() {
            continue;
        }
        for name in std::iter::once(&c.name)
            .chain(std::iter::once(&c.profile.vietnamese_name))
            .chain(c.aliases.iter())
        {
            if !name.trim().is_empty() && !pairs.iter().any(|(a, _)| a == name) {
                pairs.push((name.clone(), c.profile.pronunciation.clone()));
            }
        }
    }
    pairs.sort_by_key(|(a, _)| std::cmp::Reverse(a.len()));
    let mut result = String::new();
    let mut pos = 0;
    while pos < text.len() {
        let matched = pairs.iter().find(|(from, _)| {
            text[pos..].starts_with(from)
                && (!from.chars().next().is_some_and(char::is_alphanumeric)
                    || !text[..pos]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric))
                && (!from.chars().next_back().is_some_and(char::is_alphanumeric)
                    || !text[pos + from.len()..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric))
        });
        if let Some((from, to)) = matched {
            result.push_str(to);
            pos += from.len();
        } else {
            let c = text[pos..].chars().next().unwrap();
            result.push(c);
            pos += c.len_utf8();
        }
    }
    result
}

fn emotion_to_english(emotion: &str) -> &str {
    match emotion.trim().to_lowercase().as_str() {
        "trung tính" | "neutral" => "neutral",
        "hồi hộp" | "suspense" | "tense" | "fear" | "sợ" => "suspenseful",
        "giận" | "angry" | "anger" => "angry",
        "buồn" | "sad" | "sadness" => "sad",
        "vui" | "happy" | "joy" => "cheerful",
        "dịu dàng" | "gentle" => "gentle",
        "kinh ngạc" | "surprised" => "surprised",
        _ => emotion.trim(),
    }
}

pub fn delivery_config(base: &TtsConfig, emotion: &str, level: u8) -> TtsConfig {
    let mut cfg = base.clone();
    if !emotion.trim().is_empty() {
        let emotion_en = emotion_to_english(emotion);
        cfg.instructions = format!(
            "{}\nRead in natural, engaging American English with emotion: {}. Intensity: {}/5. Speak only the narration text; never read stage directions.",
            cfg.instructions,
            emotion_en,
            level
        );
    }
    if cfg.backend == TtsBackend::Local && !is_vieneu_voice(&cfg.voice) {
        let emotion = emotion.trim().to_lowercase();
        let (speed, pitch, volume) = match emotion.as_str() {
            "hồi hộp" | "suspense" | "tense" | "fear" | "sợ" => (0.92, -0.4, 0.96),
            "giận" | "angry" | "anger" => (1.07, 0.8, 1.08),
            "buồn" | "sad" | "sadness" => (0.87, -0.8, 0.92),
            "vui" | "happy" | "joy" | "kinh ngạc" | "surprised" => (1.06, 1.0, 1.04),
            "dịu dàng" | "gentle" => (0.93, -0.2, 0.94),
            _ => (1.0, 0.0, 1.0),
        };
        let intensity = level.clamp(1, 5) as f32 / 5.0;
        cfg.speed = (cfg.speed * (1.0 + (speed - 1.0) * intensity)).clamp(0.5, 2.0);
        cfg.pitch = (cfg.pitch + pitch * intensity).clamp(-12.0, 12.0);
        cfg.volume = (cfg.volume * (1.0 + (volume - 1.0) * intensity)).clamp(0.0, 2.0);
    }
    cfg
}

pub fn openai_speech_body(text: &str, cfg: &TtsConfig) -> serde_json::Value {
    let model = if cfg.model.trim().is_empty() {
        "gpt-4o-mini-tts"
    } else {
        &cfg.model
    };
    let mut body = json!({"model": model, "input": text, "voice": cfg.voice, "speed": cfg.speed, "response_format": "wav"});
    if !cfg.instructions.trim().is_empty() && model != "tts-1" && model != "tts-1-hd" {
        body["instructions"] = json!(cfg.instructions);
    }
    body
}

/// Pure-Rust WAV duration reader fallback when `ffprobe` is not installed.
pub fn parse_wav_duration_ms(wav_bytes: &[u8]) -> Option<u64> {
    if wav_bytes.len() < 44 || &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut byte_rate: u32 = 0;
    let mut data_size: u32 = 0;

    while offset + 8 <= wav_bytes.len() {
        let chunk_id = &wav_bytes[offset..offset + 4];
        let chunk_len = u32::from_le_bytes([
            wav_bytes[offset + 4],
            wav_bytes[offset + 5],
            wav_bytes[offset + 6],
            wav_bytes[offset + 7],
        ]);
        let body_start = offset + 8;
        if chunk_id == b"fmt " && body_start + 16 <= wav_bytes.len() {
            byte_rate = u32::from_le_bytes([
                wav_bytes[body_start + 8],
                wav_bytes[body_start + 9],
                wav_bytes[body_start + 10],
                wav_bytes[body_start + 11],
            ]);
        } else if chunk_id == b"data" {
            data_size = chunk_len;
            break;
        }
        let step = (chunk_len as usize) + (chunk_len as usize % 2);
        offset = body_start.saturating_add(step);
    }

    if byte_rate == 0 || data_size == 0 {
        return None;
    }
    Some(((data_size as f64 / byte_rate as f64) * 1000.0).round() as u64)
}

/// Wraps raw 16-bit signed little-endian mono PCM bytes into a standard RIFF WAV container.
fn wrap_pcm16_as_wav(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let bits_per_sample: u16 = 16;
    let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    let block_align = channels * (bits_per_sample / 8);
    let data_len = pcm.len() as u32;
    let riff_len = 36u32.saturating_add(data_len);

    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

fn resolve_openai_tts_url(custom_base: Option<&str>, is_custom: bool) -> String {
    let default_base = if is_custom {
        "https://oxy.portfolio-platform.store/api-proxy"
    } else {
        "https://api.openai.com"
    };
    let base = custom_base
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base);

    if base.ends_with("/audio/speech") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/audio/speech")
    } else {
        format!("{base}/v1/audio/speech")
    }
}

async fn synthesize_openai_tts(
    text: &str,
    cfg: &TtsConfig,
    provider: ProviderId,
    custom_base: Option<&str>,
    custom_provider_id: Option<&str>,
) -> Result<Vec<u8>> {
    let api_key = get_provider_api_key(provider, custom_provider_id)?
        .ok_or_else(|| anyhow!("Chưa lưu API key cho {:?} trong Cài đặt.", provider))?;
    let client = crate::ai::providers::model_http_client()?;

    let url = resolve_openai_tts_url(custom_base, provider == ProviderId::Custom);

    let resp = client
        .post(&url)
        .bearer_auth(&api_key)
        .json(&openai_speech_body(text, cfg))
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let err = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "TTS HTTP {}: {}",
            status.as_u16(),
            redact_secrets(&err.chars().take(300).collect::<String>())
        ));
    }
    Ok(resp.bytes().await?.to_vec())
}

async fn synthesize_gemini_tts(
    text: &str,
    cfg: &TtsConfig,
    custom_base: Option<&str>,
    provider_id: ProviderId,
    custom_provider_id: Option<&str>,
) -> Result<Vec<u8>> {
    let api_key = get_provider_api_key(provider_id, custom_provider_id)?
        .ok_or_else(|| anyhow!("Chưa lưu API key Gemini hoặc Custom Proxy đã chọn trong Cài đặt."))?;
    let client = crate::ai::providers::model_http_client()?;

    let model = if cfg.model.trim().is_empty() {
        "gemini-2.5-flash-preview-tts"
    } else {
        cfg.model.as_str()
    };
    let voice = if cfg.voice.trim().is_empty() {
        "Kore"
    } else {
        cfg.voice.as_str()
    };

    let base = custom_base
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("https://generativelanguage.googleapis.com");
    let url = if base.ends_with(":generateContent") {
        base.to_string()
    } else if base.ends_with("/v1beta") {
        format!("{base}/models/{model}:generateContent")
    } else {
        format!("{base}/v1beta/models/{model}:generateContent")
    };

    let mut part = json!({"text": text});
    let modern_tts = model.starts_with("gemini-3.8");
    if modern_tts {
        part["speech_metadata"] = json!({"style": cfg.instructions});
    } else if !cfg.instructions.trim().is_empty() {
        part["text"] = json!(format!(
            "{}\n\nRead the following text verbatim:\n{}",
            cfg.instructions, text
        ));
    }
    let voice_config = if modern_tts {
        json!({"voice": voice})
    } else {
        json!({"prebuiltVoiceConfig": {"voiceName": voice}})
    };
    let body = json!({
        "contents": [{ "role": "user", "parts": [part] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": voice_config
            }
        }
    });

    let req = if provider_id == ProviderId::Custom {
        client
            .post(&url)
            .bearer_auth(&api_key)
            .header("x-goog-api-key", &api_key)
            .json(&body)
    } else {
        client
            .post(&url)
            .header("x-goog-api-key", &api_key)
            .json(&body)
    };
    let resp = req.send().await?;
    let status = resp.status();
    let txt = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!(
            "Gemini TTS HTTP {}: {}",
            status.as_u16(),
            redact_secrets(&txt.chars().take(300).collect::<String>())
        ));
    }
    let val: serde_json::Value = serde_json::from_str(&txt)?;
    let b64 = val
        .pointer("/candidates/0/content/parts/0/inlineData/data")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("Gemini TTS did not return inlineData audio"))?;
    let raw = base64::engine::general_purpose::STANDARD.decode(b64)?;
    if raw.starts_with(b"RIFF") {
        Ok(raw)
    } else {
        // Gemini audio inlineData defaults to 24 kHz 16-bit mono PCM
        Ok(wrap_pcm16_as_wav(&raw, 24_000, 1))
    }
}

pub(crate) fn tts_resource_kind(cfg: &TtsConfig) -> ResourceKind {
    if cfg.backend == TtsBackend::Local && is_vieneu_voice(&cfg.voice) {
        ResourceKind::Gpu
    } else {
        ResourceKind::Api
    }
}

async fn synthesize_local_worker(engine: &JobEngine, text: &str, cfg: &TtsConfig, out_path: &Path) -> Result<()> {
    let python = resolve_worker_python()?;
    let is_vieneu = is_vieneu_voice(&cfg.voice);
    let (pool_key, max_slots) = if is_vieneu {
        ("vieneu", 1)
    } else {
        ("edge_tts", 4)
    };
    let skip_wav_convert = !is_vieneu && resolve_ffmpeg_binaries().0.is_some();
    let evt = engine.speech_workers
        .call_pooled(&python, &["-m", "comic_worker"], pool_key, max_slots, WorkerRequest {
            id: uuid::Uuid::new_v4().to_string(),
            method: "tts_synthesize".into(),
            params: json!({
                "text": text,
                "out": out_path.display().to_string(),
                "voice": cfg.voice,
                "speed": cfg.speed,
                "pitch": cfg.pitch,
                "volume": cfg.volume,
                "skip_wav_convert": skip_wav_convert,
                "engine_policy": "strict-v1",
            }),
        })
        .await?;
    match evt {
        WorkerEvent::Result { ok: true, data, .. } => validate_local_identity(&data, cfg),
        WorkerEvent::Error { msg, .. } => Err(anyhow!("Local TTS worker error: {msg}")),
        other => Err(anyhow!("Unexpected worker response: {other:?}")),
    }
}

/// Tries per segment for the local engines; the free Edge service often drops single requests.
const LOCAL_TTS_TRIES: u64 = 5;
const LOCAL_TTS_RETRY_STEP_SECS: u64 = 2;

/// Edge answers "no audio" both when it is overloaded and for some requests that then succeed.
fn is_transient_tts_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    is_transient_error(message)
        || ["no audio was received", "không trả về audio hợp lệ", "429"]
            .iter()
            .any(|marker| lower.contains(marker))
}

async fn synthesize_local_oneshot_once(text: &str, cfg: &TtsConfig, out_path: &Path) -> Result<()> {
    let python = resolve_worker_python()?;
    let is_vieneu = is_vieneu_voice(&cfg.voice);
    let skip_wav_convert = !is_vieneu && resolve_ffmpeg_binaries().0.is_some();
    let mut client = WorkerClient::spawn(&python, &["-m", "comic_worker"]).await?;
    let evt = client
        .call(WorkerRequest {
            id: uuid::Uuid::new_v4().to_string(),
            method: "tts_synthesize".into(),
            params: json!({
                "text": text,
                "out": out_path.display().to_string(),
                "voice": cfg.voice,
                "speed": cfg.speed,
                "pitch": cfg.pitch,
                "volume": cfg.volume,
                "skip_wav_convert": skip_wav_convert,
                "engine_policy": "strict-v1",
            }),
        })
        .await;
    let _ = client.shutdown().await;
    match evt? {
        WorkerEvent::Result { ok: true, data, .. } => validate_local_identity(&data, cfg),
        WorkerEvent::Error { msg, .. } => Err(anyhow!("Local TTS worker error: {msg}")),
        other => Err(anyhow!("Unexpected worker response: {other:?}")),
    }
}

async fn synthesize_local_oneshot(text: &str, cfg: &TtsConfig, out_path: &Path) -> Result<()> {
    let mut attempt = 1;
    loop {
        match synthesize_local_oneshot_once(text, cfg, out_path).await {
            Err(error)
                if attempt < LOCAL_TTS_TRIES && is_transient_tts_error(&format!("{error:#}")) =>
            {
                tracing::warn!("Preview speech attempt {attempt} failed, retrying: {error:#}");
                let wait = attempt * LOCAL_TTS_RETRY_STEP_SECS;
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                attempt += 1;
            }
            result => return result,
        }
    }
}

async fn synthesize_local_with_retry(engine: &JobEngine, text: &str, cfg: &TtsConfig, out_path: &Path) -> Result<()> {
    let mut attempt = 1;
    loop {
        match synthesize_local_worker(engine, text, cfg, out_path).await {
            Err(error)
                if attempt < LOCAL_TTS_TRIES && is_transient_tts_error(&format!("{error:#}")) =>
            {
                tracing::warn!("Speech attempt {attempt} failed, retrying: {error:#}");
                let wait = attempt * LOCAL_TTS_RETRY_STEP_SECS;
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                attempt += 1;
            }
            result => return result,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FfmpegAudioCapabilities {
    pub has_rubberband: bool,
    pub has_soxr: bool,
}

pub(crate) fn detect_ffmpeg_audio_capabilities(ffmpeg: &Path) -> FfmpegAudioCapabilities {
    static CAPS_CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, FfmpegAudioCapabilities>>,
    > = std::sync::OnceLock::new();

    let key = ffmpeg.to_path_buf();
    if let Some(cached) = CAPS_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .get(&key)
        .copied()
    {
        return cached;
    }

    let has_rubberband = std::process::Command::new(ffmpeg)
        .hide_window()
        .args(["-hide_banner", "-filters"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|line| line.contains(" rubberband "))
        });

    let has_soxr = std::process::Command::new(ffmpeg)
        .hide_window()
        .args(["-hide_banner", "-buildconf"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("--enable-libsoxr"));

    let caps = FfmpegAudioCapabilities {
        has_rubberband,
        has_soxr,
    };
    CAPS_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(key, caps);
    caps
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LoudnessMeasurement {
    pub input_i: Option<f64>,
    pub input_tp: Option<f64>,
    pub mean_volume: Option<f64>,
    pub max_volume: Option<f64>,
}

fn parse_volumedetect_db(stderr: &str, key: &str) -> Option<f64> {
    let line = stderr.lines().rfind(|l| l.contains(key))?;
    let after = line.split(key).nth(1)?.trim();
    let num_str = after.split_whitespace().next()?;
    let val = num_str.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

pub(crate) fn parse_loudness_measurement(stderr: &str) -> Option<LoudnessMeasurement> {
    let mut input_i = None;
    let mut input_tp = None;

    if let Some(end) = stderr.rfind('}') {
        if let Some(start) = stderr[..end].rfind('{') {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&stderr[start..=end]) {
                let finite_num = |k: &str| -> Option<f64> {
                    let parsed = val.get(k)?.as_str()?.trim().parse::<f64>().ok()?;
                    parsed.is_finite().then_some(parsed)
                };
                if let Some(i) = finite_num("input_i").filter(|&v| v > -60.0) {
                    input_i = Some(i);
                }
                input_tp = finite_num("input_tp");
            }
        }
    }

    let mean_volume = parse_volumedetect_db(stderr, "mean_volume:");
    let max_volume = parse_volumedetect_db(stderr, "max_volume:");

    if input_i.is_none() && input_tp.is_none() && mean_volume.is_none() && max_volume.is_none() {
        return None;
    }

    Some(LoudnessMeasurement {
        input_i,
        input_tp,
        mean_volume,
        max_volume,
    })
}

pub(crate) fn build_ffmpeg_audio_pre_filter_with_caps(
    cfg: &TtsConfig,
    caps: FfmpegAudioCapabilities,
) -> String {
    let local_vieneu = cfg.backend == TtsBackend::Local && is_vieneu_voice(&cfg.voice);
    let mut filter = if caps.has_soxr {
        "aresample=48000:resampler=soxr:precision=28,highpass=f=60".to_string()
    } else {
        "aresample=48000,highpass=f=60".to_string()
    };

    if cfg.backend != TtsBackend::Local || local_vieneu {
        let has_pitch = cfg.pitch.abs() > 1e-4;
        let pitch_ratio = 2.0_f32.powf(cfg.pitch / 12.0);
        let tempo = if cfg.backend == TtsBackend::Gemini || local_vieneu {
            cfg.speed
        } else {
            1.0
        };
        let has_tempo = (tempo - 1.0).abs() > 0.005;

        if caps.has_rubberband && (has_pitch || has_tempo) {
            filter.push_str(&format!(
                ",rubberband=tempo={tempo:.5}:pitch={pitch_ratio:.6}:formant=preserved:transients=crisp:window=short:pitchq=quality"
            ));
        } else {
            if has_pitch {
                filter.push_str(&format!(",asetrate=48000*{pitch_ratio},aresample=48000"));
            }
            let mut effective_tempo = if has_pitch { 1.0 / pitch_ratio } else { 1.0 };
            if cfg.backend == TtsBackend::Gemini || local_vieneu {
                effective_tempo *= cfg.speed;
            }
            if (effective_tempo - 1.0).abs() > 0.005 {
                while effective_tempo > 2.0 {
                    filter.push_str(",atempo=2.0");
                    effective_tempo /= 2.0;
                }
                while effective_tempo < 0.5 {
                    filter.push_str(",atempo=0.5");
                    effective_tempo /= 0.5;
                }
                filter.push_str(&format!(",atempo={effective_tempo}"));
            }
        }
    }

    filter
}

/// Builds the Mastering v3 FFmpeg audio filter graph:
/// High-precision 48 kHz + rumble highpass + formant-preserving rubberband -> strict linear gain -> lookahead limiter (-1.0 dBFS).
pub(crate) fn build_ffmpeg_master_filter(
    cfg: &TtsConfig,
    caps: FfmpegAudioCapabilities,
    measurement: Option<&LoudnessMeasurement>,
) -> String {
    let mut filter = build_ffmpeg_audio_pre_filter_with_caps(cfg, caps);

    let base_gain_db = if let Some(m) = measurement {
        if let Some(i) = m.input_i {
            (-16.0 - i).clamp(-12.0, 10.0)
        } else if let Some(mean) = m.mean_volume {
            (-19.0 - mean).clamp(-12.0, 10.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    if cfg.volume <= 0.0001 {
        filter.push_str(",volume=0");
    } else {
        let total_gain_db =
            (base_gain_db + 20.0 * (cfg.volume as f64).log10()).clamp(-24.0, 16.0);
        filter.push_str(&format!(
            ",volume={total_gain_db:.2}dB,alimiter=limit=0.891:attack=5:release=60:level=disabled:latency=enabled"
        ));
    }

    filter
}

/// Pure-Rust speech-preserving edge trimmer and micro-fader for 16-bit PCM WAVs.
/// Uses a -52 dBFS RMS threshold with 50 ms pre-pad / 80 ms post-pad and smooth half-cosine fades
/// so soft Vietnamese onset consonants and trailing tones are never cut off.
pub(crate) fn trim_and_fade_pcm16_wav(wav_bytes: &[u8]) -> Result<Vec<u8>> {
    if wav_bytes.len() < 44 || &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        anyhow::bail!("Audio WAV không hợp lệ.");
    }
    let mut sample_rate: u32 = 0;
    let mut channels: u16 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut audio_fmt: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    let mut offset = 12usize;
    while offset + 8 <= wav_bytes.len() {
        let chunk_id = &wav_bytes[offset..offset + 4];
        let chunk_len = u32::from_le_bytes([
            wav_bytes[offset + 4],
            wav_bytes[offset + 5],
            wav_bytes[offset + 6],
            wav_bytes[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        let Some(body_end) = body_start.checked_add(chunk_len) else {
            break;
        };
        if body_end > wav_bytes.len() {
            break;
        }
        if chunk_id == b"fmt " && chunk_len >= 16 {
            let b = &wav_bytes[body_start..body_end];
            audio_fmt = u16::from_le_bytes([b[0], b[1]]);
            channels = u16::from_le_bytes([b[2], b[3]]);
            sample_rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            bits_per_sample = u16::from_le_bytes([b[14], b[15]]);
        } else if chunk_id == b"data" {
            data_slice = Some(&wav_bytes[body_start..body_end]);
            break;
        }
        offset = body_end.saturating_add(chunk_len & 1);
    }

    let data = data_slice.ok_or_else(|| anyhow!("Audio WAV thiếu dữ liệu PCM."))?;
    if audio_fmt != 1 || bits_per_sample != 16 || channels == 0 || sample_rate == 0 {
        anyhow::bail!("Audio WAV không phải định dạng PCM 16-bit hợp lệ.");
    }

    let ch = channels as usize;
    let block_align = ch * 2;
    let total_frames = data.len() / block_align;
    if total_frames == 0 {
        anyhow::bail!("Audio WAV rỗng (0 mẫu).");
    }

    let mut samples: Vec<i16> = data[..total_frames * block_align]
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();

    let win_frames = ((sample_rate as usize) / 100).max(1);
    let n_wins = total_frames / win_frames;
    let thresh_rms = 0.002512_f64; // -52.0 dBFS

    let mut first_active: Option<usize> = None;
    let mut last_active: Option<usize> = None;
    for w in 0..n_wins {
        let f_start = w * win_frames;
        let f_end = f_start + win_frames;
        let mut sum_sq = 0.0_f64;
        for f in f_start..f_end {
            for c in 0..ch {
                let s = samples[f * ch + c] as f64 / 32768.0;
                sum_sq += s * s;
            }
        }
        let rms = (sum_sq / (win_frames * ch) as f64).sqrt();
        if rms >= thresh_rms {
            if first_active.is_none() {
                first_active = Some(w);
            }
            last_active = Some(w);
        }
    }

    let min_keep_frames = ((sample_rate as usize) / 4).max(1); // 250 ms
    let (start_frame, end_frame) =
        if let (Some(fa), Some(la)) = (first_active, last_active) && total_frames > min_keep_frames {
            let pre_pad = ((sample_rate as usize) * 50) / 1000;
            let post_pad = ((sample_rate as usize) * 80) / 1000;
            let mut s = (fa * win_frames).saturating_sub(pre_pad);
            let mut e = ((la + 1) * win_frames + post_pad).min(total_frames);
            if e.saturating_sub(s) < min_keep_frames {
                let deficit = min_keep_frames - e.saturating_sub(s);
                let add_before = (deficit / 2).min(s);
                s -= add_before;
                e = (e + (deficit - add_before)).min(total_frames);
                if e.saturating_sub(s) < min_keep_frames {
                    s = e.saturating_sub(min_keep_frames);
                }
            }
            (s, e)
        } else {
            (0, total_frames)
        };

    let kept = &mut samples[start_frame * ch..end_frame * ch];
    let kept_frames = end_frame - start_frame;
    let fade_in_frames = (((sample_rate as usize) * 12) / 1000).min(kept_frames / 4);
    let fade_out_frames = (((sample_rate as usize) * 18) / 1000).min(kept_frames / 4);

    if fade_in_frames > 0 {
        for f in 0..fade_in_frames {
            let t = (f as f64 + 0.5) / fade_in_frames as f64;
            let gain = 0.5 * (1.0 - (std::f64::consts::PI * t).cos());
            for c in 0..ch {
                kept[f * ch + c] = (kept[f * ch + c] as f64 * gain).round() as i16;
            }
        }
    }
    if fade_out_frames > 0 {
        for f in 0..fade_out_frames {
            let t = (f as f64 + 0.5) / fade_out_frames as f64;
            let gain = 0.5 * (1.0 + (std::f64::consts::PI * t).cos());
            let frame_idx = kept_frames - fade_out_frames + f;
            for c in 0..ch {
                kept[frame_idx * ch + c] =
                    (kept[frame_idx * ch + c] as f64 * gain).round() as i16;
            }
        }
    }

    let mut pcm_bytes = Vec::with_capacity(kept.len() * 2);
    for &s in kept.iter() {
        pcm_bytes.extend_from_slice(&s.to_le_bytes());
    }
    Ok(wrap_pcm16_as_wav(&pcm_bytes, sample_rate, channels))
}

/// Post-processes raw audio with FFmpeg Mastering v3:
/// 48 kHz soxr + 60 Hz highpass + formant-preserving rubberband -> 2-pass linear gain + -1.0 dBFS lookahead limiter -> Rust -52 dBFS speech-preserving edge trim & cosine fade.
/// If FFmpeg is not yet installed on the machine, copies the raw WAV cleanly as-is.
async fn postprocess_wav_with_ffmpeg(
    raw_wav: &Path,
    final_wav: &Path,
    cfg: &TtsConfig,
) -> Result<()> {
    let local_vieneu = cfg.backend == TtsBackend::Local && is_vieneu_voice(&cfg.voice);
    let (ffmpeg_opt, _) = resolve_ffmpeg_binaries();
    let Some(ffmpeg) = ffmpeg_opt else {
        if (cfg.backend != TtsBackend::Local || local_vieneu)
            && (cfg.pitch != 0.0
                || cfg.volume != 1.0
                || ((cfg.backend == TtsBackend::Gemini || local_vieneu) && cfg.speed != 1.0))
        {
            return Err(anyhow!(
                "Cần FFmpeg để áp dụng tốc độ/cao độ/âm lượng đã chọn."
            ));
        }
        let bytes = std::fs::read(raw_wav)?;
        write_atomic(final_wav, &bytes)?;
        return Ok(());
    };

    let caps = detect_ffmpeg_audio_capabilities(&ffmpeg);
    let tmp_out = final_wav.with_extension("tmp.wav");
    if let Some(parent) = tmp_out.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Pass 1: measure true integrated loudness + volumedetect fallback (handles < 1s clips cleanly).
    let pre_filter = build_ffmpeg_audio_pre_filter_with_caps(cfg, caps);
    let measure_filter = format!(
        "{pre_filter},volumedetect,loudnorm=I=-16:TP=-1.5:LRA=11:print_format=json"
    );
    let mut measure_cmd = Command::new(&ffmpeg);
    measure_cmd.hide_window();
    measure_cmd
        .args(["-y", "-hide_banner", "-nostats", "-i"])
        .arg(raw_wav)
        .args(["-af", &measure_filter, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let measurement = match measure_cmd.spawn() {
        Ok(child) => {
            let _pg = ProcessGroup::new().ok().inspect(|pg| {
                if let Some(pid) = child.id() {
                    let _ = pg.assign_pid(pid);
                }
            });
            child
                .wait_with_output()
                .await
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| parse_loudness_measurement(&String::from_utf8_lossy(&o.stderr)))
        }
        Err(_) => None,
    };

    let filter = build_ffmpeg_master_filter(cfg, caps, measurement.as_ref());
    let mut cmd = Command::new(&ffmpeg);
    cmd.hide_window();
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(raw_wav)
        .args([
            "-af",
            &filter,
            "-ar",
            "48000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(&tmp_out)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let child = cmd
        .spawn()
        .context("Failed to spawn FFmpeg for audio post-processing")?;
    let _pg = ProcessGroup::new().ok().inspect(|pg| {
        if let Some(pid) = child.id() {
            let _ = pg.assign_pid(pid);
        }
    });
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp_out);
        return Err(anyhow!(
            "Xử lý audio thất bại: {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(300)
                .collect::<String>()
        ));
    }

    let raw_processed = std::fs::read(&tmp_out)?;
    let _ = std::fs::remove_file(&tmp_out);
    let trimmed = trim_and_fade_pcm16_wav(&raw_processed)?;
    write_atomic(final_wav, &trimmed)?;
    Ok(())
}

/// Probes exact audio duration in milliseconds via pure-Rust WAV header parsing first,
/// falling back to `ffprobe` for non-WAV formats.
pub async fn probe_audio_duration_ms(audio_path: &Path) -> Result<u64> {
    if let Ok(bytes) = std::fs::read(audio_path) {
        if let Some(ms) = parse_wav_duration_ms(&bytes) {
            return Ok(ms);
        }
    }

    let (_, ffprobe_opt) = resolve_ffmpeg_binaries();
    if let Some(ffprobe) = ffprobe_opt {
        if let Ok(output) = Command::new(&ffprobe)
            .hide_window()
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(audio_path)
            .output()
            .await
        {
            if output.status.success() {
                let s = String::from_utf8_lossy(&output.stdout);
                if let Ok(secs) = s.trim().parse::<f64>() {
                    if secs > 0.0 {
                        return Ok((secs * 1000.0).round() as u64);
                    }
                }
            }
        }
    }

    Err(anyhow!(
        "Could not determine audio duration for {}",
        audio_path.display()
    ))
}

/// Synthesizes audio for a single script segment with hash-based caching + loudnorm post-processing.
fn normalize_default_and_local_voice(voice_cfg: &mut TtsConfig) {
    if voice_cfg.voice.trim().is_empty() {
        voice_cfg.voice = match voice_cfg.backend {
            TtsBackend::Local => "en-US-AndrewMultilingualNeural",
            TtsBackend::Gemini => "Charon",
            _ => "onyx",
        }
        .into();
    }
    if voice_cfg.backend == TtsBackend::Local {
        voice_cfg.voice = normalized_local_voice(&voice_cfg.voice);
    }
}

struct ResolvedTtsConnection {
    connection_json: serde_json::Value,
    custom_base: Option<String>,
    custom_provider_id: Option<String>,
    gemini_direct: bool,
}

fn resolve_tts_connection(
    settings: &crate::models::AppSettings,
    backend: TtsBackend,
) -> Result<ResolvedTtsConnection> {
    let gemini_direct =
        backend == TtsBackend::Gemini && get_provider_api_key(ProviderId::Gemini, None)?.is_some();
    let connection = match backend {
        TtsBackend::Local => None,
        TtsBackend::OpenAi => Some(settings.provider_connection(ProviderId::OpenAi, None)?),
        TtsBackend::Gemini if gemini_direct => {
            Some(settings.provider_connection(ProviderId::Gemini, None)?)
        }
        TtsBackend::Custom | TtsBackend::Gemini => {
            let custom_id = settings
                .task_profiles
                .get("tts")
                .filter(|p| p.provider == ProviderId::Custom)
                .and_then(|p| p.custom_provider_id.as_deref());
            Some(settings.provider_connection(ProviderId::Custom, custom_id)?)
        }
    };
    let custom_base = connection.as_ref().and_then(|c| c.base_url).map(String::from);
    let custom_provider_id = connection
        .as_ref()
        .and_then(|c| c.custom_provider_id)
        .map(String::from);
    let connection_json = serde_json::to_value(&connection)?;
    Ok(ResolvedTtsConnection {
        connection_json,
        custom_base,
        custom_provider_id,
        gemini_direct,
    })
}

async fn ensure_cached_tts_wav(
    engine: &JobEngine,
    text: &str,
    cfg: &TtsConfig,
    cached: &Path,
    custom_base: Option<&str>,
    custom_provider_id: Option<&str>,
    gemini_direct: bool,
) -> std::result::Result<(), JobError> {
    if !cached.exists() || (cfg.backend == TtsBackend::Local && !local_cache_matches(cached, cfg)) {
        let raw_tmp = cached.with_extension("raw.wav");
        match cfg.backend {
            TtsBackend::OpenAi | TtsBackend::Custom => {
                let pid = if cfg.backend == TtsBackend::Custom {
                    ProviderId::Custom
                } else {
                    ProviderId::OpenAi
                };
                let bytes = synthesize_openai_tts(
                    text,
                    cfg,
                    pid,
                    custom_base,
                    custom_provider_id,
                )
                .await
                .map_err(|e| {
                    let msg = e.to_string();
                    if is_transient_error(&msg) {
                        JobError::Retryable {
                            message: msg,
                            retry_after_secs: None,
                        }
                    } else {
                        JobError::Permanent(msg)
                    }
                })?;
                write_atomic(&raw_tmp, &bytes).map_err(|e| JobError::Permanent(e.to_string()))?;
            }
            TtsBackend::Gemini => {
                let bytes = synthesize_gemini_tts(
                    text,
                    cfg,
                    custom_base,
                    if gemini_direct {
                        ProviderId::Gemini
                    } else {
                        ProviderId::Custom
                    },
                    custom_provider_id,
                )
                .await
                .map_err(|e| {
                    let msg = e.to_string();
                    if is_transient_error(&msg) {
                        JobError::Retryable {
                            message: msg,
                            retry_after_secs: None,
                        }
                    } else {
                        JobError::Permanent(msg)
                    }
                })?;
                write_atomic(&raw_tmp, &bytes).map_err(|e| JobError::Permanent(e.to_string()))?;
            }
            TtsBackend::Local => {
                synthesize_local_with_retry(engine, text, cfg, &raw_tmp)
                    .await
                    .map_err(|e| JobError::Permanent(e.to_string()))?;
            }
        }

        postprocess_wav_with_ffmpeg(&raw_tmp, cached, cfg)
            .await
            .map_err(|e| JobError::Permanent(e.to_string()))?;
        if cfg.backend == TtsBackend::Local {
            let metadata = serde_json::to_vec(&expected_local_identity(cfg))
                .map_err(|e| JobError::Permanent(e.to_string()))?;
            write_atomic(&cached.with_extension("json"), &metadata)
                .map_err(|e| JobError::Permanent(e.to_string()))?;
        }
        let _ = std::fs::remove_file(&raw_tmp);
    }
    Ok(())
}

/// Synthesizes a short cached preview WAV for the given TTS settings and returns its path.
pub async fn preview_tts_voice(
    pool: &SqlitePool,
    ws: &Workspace,
    cfg: &TtsConfig,
    sample_text: Option<&str>,
) -> Result<String> {
    crate::project::validate_tts(cfg)?;
    let mut voice_cfg = cfg.clone();
    normalize_default_and_local_voice(&mut voice_cfg);
    crate::project::validate_tts(&voice_cfg)?;

    let text = sample_text
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_VOICE_PREVIEW_SAMPLE);
    let key = voice_preview_cache_key(&voice_cfg, Some(text));
    let preview_dir = ws.cache_dir().join("voice_previews");
    std::fs::create_dir_all(&preview_dir)?;
    let cached = preview_dir.join(format!("{key}.wav"));

    if cached.is_file()
        && (voice_cfg.backend != TtsBackend::Local || local_cache_matches(&cached, &voice_cfg))
    {
        return Ok(cached.display().to_string());
    }

    let settings = load_settings(pool).await?;
    let conn = resolve_tts_connection(&settings, voice_cfg.backend)?;
    let raw_tmp = cached.with_extension("raw.wav");

    let synth_res: Result<()> = match voice_cfg.backend {
        TtsBackend::OpenAi | TtsBackend::Custom => {
            let pid = if voice_cfg.backend == TtsBackend::Custom {
                ProviderId::Custom
            } else {
                ProviderId::OpenAi
            };
            let bytes = synthesize_openai_tts(
                text,
                &voice_cfg,
                pid,
                conn.custom_base.as_deref(),
                conn.custom_provider_id.as_deref(),
            )
            .await?;
            write_atomic(&raw_tmp, &bytes)
        }
        TtsBackend::Gemini => {
            let pid = if conn.gemini_direct {
                ProviderId::Gemini
            } else {
                ProviderId::Custom
            };
            let bytes = synthesize_gemini_tts(
                text,
                &voice_cfg,
                conn.custom_base.as_deref(),
                pid,
                conn.custom_provider_id.as_deref(),
            )
            .await?;
            write_atomic(&raw_tmp, &bytes)
        }
        TtsBackend::Local => synthesize_local_oneshot(text, &voice_cfg, &raw_tmp).await,
    };

    if let Err(err) = synth_res {
        let _ = std::fs::remove_file(&raw_tmp);
        return Err(err);
    }

    if let Err(err) = postprocess_wav_with_ffmpeg(&raw_tmp, &cached, &voice_cfg).await {
        let _ = std::fs::remove_file(&raw_tmp);
        return Err(err);
    }
    if voice_cfg.backend == TtsBackend::Local {
        let metadata = serde_json::to_vec(&expected_local_identity(&voice_cfg))?;
        write_atomic(&cached.with_extension("json"), &metadata)?;
    }
    let _ = std::fs::remove_file(&raw_tmp);
    Ok(cached.display().to_string())
}

pub async fn synthesize_segment_tts(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    segment_id: &str,
    cfg: &TtsConfig,
) -> Result<ScriptSegmentRecord> {
    let requested_config = cfg.clone();
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;
    let segments = list_script_segments(pool, chapter_id).await?;
    let seg = segments
        .into_iter()
        .find(|s| s.id == segment_id)
        .ok_or_else(|| anyhow!("Script segment not found: {segment_id}"))?;

    let mode = chapter.audio_mode.unwrap_or(series.audio_mode);
    if chapter.story_revision != chapter.script_story_revision {
        return Err(anyhow!(
            "Phần nội dung giữ/bỏ đã thay đổi. Hãy tạo lại kịch bản trước khi tạo giọng đọc."
        ));
    }
    if mode != chapter.script_audio_mode {
        return Err(anyhow!(
            "Chế độ audio đã đổi. Hãy tạo lại kịch bản trước khi tạo TTS."
        ));
    }
    crate::project::validate_tts(cfg)?;
    let characters = list_characters(pool, &series.id).await?;
    let mut voice_cfg = cfg.clone();
    if mode == AudioMode::Dubbing {
        if let Some(voice) = characters
            .iter()
            .find(|c| Some(&c.id) == seg.speaker_id.as_ref())
            .and_then(|c| c.profile.voice.as_ref())
            .filter(|v| v.backend.is_none_or(|backend| backend == cfg.backend))
        {
            if !voice.voice.trim().is_empty() {
                voice_cfg.voice = voice.voice.clone();
            }
            voice_cfg.speed = voice.speed;
            voice_cfg.pitch = voice.pitch;
        }
    }
    normalize_default_and_local_voice(&mut voice_cfg);
    let cfg = delivery_config(
        &voice_cfg,
        &seg.emotion,
        series.project_settings.emotion_level,
    );
    crate::project::validate_tts(&cfg)?;
    let spoken_text = pronunciation_text(
        &seg.text,
        &crate::language::spoken_rules(
            &series.project_settings.language,
            &series.project_settings.pronunciations,
            &characters,
        ),
        &characters,
    );

    if seg.text.trim().is_empty() {
        return Err(anyhow!(
            "Đoạn #{} đang trống, không thể tạo TTS.",
            seg.idx + 1
        ));
    }

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let cache_dir = ws.cache_dir().join("tts");
    std::fs::create_dir_all(&cache_dir)?;

    let settings = load_settings(pool).await?;
    let ResolvedTtsConnection {
        connection_json,
        custom_base,
        custom_provider_id,
        gemini_direct,
    } = resolve_tts_connection(&settings, cfg.backend)?;
    let key = sha256_hex(
        json!({
            "tts": tts_cache_key(&spoken_text, &cfg), "mastering": "studio_v3_clean",
            "audio_mode": mode, "speaker": seg.speaker_id,
            "emotion": seg.emotion, "pronunciations": series.project_settings.pronunciations,
            "provider_connection": connection_json,
            "gemini_direct": gemini_direct,
        })
        .to_string()
        .as_bytes(),
    );
    let cached_wav = cache_dir.join(format!("{key}.wav"));
    let _cache_writer = engine.lock_cache(&format!("tts:{key}")).await?;
    // The segment ID keeps files distinct when segments are renumbered.
    let final_wav = chapter_dir.join("audio").join(format!(
        "seg_{:04}_{}_{}.wav",
        seg.idx + 1,
        seg.id.get(..8).unwrap_or(&seg.id),
        &key[..12]
    ));

    let resource = tts_resource_kind(&cfg);

    let job_id = engine
        .enqueue_job(chapter_id, PipelineStep::Tts, &seg.id, &key)
        .await?;

    let text = spoken_text;
    let cfg_clone = cfg.clone();
    let cached_clone = cached_wav.clone();
    let final_clone = final_wav.clone();
    let custom_base_clone = custom_base.clone();
    let custom_provider_id_clone = custom_provider_id.clone();

    let _ = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::Tts,
            &seg.id,
            resource,
            move |_token| {
                let text = text.clone();
                let cfg = cfg_clone.clone();
                let cached = cached_clone.clone();
                let final_out = final_clone.clone();
                let custom_base = custom_base_clone.clone();
                let custom_provider_id = custom_provider_id_clone.clone();
                async move {
                    ensure_cached_tts_wav(
                        engine,
                        &text,
                        &cfg,
                        &cached,
                        custom_base.as_deref(),
                        custom_provider_id.as_deref(),
                        gemini_direct,
                    )
                    .await?;

                    let bytes =
                        std::fs::read(&cached).map_err(|e| JobError::Permanent(e.to_string()))?;
                    write_atomic(&final_out, &bytes)
                        .map_err(|e| JobError::Permanent(e.to_string()))?;

                    Ok(final_out.display().to_string())
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let duration_ms = probe_audio_duration_ms(&final_wav).await?;
    let rel = final_wav
        .strip_prefix(ws.root())
        .unwrap_or(&final_wav)
        .to_string_lossy()
        .replace('\\', "/");
    let audio_engine_name = if cfg.backend == TtsBackend::Local {
        expected_local_identity(&cfg).engine
    } else {
        cfg.backend.as_str().into()
    };
    let updated = update_script_segment_audio_metadata(
        pool,
        &seg.id,
        &rel,
        duration_ms as i64,
        Some(&audio_engine_name),
        Some(&cfg.voice),
        Some(&requested_config),
    )
    .await?;
    let _ = engine
        .mark_downstream_stale(chapter_id, PipelineStep::Tts)
        .await;
    Ok(updated)
}

/// Synthesizes or reuses cached TTS audio for an intro/outro video card using the series voice config.
pub async fn synthesize_card_tts(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    card_key: &str,
    raw_text: &str,
) -> Result<(PathBuf, u64)> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Lời thoại {card_key} đang trống."));
    }
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chapter not found: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Series not found: {}", chapter.series_id))?;

    let mut voice_cfg = series.project_settings.tts.clone();
    crate::project::validate_tts(&voice_cfg)?;
    normalize_default_and_local_voice(&mut voice_cfg);
    let cfg = delivery_config(
        &voice_cfg,
        "neutral",
        series.project_settings.emotion_level,
    );
    crate::project::validate_tts(&cfg)?;

    let characters = list_characters(pool, &series.id).await?;
    let spoken_text = pronunciation_text(
        trimmed,
        &crate::language::spoken_rules(
            &series.project_settings.language,
            &series.project_settings.pronunciations,
            &characters,
        ),
        &characters,
    );

    let chapter_dir = ws.ensure_chapter_dirs(&series.slug, &slugify(&chapter.number))?;
    let cache_dir = ws.cache_dir().join("tts");
    std::fs::create_dir_all(&cache_dir)?;

    let settings = load_settings(pool).await?;
    let ResolvedTtsConnection {
        connection_json,
        custom_base,
        custom_provider_id,
        gemini_direct,
    } = resolve_tts_connection(&settings, cfg.backend)?;

    let key = sha256_hex(
        json!({
            "tts": tts_cache_key(&spoken_text, &cfg),
            "mastering": "studio_v3_clean",
            "card": true,
            "speaker": Option::<String>::None,
            "emotion": "neutral",
            "pronunciations": series.project_settings.pronunciations,
            "provider_connection": connection_json,
            "gemini_direct": gemini_direct,
        })
        .to_string()
        .as_bytes(),
    );
    let cached_wav = cache_dir.join(format!("{key}.wav"));
    let _cache_writer = engine.lock_cache(&format!("tts:{key}")).await?;
    let final_wav = chapter_dir
        .join("audio")
        .join(format!("card_{card_key}_{}.wav", &key[..12]));

    let resource = tts_resource_kind(&cfg);
    let item_key = format!("card_{card_key}");
    let job_id = engine
        .enqueue_job(chapter_id, PipelineStep::Tts, &item_key, &key)
        .await?;

    let text = spoken_text;
    let cfg_clone = cfg.clone();
    let cached_clone = cached_wav.clone();
    let final_clone = final_wav.clone();
    let custom_base_clone = custom_base.clone();
    let custom_provider_id_clone = custom_provider_id.clone();

    let _ = engine
        .execute_job(
            &job_id,
            chapter_id,
            PipelineStep::Tts,
            &item_key,
            resource,
            move |_token| {
                let text = text.clone();
                let cfg = cfg_clone.clone();
                let cached = cached_clone.clone();
                let final_out = final_clone.clone();
                let custom_base = custom_base_clone.clone();
                let custom_provider_id = custom_provider_id_clone.clone();
                async move {
                    ensure_cached_tts_wav(
                        engine,
                        &text,
                        &cfg,
                        &cached,
                        custom_base.as_deref(),
                        custom_provider_id.as_deref(),
                        gemini_direct,
                    )
                    .await?;

                    let bytes =
                        std::fs::read(&cached).map_err(|e| JobError::Permanent(e.to_string()))?;
                    write_atomic(&final_out, &bytes)
                        .map_err(|e| JobError::Permanent(e.to_string()))?;

                    Ok(final_out.display().to_string())
                }
            },
        )
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    let duration_ms = probe_audio_duration_ms(&final_wav).await?;
    Ok((final_wav, duration_ms))
}

const MAX_FAILURES_IN_A_ROW: usize = 3;

pub async fn synthesize_chapter_tts(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    cfg: &TtsConfig,
) -> Result<Vec<ScriptSegmentRecord>> {
    let segments = list_script_segments(pool, chapter_id).await?;
    if segments.is_empty() {
        return Err(anyhow!("Chương chưa có đoạn kịch bản nào để tạo TTS."));
    }
    let total = segments.len();
    let mut out = Vec::with_capacity(total);
    let mut failed = Vec::new();
    let mut last_error = String::new();
    let mut in_a_row = 0;

    if cfg.backend == TtsBackend::Local {
        for (position, seg) in segments.into_iter().enumerate() {
            match synthesize_segment_tts(pool, ws, engine, chapter_id, &seg.id, cfg).await {
                Ok(updated) => {
                    in_a_row = 0;
                    out.push(updated);
                }
                Err(error) => {
                    failed.push((position + 1).to_string());
                    last_error = error.to_string();
                    in_a_row += 1;
                    // Several in a row means the engine or its setup is broken, not one request.
                    if in_a_row >= MAX_FAILURES_IN_A_ROW {
                        break;
                    }
                }
            }
        }
    } else {
        let mut iter = segments.into_iter().enumerate();
        let mut running = futures_util::stream::FuturesUnordered::new();
        let mut completed = Vec::new();
        loop {
            while running.len() < 4 && in_a_row < MAX_FAILURES_IN_A_ROW {
                let Some((position, seg)) = iter.next() else {
                    break;
                };
                running.push(async move {
                    let res = synthesize_segment_tts(pool, ws, engine, chapter_id, &seg.id, cfg).await;
                    (position, res)
                });
            }
            let Some((position, res)) = running.next().await else {
                break;
            };
            match res {
                Ok(updated) => {
                    in_a_row = 0;
                    completed.push((position, Ok(updated)));
                }
                Err(error) => {
                    in_a_row += 1;
                    completed.push((position, Err(error.to_string())));
                }
            }
        }
        completed.sort_by_key(|(pos, _)| *pos);
        for (position, res) in completed {
            match res {
                Ok(updated) => out.push(updated),
                Err(err) => {
                    failed.push((position + 1).to_string());
                    last_error = err;
                }
            }
        }
    }

    if !failed.is_empty() {
        return Err(anyhow!(
            "Tạo được {}/{total} đoạn (phần xong đã lưu). Lỗi ở đoạn {}: {last_error}\nBấm “Tạo TTS cả chương” lần nữa để làm tiếp phần còn thiếu.",
            out.len(),
            failed.join(", ")
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_wav_duration_accurately() {
        // 1 second of 48 kHz mono 16-bit PCM = 96,000 bytes
        let pcm = vec![0u8; 96_000];
        let wav = wrap_pcm16_as_wav(&pcm, 48_000, 1);
        assert_eq!(parse_wav_duration_ms(&wav), Some(1000));
    }

    #[test]
    fn tts_cache_key_changes_when_voice_or_text_changes() {
        let c1 = TtsConfig::default();
        let mut c2 = c1.clone();
        c2.speed = 1.2;
        assert_ne!(
            tts_cache_key("Xin chào", &c1),
            tts_cache_key("Xin chào", &c2)
        );
        assert_ne!(
            tts_cache_key("Xin chào", &c1),
            tts_cache_key("Tạm biệt", &c1)
        );
    }

    #[test]
    fn local_cache_separates_voices_and_does_not_reuse_legacy_fallback_audio() {
        let male = TtsConfig::default();
        let female = TtsConfig {
            voice: "en-US-AvaMultilingualNeural".into(),
            ..male.clone()
        };
        assert_ne!(
            tts_cache_key("Same sentence", &male),
            tts_cache_key("Same sentence", &female)
        );
        let alias = TtsConfig {
            voice: "nam".into(),
            ..male.clone()
        };
        assert_eq!(
            tts_cache_key("Same sentence", &male),
            tts_cache_key("Same sentence", &alias)
        );
        let legacy = sha256_hex(
            json!({"version":2,"text":"Same sentence","config":male})
                .to_string()
                .as_bytes(),
        );
        assert_ne!(tts_cache_key("Same sentence", &male), legacy);
    }

    #[test]
    fn mismatched_worker_voice_engine_or_missing_policy_is_rejected() {
        let cfg = TtsConfig::default();
        assert!(validate_local_identity(&json!({"engine":"edge_tts","voice":"en-US-AndrewMultilingualNeural","engine_policy":"strict-v1"}), &cfg).is_ok());
        for invalid in [
            json!({"engine":"edge_tts","voice":"en-US-AvaMultilingualNeural","engine_policy":"strict-v1"}),
            json!({"engine":"windows_sapi","voice":"en-US-AndrewMultilingualNeural","engine_policy":"strict-v1"}),
            json!({"engine":"edge_tts","voice":"en-US-AndrewMultilingualNeural"}),
            json!({"engine":"fallback_wav","voice":"en-US-AndrewMultilingualNeural","engine_policy":"strict-v1"}),
        ] {
            assert!(validate_local_identity(&invalid, &cfg).is_err());
        }
    }

    #[test]
    fn paid_provider_cache_contract_is_unchanged() {
        let cfg = TtsConfig {
            backend: TtsBackend::OpenAi,
            voice: "alloy".into(),
            ..Default::default()
        };
        let original = sha256_hex(
            json!({"version":2,"text":"Hello","config":cfg})
                .to_string()
                .as_bytes(),
        );
        assert_eq!(tts_cache_key("Hello", &cfg), original);
    }

    #[test]
    fn caches_from_the_wrong_sample_rate_pitch_pipeline_are_not_reused() {
        let local = TtsConfig {
            voice: "vieneu:Trúc Ly".into(),
            pitch: -0.24,
            ..Default::default()
        };
        let old_local = sha256_hex(
            json!({"version":4,"policy":"strict-v1","text":"Text","config":local})
                .to_string()
                .as_bytes(),
        );
        assert_ne!(tts_cache_key("Text", &local), old_local);
        let paid = TtsConfig {
            backend: TtsBackend::OpenAi,
            voice: "alloy".into(),
            pitch: 1.0,
            ..Default::default()
        };
        let old_paid = sha256_hex(
            json!({"version":2,"text":"Text","config":paid})
                .to_string()
                .as_bytes(),
        );
        assert_ne!(tts_cache_key("Text", &paid), old_paid);
    }

    #[test]
    fn vieneu_presets_use_vieneu_engine_and_distinct_cache_entries() {
        let first = TtsConfig {
            voice: "vieneu:Trúc Ly".into(),
            ..Default::default()
        };
        let second = TtsConfig {
            voice: "vieneu:Quang Sơn".into(),
            ..first.clone()
        };
        assert_eq!(expected_local_identity(&first).engine, "vieneu_tts");
        assert_ne!(
            tts_cache_key("Text", &first),
            tts_cache_key("Text", &second)
        );
        assert!(validate_local_identity(&json!({"engine":"vieneu_tts","voice":"vieneu:Trúc Ly","engine_policy":"strict-v1"}), &first).is_ok());
        assert!(
            validate_local_identity(
                &json!({"engine":"edge_tts","voice":"vieneu:Trúc Ly","engine_policy":"strict-v1"}),
                &first
            )
            .is_err()
        );
    }

    #[test]
    fn vieneu_delivery_config_keeps_consistent_voice_across_emotions() {
        let base = TtsConfig {
            backend: TtsBackend::Local,
            voice: "vieneu:Ngọc Huyền".into(),
            speed: 1.25,
            pitch: 0.0,
            volume: 1.0,
            ..Default::default()
        };
        for emotion in ["giận", "hồi hộp", "kinh ngạc", "buồn", "dịu dàng"] {
            let out = delivery_config(&base, emotion, 5);
            assert_eq!(out.speed, 1.25, "emotion {emotion} changed speed");
            assert_eq!(out.pitch, 0.0, "emotion {emotion} changed pitch");
            assert_eq!(out.volume, 1.0, "emotion {emotion} changed volume");
        }
        // Edge TTS continues to use prosody variation.
        let edge = delivery_config(&TtsConfig::default(), "buồn", 5);
        assert!(edge.speed < TtsConfig::default().speed);
        assert!(edge.pitch < 0.0);
    }

    #[test]
    fn ffmpeg_filter_avoids_double_atempo_and_normalizes_after_tempo() {
        let rb_caps = FfmpegAudioCapabilities {
            has_rubberband: true,
            has_soxr: true,
        };
        let fallback_caps = FfmpegAudioCapabilities {
            has_rubberband: false,
            has_soxr: false,
        };

        let normal = TtsConfig {
            backend: TtsBackend::Local,
            voice: "vieneu:Ngọc Huyền".into(),
            speed: 1.25,
            pitch: 0.0,
            volume: 1.0,
            ..Default::default()
        };
        let f_rb = build_ffmpeg_master_filter(&normal, rb_caps, None);
        assert!(f_rb.contains("resampler=soxr:precision=28"), "{f_rb}");
        assert!(f_rb.contains("highpass=f=60"), "{f_rb}");
        assert!(f_rb.contains("rubberband=tempo=1.25000:pitch=1.000000:formant=preserved"), "{f_rb}");
        assert!(!f_rb.contains("silenceremove"), "{f_rb}");
        assert!(!f_rb.contains("acompressor"), "{f_rb}");
        assert!(!f_rb.contains("loudnorm="), "{f_rb}");
        assert!(f_rb.contains("alimiter=limit=0.891:attack=5:release=60:level=disabled:latency=enabled"), "{f_rb}");

        let pitched = TtsConfig {
            backend: TtsBackend::Local,
            voice: "vieneu:Ngọc Huyền".into(),
            speed: 1.25,
            pitch: 1.0,
            volume: 1.1,
            ..Default::default()
        };
        let f_fb = build_ffmpeg_master_filter(&pitched, fallback_caps, None);
        assert!(f_fb.contains("asetrate=48000*"), "{f_fb}");
        assert_eq!(f_fb.matches("atempo=").count(), 1, "{f_fb}");
        assert!(f_fb.find("atempo=").unwrap() < f_fb.find("alimiter=").unwrap(), "{f_fb}");
        assert!(f_fb.contains("volume=0.83dB"), "{f_fb}");
        assert!(f_fb.contains("level=disabled:latency=enabled"), "{f_fb}");

        let muted = TtsConfig {
            volume: 0.0,
            ..normal
        };
        let f_mute = build_ffmpeg_master_filter(&muted, rb_caps, None);
        assert!(f_mute.ends_with(",volume=0"), "{f_mute}");
    }

    #[tokio::test]
    #[ignore = "Requires FFmpeg; exercises real PCM duration and frequency, no network/model"]
    async fn postprocess_pitch_preserves_duration_and_frequency() {
        let root = std::env::temp_dir().join(format!("tts-pitch-rate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let raw = root.join("tone.wav");
        let pcm = (0..96_000)
            .flat_map(|i| {
                let sample =
                    ((i as f64 * 440.0 * std::f64::consts::TAU / 48_000.0).sin() * 8000.0) as i16;
                sample.to_le_bytes()
            })
            .collect::<Vec<_>>();
        std::fs::write(&raw, wrap_pcm16_as_wav(&pcm, 48_000, 1)).unwrap();
        for (n, (backend, voice, speed, pitch)) in [
            (TtsBackend::Local, "vieneu:Trúc Ly", 1.0948, -0.24),
            (TtsBackend::Local, "vieneu:Trúc Ly", 1.25, 2.0),
            (TtsBackend::Gemini, "Kore", 1.2, -1.0),
            (TtsBackend::OpenAi, "alloy", 1.0, 1.0),
        ]
        .into_iter()
        .enumerate()
        {
            let cfg = TtsConfig {
                backend,
                voice: voice.into(),
                speed,
                pitch,
                ..Default::default()
            };
            let output = root.join(format!("case-{n}.wav"));
            postprocess_wav_with_ffmpeg(&raw, &output, &cfg)
                .await
                .unwrap();
            let bytes = std::fs::read(output).unwrap();
            let actual_ms = parse_wav_duration_ms(&bytes).unwrap() as f64;
            let expected_ms = 2000.0 / speed as f64;
            assert!(
                (actual_ms - expected_ms).abs() < 200.0,
                "{backend:?}: duration {actual_ms}ms, expected {expected_ms}ms"
            );
            let mut offset = 12;
            let mut samples = Vec::new();
            while offset + 8 <= bytes.len() {
                let length =
                    u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
                if &bytes[offset..offset + 4] == b"data" {
                    samples = bytes[offset + 8..(offset + 8 + length).min(bytes.len())]
                        .chunks_exact(2)
                        .map(|s| i16::from_le_bytes([s[0], s[1]]))
                        .collect();
                    break;
                }
                offset += 8 + length + length % 2;
            }
            assert!(samples.len() > 10_000);
            let middle = &samples[4800..samples.len() - 4800];
            let crossings = middle.windows(2).filter(|s| s[0] <= 0 && s[1] > 0).count();
            let frequency = crossings as f64 * 48_000.0 / middle.len() as f64;
            let expected_hz = 440.0 * 2.0_f64.powf(pitch as f64 / 12.0);
            assert!(
                (frequency - expected_hz).abs() < expected_hz * 0.03,
                "{backend:?}: frequency {frequency}, expected {expected_hz}"
            );
            println!(
                "{backend:?}: {actual_ms}ms; pitch {frequency:.1}Hz (expected {expected_hz:.1}Hz)"
            );
        }
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match std::fs::remove_dir_all(&root) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) if std::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary workspace cleanup failed ({}): {error}",
                        root.display()
                    );
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
    }

    #[test]
    fn parse_loudnorm_stats_and_linear_filter_generation() {
        let stderr = r#"
[Parsed_volumedetect_2 @ 000001] mean_volume: -24.0 dB
[Parsed_volumedetect_2 @ 000001] max_volume: -4.2 dB
[Parsed_loudnorm_4 @ 000001]
{
    "input_i" : "-22.50",
    "input_tp" : "-4.10",
    "input_lra" : "6.20",
    "input_thresh" : "-32.80",
    "output_i" : "-16.02",
    "output_tp" : "-1.50",
    "output_lra" : "5.80",
    "output_thresh" : "-26.10",
    "normalization_type" : "linear",
    "target_offset" : "0.15"
}
"#;
        let m = parse_loudness_measurement(stderr).unwrap();
        assert_eq!(m.input_i, Some(-22.5));
        assert_eq!(m.mean_volume, Some(-24.0));

        let caps = FfmpegAudioCapabilities {
            has_rubberband: true,
            has_soxr: true,
        };
        let filter = build_ffmpeg_master_filter(&TtsConfig::default(), caps, Some(&m));
        assert!(filter.contains("volume=6.50dB"), "{filter}");
        assert!(filter.contains("alimiter=limit=0.891:attack=5:release=60:level=disabled:latency=enabled"), "{filter}");
        assert!(!filter.contains("equalizer="), "{filter}");
        assert!(!filter.contains("acompressor="), "{filter}");
        assert!(!filter.contains("silenceremove"), "{filter}");

        // Short clip where loudnorm reports "-inf" falls back to volumedetect mean_volume
        let short_stderr = r#"
[Parsed_volumedetect_2 @ 000001] mean_volume: -24.5 dB
[Parsed_volumedetect_2 @ 000001] max_volume: -12.0 dB
[Parsed_loudnorm_4 @ 000001]
{
    "input_i" : "-inf",
    "input_tp" : "1.53",
    "input_lra" : "0.00",
    "input_thresh" : "-70.00",
    "output_i" : "-inf",
    "output_tp" : "-1.50",
    "output_lra" : "0.00",
    "output_thresh" : "-70.00",
    "normalization_type" : "linear",
    "target_offset" : "inf"
}
"#;
        let short_m = parse_loudness_measurement(short_stderr).unwrap();
        assert_eq!(short_m.input_i, None);
        assert_eq!(short_m.mean_volume, Some(-24.5));
        let short_filter = build_ffmpeg_master_filter(&TtsConfig::default(), caps, Some(&short_m));
        assert!(short_filter.contains("volume=5.50dB"), "{short_filter}");
    }

    #[test]
    fn trim_and_fade_preserves_soft_consonants_and_removes_excess_dead_silence() {
        let sr = 48_000usize;
        // 500ms dead silence + 100ms soft -40dBFS onset + 400ms speech + 100ms soft -40dBFS tail + 500ms dead silence
        let mut samples = vec![0i16; sr / 2]; // 500ms silence
        for i in 0..(sr / 10) {
            let s = ((i as f64 * 320.0 * std::f64::consts::TAU / sr as f64).sin() * 327.0) as i16; // -40 dBFS
            samples.push(s);
        }
        for i in 0..((sr * 4) / 10) {
            let s = ((i as f64 * 240.0 * std::f64::consts::TAU / sr as f64).sin() * 8000.0) as i16;
            samples.push(s);
        }
        for i in 0..(sr / 10) {
            let s = ((i as f64 * 320.0 * std::f64::consts::TAU / sr as f64).sin() * 327.0) as i16; // -40 dBFS
            samples.push(s);
        }
        samples.extend(vec![0i16; sr / 2]); // 500ms silence

        let mut pcm = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            pcm.extend_from_slice(&s.to_le_bytes());
        }
        let wav = wrap_pcm16_as_wav(&pcm, sr as u32, 1);
        let trimmed = trim_and_fade_pcm16_wav(&wav).unwrap();
        let out_ms = parse_wav_duration_ms(&trimmed).unwrap();
        // Kept 50ms pre + 600ms active + 80ms post = ~730ms (trimmed ~870ms dead silence without touching -40dBFS)
        assert!((700..=760).contains(&out_ms), "unexpected trimmed duration: {out_ms}ms");

        // Verify smooth edge fade-in and fade-out (first and last sample near 0)
        let data_off = trimmed.windows(4).position(|w| w == b"data").unwrap() + 8;
        let out_samples: Vec<i16> = trimmed[data_off..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert!(out_samples[0].abs() <= 5);
        assert!(out_samples[out_samples.len() - 1].abs() <= 5);
    }

    #[tokio::test]
    #[ignore = "Requires FFmpeg; verifies short 0.35s and high-crest 2.5s speech never clips or drops to -inf"]
    async fn postprocess_short_and_high_crest_speech_never_clips_or_chops() {
        let root = std::env::temp_dir().join(format!("tts-master-v3-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let sr = 48_000usize;

        let make_speech_wav = |path: &Path, dur_s: f64| {
            let n = (dur_s * sr as f64).round() as usize;
            let mut pcm = Vec::with_capacity(n * 2);
            for i in 0..n {
                let t = i as f64 / sr as f64;
                let mut env = if (t * 4.0) as usize % 2 == 0 { 0.12 } else { 0.01 };
                if ((t % 0.5) - 0.1).abs() < 0.005 {
                    env = 0.85; // sharp plosive peak
                }
                let s = ((2.0 * std::f64::consts::PI * 260.0 * t).sin() * env * 32767.0) as i16;
                pcm.extend_from_slice(&s.to_le_bytes());
            }
            std::fs::write(path, wrap_pcm16_as_wav(&pcm, sr as u32, 1)).unwrap();
        };

        let short_raw = root.join("short.wav");
        let crest_raw = root.join("crest.wav");
        make_speech_wav(&short_raw, 0.35);
        make_speech_wav(&crest_raw, 2.5);

        let cfg = TtsConfig {
            backend: TtsBackend::Local,
            voice: "vieneu:Ngọc Huyền".into(),
            speed: 1.20,
            ..Default::default()
        };

        for (name, raw) in [("short", &short_raw), ("crest", &crest_raw)] {
            let out = root.join(format!("{name}_out.wav"));
            postprocess_wav_with_ffmpeg(raw, &out, &cfg).await.unwrap();
            let bytes = std::fs::read(&out).unwrap();
            let data_off = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let samples: Vec<i16> = bytes[data_off..]
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            let max_amp = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            assert!(
                max_amp > 2000 && max_amp <= 29600,
                "{name}: unexpected peak amplitude {max_amp}"
            );
            assert!(samples.first().unwrap().abs() <= 5);
            assert!(samples.last().unwrap().abs() <= 5);
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn tts_resource_kind_unblocks_edge_from_gpu_and_probes_wav_fast() {
        let edge = TtsConfig::default();
        assert_eq!(tts_resource_kind(&edge), ResourceKind::Api);
        let vieneu = TtsConfig {
            voice: "vieneu:Ngọc Huyền".into(),
            ..edge.clone()
        };
        assert_eq!(tts_resource_kind(&vieneu), ResourceKind::Gpu);

        let wav_path = std::env::temp_dir().join(format!("probe-fast-{}.wav", uuid::Uuid::new_v4()));
        std::fs::write(&wav_path, wrap_pcm16_as_wav(&vec![0u8; 48_000], 48_000, 1)).unwrap();
        let ms = probe_audio_duration_ms(&wav_path).await.unwrap();
        assert_eq!(ms, 500);
        let _ = std::fs::remove_file(&wav_path);
    }
}
