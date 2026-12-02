use crate::ai::shape;
use crate::ai::{
    ChatMessage, ContentPart, LlmProvider, ModelInfo, ProviderCaps, UnifiedRequest, UnifiedResponse,
};
use crate::models::{AppSettings, PanelBbox, ProviderId, TaskProfile, TokenUsage};
use crate::secrets::{get_provider_api_key, redact_secrets};
use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

/// Bound connection establishment only. Model inference and response reading have no total
/// application deadline; provider errors and explicit cancellation terminate the request.
pub(crate) fn model_http_client() -> Result<Client> {
    static CLIENT: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Crops an optional panel bounding box from `image_path`, resizes with Lanczos3
/// (<= 1600 px, or <= 2048 px for tall webtoon strips), and encodes as high-detail Q92 JPEG bytes.
pub fn prepare_image_jpeg_bytes(image_path: &Path, bbox: Option<&PanelBbox>) -> Result<Vec<u8>> {
    let mut img = image::open(image_path)
        .with_context(|| format!("Failed to open image for Vision: {}", image_path.display()))?;

    if let Some(b) = bbox {
        let iw = img.width();
        let ih = img.height();
        let x = (b.x.max(0) as u32).min(iw.saturating_sub(1));
        let y = (b.y.max(0) as u32).min(ih.saturating_sub(1));
        let w = (b.w.max(1) as u32).min(iw.saturating_sub(x));
        let h = (b.h.max(1) as u32).min(ih.saturating_sub(y));
        if w > 0 && h > 0 {
            img = img.crop_imm(x, y, w, h);
        }
    }

    let w = img.width().max(1);
    let h = img.height().max(1);
    let aspect = w.max(h) as f32 / w.min(h) as f32;
    let max_limit = if aspect > 2.0 { 2048 } else { 1600 };
    let max_dim = w.max(h);
    if max_dim > max_limit {
        let scale = max_limit as f32 / max_dim as f32;
        let nw = ((w as f32 * scale).round() as u32).max(1);
        let nh = ((h as f32 * scale).round() as u32).max(1);
        img = img.resize(nw, nh, FilterType::Lanczos3);
    }

    let mut buf = Cursor::new(Vec::new());
    let rgb = img.to_rgb8();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, 92);
    encoder.encode_image(&rgb)?;
    Ok(buf.into_inner())
}

