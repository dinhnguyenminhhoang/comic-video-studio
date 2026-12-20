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
    pub fn fallback_profile(&self, task: &str) -> Option<&TaskProfile> {
        self.task_profiles.get(&format!("{task}_fallback"))
            .filter(|profile| !profile.model.trim().is_empty())
    }
    pub fn fallback_retries_for(&self, task: &str) -> u32 {
        self.task_profiles.get(task).and_then(|profile| profile.fallback_retries)
            .unwrap_or(self.fallback_retries).min(crate::models::MAX_FALLBACK_RETRIES)
    }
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
        ensure!((1..=crate::models::MAX_CONCURRENCY).contains(&self.api_concurrency), "Số tác vụ AI/API phải từ 1 đến 64.");
        ensure!((1..=crate::models::MAX_CONCURRENCY).contains(&self.tts_concurrency), "Số tác vụ TTS phải từ 1 đến 64.");
        ensure!(self.fallback_retries <= crate::models::MAX_FALLBACK_RETRIES, "Số retry trước fallback phải từ 0 đến 10.");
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
        for (task, profile) in &self.task_profiles {
            ensure!(profile.fallback_retries.is_none_or(|value| value <= crate::models::MAX_FALLBACK_RETRIES), "Số retry trước fallback không hợp lệ ({task}).");
            self.task_connection(profile)?;
            if matches!(
                task.as_str(),
                "story_memory"
                    | "story_memory_fallback"
                    | "continuity_review"
                    | "vision_scene_fallback"
                    | "script_fallback"
            ) {
                ensure!(
                    !profile.model.trim().is_empty(),
                    "Chưa chọn model AI ({task})."
                );
            }
            if let Some(tokens) = profile.max_output_tokens {
                ensure!(
                    (1..=1_048_576).contains(&tokens),
                    "Giới hạn token không hợp lệ ({task})."
                );
            }
            if let Some(seconds) = profile.timeout_secs {
                ensure!(
                    (1..=86_400).contains(&seconds),
                    "Thời gian chờ không hợp lệ ({task})."
                );
            }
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

    #[test]
    fn missing_or_empty_execution_settings_keep_existing_profiles() {
        let mut settings = AppSettings::default();
        settings.api_concurrency = 30;
        let mut profile = settings.task_profiles["vision_scene"].clone();
        profile.model = "explicit-fallback".into();
        settings.task_profiles.insert("vision_scene_fallback".into(), profile);
        let mut value = serde_json::to_value(&settings).unwrap();
        value.as_object_mut().unwrap().remove("tts_concurrency");
        value.as_object_mut().unwrap().remove("fallback_retries");
        let loaded = decode_settings(&value.to_string()).unwrap();
        assert_eq!(loaded.api_concurrency, 30);
        assert_eq!(loaded.tts_concurrency, 4);
        assert_eq!(loaded.fallback_retries_for("vision_scene"), 1);
        assert_eq!(loaded.task_profiles["vision_scene_fallback"].model, "explicit-fallback");
        for empty in [serde_json::Value::Null, serde_json::json!(""), serde_json::json!(0), serde_json::json!(-1)] {
            value["tts_concurrency"] = empty;
            let loaded = decode_settings(&value.to_string()).unwrap();
            assert_eq!(loaded.tts_concurrency, 4);
            assert_eq!(loaded.task_profiles["vision_scene_fallback"].model, "explicit-fallback");
        }
        value["fallback_retries"] = serde_json::Value::Null;
        assert_eq!(decode_settings(&value.to_string()).unwrap().fallback_retries, 1);
    }

    #[test]
    fn retry_zero_and_task_override_are_preserved() {
        let mut settings = AppSettings::default();
        assert!(settings.fallback_profile("script").is_none());
        let blank = settings.task_profiles["script"].clone();
        settings.task_profiles.insert("script_fallback".into(), blank);
        assert!(settings.fallback_profile("script").is_none());
        settings.task_profiles.remove("script_fallback");
        settings.fallback_retries = 3;
        assert_eq!(settings.fallback_retries_for("script"), 3);
        settings.task_profiles.get_mut("script").unwrap().fallback_retries = Some(0);
        let loaded = decode_settings(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(loaded.fallback_retries_for("script"), 0);
        assert_eq!(loaded.fallback_retries_for("vision_scene"), 3);
        settings.tts_concurrency = 65;
        assert!(settings.validate_providers().is_err());
        settings.tts_concurrency = 4;
        settings.task_profiles.get_mut("script").unwrap().fallback_retries = Some(11);
        assert!(settings.validate_providers().is_err());
    }

    #[test]
    fn legacy_profiles_keep_their_defaults() {
        let raw = serde_json::to_string(&AppSettings::default()).unwrap();
        assert!(!raw.contains("timeout_secs") && !raw.contains("max_output_tokens"));
        let settings = decode_settings(&raw).unwrap();
        settings.validate_providers().unwrap();
        assert!(!settings.task_profiles.contains_key("story_memory"));
        assert!(!settings.task_profiles.contains_key("continuity_review"));
    }

    #[test]
    fn optional_profiles_round_trip_and_validate_limits() {
        let mut settings = AppSettings::default();
        for key in [
            "story_memory",
            "story_memory_fallback",
            "continuity_review",
            "vision_scene_fallback",
            "script_fallback",
        ] {
            let mut profile = settings.task_profiles["translate"].clone();
            profile.model = key.to_string();
            profile.max_output_tokens = Some(16384);
            profile.timeout_secs = Some(120);
            settings.task_profiles.insert(key.into(), profile);
        }
        let mut loaded = decode_settings(&serde_json::to_string(&settings).unwrap()).unwrap();
        loaded.validate_providers().unwrap();
        assert_eq!(
            loaded.task_profiles["vision_scene_fallback"].model,
            "vision_scene_fallback"
        );
        assert_eq!(
            loaded.task_profiles["script_fallback"].model,
            "script_fallback"
        );
        assert_eq!(loaded.task_profiles["script"].timeout_secs, None);
        assert_eq!(loaded.task_profiles["vision_scene"].timeout_secs, None);
        assert_eq!(
            loaded.task_profiles["story_memory"].max_output_tokens,
            Some(16384)
        );
        assert_eq!(
            loaded.task_profiles["story_memory_fallback"].timeout_secs,
            Some(120)
        );
        assert_eq!(loaded.task_profiles["translate"].timeout_secs, None);
        for (tokens, timeout) in [(0, 1), (1_048_577, 1), (1, 0), (1, 86_401)] {
            let profile = loaded.task_profiles.get_mut("continuity_review").unwrap();
            profile.max_output_tokens = Some(tokens);
            profile.timeout_secs = Some(timeout);
            assert!(loaded.validate_providers().is_err());
        }
    }
}
