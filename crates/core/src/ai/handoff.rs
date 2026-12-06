//! Agent Handoff: with `CVS_AGENT_HANDOFF_DIR` set, an agent (and its parallel subagents)
//! answers in place of the HTTP provider.
//! A request is written to `requests/<key>/` and its answer is read from `answers/<key>.json`.
//! Shared chapter-level context is deduplicated into `shared_context/` so each `prompt.md`
//! stays compact (~2–5 KB) for instant reading by subagents without spawning shell parsers.

use crate::ai::providers::{encode_part_image, parse_json_lenient};
use crate::ai::{UnifiedRequest, UnifiedResponse};
use crate::models::TokenUsage;
use crate::workspace::{sha256_hex, write_atomic};
use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const HANDOFF_DIR_ENV: &str = "CVS_AGENT_HANDOFF_DIR";
const INLINE_JSON_THRESHOLD_BYTES: usize = 3_500;

/// The request was written out and has no answer yet. It is not a provider failure, so it is
/// neither retried nor counted as a rate limit.
#[derive(Debug, thiserror::Error)]
#[error("Agent handoff pending: {}", .0.display())]
pub struct HandoffPending(pub PathBuf);

/// The handoff directory, or `None` when requests go to the provider as usual.
pub fn handoff_dir() -> Result<Option<PathBuf>> {
    let Some(raw) = std::env::var_os(HANDOFF_DIR_ENV).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let dir = PathBuf::from(raw);
    // A relative path would silently depend on where the program was started.
    ensure!(
        dir.is_absolute(),
        "{HANDOFF_DIR_ENV} phải là đường dẫn tuyệt đối: {}",
        dir.display()
    );
    Ok(Some(dir))
}

/// True when `CVS_AGENT_HANDOFF_DIR` is configured to a valid absolute path.
pub fn is_active() -> bool {
    handoff_dir().ok().flatten().is_some()
}

fn sanitize_handoff_key(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(96));
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            if out.len() >= 96 {
                break;
            }
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn read_answer_if_present(answer_path: &Path, key: &str) -> Result<Option<UnifiedResponse>> {
    match std::fs::read_to_string(answer_path) {
        Ok(raw) => {
            // Windows editors may add a byte order mark.
            let raw = raw.trim_start_matches('\u{feff}').to_string();
            tracing::info!(answer = %answer_path.display(), "Agent handoff: dùng câu trả lời");
            Ok(Some(UnifiedResponse {
                json: parse_json_lenient(&raw).ok(),
                text: Some(raw),
                usage: TokenUsage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
                finish_reason: "stop".into(),
                raw_id: Some(format!("handoff:{key}")),
            }))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("Không đọc được {}", answer_path.display()))
        }
    }
}

/// Returns the agent's answer for `req`, or writes the request out and fails with
/// `HandoffPending`.
pub fn respond(dir: &Path, req: &UnifiedRequest) -> Result<UnifiedResponse> {
    let explicit_key = req.handoff_key.as_deref().and_then(sanitize_handoff_key);

    // Fast path: check explicit stable key BEFORE reading/encoding any panel JPEGs from disk!
    if let Some(ref key) = explicit_key {
        let answer_path = dir.join("answers").join(format!("{key}.json"));
        if let Some(resp) = read_answer_if_present(&answer_path, key)? {
            return Ok(resp);
        }
    }

    // Encode JPEG bytes in order of appearance (needed either for legacy key lookup or to write request).
    let mut images: Vec<Vec<u8>> = Vec::new();
    let mut hashed = Vec::with_capacity(req.messages.len());
    let mut written = Vec::with_capacity(req.messages.len());
    for message in &req.messages {
        let mut hashed_parts = Vec::new();
        let mut written_parts = Vec::new();
        for part in &message.parts {
            if let Some(text) = &part.text {
                hashed_parts.push(json!({ "text": text }));
                written_parts.push(json!({ "text": text }));
            }
            if let Some(path) = &part.image_path {
                let bytes =
                    base64::engine::general_purpose::STANDARD.decode(encode_part_image(path)?)?;
                hashed_parts.push(json!({ "image_sha256": sha256_hex(&bytes) }));
                images.push(bytes);
                written_parts.push(json!({ "image": image_name(images.len()) }));
            }
        }
        hashed.push(json!({ "role": message.role, "parts": hashed_parts }));
        written.push(json!({ "role": message.role, "parts": written_parts }));
    }

    let legacy_identity = sorted_keys(&json!({
        "model": req.model,
        "system": req.system,
        "messages": hashed,
        "json_schema": req.json_schema,
    }));
    let legacy_key = sha256_hex(legacy_identity.to_string().as_bytes())[..16].to_string();

    // Backward-compatible fallback: accept answers saved under the legacy 16-char hash too.
    let legacy_answer_path = dir.join("answers").join(format!("{legacy_key}.json"));
    if let Some(resp) = read_answer_if_present(&legacy_answer_path, &legacy_key)? {
        return Ok(resp);
    }

    let key = explicit_key.unwrap_or(legacy_key);
    let answer_path = dir.join("answers").join(format!("{key}.json"));
    let request_dir = dir.join("requests").join(&key);
    std::fs::create_dir_all(dir.join("answers"))?;
    for (index, bytes) in images.iter().enumerate() {
        write_atomic(&request_dir.join(image_name(index + 1)), bytes)?;
    }
    let prompt_md = readable_prompt(dir, req, &written, &request_dir, &answer_path)?;
    write_atomic(&request_dir.join("prompt.md"), prompt_md.as_bytes())?;
    // Written last: its presence means the request is complete.
    write_atomic(
        &request_dir.join("request.json"),
        serde_json::to_string_pretty(&json!({
            "key": key,
            "answer_path": answer_path,
            "model": req.model,
            "system": req.system,
            "temperature": req.temperature,
            "max_tokens": req.max_tokens,
            "json_schema": req.json_schema,
            "messages": written,
        }))?
        .as_bytes(),
    )?;
    Err(HandoffPending(request_dir).into())
}

