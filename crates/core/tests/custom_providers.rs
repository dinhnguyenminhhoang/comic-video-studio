//! Exercise per-proxy credentials and HTTP routing without using real provider keys or services.
//! Temporary Windows credentials use unique IDs and are removed even if an assertion fails.
#![cfg(windows)]

use pipeline_core::ai::providers::HttpLlmProvider;
use pipeline_core::ai::verify::verify_provider_key_and_list_models;
use pipeline_core::ai::{LlmProvider, UnifiedRequest};
use pipeline_core::models::{AppSettings, CustomProviderConfig, ProviderId};
use pipeline_core::secrets::{
    delete_provider_api_key, get_provider_api_key, get_provider_key_status, set_provider_api_key,
};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct TestCredentials(Vec<String>);

impl Drop for TestCredentials {
    fn drop(&mut self) {
        for id in &self.0 {
            let _ = delete_provider_api_key(ProviderId::Custom, Some(id));
        }
    }
}

#[tokio::test]
async fn selected_proxy_uses_its_own_key_for_models_and_chat() {
    let credentials = TestCredentials(vec![
        format!("qa-{}", uuid::Uuid::new_v4()),
        format!("qa-{}", uuid::Uuid::new_v4()),
    ]);
    let keys = ["sk-local-fixture-1111", "sk-local-fixture-2222"];
    for (id, key) in credentials.0.iter().zip(keys) {
        set_provider_api_key(ProviderId::Custom, Some(id), key).unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let received = requests.clone();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut data = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let count = stream.read(&mut buffer).await.unwrap();
                if count == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..count]);
                if data.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let header = String::from_utf8_lossy(&data);
            let path = header
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .to_string();
            let auth = header
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.trim().to_string())
                .unwrap_or_default();
            received.lock().unwrap().push((path.clone(), auth));
            let proxy = if path.starts_with("/two/") {
                "two"
            } else {
                "one"
            };
            let body = if path.ends_with("/models") {
                serde_json::json!({"data":[{"id":format!("{proxy}-model")}]}).to_string()
            } else {
                serde_json::json!({"choices":[{"message":{"content":proxy},"finish_reason":"stop"}]}).to_string()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let mut settings = AppSettings::default();
    settings.custom_providers = credentials
        .0
        .iter()
        .zip(["one", "two"])
        .map(|(id, name)| CustomProviderConfig {
            id: id.clone(),
            name: name.into(),
            base_url: format!("http://{address}/{name}/v1"),
        })
        .collect();
    let mut identities = Vec::new();
    for (index, expected) in ["one", "two"].into_iter().enumerate() {
        let config = &settings.custom_providers[index];
        let checked = verify_provider_key_and_list_models(
            ProviderId::Custom,
            Some(&config.base_url),
            Some(&config.id),
        )
        .await;
        assert!(checked.ok, "{:?}", checked.error);
        assert_eq!(checked.models, [format!("{expected}-model")]);
        let mut profile = settings.task_profiles["translate"].clone();
        profile.custom_provider_id = Some(config.id.clone());
        let provider = HttpLlmProvider::from_profile(&settings, &profile).unwrap();
        identities.push(provider.cache_identity());
        let response = provider
            .generate(UnifiedRequest {
                model: "shared-model".into(),
                system: "Local test".into(),
                messages: vec![],
                json_schema: None,
                temperature: None,
                max_tokens: None,
            })
            .await
            .unwrap();
        assert_eq!(response.text.as_deref(), Some(expected));
        let status = get_provider_key_status(ProviderId::Custom, Some(&config.id)).unwrap();
        assert_eq!(
            status.custom_provider_id.as_deref(),
            Some(config.id.as_str())
        );
        assert_eq!(
            status.last4.as_deref(),
            Some(if index == 0 { "1111" } else { "2222" })
        );
    }
    assert_ne!(identities[0], identities[1]);
    let hits = requests.lock().unwrap().clone();
    assert_eq!(hits.len(), 4);
    for (path, auth) in &hits {
        assert_eq!(
            auth,
            &format!(
                "Bearer {}",
                if path.starts_with("/one/") {
                    keys[0]
                } else {
                    keys[1]
                }
            )
        );
    }

    delete_provider_api_key(ProviderId::Custom, Some(&credentials.0[0])).unwrap();
    assert!(
        get_provider_api_key(ProviderId::Custom, Some(&credentials.0[0]))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        get_provider_api_key(ProviderId::Custom, Some(&credentials.0[1]))
            .unwrap()
            .as_deref(),
        Some(keys[1])
    );
    server.abort();
}
