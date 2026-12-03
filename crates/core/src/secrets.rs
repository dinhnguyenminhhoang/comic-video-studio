use crate::models::ProviderId;
use anyhow::{Result, ensure};
use keyring::Entry;
use serde::{Deserialize, Serialize};

const SERVICE_NAME: &str = "com.comicvideo.studio.en";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyStatus {
    pub provider: ProviderId,
    pub custom_provider_id: Option<String>,
    pub configured: bool,
    pub last4: Option<String>,
}

fn entry_for(account: &str) -> Result<Entry> {
    Ok(Entry::new(SERVICE_NAME, account)?)
}

fn provider_key_account(provider: ProviderId, custom_provider_id: Option<&str>) -> Result<String> {
    ensure!(
        provider == ProviderId::Custom || custom_provider_id.is_none(),
        "Chỉ Custom Proxy mới có ID cấu hình riêng."
    );
    if let Some(id) = custom_provider_id {
        crate::settings::validate_custom_provider_id(id)?;
        if id != "custom" {
            return Ok(format!("api_key:custom:{id}"));
        }
    }
    Ok(format!("api_key:{}", provider.as_str()))
}

/// Stores an API key in Windows Credential Manager (one-way from UI -> Rust).
pub fn set_provider_api_key(
    provider: ProviderId,
    custom_provider_id: Option<&str>,
    api_key: &str,
) -> Result<()> {
    let account = provider_key_account(provider, custom_provider_id)?;
    let entry = entry_for(&account)?;
    entry.set_password(api_key.trim())?;
    Ok(())
}

pub fn delete_provider_api_key(
    provider: ProviderId,
    custom_provider_id: Option<&str>,
) -> Result<()> {
    let account = provider_key_account(provider, custom_provider_id)?;
    let entry = entry_for(&account)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Reads the raw API key for internal Rust HTTP requests only (never return to UI).
pub fn get_provider_api_key(
    provider: ProviderId,
    custom_provider_id: Option<&str>,
) -> Result<Option<String>> {
    let account = provider_key_account(provider, custom_provider_id)?;
    let entry = entry_for(&account)?;
    match entry.get_password() {
        Ok(secret) if !secret.is_empty() => Ok(Some(secret)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Safe metadata returned to the frontend (masked to last 4 chars only).
pub fn get_provider_key_status(
    provider: ProviderId,
    custom_provider_id: Option<&str>,
) -> Result<KeyStatus> {
    let secret = get_provider_api_key(provider, custom_provider_id)?;
    let last4 = secret.as_ref().map(|s| {
        let chars: Vec<char> = s.chars().collect();
        let start = chars.len().saturating_sub(4);
        chars[start..].iter().collect()
    });
    Ok(KeyStatus {
        provider,
        custom_provider_id: custom_provider_id.map(String::from),
        configured: secret.is_some(),
        last4,
    })
}

/// Generic named secret helpers (e.g., Google Drive OAuth client_id / client_secret / refresh_token).
pub fn set_named_secret(name: &str, value: &str) -> Result<()> {
    let account = format!("secret:{name}");
    let entry = entry_for(&account)?;
    if value.trim().is_empty() {
        let _ = entry.delete_credential();
    } else {
        entry.set_password(value.trim())?;
    }
    Ok(())
}

pub fn get_named_secret(name: &str) -> Result<Option<String>> {
    let account = format!("secret:{name}");
    let entry = entry_for(&account)?;
    match entry.get_password() {
        Ok(secret) if !secret.is_empty() => Ok(Some(secret)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn mask_last4(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let start = chars.len().saturating_sub(4);
    chars[start..].iter().collect()
}

/// Redacts sensitive headers and API key-like tokens before writing logs or error bundles.
pub fn redact_secrets(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        if lower.contains("authorization:")
            || lower.contains("x-api-key:")
            || lower.contains("x-goog-api-key:")
        {
            if let Some((prefix, _)) = line.split_once(':') {
                result.push_str(prefix);
                result.push_str(": [REDACTED]");
                if line.ends_with('\n') {
                    result.push('\n');
                }
                continue;
            }
        }
        result.push_str(&redact_inline_tokens(line));
    }
    result
}

fn redact_inline_tokens(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        let rest = &line[idx..];
        let is_secret_prefix = rest.starts_with("sk-")
            || rest.starts_with("AIza")
            || rest.starts_with("GOCSPX-")
            || rest.starts_with("1//")
            || rest.starts_with("Bearer ");

        if is_secret_prefix {
            if rest.starts_with("Bearer ") {
                out.push_str("Bearer [REDACTED]");
                // Advance past "Bearer " + token chars
                for _ in 0..6 {
                    chars.next();
                }
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            } else {
                out.push_str("[REDACTED_KEY]");
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_proxy_credentials_are_isolated_and_keep_the_legacy_account() {
        assert_eq!(
            provider_key_account(ProviderId::Custom, None).unwrap(),
            "api_key:custom"
        );
        assert_eq!(
            provider_key_account(ProviderId::Custom, Some("custom")).unwrap(),
            "api_key:custom"
        );
        let second = provider_key_account(ProviderId::Custom, Some("proxy-2")).unwrap();
        let third = provider_key_account(ProviderId::Custom, Some("proxy-3")).unwrap();
        assert_eq!(second, "api_key:custom:proxy-2");
        assert_ne!(second, third);
        assert_eq!(
            provider_key_account(ProviderId::OpenAi, None).unwrap(),
            "api_key:openai"
        );
        assert!(provider_key_account(ProviderId::OpenAi, Some("proxy-2")).is_err());
        assert!(provider_key_account(ProviderId::Custom, Some("bad:id")).is_err());
    }

    #[test]
    fn redacts_headers_and_key_prefixes() {
        let sample = "Authorization: Bearer sk-ant-api03-1234567890\nx-api-key: secret\nurl?key=AIzaSyAbCdEf123456&ok=1";
        let cleaned = redact_secrets(sample);
        assert!(!cleaned.contains("sk-ant"));
        assert!(!cleaned.contains("secret"));
        assert!(!cleaned.contains("AIzaSy"));
        assert!(cleaned.contains("Authorization: [REDACTED]"));
        assert!(cleaned.contains("x-api-key: [REDACTED]"));
        assert!(cleaned.contains("[REDACTED_KEY]"));
    }
}
