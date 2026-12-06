use crate::db::{get_setting, set_setting};
use crate::models::{AppSettings, CustomProviderConfig, ProviderId, TaskProfile};
use anyhow::{Context, Result, ensure};
use sqlx::SqlitePool;
use std::collections::HashSet;

const SETTINGS_KEY: &str = "app_settings_v1";

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProviderConnection<'a> {
    pub provider: ProviderId,
    pub custom_provider_id: Option<&'a str>,
    pub base_url: Option<&'a str>,
}

pub fn validate_custom_provider_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "ID Custom Proxy không hợp lệ."
    );
    Ok(())
}

impl AppSettings {
    pub fn provider_connection(
        &self,
        provider: ProviderId,
        custom_provider_id: Option<&str>,
    ) -> Result<ProviderConnection<'_>> {
        if provider != ProviderId::Custom {
            ensure!(
                custom_provider_id.is_none(),
                "Chỉ Custom Proxy mới có ID cấu hình riêng."
            );
            return Ok(ProviderConnection {
                provider,
                custom_provider_id: None,
                base_url: self.provider_base_urls.get(&provider).map(String::as_str),
            });
        }
        // The original credential account remains attached to the legacy `custom` ID.
        let id = custom_provider_id.unwrap_or("custom");
        let config = self
            .custom_providers
            .iter()
            .find(|p| p.id == id)
            .with_context(|| {
                format!("Không tìm thấy Custom Proxy '{id}'. Hãy chọn lại trong Cài đặt.")
            })?;
        ensure!(
            !config.base_url.trim().is_empty(),
            "Chưa nhập Base URL cho {}.",
            config.name
        );
        Ok(ProviderConnection {
            provider,
            custom_provider_id: Some(&config.id),
            base_url: Some(config.base_url.trim()),
        })
    }

    pub fn task_connection(&self, profile: &TaskProfile) -> Result<ProviderConnection<'_>> {
        self.provider_connection(profile.provider, profile.custom_provider_id.as_deref())
    }

    pub fn validate_providers(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for config in &self.custom_providers {
            validate_custom_provider_id(&config.id)?;
            ensure!(
                ids.insert(&config.id),
                "ID Custom Proxy bị trùng: {}.",
                config.id
            );
            ensure!(!config.name.trim().is_empty(), "Hãy nhập tên Custom Proxy.");
            let url = url::Url::parse(config.base_url.trim())
                .with_context(|| format!("Base URL của {} không hợp lệ.", config.name))?;
            ensure!(
                matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
                "Base URL của {} phải bắt đầu bằng http:// hoặc https://.",
                config.name
            );
            ensure!(
                url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "Base URL của {} chỉ được chứa địa chỉ endpoint, không chứa thông tin đăng nhập, query hoặc fragment.",
                config.name
            );
        }
        for profile in self.task_profiles.values() {
            self.task_connection(profile)?;
        }
        Ok(())
    }
}

fn decode_settings(raw: &str) -> Result<AppSettings> {
    let value: serde_json::Value = serde_json::from_str(raw)?;
    let mut parsed: AppSettings = serde_json::from_value(value.clone())?;
    if value.get("custom_providers").is_none() {
        let base_url = parsed
            .provider_base_urls
            .get(&ProviderId::Custom)
            .filter(|url| !url.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| AppSettings::default().custom_providers[0].base_url.clone());
        parsed.custom_providers = vec![CustomProviderConfig {
            id: "custom".into(),
            name: "Custom 1".into(),
            base_url,
        }];
        for profile in parsed.task_profiles.values_mut() {
            if profile.provider == ProviderId::Custom {
                profile.custom_provider_id = Some("custom".into());
            }
        }
    }
    Ok(parsed)
}

pub async fn load_settings(pool: &SqlitePool) -> Result<AppSettings> {
    match get_setting(pool, SETTINGS_KEY).await? {
        Some(raw) => {
            let parsed = decode_settings(&raw).unwrap_or_default();
            Ok(parsed)
        }
        None => Ok(AppSettings::default()),
    }
}

pub async fn save_settings(pool: &SqlitePool, settings: &AppSettings) -> Result<()> {
    settings.validate_providers()?;
    let serialized = serde_json::to_string_pretty(settings)?;
    set_setting(pool, SETTINGS_KEY, &serialized).await
}
