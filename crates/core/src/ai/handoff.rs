//! Agent Handoff: with `CVS_AGENT_HANDOFF_DIR` set, an agent answers in place of the provider.
//! A request is written to `requests/<key>/` and its answer is read from `answers/<key>.json`.
//! No credential or HTTP header is ever written there.

use crate::ai::providers::{encode_part_image, parse_json_lenient};
use crate::ai::{UnifiedRequest, UnifiedResponse};
use crate::models::TokenUsage;
use crate::workspace::{sha256_hex, write_atomic};
use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const HANDOFF_DIR_ENV: &str = "CVS_AGENT_HANDOFF_DIR";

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

/// Returns the agent's answer for `req`, or writes the request out and fails with
/// `HandoffPending`.
pub fn respond(dir: &Path, req: &UnifiedRequest) -> Result<UnifiedResponse> {
    // JPEG bytes in order of appearance: what a provider would have received.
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

    let identity = sorted_keys(&json!({
        "model": req.model,
        "system": req.system,
        "messages": hashed,
        "json_schema": req.json_schema,
    }));
    let key = sha256_hex(identity.to_string().as_bytes())[..16].to_string();
    let answer_path = dir.join("answers").join(format!("{key}.json"));

    match std::fs::read_to_string(&answer_path) {
        Ok(raw) => {
            // Windows editors may add a byte order mark.
            let raw = raw.trim_start_matches('\u{feff}').to_string();
            tracing::info!(answer = %answer_path.display(), "Agent handoff: dùng câu trả lời");
            // An unreadable answer is passed on, to be refused like a model's answer.
            return Ok(UnifiedResponse {
                json: parse_json_lenient(&raw).ok(),
                text: Some(raw),
                usage: TokenUsage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
                finish_reason: "stop".into(),
                raw_id: Some(format!("handoff:{key}")),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Không đọc được {}", answer_path.display()));
        }
    }

    let request_dir = dir.join("requests").join(&key);
    std::fs::create_dir_all(dir.join("answers"))?;
    for (index, bytes) in images.iter().enumerate() {
        write_atomic(&request_dir.join(image_name(index + 1)), bytes)?;
    }
    write_atomic(
        &request_dir.join("prompt.md"),
        readable_prompt(req, &written, &request_dir, &answer_path).as_bytes(),
    )?;
    // Written last: its presence means the request is complete.
    write_atomic(
        &request_dir.join("request.json"),
        serde_json::to_string_pretty(&json!({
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
    req: &UnifiedRequest,
    messages: &[Value],
    request_dir: &Path,
    answer_path: &Path,
) -> String {
    let mut out = format!(
        "Ghi câu trả lời (một object JSON theo `json_schema` trong request.json) vào:\n{}\n\n# system\n\n{}\n",
        answer_path.display(),
        req.system
    );
    for message in messages {
        out.push_str(&format!(
            "\n# {}\n",
            message["role"].as_str().unwrap_or_default()
        ));
        for part in message["parts"].as_array().into_iter().flatten() {
            match (part["text"].as_str(), part["image"].as_str()) {
                (Some(text), _) => out.push_str(&format!("\n{text}\n")),
                (None, Some(image)) => {
                    out.push_str(&format!("\n[ảnh] {}\n", request_dir.join(image).display()))
                }
                (None, None) => {}
            }
        }
    }
    out
}
