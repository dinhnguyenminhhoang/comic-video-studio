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

pub fn resolve_models_urls(provider: ProviderId, custom_base_url: Option<&str>) -> Vec<String> {
    let custom = custom_base_url
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty());

    match (provider, custom) {
        (ProviderId::OpenAi, None) => vec!["https://api.openai.com/v1/models".into()],
        (ProviderId::Anthropic, None) => vec!["https://api.anthropic.com/v1/models".into()],
        (ProviderId::Gemini, None) => {
            vec!["https://generativelanguage.googleapis.com/v1beta/models".into()]
        }
        (ProviderId::Custom, None) => {
            vec![
                "https://oxy.portfolio-platform.store/api-proxy/v1/models".into(),
                "https://oxy.portfolio-platform.store/api-proxy/models".into(),
            ]
        }
        (ProviderId::OpenAi | ProviderId::Custom, Some(base)) => {
            if base.ends_with("/models") {
                vec![base.to_string()]
            } else if base.ends_with("/v1") {
                vec![format!("{base}/models")]
            } else {
                vec![format!("{base}/v1/models"), format!("{base}/models")]
            }
        }
        (ProviderId::Anthropic, Some(base)) => {
            if base.ends_with("/models") {
                vec![base.to_string()]
            } else if base.ends_with("/v1") {
                vec![format!("{base}/models")]
            } else {
                vec![format!("{base}/v1/models"), format!("{base}/models")]
            }
        }
        (ProviderId::Gemini, Some(base)) => {
            if base.ends_with("/models") {
                vec![base.to_string()]
            } else if base.ends_with("/v1beta") {
                vec![format!("{base}/models")]
            } else {
                vec![
                    format!("{base}/v1beta/models"),
                    format!("{base}/v1/models"),
                    format!("{base}/models"),
                ]
            }
        }
    }
}

/// Verifies the stored API key for `provider` (using optional custom proxy Base URL)
/// and dynamically fetches its model list.
pub async fn verify_provider_key_and_list_models(
    provider: ProviderId,
    custom_base_url: Option<&str>,
    custom_provider_id: Option<&str>,
) -> ProviderCheckResult {
    let start = Instant::now();
    let api_key = match get_provider_api_key(provider, custom_provider_id) {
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

    let candidate_urls = resolve_models_urls(provider, custom_base_url);
    let mut last_error: Option<String> = None;

    for url in &candidate_urls {
        let req = match provider {
            ProviderId::OpenAi | ProviderId::Custom => client.get(url).bearer_auth(&api_key),
            ProviderId::Anthropic => client
                .get(url)
                .header("x-api-key", &api_key)
                .header("anthropic-version", "2023-06-01"),
            ProviderId::Gemini => client.get(url).header("x-goog-api-key", &api_key),
        };

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let body_text = resp.text().await.unwrap_or_default();
                if status.is_success() {
                    let models = parse_model_ids(provider, &body_text);
                    return ProviderCheckResult {
                        provider,
                        ok: true,
                        models,
                        latency_ms: start.elapsed().as_millis() as u64,
                        error: None,
                    };
                }
                last_error = Some(format!(
                    "HTTP {} ({url}): {}",
                    status.as_u16(),
                    redact_secrets(&body_text.chars().take(280).collect::<String>())
                ));
                // Only fall through to next URL variant on 404/405
                if status.as_u16() != 404 && status.as_u16() != 405 {
                    break;
                }
            }
            Err(err) => {
                last_error = Some(redact_secrets(&err.to_string()));
                break;
            }
        }
    }

    ProviderCheckResult {
        provider,
        ok: false,
        models: vec![],
        latency_ms: start.elapsed().as_millis() as u64,
        error: last_error,
    }
}

fn parse_model_ids(provider: ProviderId, body: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return vec![];
    };

    let mut ids: Vec<String> = match provider {
        ProviderId::OpenAi | ProviderId::Anthropic | ProviderId::Custom => {
            if let Some(arr) = val.get("data").and_then(Value::as_array) {
                arr.iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str).map(String::from))
                    .collect()
            } else if let Some(arr) = val.get("models").and_then(Value::as_array) {
                arr.iter()
                    .filter_map(|item| {
                        item.get("id")
                            .or_else(|| item.get("name"))
                            .and_then(Value::as_str)
                            .map(|s| s.strip_prefix("models/").unwrap_or(s).to_string())
                    })
                    .collect()
            } else {
                vec![]
            }
        }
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

    #[test]
    fn resolves_custom_proxy_models_urls_cleanly() {
        let urls = resolve_models_urls(
            ProviderId::Custom,
            Some("https://oxy.portfolio-platform.store/api-proxy/"),
        );
        assert_eq!(
            urls,
            vec![
                "https://oxy.portfolio-platform.store/api-proxy/v1/models",
                "https://oxy.portfolio-platform.store/api-proxy/models",
            ]
        );

        let v1_urls = resolve_models_urls(
            ProviderId::Custom,
            Some("https://oxy.portfolio-platform.store/api-proxy/v1"),
        );
        assert_eq!(
            v1_urls,
            vec!["https://oxy.portfolio-platform.store/api-proxy/v1/models"]
        );
    }
}
