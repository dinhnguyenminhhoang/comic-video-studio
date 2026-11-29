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

#[cfg(test)]
mod tests {
    use super::*;

    fn with_second_proxy() -> AppSettings {
        let mut settings = AppSettings::default();
        settings.custom_providers.push(CustomProviderConfig {
            id: "proxy-2".into(),
            name: "Custom 2".into(),
            base_url: "http://127.0.0.1:12345/v1".into(),
        });
        settings
            .task_profiles
            .get_mut("translate")
            .unwrap()
            .custom_provider_id = Some("proxy-2".into());
        settings
    }

    #[test]
    fn migrates_legacy_proxy_without_changing_endpoint_or_task_models() {
        let mut legacy = serde_json::to_value(AppSettings::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("custom_providers");
        legacy["provider_base_urls"]["custom"] = serde_json::json!("https://legacy.example/v1");
        for profile in legacy["task_profiles"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            profile
                .as_object_mut()
                .unwrap()
                .remove("custom_provider_id");
            profile["model"] = serde_json::json!("existing-model");
        }
        let migrated = decode_settings(&legacy.to_string()).unwrap();
        assert_eq!(migrated.custom_providers.len(), 1);
        assert_eq!(migrated.custom_providers[0].id, "custom");
        for profile in migrated.task_profiles.values() {
            let connection = migrated.task_connection(profile).unwrap();
            assert_eq!(connection.base_url, Some("https://legacy.example/v1"));
            assert_eq!(connection.custom_provider_id, Some("custom"));
            assert_eq!(profile.model, "existing-model");
        }
        migrated.validate_providers().unwrap();
    }

    #[test]
    fn routes_each_task_to_its_selected_proxy_and_keeps_builtin_overrides() {
        let mut settings = with_second_proxy();
        settings
            .provider_base_urls
            .insert(ProviderId::OpenAi, "https://openai.example/v1".into());
        settings.validate_providers().unwrap();
        let connection = settings
            .task_connection(&settings.task_profiles["translate"])
            .unwrap();
        assert_eq!(connection.custom_provider_id, Some("proxy-2"));
        assert_eq!(connection.base_url, Some("http://127.0.0.1:12345/v1"));
        let original = settings
            .task_connection(&settings.task_profiles["script"])
            .unwrap();
        assert_eq!(original.custom_provider_id, Some("custom"));
        assert_ne!(connection.base_url, original.base_url);
        let builtin = settings
            .provider_connection(ProviderId::OpenAi, None)
            .unwrap();
        assert_eq!(builtin.base_url, Some("https://openai.example/v1"));
        assert_eq!(builtin.custom_provider_id, None);
    }

    #[test]
    fn rejects_deleted_proxy_references_instead_of_using_another_proxy() {
        let mut settings = with_second_proxy();
        settings.custom_providers.retain(|p| p.id != "proxy-2");
        assert!(
            settings
                .task_connection(&settings.task_profiles["translate"])
                .is_err()
        );
        assert!(settings.validate_providers().is_err());
    }

    #[test]
    fn rejects_duplicate_ids_and_invalid_proxy_urls() {
        let mut settings = with_second_proxy();
        settings.custom_providers[1].id = "custom".into();
        assert!(settings.validate_providers().is_err());
        settings.custom_providers[1].id = "proxy-2".into();
        for invalid in [
            "",
            "invalid",
            "file:///C:/proxy",
            "https://user:password@example.com",
            "https://example.com?key=secret",
        ] {
            settings.custom_providers[1].base_url = invalid.into();
            assert!(settings.validate_providers().is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn explicitly_empty_custom_list_stays_empty_after_reload() {
        let mut settings = AppSettings::default();
        settings.custom_providers.clear();
        for profile in settings.task_profiles.values_mut() {
            profile.provider = ProviderId::OpenAi;
            profile.custom_provider_id = None;
        }
        settings.validate_providers().unwrap();
        let loaded = decode_settings(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(loaded.custom_providers.is_empty());
    }

    #[tokio::test]
    async fn persists_proxy_list_and_task_selection_and_rejects_invalid_update() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let settings = with_second_proxy();
        save_settings(&pool, &settings).await.unwrap();
        let loaded = load_settings(&pool).await.unwrap();
        assert_eq!(loaded.custom_providers.len(), 2);
        assert_eq!(
            loaded.task_profiles["translate"]
                .custom_provider_id
                .as_deref(),
            Some("proxy-2")
        );
        let mut invalid = loaded.clone();
        invalid.custom_providers.pop();
        assert!(save_settings(&pool, &invalid).await.is_err());
        assert_eq!(
            load_settings(&pool).await.unwrap().custom_providers.len(),
            2
        );
        pool.close().await;
    }
}