/// Request directories under `dir` that have no answer file yet, sorted by name.
pub fn pending_requests(dir: &Path) -> Result<Vec<PathBuf>> {
    ensure!(
        dir.is_dir(),
        "Không tìm thấy thư mục handoff: {}",
        dir.display()
    );
    let requests = dir.join("requests");
    if !requests.exists() {
        return Ok(Vec::new());
    }
    let mut pending = Vec::new();
    for entry in std::fs::read_dir(&requests)? {
        let entry = entry?;
        let mut answer = entry.file_name();
        answer.push(".json");
        if entry.path().join("request.json").is_file()
            && !dir.join("answers").join(answer).is_file()
        {
            pending.push(entry.path());
        }
    }
    pending.sort();
    Ok(pending)
}

fn image_name(number: usize) -> String {
    format!("img_{number:02}.jpg")
}

/// Writes `value` once into `<handoff_dir>/shared_context/ctx_<hash12>.json` and returns its path.
fn write_shared_context(handoff_root: &Path, value: &Value) -> Result<PathBuf> {
    let canonical = sorted_keys(value).to_string();
    let hash12 = &sha256_hex(canonical.as_bytes())[..12];
    let shared_dir = handoff_root.join("shared_context");
    std::fs::create_dir_all(&shared_dir)?;
    let path = shared_dir.join(format!("ctx_{hash12}.json"));
    if !path.is_file() {
        let pretty = serde_json::to_string_pretty(value)?;
        write_atomic(&path, pretty.as_bytes())?;
    }
    Ok(path)
}

/// Compacts giant repeated continuity JSON lines inside `prompt.md` by moving chapter-wide context
/// into `<handoff_dir>/shared_context/ctx_<hash12>.json` and pretty-printing per-batch items.
fn compact_user_text_for_prompt(handoff_root: &Path, text: &str) -> Result<String> {
    if text.len() <= INLINE_JSON_THRESHOLD_BYTES {
        return Ok(text.to_string());
    }
    let mut out_lines = Vec::new();
    for line in text.lines() {
        if line.len() <= INLINE_JSON_THRESHOLD_BYTES {
            out_lines.push(line.to_string());
            continue;
        }
        // Case 1: pure JSON object line (e.g. translate payload after `Dữ liệu (JSON):\n{...}`).
        let trimmed = line.trim();
        if trimmed.starts_with('{')
            && trimmed.ends_with('}')
            && let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(trimmed)
        {
            let mut shared = Map::new();
            for k in ["project", "continuity", "chapter_confirmed_characters"] {
                if let Some(v) = map.remove(k) {
                    shared.insert(k.to_string(), v);
                }
            }
            if !shared.is_empty() {
                let shared_path = write_shared_context(handoff_root, &Value::Object(shared))?;
                map.insert(
                    "shared_context_file".into(),
                    Value::String(shared_path.display().to_string()),
                );
            }
            out_lines.push(serde_json::to_string_pretty(&Value::Object(map))?);
            continue;
        }
        // Case 2: `Prefix: {...}` line (e.g. `Ngữ cảnh (JSON gồm ...): {...}`).
        if let Some(colon_idx) = line.find(": {") {
            let prefix = &line[..colon_idx];
            let json_part = line[colon_idx + 2..].trim();
            if let Ok(parsed) = serde_json::from_str::<Value>(json_part) {
                let shared_path = write_shared_context(handoff_root, &parsed)?;
                out_lines.push(format!(
                    "{prefix} (đã tách ra file dùng chung, đọc 1 lần cho cả chương): {}",
                    shared_path.display()
                ));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    Ok(out_lines.join("\n"))
}

/// The same value with object keys in a fixed order, whatever order they were inserted in.
fn sorted_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted_keys(&map[k.as_str()])))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(rows) => Value::Array(rows.iter().map(sorted_keys).collect()),
        other => other.clone(),
    }
}

fn readable_prompt(
    handoff_root: &Path,
    req: &UnifiedRequest,
    messages: &[Value],
    request_dir: &Path,
    answer_path: &Path,
) -> Result<String> {
    let mut out = format!(
        "Ghi câu trả lời (một object JSON theo `json_schema` trong request.json) vào:\n{}\n\n# system\n\n{}\n",
        answer_path.display(),
        req.system
    );
    if let Some(schema) = &req.json_schema {
        out.push_str(&format!(
            "\n# json_schema\n\n```json\n{}\n```\n",
            serde_json::to_string_pretty(schema)?
        ));
    }
    for message in messages {
        out.push_str(&format!(
            "\n# {}\n",
            message["role"].as_str().unwrap_or_default()
        ));
        for part in message["parts"].as_array().into_iter().flatten() {
            match (part["text"].as_str(), part["image"].as_str()) {
                (Some(text), _) => {
                    let compacted = compact_user_text_for_prompt(handoff_root, text)?;
                    out.push_str(&format!("\n{compacted}\n"));
                }
                (None, Some(image)) => {
                    out.push_str(&format!("\n[ảnh] {}\n", request_dir.join(image).display()))
                }
                (None, None) => {}
            }
        }
    }
    Ok(out)
}