/// Crops an optional panel bounding box from `image_path` and encodes as Q92 JPEG base64.
pub fn prepare_image_jpeg_base64(image_path: &Path, bbox: Option<&PanelBbox>) -> Result<String> {
    let bytes = prepare_image_jpeg_bytes(image_path, bbox)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

fn encode_part_image(path: &Path) -> Result<String> {
    let is_jpg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
    if is_jpg
        && let Ok((w, h)) = image::image_dimensions(path)
        && w <= 2048
        && h <= 2048
        && let Ok(bytes) = std::fs::read(path)
        && bytes.starts_with(&[0xFF, 0xD8])
    {
        return Ok(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    prepare_image_jpeg_base64(path, None)
}

pub fn resolve_openai_chat_url(custom_base: Option<&str>, is_custom_provider: bool) -> String {
    let default_base = if is_custom_provider {
        "https://oxy.portfolio-platform.store/api-proxy"
    } else {
        "https://api.openai.com"
    };
    let base = custom_base
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base);

    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

pub fn resolve_anthropic_messages_url(custom_base: Option<&str>) -> String {
    let base = custom_base
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("https://api.anthropic.com");

    if base.ends_with("/messages") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

pub fn resolve_gemini_generate_url(custom_base: Option<&str>, model: &str) -> String {
    let base = custom_base
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("https://generativelanguage.googleapis.com");

    if base.ends_with(":generateContent") {
        base.to_string()
    } else if base.ends_with("/v1beta") {
        format!("{base}/models/{model}:generateContent")
    } else {
        format!("{base}/v1beta/models/{model}:generateContent")
    }
}

fn http_failure(label: &str, status: u16, header: Option<&str>, body: &str) -> anyhow::Error {
    crate::ai::rate_limit::HttpFailure {
        status,
        retry_after_secs: crate::ai::rate_limit::retry_after(header, body),
        message: format!(
            "{label} HTTP {status}: {}",
            redact_secrets(&body.chars().take(400).collect::<String>())
        ),
    }
    .into()
}

#[derive(Debug, Clone)]
pub struct HttpLlmProvider {
    provider: ProviderId,
    custom_provider_id: Option<String>,
    api_key: String,
    base_url: Option<String>,
    max_concurrency: usize,
}

impl HttpLlmProvider {
    pub fn cache_identity(&self) -> String {
        serde_json::json!({
            "provider": self.provider,
            "custom_provider_id": self.custom_provider_id,
            "base_url": self.base_url,
        })
        .to_string()
    }

    pub fn from_profile(settings: &AppSettings, profile: &TaskProfile) -> Result<Self> {
        let connection = settings.task_connection(profile)?;
        let mut provider = Self::from_keyring_with_base_and_id(
            connection.provider,
            connection.base_url,
            connection.custom_provider_id,
        )?;
        provider.max_concurrency = settings.api_concurrency.max(1);
        Ok(provider)
    }

    pub fn from_keyring(provider: ProviderId) -> Result<Self> {
        Self::from_keyring_with_base(provider, None)
    }

    pub fn from_keyring_with_base(
        provider: ProviderId,
        custom_base_url: Option<&str>,
    ) -> Result<Self> {
        Self::from_keyring_with_base_and_id(provider, custom_base_url, None)
    }

    fn from_keyring_with_base_and_id(
        provider: ProviderId,
        custom_base_url: Option<&str>,
        custom_provider_id: Option<&str>,
    ) -> Result<Self> {
        let api_key = get_provider_api_key(provider, custom_provider_id)?
            .ok_or_else(|| anyhow!("Chưa cấu hình API key cho provider {:?}", provider))?;
        let cleaned_base = custom_base_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(Self {
            provider,
            custom_provider_id: custom_provider_id.map(String::from),
            api_key,
            base_url: cleaned_base,
            max_concurrency: 4,
        })
    }

    pub fn with_key_and_base_url(
        provider: ProviderId,
        api_key: impl Into<String>,
        base_url: Option<String>,
    ) -> Self {
        Self {
            provider,
            custom_provider_id: None,
            api_key: api_key.into(),
            base_url,
            max_concurrency: 4,
        }
    }

    async fn generate_openai_compatible(
        &self,
        req: &UnifiedRequest,
        is_custom: bool,
    ) -> Result<UnifiedResponse> {
        let client = model_http_client()?;
        let url = resolve_openai_chat_url(self.base_url.as_deref(), is_custom);

        let mut messages = vec![json!({
            "role": "system",
            "content": req.system,
        })];

        for msg in &req.messages {
            let mut content = Vec::new();
            for part in &msg.parts {
                if let Some(t) = &part.text {
                    content.push(json!({ "type": "text", "text": t }));
                }
                if let Some(p) = &part.image_path {
                    let b64 = encode_part_image(p)?;
                    content.push(json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:image/jpeg;base64,{b64}") }
                    }));
                }
            }
            messages.push(json!({ "role": msg.role, "content": content }));
        }

        let mut body = json!({
            "model": req.model,
            "messages": messages,
        });
        if let Some(temp) = req.temperature {
            body["temperature"] = json!(temp);
        }
        if let Some(max_tok) = req.max_tokens {
            body["max_tokens"] = json!(max_tok);
        }
        if let Some(schema) = &req.json_schema {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": {
                    "name": "structured_output",
                    "strict": false,
                    "schema": schema,
                }
            });
        }

        let mut resp = client
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await?;
        let mut status = resp.status();
        let mut retry_header = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .map(String::from);
        let mut text = resp.text().await.unwrap_or_default();

        // Compatibility fallback for custom OpenAI-compatible proxies that reject `json_schema`
        if status.as_u16() == 400
            && req.json_schema.is_some()
            && (text.to_ascii_lowercase().contains("response_format")
                || text.to_ascii_lowercase().contains("json_schema"))
        {
            body.as_object_mut().map(|m| m.remove("response_format"));
            resp = client
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await?;
            status = resp.status();
            retry_header = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|h| h.to_str().ok())
                .map(String::from);
            text = resp.text().await.unwrap_or_default();
        }

        if !status.is_success() {
            return Err(http_failure(
                if is_custom { "Custom Proxy" } else { "OpenAI" },
                status.as_u16(),
                retry_header.as_deref(),
                &text,
            ));
        }

        let val: Value = serde_json::from_str(&text)?;
        let choice = val
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .ok_or_else(|| anyhow!("Provider returned empty choices"))?;
        let finish_reason = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .unwrap_or("stop")
            .to_string();
        if finish_reason == "content_filter" {
            return Err(anyhow!("CONTENT_REFUSED: content_filter"));
        }

        let raw_text = choice
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .map(String::from);
        let parsed_json = raw_text.as_deref().and_then(|s| parse_json_lenient(s).ok());
        let usage = TokenUsage {
            input_tokens: val
                .get("usage")
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output_tokens: val
                .get("usage")
                .and_then(|u| u.get("completion_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };

        Ok(UnifiedResponse {
            text: raw_text,
            json: parsed_json,
            usage,
            finish_reason,
            raw_id: val.get("id").and_then(Value::as_str).map(String::from),
        })
    }

    async fn generate_anthropic(&self, req: &UnifiedRequest) -> Result<UnifiedResponse> {
        let client = model_http_client()?;
        let url = resolve_anthropic_messages_url(self.base_url.as_deref());

        let mut messages = Vec::new();
        for msg in &req.messages {
            let mut content = Vec::new();
            for part in &msg.parts {
                if let Some(p) = &part.image_path {
                    let b64 = encode_part_image(p)?;
                    content.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": "image/jpeg",
                            "data": b64,
                        }
                    }));
                }
                if let Some(t) = &part.text {
                    content.push(json!({ "type": "text", "text": t }));
                }
            }
            messages.push(json!({ "role": msg.role, "content": content }));
        }

        let mut body = json!({
            "model": req.model,
            "system": req.system,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "messages": messages,
        });
        if let Some(temp) = req.temperature {
            body["temperature"] = json!(temp);
        }
        if let Some(schema) = &req.json_schema {
            body["tools"] = json!([{
                "name": "structured_output",
                "description": "Return the structured JSON response matching the schema.",
                "input_schema": schema,
            }]);
            body["tool_choice"] = json!({ "type": "tool", "name": "structured_output" });
        }

        let resp = client
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        let retry_header = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .map(String::from);
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(http_failure(
                "Anthropic",
                status.as_u16(),
                retry_header.as_deref(),
                &text,
            ));
        }

        let val: Value = serde_json::from_str(&text)?;
        let finish_reason = val
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_string();
        if finish_reason == "refusal" {
            return Err(anyhow!("CONTENT_REFUSED: Anthropic refusal"));
        }

        let mut raw_text = None;
        let mut parsed_json = None;
        if let Some(blocks) = val.get("content").and_then(Value::as_array) {
            for b in blocks {
                match b.get("type").and_then(Value::as_str) {
                    Some("tool_use") => {
                        if let Some(input) = b.get("input") {
                            parsed_json = Some(input.clone());
                            raw_text = Some(input.to_string());
                        }
                    }
                    Some("text") => {
                        if let Some(t) = b.get("text").and_then(Value::as_str) {
                            raw_text = Some(t.to_string());
                            if parsed_json.is_none() {
                                parsed_json = parse_json_lenient(t).ok();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let usage = TokenUsage {
            input_tokens: val
                .get("usage")
                .and_then(|u| u.get("input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output_tokens: val
                .get("usage")
                .and_then(|u| u.get("output_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };

        Ok(UnifiedResponse {
            text: raw_text,
            json: parsed_json,
            usage,
            finish_reason,
            raw_id: val.get("id").and_then(Value::as_str).map(String::from),
        })
    }

    async fn generate_gemini(&self, req: &UnifiedRequest) -> Result<UnifiedResponse> {
        let client = model_http_client()?;
        let url = resolve_gemini_generate_url(self.base_url.as_deref(), &req.model);

        let mut contents = Vec::new();
        for msg in &req.messages {
            let role = if msg.role == "assistant" {
                "model"
            } else {
                "user"
            };
            let mut parts = Vec::new();
            for part in &msg.parts {
                if let Some(t) = &part.text {
                    parts.push(json!({ "text": t }));
                }
                if let Some(p) = &part.image_path {
                    let b64 = encode_part_image(p)?;
                    parts.push(json!({
                        "inlineData": {
                            "mimeType": "image/jpeg",
                            "data": b64,
                        }
                    }));
                }
            }
            contents.push(json!({ "role": role, "parts": parts }));
        }

        let mut gen_cfg = json!({});
        if let Some(temp) = req.temperature {
            gen_cfg["temperature"] = json!(temp);
        }
        if let Some(max_tok) = req.max_tokens {
            gen_cfg["maxOutputTokens"] = json!(max_tok);
        }
        if let Some(schema) = &req.json_schema {
            gen_cfg["responseMimeType"] = json!("application/json");
            gen_cfg["responseSchema"] = schema.clone();
        }

        let body = json!({
            "systemInstruction": { "parts": [{ "text": req.system }] },
            "contents": contents,
            "generationConfig": gen_cfg,
        });

        let resp = client
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        let retry_header = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .map(String::from);
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(http_failure(
                "Gemini",
                status.as_u16(),
                retry_header.as_deref(),
                &text,
            ));
        }

        let val: Value = serde_json::from_str(&text)?;
        let candidate = val
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .ok_or_else(|| anyhow!("Gemini returned empty candidates"))?;

        let finish_reason = candidate
            .get("finishReason")
            .and_then(Value::as_str)
            .unwrap_or("STOP")
            .to_string();
        if matches!(
            finish_reason.as_str(),
            "SAFETY" | "PROHIBITED_CONTENT" | "RECITATION"
        ) {
            return Err(anyhow!("CONTENT_REFUSED: Gemini {finish_reason}"));
        }

        let raw_text = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        let parsed_json = raw_text.as_deref().and_then(|s| parse_json_lenient(s).ok());

        let usage = TokenUsage {
            input_tokens: val
                .get("usageMetadata")
                .and_then(|u| u.get("promptTokenCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output_tokens: val
                .get("usageMetadata")
                .and_then(|u| u.get("candidatesTokenCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };

        Ok(UnifiedResponse {
            text: raw_text,
            json: parsed_json,
            usage,
            finish_reason,
            raw_id: val
                .get("responseId")
                .and_then(Value::as_str)
                .map(String::from),
        })
    }
}

#[async_trait]
impl LlmProvider for HttpLlmProvider {
    fn id(&self) -> ProviderId {
        self.provider
    }

    fn caps(&self, _model: &str) -> ProviderCaps {
        ProviderCaps {
            vision: true,
            json_schema: true,
            max_images: 8,
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        let res = crate::ai::verify::verify_provider_key_and_list_models(
            self.provider,
            self.base_url.as_deref(),
            self.custom_provider_id.as_deref(),
        )
        .await;
        if !res.ok {
            return Err(anyhow!(
                res.error.unwrap_or_else(|| "Model list failed".into())
            ));
        }
        Ok(res
            .models
            .into_iter()
            .map(|id| ModelInfo {
                display_name: id.clone(),
                caps: self.caps(&id),
                id,
            })
            .collect())
    }

    async fn generate(&self, req: UnifiedRequest) -> Result<UnifiedResponse> {
        let identity = crate::workspace::sha256_hex(
            format!("{}|{}", self.cache_identity(), self.api_key).as_bytes(),
        );
        let gate = crate::ai::rate_limit::ProviderGate::shared(&identity);
        let permit = gate.acquire(self.max_concurrency).await;
        let result = match self.provider {
            ProviderId::OpenAi => self.generate_openai_compatible(&req, false).await,
            ProviderId::Custom => self.generate_openai_compatible(&req, true).await,
            ProviderId::Anthropic => self.generate_anthropic(&req).await,
            ProviderId::Gemini => self.generate_gemini(&req).await,
        };
        if let Err(error) = &result {
            if let Some(failure) = error.downcast_ref::<crate::ai::rate_limit::HttpFailure>()
                && failure.status == 429
            {
                permit.rate_limited(failure.retry_after_secs);
            }
        } else {
            permit.succeeded();
        }
        result
    }
}

/// Extracts valid JSON even if the model wraps it with `<think>...</think>`,
/// prose preamble, or markdown ```json fences anywhere in the response.
pub fn parse_json_lenient(raw: &str) -> Result<Value> {
    let mut text = raw.trim();

    // 1. Strip <think>...</think> reasoning blocks if present
    let stripped_think;
    if let Some(end_idx) = text.rfind("</think>") {
        stripped_think = text[end_idx + "</think>".len()..].trim();
        text = stripped_think;
    }

    // 2. Direct parse
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return Ok(v);
    }

    // 3. Extract inside ```json ... ``` or ``` ... ``` fence anywhere in text
    if let Some(fence_start) = text.find("```") {
        let after = &text[fence_start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        let body = &after[body_start..];
        let inner = if let Some(fence_end) = body.find("```") {
            body[..fence_end].trim()
        } else {
            body.trim()
        };
        if let Ok(v) = serde_json::from_str::<Value>(inner) {
            return Ok(v);
        }
    }

    // 4. A list that starts before any object, e.g. `Result: [{...}, {...}]`
    if let (Some(first), Some(last)) = (text.find('['), text.rfind(']'))
        && first < last
        && text.find('{').is_none_or(|brace| first < brace)
        && let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(&text[first..=last])
        // Not a note such as `[1]` in front of the answer.
        && rows.iter().any(Value::is_object)
    {
        return Ok(Value::Array(rows));
    }

    // 5. Fallback: find outermost `{ ... }` JSON object slice
    if let (Some(first_brace), Some(last_brace)) = (text.find('{'), text.rfind('}')) {
        if last_brace > first_brace {
            if let Ok(v) = serde_json::from_str::<Value>(&text[first_brace..=last_brace]) {
                return Ok(v);
            }
        }
    }

    Err(anyhow!(
        "response was not valid JSON (preview: {})",
        text.chars().take(180).collect::<String>()
    ))
}

/// The model answered, but the answer cannot be used. Callers that sent several items can
/// retry with fewer of them.
#[derive(Debug, thiserror::Error)]
#[error("{detail}")]
pub struct InvalidOutput {
    /// The response stopped at the output token limit.
    pub truncated: bool,
    pub detail: String,
}

/// Whether a provider's finish reason means the output token limit was reached.
pub fn is_truncated(finish_reason: &str) -> bool {
    matches!(
        finish_reason.to_ascii_lowercase().as_str(),
        "length" | "max_tokens" | "model_length"
    )
}

fn truncated_error() -> anyhow::Error {
    InvalidOutput {
        truncated: true,
        detail: "Phản hồi của AI bị cắt vì chạm giới hạn độ dài.".into(),
    }
    .into()
}

/// Reads an answer as `T` after moving it into the expected shape. The error explains the
/// problem twice: in words for the model, and as the parser reported it.
fn read_answer<T: DeserializeOwned>(
    response: &UnifiedResponse,
    schema: Option<&Value>,
) -> std::result::Result<T, (String, String)> {
    let Some(value) = response.json.clone().or_else(|| {
        response
            .text
            .as_deref()
            .and_then(|text| parse_json_lenient(text).ok())
    }) else {
        return Err((
            "không phải JSON hợp lệ.".into(),
            "response was not valid JSON".into(),
        ));
    };
    let value = match schema {
        Some(schema) => shape::fit_to_schema(value, schema),
        None => value,
    };
    if schema.is_some_and(|schema| shape::has_array_for_object(&value, schema)) {
        return Err((
            shape::describe_problem(&value, schema, ""),
            "an array was used where an object is required".into(),
        ));
    }
    serde_json::from_value(value.clone()).map_err(|error| {
        let error = error.to_string();
        (shape::describe_problem(&value, schema, &error), error)
    })
}

/// What the model answered, also when the provider only returned parsed JSON.
fn answer_text(response: &UnifiedResponse) -> Option<String> {
    response
        .text
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| response.json.as_ref().map(Value::to_string))
}

fn response_preview(response: &UnifiedResponse) -> String {
    answer_text(response)
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect()
}

/// Calls `provider.generate` and deserializes into `T`.
/// The expected shape is also written in the prompt, because some proxies drop the schema.
/// Plan Section 6: an invalid answer is sent back ONCE with the problem and the shape, and the
/// call fails permanently if the second answer is still invalid.
/// A truncated response is not retried unchanged because it would be cut off again.
pub async fn generate_validated_json<T: DeserializeOwned>(
    provider: &dyn LlmProvider,
    req: UnifiedRequest,
) -> Result<(T, UnifiedResponse)> {
    generate_validated_json_with_check(provider, req, |_| Ok(())).await
}

/// Same as `generate_validated_json`, plus a semantic/quality check on the parsed output.
/// When `check` returns `Err(problem)`, the model is asked once to fix it before failing.
pub async fn generate_validated_json_with_check<T, F>(
    provider: &dyn LlmProvider,
    mut req: UnifiedRequest,
    check: F,
) -> Result<(T, UnifiedResponse)>
where
    T: DeserializeOwned,
    F: Fn(&T) -> std::result::Result<(), String>,
{
    let schema = req.json_schema.clone();
    if let Some(schema) = &schema {
        req.system = format!(
            "{}\n\n{}",
            req.system.trim_end(),
            shape::instructions(schema)
        );
    }

    let first = provider.generate(req.clone()).await?;
    let problem = match read_answer::<T>(&first, schema.as_ref()) {
        Ok(parsed) => match check(&parsed) {
            Ok(()) => return Ok((parsed, first)),
            Err(problem) => problem,
        },
        Err(_) if is_truncated(&first.finish_reason) => return Err(truncated_error()),
        Err((problem, _)) => problem,
    };
    if let Some(text) = answer_text(&first) {
        req.messages.push(ChatMessage {
            role: "assistant".into(),
            parts: vec![ContentPart {
                text: Some(text),
                image_path: None,
            }],
        });
    }
    req.messages.push(ChatMessage {
        role: "user".into(),
        parts: vec![ContentPart {
            text: Some(shape::correction(schema.as_ref(), &problem)),
            image_path: None,
        }],
    });

    let second = provider.generate(req).await?;
    match read_answer::<T>(&second, schema.as_ref()) {
        Ok(parsed) => match check(&parsed) {
            Ok(()) => Ok((parsed, second)),
            Err(reason) => Err(InvalidOutput {
                truncated: false,
                detail: format!(
                    "Output quality validation failed twice: {reason} | AI trả về: {}",
                    response_preview(&second)
                ),
            }
            .into()),
        },
        Err(_) if is_truncated(&second.finish_reason) => Err(truncated_error()),
        Err((_, reason)) => Err(InvalidOutput {
            truncated: false,
            detail: format!(
                "JSON validation failed twice: {reason} | AI trả về: {}",
                response_preview(&second)
            ),
        }
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_and_raw_json() {
        let fenced = "```json\n{\"ok\": true, \"n\": 3}\n```";
        let v = parse_json_lenient(fenced).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["n"], 3);

        let with_think = "<think>checking panel 1...</think>\nHere is the result:\n```json\n{\"decisions\":[{\"panel_id\":\"p1\",\"is_story\":false,\"reason\":\"credit\"}]}\n```";
        let v2 = parse_json_lenient(with_think).unwrap();
        assert_eq!(v2["decisions"][0]["is_story"], false);
    }

    #[test]
    fn normalizes_custom_proxy_chat_endpoints() {
        assert_eq!(
            resolve_openai_chat_url(Some("https://oxy.portfolio-platform.store/api-proxy"), true),
            "https://oxy.portfolio-platform.store/api-proxy/v1/chat/completions"
        );
        assert_eq!(
            resolve_openai_chat_url(
                Some("https://oxy.portfolio-platform.store/api-proxy/v1/"),
                true
            ),
            "https://oxy.portfolio-platform.store/api-proxy/v1/chat/completions"
        );
    }

    #[test]
    fn prepare_image_jpeg_bytes_keeps_high_res_and_passthrough_skips_recompression() {
        let root = std::env::temp_dir().join(format!("vision-prep-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let wide_png = root.join("wide.png");
        image::RgbImage::from_pixel(2400, 1200, image::Rgb([30, 120, 210]))
            .save(&wide_png)
            .unwrap();
        let wide_jpg_bytes = prepare_image_jpeg_bytes(&wide_png, None).unwrap();
        assert!(wide_jpg_bytes.starts_with(&[0xFF, 0xD8]));
        let wide_dec = image::load_from_memory(&wide_jpg_bytes).unwrap();
        assert_eq!((wide_dec.width(), wide_dec.height()), (1600, 800));

        let tall_png = root.join("tall.png");
        image::RgbImage::from_pixel(900, 2400, image::Rgb([200, 80, 40]))
            .save(&tall_png)
            .unwrap();
        let tall_jpg_bytes = prepare_image_jpeg_bytes(&tall_png, None).unwrap();
        let tall_dec = image::load_from_memory(&tall_jpg_bytes).unwrap();
        assert_eq!((tall_dec.width(), tall_dec.height()), (768, 2048));

        let cached_jpg = root.join("cached.jpg");
        std::fs::write(&cached_jpg, &wide_jpg_bytes).unwrap();
        let b64 = encode_part_image(&cached_jpg).unwrap();
        let roundtrip = base64::engine::general_purpose::STANDARD.decode(&b64).unwrap();
        assert_eq!(roundtrip, wide_jpg_bytes, "must pass JPEG through without double-compression");

        let _ = std::fs::remove_dir_all(&root);
    }
}
