pub mod batch;
pub mod character_guard;
pub(crate) mod continuity;
pub(crate) mod fallback;
pub mod handoff;
pub mod pipeline;
pub mod pricing;
pub mod prompts;
pub mod providers;
pub mod rate_limit;
pub mod shape;
pub mod verify;
pub mod vietnamese;

use crate::models::{ProviderId, TokenUsage};
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCaps {
    pub vision: bool,
    pub json_schema: bool,
    pub max_images: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: String,
    pub caps: ProviderCaps,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentPart {
    pub text: Option<String>,
    pub image_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub parts: Vec<ContentPart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<ChatMessage>,
    pub json_schema: Option<serde_json::Value>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedResponse {
    pub text: Option<String>,
    pub json: Option<serde_json::Value>,
    pub usage: TokenUsage,
    pub finish_reason: String,
    pub raw_id: Option<String>,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn output_retries(&self) -> u32 { crate::models::default_fallback_retries() }
    fn id(&self) -> ProviderId;
    fn caps(&self, model: &str) -> ProviderCaps;
    async fn list_models(&self) -> Result<Vec<ModelInfo>>;
    async fn generate(&self, req: UnifiedRequest) -> Result<UnifiedResponse>;
}
