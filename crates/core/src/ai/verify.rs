use crate::models::{ProviderCheckResult, ProviderId};
use crate::secrets::{get_provider_api_key, redact_secrets};
use reqwest::Client;
use serde_json::Value;
use std::time::{Duration, Instant};

fn build_http_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
}

/// Verifies the stored API key for `provider` and dynamically fetches its model list.
/// Plan Section 6: never hard-code model IDs — query each provider's model listing endpoint.
pub async fn verify_provider_key_and_list_models(provider: ProviderId) -> ProviderCheckResult {
    let start = Instant::now();
    let api_key = match get_provider_api_key(provider) {
        Ok(Some(k)) => k,
        Ok(None) => {
            return ProviderCheckResult {
                provider,
                ok: false,
                models: vec![],
                latency_ms: start.elapsed().as_millis() as u64,
                error: Some("Chưa lưu API key cho provider này.".into()),
            };
        }
        Err(e) => {
            return ProviderCheckResult {
                provider,
                ok: false,
                models: vec![],
                latency_ms: start.elapsed().as_millis() as u64,
                error: Some(redact_secrets(&e.to_string())),
            };
        }
    };

    let client = match build_http_client() {
        Ok(c) => c,
        Err(e) => {
            return ProviderCheckResult {
                provider,
                ok: false,
                models: vec![],
                latency_ms: start.elapsed().as_millis() as u64,
                error: Some(e.to_string()),
            };
        }
    };

    let response = match provider {
        ProviderId::OpenAi => {
            client
                .get("https://api.openai.com/v1/models")
                .bearer_auth(&api_key)
                .send()
                .await
        }
        ProviderId::Anthropic => {
            client
                .get("https://api.anthropic.com/v1/models")
                .header("x-api-key", &api_key)
                .header("anthropic-version", "2023-06-01")
                .send()
                .await
        }
        ProviderId::Gemini => {
            client
                .get("https://generativelanguage.googleapis.com/v1beta/models")
                .header("x-goog-api-key", &api_key)
                .send()
                .await
        }
    };

    let latency_ms = start.elapsed().as_millis() as u64;
    match response {
        Ok(resp) => {
            let status = resp.status();
            let body_text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return ProviderCheckResult {
                    provider,
                    ok: false,
                    models: vec![],
                    latency_ms,
                    error: Some(format!(
                        "HTTP {}: {}",
                        status.as_u16(),
                        redact_secrets(&body_text.chars().take(280).collect::<String>())
                    )),
                };
            }

            let models = parse_model_ids(provider, &body_text);
            ProviderCheckResult {
                provider,
                ok: true,
                models,
                latency_ms,
                error: None,
            }
        }
        Err(err) => ProviderCheckResult {
            provider,
            ok: false,
            models: vec![],
            latency_ms,
            error: Some(redact_secrets(&err.to_string())),
        },
    }
}

fn parse_model_ids(provider: ProviderId, body: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return vec![];
    };

    let mut ids: Vec<String> = match provider {
        ProviderId::OpenAi | ProviderId::Anthropic => val
            .get("data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str).map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        ProviderId::Gemini => val
            .get("models")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.get("name")
                            .and_then(Value::as_str)
                            .map(|s| s.strip_prefix("models/").unwrap_or(s).to_string())
                    })
                    .collect()
            })
            .unwrap_or_default(),
    };

    ids.sort();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_and_gemini_model_lists() {
        let oa = r#"{"data":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"}]}"#;
        assert_eq!(
            parse_model_ids(ProviderId::OpenAi, oa),
            vec!["gpt-4o".to_string(), "gpt-4o-mini".to_string()]
        );

        let gem = r#"{"models":[{"name":"models/gemini-2.5-pro"},{"name":"models/gemini-2.5-flash"}]}"#;
        assert_eq!(
            parse_model_ids(ProviderId::Gemini, gem),
            vec![
                "gemini-2.5-flash".to_string(),
                "gemini-2.5-pro".to_string()
            ]
        );
    }
}
