use crate::db::{get_setting, set_setting};
use crate::models::AppSettings;
use anyhow::Result;
use sqlx::SqlitePool;

const SETTINGS_KEY: &str = "app_settings_v1";

pub async fn load_settings(pool: &SqlitePool) -> Result<AppSettings> {
    match get_setting(pool, SETTINGS_KEY).await? {
        Some(raw) => {
            let parsed: AppSettings = serde_json::from_str(&raw).unwrap_or_default();
            Ok(parsed)
        }
        None => Ok(AppSettings::default()),
    }
}

pub async fn save_settings(pool: &SqlitePool, settings: &AppSettings) -> Result<()> {
    let serialized = serde_json::to_string_pretty(settings)?;
    set_setting(pool, SETTINGS_KEY, &serialized).await
}
