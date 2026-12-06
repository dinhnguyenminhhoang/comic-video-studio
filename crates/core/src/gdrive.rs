use crate::db::{get_chapter_by_id, get_series_by_id, slugify, SqlitePool};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    BatchShortsDriveUploadResult, DriveUploadRecord, GoogleDriveCheckResult, GoogleDriveStatus,
    GoogleDriveUploadResult, JobStatus, LocalCleanupPreview, LocalCleanupResult, PipelineStep,
    ShortDriveUploadItemResult,
};
use crate::secrets::{get_named_secret, mask_last4, redact_secrets, set_named_secret};
use crate::settings::load_settings;
use crate::shorts::load_chapter_shorts_plan;
use crate::timeline::chapter_render_dir;
use crate::workspace::Workspace;
use anyhow::{anyhow, ensure, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use sqlx::Row;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;
use tokio::io::AsyncReadExt;
use tokio::sync::Mutex as AsyncMutex;

const CHUNK_SIZE: usize = 8 * 1024 * 1024; // 8 MiB (multiple of 256 KiB per Google Drive spec)
const SECRET_CLIENT_ID: &str = "gdrive_client_id";
const SECRET_CLIENT_SECRET: &str = "gdrive_client_secret";
const SECRET_REFRESH_TOKEN: &str = "gdrive_refresh_token";

#[derive(Debug, Clone)]
pub struct ResolvedDriveConfig {
    pub enabled: bool,
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    pub folder_id: String,
    pub auto_upload_1080p: bool,
    pub upload_srt: bool,
    pub auto_upload_shorts: bool,
    pub delete_local_after_upload: bool,
    pub source: String,
}

impl ResolvedDriveConfig {
    pub fn is_configured(&self) -> bool {
        !self.client_id.trim().is_empty()
            && !self.client_secret.trim().is_empty()
            && !self.refresh_token.trim().is_empty()
    }
}

/// Parses KEY=VALUE lines from a `.env` file (ignoring comments and empty lines).
pub fn parse_dotenv_str(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_string();
            let val = v
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

fn load_local_dotenv(ws: &Workspace) -> HashMap<String, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".env"));
        if let Some(p1) = cwd.parent() {
            candidates.push(p1.join(".env"));
            if let Some(p2) = p1.parent() {
                candidates.push(p2.join(".env"));
            }
        }
    }
    candidates.push(ws.root().join(".env"));

    for path in candidates {
        if path.exists() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let parsed = parse_dotenv_str(&text);
                if parsed.contains_key("GOOGLE_DRIVE_REFRESH_TOKEN")
                    || parsed.contains_key("GOOGLE_DRIVE_CLIENT_ID")
                {
                    return parsed;
                }
            }
        }
    }
    HashMap::new()
}

fn env_or_dotenv(dotenv: &HashMap<String, String>, key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| dotenv.get(key).cloned().filter(|v| !v.trim().is_empty()))
}

pub async fn resolve_drive_config(pool: &SqlitePool, ws: &Workspace) -> Result<ResolvedDriveConfig> {
    let settings = load_settings(pool).await.unwrap_or_default();
    let dotenv = load_local_dotenv(ws);

    let kr_cid = get_named_secret(SECRET_CLIENT_ID).ok().flatten();
    let kr_csec = get_named_secret(SECRET_CLIENT_SECRET).ok().flatten();
    let kr_rt = get_named_secret(SECRET_REFRESH_TOKEN).ok().flatten();

    let has_keyring = kr_cid.is_some() && kr_csec.is_some() && kr_rt.is_some();

    let client_id = kr_cid
        .or_else(|| env_or_dotenv(&dotenv, "GOOGLE_DRIVE_CLIENT_ID"))
        .unwrap_or_default();
    let client_secret = kr_csec
        .or_else(|| env_or_dotenv(&dotenv, "GOOGLE_DRIVE_CLIENT_SECRET"))
        .unwrap_or_default();
    let refresh_token = kr_rt
        .or_else(|| env_or_dotenv(&dotenv, "GOOGLE_DRIVE_REFRESH_TOKEN"))
        .unwrap_or_default();

    let env_enabled = env_or_dotenv(&dotenv, "STORAGE_GOOGLE_DRIVE_ENABLED")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);

    let folder_id = if !settings.google_drive.folder_id.trim().is_empty() {
        settings.google_drive.folder_id.trim().to_string()
    } else {
        env_or_dotenv(&dotenv, "GOOGLE_DRIVE_FOLDER_ID").unwrap_or_default()
    };

    let enabled = settings.google_drive.enabled || (env_enabled && !has_keyring);

    let source = if has_keyring {
        "credential_manager".to_string()
    } else if !client_id.is_empty() && !refresh_token.is_empty() {
        "dotenv".to_string()
    } else {
        "none".to_string()
    };

    Ok(ResolvedDriveConfig {
        enabled,
        client_id,
        client_secret,
        refresh_token,
        folder_id,
        auto_upload_1080p: settings.google_drive.auto_upload_1080p,
        upload_srt: settings.google_drive.upload_srt,
        auto_upload_shorts: settings.google_drive.auto_upload_shorts,
        delete_local_after_upload: settings.google_drive.delete_local_after_upload,
        source,
    })
}

pub fn save_google_drive_secrets(
    client_id: Option<&str>,
    client_secret: Option<&str>,
    refresh_token: Option<&str>,
) -> Result<()> {
    if let Some(cid) = client_id {
        if !cid.trim().is_empty() {
            set_named_secret(SECRET_CLIENT_ID, cid)?;
        }
    }
    if let Some(csec) = client_secret {
        if !csec.trim().is_empty() {
            set_named_secret(SECRET_CLIENT_SECRET, csec)?;
        }
    }
    if let Some(rt) = refresh_token {
        if !rt.trim().is_empty() {
            set_named_secret(SECRET_REFRESH_TOKEN, rt)?;
        }
    }
    Ok(())
}

pub fn clear_google_drive_secrets() -> Result<()> {
    set_named_secret(SECRET_CLIENT_ID, "")?;
    set_named_secret(SECRET_CLIENT_SECRET, "")?;
    set_named_secret(SECRET_REFRESH_TOKEN, "")?;
    Ok(())
}

pub async fn get_google_drive_status(pool: &SqlitePool, ws: &Workspace) -> Result<GoogleDriveStatus> {
    let cfg = resolve_drive_config(pool, ws).await?;
    Ok(GoogleDriveStatus {
        enabled: cfg.enabled,
        configured: cfg.is_configured(),
        source: cfg.source.clone(),
        folder_id: cfg.folder_id.clone(),
        auto_upload_1080p: cfg.auto_upload_1080p,
        upload_srt: cfg.upload_srt,
        auto_upload_shorts: cfg.auto_upload_shorts,
        delete_local_after_upload: cfg.delete_local_after_upload,
        client_id_last4: (!cfg.client_id.is_empty()).then(|| mask_last4(&cfg.client_id)),
        refresh_token_last4: (!cfg.refresh_token.is_empty()).then(|| mask_last4(&cfg.refresh_token)),
    })
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
}

async fn refresh_access_token(client: &Client, cfg: &ResolvedDriveConfig) -> Result<String> {
    if !cfg.is_configured() {
        return Err(anyhow!(
            "Chưa cấu hình Google Drive (thiếu Client ID / Client Secret / Refresh Token)."
        ));
    }
    let resp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("refresh_token", cfg.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .context("Không thể kết nối tới Google OAuth2")?;

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(anyhow!(
            "Google OAuth2 trả lỗi {}: {}",
            status.as_u16(),
            redact_secrets(&text)
        ));
    }
    let parsed: OAuthTokenResponse =
        serde_json::from_str(&text).context("Phản hồi OAuth2 không hợp lệ")?;
    Ok(parsed.access_token)
}

pub async fn test_google_drive_connection(
    pool: &SqlitePool,
    ws: &Workspace,
) -> GoogleDriveCheckResult {
    let cfg = match resolve_drive_config(pool, ws).await {
        Ok(c) => c,
        Err(e) => {
            return GoogleDriveCheckResult {
                ok: false,
                account_email: None,
                folder_name: None,
                folder_url: None,
                error: Some(e.to_string()),
            };
        }
    };

    let client = Client::new();
    let token = match refresh_access_token(&client, &cfg).await {
        Ok(t) => t,
        Err(e) => {
            return GoogleDriveCheckResult {
                ok: false,
                account_email: None,
                folder_name: None,
                folder_url: None,
                error: Some(e.to_string()),
            };
        }
    };

    // Fetch account email
    let account_email = match client
        .get("https://www.googleapis.com/drive/v3/about?fields=user(displayName,emailAddress)")
        .bearer_auth(&token)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| {
                v.pointer("/user/emailAddress")
                    .and_then(|e| e.as_str())
                    .map(|s| s.to_string())
            }),
        _ => None,
    };

    // Verify target folder if specified
    let mut folder_name = None;
    let mut folder_url = None;
    if !cfg.folder_id.trim().is_empty() {
        let url = format!(
            "https://www.googleapis.com/drive/v3/files/{}?fields=id,name,mimeType,webViewLink&supportsAllDrives=true",
            cfg.folder_id.trim()
        );
        match client.get(&url).bearer_auth(&token).send().await {
            Ok(r) if r.status().is_success() => {
                if let Ok(v) = r.json::<serde_json::Value>().await {
                    folder_name = v.get("name").and_then(|s| s.as_str()).map(|s| s.to_string());
                    folder_url = v
                        .get("webViewLink")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            Some(format!(
                                "https://drive.google.com/drive/folders/{}",
                                cfg.folder_id.trim()
                            ))
                        });
                }
            }
            Ok(r) => {
                let status = r.status();
                let body = r.text().await.unwrap_or_default();
                return GoogleDriveCheckResult {
                    ok: false,
                    account_email,
                    folder_name: None,
                    folder_url: None,
                    error: Some(format!(
                        "Token OK nhưng không truy cập được thư mục {} (HTTP {}): {}",
                        cfg.folder_id,
                        status.as_u16(),
                        redact_secrets(&body)
                    )),
                };
            }
            Err(e) => {
                return GoogleDriveCheckResult {
                    ok: false,
                    account_email,
                    folder_name: None,
                    folder_url: None,
                    error: Some(format!("Lỗi kiểm tra thư mục Drive: {e}")),
                };
            }
        }
    }

    GoogleDriveCheckResult {
        ok: true,
        account_email,
        folder_name,
        folder_url,
        error: None,
    }
}

#[derive(Deserialize)]
struct DriveFileMeta {
    id: String,
    name: Option<String>,
    #[serde(rename = "webViewLink")]
    web_view_link: Option<String>,
}

#[derive(Deserialize)]
struct DriveFolderListResponse {
    #[serde(default)]
    files: Vec<DriveFileMeta>,
}

const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";
const DRIVE_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";
const DRIVE_FOLDER_MIME: &str = "application/vnd.google-apps.folder";

static FOLDER_LOCK: LazyLock<AsyncMutex<()>> = LazyLock::new(|| AsyncMutex::new(()));
static FOLDER_CACHE: LazyLock<std::sync::Mutex<HashMap<(String, String, String), String>>> =
    LazyLock::new(Default::default);

pub fn sanitize_drive_folder_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || c == '/' || c == '\\' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

pub fn drive_folder_segments(kind: &str, series_name: &str, chapter_number: &str) -> [String; 3] {
    let root_kind = if kind == "shorts" { "shorts" } else { "video" };
    let series_dir = sanitize_drive_folder_name(series_name, "Series");
    let chap_dir = crate::output_labels::drive_chapter_folder(&sanitize_drive_folder_name(chapter_number, "0"));
    [root_kind.to_string(), series_dir, chap_dir]
}

fn escape_drive_query_literal(val: &str) -> String {
    val.replace('\\', "\\\\").replace('\'', "\\'")
}

fn drive_folder_url(folder_id: &str) -> String {
    format!("https://drive.google.com/drive/folders/{folder_id}")
}

/// Finds or creates a nested folder hierarchy (`segments`) under `root_folder_id` (or Drive `root`
/// when empty), holding a lock + memory cache to prevent duplicate folder creation.
pub async fn ensure_drive_folder_path_with(
    client: &Client,
    api_base: &str,
    token: &str,
    root_folder_id: &str,
    segments: &[String],
) -> Result<String> {
    let api_base = api_base.trim_end_matches('/');
    let mut parent = root_folder_id.trim().to_string();
    let _guard = FOLDER_LOCK.lock().await;

    for seg in segments {
        let seg_name = sanitize_drive_folder_name(seg, "Folder");
        let parent_key = if parent.is_empty() {
            "root".to_string()
        } else {
            parent.clone()
        };
        let cache_key = (api_base.to_string(), parent_key.clone(), seg_name.clone());
        if let Some(cached_id) = FOLDER_CACHE.lock().unwrap().get(&cache_key).cloned() {
            parent = cached_id;
            continue;
        }

        let q = format!(
            "mimeType='{}' and name='{}' and '{}' in parents and trashed=false",
            DRIVE_FOLDER_MIME,
            escape_drive_query_literal(&seg_name),
            escape_drive_query_literal(&parent_key)
        );
        let list_url = format!("{api_base}/files");
        let resp = client
            .get(&list_url)
            .bearer_auth(token)
            .query(&[
                ("q", q.as_str()),
                ("fields", "files(id,name)"),
                ("supportsAllDrives", "true"),
                ("includeItemsFromAllDrives", "true"),
                ("pageSize", "1"),
            ])
            .send()
            .await
            .context("Lỗi truy vấn thư mục Google Drive")?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "Google Drive tìm thư mục '{}' lỗi {}: {}",
                seg_name,
                status.as_u16(),
                redact_secrets(&err_body)
            ));
        }
        let parsed: DriveFolderListResponse = resp
            .json()
            .await
            .context("Phản hồi danh sách thư mục Drive không hợp lệ")?;

        let folder_id = if let Some(existing) = parsed.files.into_iter().next() {
            existing.id
        } else {
            let mut body = serde_json::json!({
                "name": seg_name,
                "mimeType": DRIVE_FOLDER_MIME,
            });
            if !parent.is_empty() {
                body["parents"] = serde_json::json!([parent]);
            }
            let create_resp = client
                .post(&list_url)
                .bearer_auth(token)
                .query(&[("supportsAllDrives", "true"), ("fields", "id,name")])
                .json(&body)
                .send()
                .await
                .context("Lỗi tạo thư mục trên Google Drive")?;
            let c_status = create_resp.status();
            let c_text = create_resp.text().await.unwrap_or_default();
            if !c_status.is_success() {
                return Err(anyhow!(
                    "Google Drive tạo thư mục '{}' lỗi {}: {}",
                    seg_name,
                    c_status.as_u16(),
                    redact_secrets(&c_text)
                ));
            }
            let created: DriveFileMeta = serde_json::from_str(&c_text)
                .with_context(|| format!("Phản hồi tạo thư mục Drive không hợp lệ: {c_text}"))?;
            created.id
        };

        FOLDER_CACHE
            .lock()
            .unwrap()
            .insert(cache_key, folder_id.clone());
        parent = folder_id;
    }

    Ok(parent)
}

async fn upload_single_resumable_with(
    client: &Client,
    upload_base: &str,
    token: &str,
    local_path: &Path,
    remote_name: &str,
    mime_type: &str,
    folder_id: &str,
    progress_cb: Option<(&JobEngine, &str, &str, &str)>,
) -> Result<(String, String, u64)> {
    let meta_fs = tokio::fs::metadata(local_path)
        .await
        .with_context(|| format!("Không đọc được file {}", local_path.display()))?;
    let total_size = meta_fs.len();
    if total_size == 0 {
        return Err(anyhow!("File rỗng: {}", local_path.display()));
    }

    let mut body_meta = serde_json::json!({ "name": remote_name });
    if !folder_id.trim().is_empty() {
        body_meta["parents"] = serde_json::json!([folder_id.trim()]);
    }

    let upload_endpoint = format!(
        "{}/files?uploadType=resumable&supportsAllDrives=true&fields=id,name,size,webViewLink",
        upload_base.trim_end_matches('/')
    );
    let init_resp = client
        .post(&upload_endpoint)
        .bearer_auth(token)
        .header("X-Upload-Content-Type", mime_type)
        .header("X-Upload-Content-Length", total_size.to_string())
        .json(&body_meta)
        .send()
        .await
        .context("Lỗi khởi tạo phiên upload Google Drive")?;

    let init_status = init_resp.status();
    if !init_status.is_success() {
        let err_body = init_resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Google Drive init upload lỗi {}: {}",
            init_status.as_u16(),
            redact_secrets(&err_body)
        ));
    }

    let upload_url = init_resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("Google Drive không trả về Location header cho phiên upload"))?;

    // 2. Upload file in 8 MiB chunks
    let mut file = tokio::fs::File::open(local_path).await?;
    let mut offset: u64 = 0;
    let mut buf = vec![0u8; CHUNK_SIZE];

    loop {
        let mut filled = 0usize;
        while filled < CHUNK_SIZE {
            let n = file.read(&mut buf[filled..]).await?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled == 0 {
            return Err(anyhow!("Kết thúc file bất ngờ khi upload Google Drive"));
        }

        let start = offset;
        let end = offset + filled as u64 - 1;
        let content_range = format!("bytes {start}-{end}/{total_size}");
        let chunk_bytes = buf[..filled].to_vec();

        let resp = client
            .put(&upload_url)
            .header("Content-Type", mime_type)
            .header("Content-Length", filled.to_string())
            .header("Content-Range", content_range)
            .body(chunk_bytes)
            .send()
            .await
            .context("Lỗi gửi chunk lên Google Drive")?;

        offset += filled as u64;
        if let Some((engine, job_id, chapter_id, item_key)) = progress_cb {
            let pct = (((offset as f64 / total_size as f64) * 95.0).round() as u8).min(98);
            engine.emit_progress(
                job_id,
                chapter_id,
                PipelineStep::PublishYoutube.as_str(),
                item_key,
                JobStatus::Running,
                pct,
                Some(format!(
                    "Đã tải {:.1} / {:.1} MB lên Google Drive",
                    offset as f64 / (1024.0 * 1024.0),
                    total_size as f64 / (1024.0 * 1024.0)
                )),
                false,
            );
        }

        let status = resp.status();
        if status.as_u16() == 308 {
            continue;
        }
        let resp_text = resp.text().await.unwrap_or_default();
        if status.is_success() {
            let file_meta: DriveFileMeta = serde_json::from_str(&resp_text)
                .with_context(|| format!("Phản hồi hoàn tất upload Drive không hợp lệ: {resp_text}"))?;
            let link = file_meta
                .web_view_link
                .unwrap_or_else(|| format!("https://drive.google.com/file/d/{}/view", file_meta.id));
            let _ = file_meta.name;
            return Ok((file_meta.id, link, total_size));
        }

        return Err(anyhow!(
            "Google Drive chunk upload lỗi {}: {}",
            status.as_u16(),
            redact_secrets(&resp_text)
        ));
    }
}

fn file_size_and_mtime(path: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((meta.len(), mtime))
}

#[allow(clippy::too_many_arguments)]
async fn record_drive_upload(
    pool: &SqlitePool,
    chapter_id: &str,
    kind: &str,
    clip_id: &str,
    local_path: &Path,
    srt_local_path: Option<&Path>,
    file_size: u64,
    file_mtime: i64,
    drive_file_id: &str,
    drive_folder_id: &str,
    web_view_link: &str,
    srt_file_id: Option<&str>,
    srt_web_view_link: Option<&str>,
    remote_name: &str,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO drive_uploads (id, chapter_id, kind, clip_id, local_path, srt_local_path, file_size, file_mtime, drive_file_id, drive_folder_id, web_view_link, srt_file_id, srt_web_view_link, remote_name) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(chapter_id)
    .bind(kind)
    .bind(clip_id)
    .bind(local_path.display().to_string())
    .bind(srt_local_path.map(|p| p.display().to_string()))
    .bind(file_size as i64)
    .bind(file_mtime)
    .bind(drive_file_id)
    .bind(drive_folder_id)
    .bind(web_view_link)
    .bind(srt_file_id)
    .bind(srt_web_view_link)
    .bind(remote_name)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn chapter_has_pending_compilation(pool: &SqlitePool, chapter_id: &str) -> Result<bool> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT chapter_ids_json FROM compilations WHERE status IN ('waiting', 'merging')",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().any(|json_str| {
        serde_json::from_str::<Vec<String>>(json_str)
            .ok()
            .is_some_and(|ids| ids.iter().any(|id| id == chapter_id))
    }))
}

async fn entry_has_youtube_upload(
    pool: &SqlitePool,
    chapter_id: &str,
    kind: &str,
    clip_id: &str,
) -> Result<bool> {
    if kind == "short" {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM short_uploads WHERE chapter_id = ? AND clip_id = ? AND status = 'completed' AND video_id IS NOT NULL AND TRIM(video_id) <> ''",
        )
        .bind(chapter_id)
        .bind(clip_id)
        .fetch_one(pool)
        .await?;
        Ok(count > 0)
    } else if kind == "compilation" {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM compilation_uploads WHERE compilation_id = ? AND status = 'completed' AND video_id IS NOT NULL AND TRIM(video_id) <> ''",
        )
        .bind(clip_id)
        .fetch_one(pool)
        .await?;
        Ok(count > 0)
    } else {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM uploads WHERE chapter_id = ? AND status = 'completed' AND video_id IS NOT NULL AND TRIM(video_id) <> ''",
        )
        .bind(chapter_id)
        .fetch_one(pool)
        .await?;
        Ok(count > 0)
    }
}

async fn chapter_is_busy_for_cleanup(
    pool: &SqlitePool,
    chapter_id: &str,
    kind: &str,
    clip_id: &str,
) -> Result<bool> {
    let active: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM auto_runs WHERE chapter_id = ? AND status IN ('queued', 'running')) + (SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND status = 'running')",
    )
    .bind(chapter_id)
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;
    if active > 0 {
        return Ok(true);
    }
    if kind == "short" {
        if !clip_id.is_empty() && crate::youtube::upload::is_uploading_short(chapter_id, clip_id) {
            return Ok(true);
        }
    } else if kind == "compilation" {
        if !clip_id.is_empty() && crate::youtube::upload::is_uploading_compilation(clip_id) {
            return Ok(true);
        }
    } else {
        if crate::youtube::upload::is_uploading(chapter_id) {
            return Ok(true);
        }
        if chapter_has_pending_compilation(pool, chapter_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
async fn try_delete_uploaded_local_entry(
    pool: &SqlitePool,
    record_id: &str,
    local_path: &Path,
    srt_path: Option<&Path>,
    kind: &str,
    expected_size: u64,
    expected_mtime: i64,
    has_uploaded_srt: bool,
) -> Result<(bool, u64, bool)> {
    let Some((cur_size, cur_mtime)) = file_size_and_mtime(local_path) else {
        sqlx::query(
            "UPDATE drive_uploads SET local_deleted_at = COALESCE(local_deleted_at, datetime('now')) WHERE id = ?",
        )
        .bind(record_id)
        .execute(pool)
        .await?;
        return Ok((false, 0, false));
    };
    if cur_size != expected_size || cur_mtime != expected_mtime {
        return Ok((false, 0, false));
    }

    std::fs::remove_file(local_path)
        .with_context(|| format!("Không xóa được file local {}", local_path.display()))?;
    let mut freed = cur_size;
    let mut deleted_srt = false;

    if has_uploaded_srt
        && let Some(srt) = srt_path
        && srt.is_file()
    {
        if let Ok(m) = std::fs::metadata(srt) {
            freed += m.len();
        }
        if std::fs::remove_file(srt).is_ok() {
            deleted_srt = true;
        }
    }

    if kind == "short" {
        let hash_sidecar = local_path.with_extension("hash");
        if hash_sidecar.is_file() {
            let _ = std::fs::remove_file(&hash_sidecar);
        }
    }

    sqlx::query(
        "UPDATE drive_uploads SET local_deleted_at = datetime('now') WHERE local_path = ? AND local_deleted_at IS NULL",
    )
    .bind(local_path.display().to_string())
    .execute(pool)
    .await?;

    Ok((true, freed, deleted_srt))
}

/// Uploads the chapter's rendered MP4 (1080p or 540p) + optional `.srt` subtitle directly to Google Drive
/// inside `video/<Series>/Chương <number>/`.
pub async fn upload_chapter_render_to_drive(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    preview_540p: bool,
    custom_file_path: Option<&str>,
) -> Result<GoogleDriveUploadResult> {
    let cfg = resolve_drive_config(pool, ws).await?;
    if !cfg.is_configured() {
        return Err(anyhow!(
            "Chưa cấu hình Google Drive. Vào tab Cài đặt để nhập thông tin hoặc kiểm tra file .env."
        ));
    }
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let token = refresh_access_token(&client, &cfg).await?;
    upload_chapter_render_to_drive_with(
        pool,
        ws,
        engine,
        chapter_id,
        preview_540p,
        custom_file_path,
        &cfg,
        &client,
        DRIVE_API_BASE,
        DRIVE_UPLOAD_BASE,
        &token,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn upload_chapter_render_to_drive_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    preview_540p: bool,
    custom_file_path: Option<&str>,
    cfg: &ResolvedDriveConfig,
    client: &Client,
    api_base: &str,
    upload_base: &str,
    token: &str,
) -> Result<GoogleDriveUploadResult> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện: {}", chapter.series_id))?;

    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let video_path = if let Some(p) = custom_file_path.filter(|s| !s.trim().is_empty()) {
        PathBuf::from(p)
    } else {
        let p1080 = render_dir.join("final_1080p.mp4");
        let p540 = render_dir.join("preview_540p.mp4");
        if preview_540p {
            if p540.exists() { p540 } else { p1080 }
        } else if p1080.exists() {
            p1080
        } else {
            p540
        }
    };

    if !video_path.exists() {
        return Err(anyhow!(
            "Chưa có file video đã render ({}). Hãy bấm Render trước khi đẩy lên Google Drive.",
            video_path.display()
        ));
    }

    let is_540 = video_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.contains("540p"))
        .unwrap_or(preview_540p);
    let quality_tag = if is_540 {
        "540p".to_string()
    } else {
        crate::video_merge::quality_tag(&video_path, "1080p").await
    };
    let base_stem = format!("{}_chap_{}", series.slug, slugify(&chapter.number));
    let remote_video_name = format!("{base_stem}_{quality_tag}.mp4");
    let (file_size_snap, file_mtime_snap) = file_size_and_mtime(&video_path)
        .ok_or_else(|| anyhow!("Không đọc được thông tin file {}", video_path.display()))?;

    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::PublishYoutube,
            "gdrive_upload",
            &remote_video_name,
        )
        .await?;

    let res = execute_drive_upload(engine, &job_id, chapter_id, "gdrive_upload", || async {
        let segments = drive_folder_segments("video", &series.name, &chapter.number);
        let target_folder_id = ensure_drive_folder_path_with(
            client,
            api_base,
            token,
            &cfg.folder_id,
            &segments,
        )
        .await?;

        let (file_id, web_view_link, size_bytes) = upload_single_resumable_with(
            client,
            upload_base,
            token,
            &video_path,
            &remote_video_name,
            "video/mp4",
            &target_folder_id,
            Some((engine, &job_id, chapter_id, "gdrive_upload")),
        )
        .await?;

        let mut srt_file_id = None;
        let mut srt_web_view_link = None;
        let srt_path = render_dir.join("subs.srt");
        let has_srt = cfg.upload_srt
            && srt_path.exists()
            && std::fs::metadata(&srt_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false);
        if has_srt {
            let remote_srt_name = format!("{base_stem}.srt");
            if let Ok((sid, slink, _)) = upload_single_resumable_with(
                client,
                upload_base,
                token,
                &srt_path,
                &remote_srt_name,
                "application/x-subrip",
                &target_folder_id,
                None,
            )
            .await
            {
                srt_file_id = Some(sid);
                srt_web_view_link = Some(slink);
            }
        }

        let record_id = record_drive_upload(
            pool,
            chapter_id,
            "video",
            "",
            &video_path,
            has_srt.then_some(srt_path.as_path()),
            file_size_snap,
            file_mtime_snap,
            &file_id,
            &target_folder_id,
            &web_view_link,
            srt_file_id.as_deref(),
            srt_web_view_link.as_deref(),
            &remote_video_name,
        )
        .await?;

        let mut local_deleted = false;
        if cfg.delete_local_after_upload
            && entry_has_youtube_upload(pool, chapter_id, "video", "").await?
            && !chapter_is_busy_for_cleanup(pool, chapter_id, "video", "").await?
        {
            let (deleted, _, _) = try_delete_uploaded_local_entry(
                pool,
                &record_id,
                &video_path,
                has_srt.then_some(srt_path.as_path()),
                "video",
                file_size_snap,
                file_mtime_snap,
                srt_file_id.is_some(),
            )
            .await?;
            local_deleted = deleted;
        }

        let folder_url = (!target_folder_id.is_empty()).then(|| drive_folder_url(&target_folder_id));
        Ok(GoogleDriveUploadResult {
            file_id,
            file_name: remote_video_name.clone(),
            size_bytes,
            web_view_link,
            srt_file_id,
            srt_web_view_link,
            folder_id: (!target_folder_id.is_empty()).then_some(target_folder_id),
            folder_url,
            local_deleted,
        })
    })
    .await?;

    Ok(res)
}

/// Uploads a merged compilation video + its merged `.srt` subtitle to Google Drive
/// under `video/<Series>/Chương <from>–<to>/`.
pub async fn upload_compilation_to_drive(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    compilation_id: &str,
) -> Result<GoogleDriveUploadResult> {
    let cfg = resolve_drive_config(pool, ws).await?;
    if !cfg.is_configured() {
        return Err(anyhow!(
            "Chưa cấu hình Google Drive. Vào tab Cài đặt để nhập thông tin hoặc kiểm tra file .env."
        ));
    }
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    ensure!(
        compilation.status != "merging",
        "Tập gộp đang ghép video. Chờ ghép xong rồi đẩy lên Google Drive."
    );
    let series = get_series_by_id(pool, &compilation.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện: {}", compilation.series_id))?;
    let video_path = crate::compilation::compilation_video_path(pool, ws, &compilation).await?;
    ensure!(
        video_path.is_file(),
        "Chưa có file video tập gộp ({}). Hãy ghép chương trước khi đẩy Drive.",
        video_path.display()
    );
    let anchor_chapter_id = crate::compilation::anchor_chapter_id(pool, &compilation).await?;
    let (file_size_snap, file_mtime_snap) = file_size_and_mtime(&video_path)
        .ok_or_else(|| anyhow!("Không đọc được thông tin file {}", video_path.display()))?;

    let quality_tag = crate::video_merge::quality_tag(&video_path, "1080p").await;
    let range_slug = format!(
        "{}-{}",
        slugify(&compilation.from_number),
        slugify(&compilation.to_number)
    );
    let base_stem = format!("{}_chap_{range_slug}", series.slug);
    let remote_video_name = format!("{base_stem}_{quality_tag}.mp4");
    let item_key = format!("gdrive_compilation:{compilation_id}");

    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let token = refresh_access_token(&client, &cfg).await?;

    let job_id = engine
        .enqueue_job(
            &anchor_chapter_id,
            PipelineStep::PublishYoutube,
            &item_key,
            &remote_video_name,
        )
        .await?;

    let res = execute_drive_upload(
        engine,
        &job_id,
        &anchor_chapter_id,
        &item_key,
        || async {
            let range_folder = if compilation.from_number == compilation.to_number {
                compilation.from_number.clone()
            } else {
                format!("{}–{}", compilation.from_number, compilation.to_number)
            };
            let segments = drive_folder_segments("video", &series.name, &range_folder);
            let target_folder_id = ensure_drive_folder_path_with(
                &client,
                DRIVE_API_BASE,
                &token,
                &cfg.folder_id,
                &segments,
            )
            .await?;

            let (file_id, web_view_link, size_bytes) = upload_single_resumable_with(
                &client,
                DRIVE_UPLOAD_BASE,
                &token,
                &video_path,
                &remote_video_name,
                "video/mp4",
                &target_folder_id,
                Some((engine, &job_id, &anchor_chapter_id, &item_key)),
            )
            .await?;

            let mut srt_file_id = None;
            let mut srt_web_view_link = None;
            let srt_path = video_path.with_extension("srt");
            let has_srt = cfg.upload_srt
                && srt_path.is_file()
                && std::fs::metadata(&srt_path)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
            if has_srt {
                let remote_srt_name = format!("{base_stem}.srt");
                if let Ok((sid, slink, _)) = upload_single_resumable_with(
                    &client,
                    DRIVE_UPLOAD_BASE,
                    &token,
                    &srt_path,
                    &remote_srt_name,
                    "application/x-subrip",
                    &target_folder_id,
                    None,
                )
                .await
                {
                    srt_file_id = Some(sid);
                    srt_web_view_link = Some(slink);
                }
            }

            let record_id = record_drive_upload(
                pool,
                &anchor_chapter_id,
                "compilation",
                compilation_id,
                &video_path,
                has_srt.then_some(srt_path.as_path()),
                file_size_snap,
                file_mtime_snap,
                &file_id,
                &target_folder_id,
                &web_view_link,
                srt_file_id.as_deref(),
                srt_web_view_link.as_deref(),
                &remote_video_name,
            )
            .await?;

            let mut local_deleted = false;
            if cfg.delete_local_after_upload
                && entry_has_youtube_upload(pool, &anchor_chapter_id, "compilation", compilation_id)
                    .await?
                && !chapter_is_busy_for_cleanup(
                    pool,
                    &anchor_chapter_id,
                    "compilation",
                    compilation_id,
                )
                .await?
            {
                let (deleted, _, _) = try_delete_uploaded_local_entry(
                    pool,
                    &record_id,
                    &video_path,
                    has_srt.then_some(srt_path.as_path()),
                    "compilation",
                    file_size_snap,
                    file_mtime_snap,
                    srt_file_id.is_some(),
                )
                .await?;
                local_deleted = deleted;
            }

            let folder_url =
                (!target_folder_id.is_empty()).then(|| drive_folder_url(&target_folder_id));
            Ok(GoogleDriveUploadResult {
                file_id,
                file_name: remote_video_name.clone(),
                size_bytes,
                web_view_link,
                srt_file_id,
                srt_web_view_link,
                folder_id: (!target_folder_id.is_empty()).then_some(target_folder_id),
                folder_url,
                local_deleted,
            })
        },
    )
    .await?;

    Ok(res)
}

/// Uploads selected (or all rendered) Short clips of a chapter to Google Drive inside
/// `shorts/<Series>/Chương <number>/`.
pub async fn upload_chapter_shorts_to_drive(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_ids: Option<Vec<String>>,
    delete_local_override: Option<bool>,
) -> Result<BatchShortsDriveUploadResult> {
    let cfg = resolve_drive_config(pool, ws).await?;
    if !cfg.is_configured() {
        return Err(anyhow!(
            "Chưa cấu hình Google Drive. Vào tab Cài đặt để nhập thông tin hoặc kiểm tra file .env."
        ));
    }
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let token = refresh_access_token(&client, &cfg).await?;
    upload_chapter_shorts_to_drive_with(
        pool,
        ws,
        engine,
        chapter_id,
        clip_ids,
        delete_local_override,
        &cfg,
        &client,
        DRIVE_API_BASE,
        DRIVE_UPLOAD_BASE,
        &token,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn upload_chapter_shorts_to_drive_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_ids: Option<Vec<String>>,
    delete_local_override: Option<bool>,
    cfg: &ResolvedDriveConfig,
    client: &Client,
    api_base: &str,
    upload_base: &str,
    token: &str,
) -> Result<BatchShortsDriveUploadResult> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy chương: {chapter_id}"))?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .ok_or_else(|| anyhow!("Không tìm thấy bộ truyện: {}", chapter.series_id))?;

    let plan = load_chapter_shorts_plan(pool, ws, chapter_id)
        .await?
        .ok_or_else(|| anyhow!("Chương chưa có Video Short nào. Hãy cắt & xuất ở Bước 9b trước."))?;
    let filter_set: Option<HashSet<String>> = clip_ids.map(|ids| ids.into_iter().collect());
    let targets: Vec<_> = plan
        .clips
        .iter()
        .filter(|c| match &filter_set {
            Some(set) => set.contains(&c.id),
            None => c.output_abs_path.as_deref().is_some_and(|p| Path::new(p).is_file()),
        })
        .cloned()
        .collect();
    ensure!(
        !targets.is_empty(),
        "Không có file Video Short nào sẵn sàng để đẩy lên Google Drive."
    );

    let segments = drive_folder_segments("shorts", &series.name, &chapter.number);
    let target_folder_id = ensure_drive_folder_path_with(
        client,
        api_base,
        token,
        &cfg.folder_id,
        &segments,
    )
    .await?;
    let folder_url = if target_folder_id.is_empty() {
        String::new()
    } else {
        drive_folder_url(&target_folder_id)
    };

    let should_delete_local = delete_local_override.unwrap_or(cfg.delete_local_after_upload);
    let base_stem = format!("{}_chap_{}", series.slug, slugify(&chapter.number));
    let mut items = Vec::with_capacity(targets.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut deleted_local_count = 0usize;
    let mut freed_bytes = 0u64;

    for clip in targets {
        let remote_name = format!("{base_stem}_short_{:02}.mp4", clip.index);
        let Some(video_path_str) = clip.output_abs_path.clone() else {
            failed += 1;
            items.push(ShortDriveUploadItemResult {
                clip_id: clip.id,
                index: clip.index,
                file_name: remote_name,
                ok: false,
                result: None,
                error: Some("Chưa xuất file MP4 cho Video Short này.".into()),
            });
            continue;
        };
        let video_path = PathBuf::from(&video_path_str);
        let Some((file_size_snap, file_mtime_snap)) = file_size_and_mtime(&video_path) else {
            failed += 1;
            items.push(ShortDriveUploadItemResult {
                clip_id: clip.id,
                index: clip.index,
                file_name: remote_name,
                ok: false,
                result: None,
                error: Some(format!("Không tìm thấy file local {}", video_path.display())),
            });
            continue;
        };

        let item_key = format!("short_gdrive_upload:{}", clip.id);
        let job_id = engine
            .enqueue_job(
                chapter_id,
                PipelineStep::PublishYoutube,
                &item_key,
                &remote_name,
            )
            .await?;

        let srt_path_opt = clip
            .srt_abs_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_file());
        let upload_res = execute_drive_upload(engine, &job_id, chapter_id, &item_key, || async {
            let (file_id, web_view_link, size_bytes) = upload_single_resumable_with(
                client,
                upload_base,
                token,
                &video_path,
                &remote_name,
                "video/mp4",
                &target_folder_id,
                Some((engine, &job_id, chapter_id, &item_key)),
            )
            .await?;

            let mut srt_file_id = None;
            let mut srt_web_view_link = None;
            if cfg.upload_srt
                && let Some(ref srt_path) = srt_path_opt
                && std::fs::metadata(srt_path).is_ok_and(|m| m.len() > 0)
            {
                let remote_srt_name = format!("{base_stem}_short_{:02}.srt", clip.index);
                if let Ok((sid, slink, _)) = upload_single_resumable_with(
                    client,
                    upload_base,
                    token,
                    srt_path,
                    &remote_srt_name,
                    "application/x-subrip",
                    &target_folder_id,
                    None,
                )
                .await
                {
                    srt_file_id = Some(sid);
                    srt_web_view_link = Some(slink);
                }
            }

            let record_id = record_drive_upload(
                pool,
                chapter_id,
                "short",
                &clip.id,
                &video_path,
                srt_path_opt.as_deref(),
                file_size_snap,
                file_mtime_snap,
                &file_id,
                &target_folder_id,
                &web_view_link,
                srt_file_id.as_deref(),
                srt_web_view_link.as_deref(),
                &remote_name,
            )
            .await?;

            let mut local_deleted = false;
            if should_delete_local
                && entry_has_youtube_upload(pool, chapter_id, "short", &clip.id).await?
                && !chapter_is_busy_for_cleanup(pool, chapter_id, "short", &clip.id).await?
            {
                let (deleted, _, _) = try_delete_uploaded_local_entry(
                    pool,
                    &record_id,
                    &video_path,
                    srt_path_opt.as_deref(),
                    "short",
                    file_size_snap,
                    file_mtime_snap,
                    srt_file_id.is_some(),
                )
                .await?;
                local_deleted = deleted;
            }

            Ok(GoogleDriveUploadResult {
                file_id,
                file_name: remote_name.clone(),
                size_bytes,
                web_view_link,
                srt_file_id,
                srt_web_view_link,
                folder_id: (!target_folder_id.is_empty()).then_some(target_folder_id.clone()),
                folder_url: (!folder_url.is_empty()).then_some(folder_url.clone()),
                local_deleted,
            })
        })
        .await;

        match upload_res {
            Ok(r) => {
                succeeded += 1;
                if r.local_deleted {
                    deleted_local_count += 1;
                    freed_bytes += r.size_bytes;
                }
                items.push(ShortDriveUploadItemResult {
                    clip_id: clip.id,
                    index: clip.index,
                    file_name: remote_name,
                    ok: true,
                    result: Some(r),
                    error: None,
                });
            }
            Err(err) => {
                failed += 1;
                items.push(ShortDriveUploadItemResult {
                    clip_id: clip.id,
                    index: clip.index,
                    file_name: remote_name,
                    ok: false,
                    result: None,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    Ok(BatchShortsDriveUploadResult {
        chapter_id: chapter_id.to_string(),
        folder_id: target_folder_id,
        folder_url,
        succeeded,
        failed,
        deleted_local_count,
        freed_bytes,
        items,
    })
}

pub async fn list_chapter_drive_uploads(
    pool: &SqlitePool,
    chapter_id: &str,
) -> Result<Vec<DriveUploadRecord>> {
    let rows = sqlx::query(
        "SELECT id, chapter_id, kind, clip_id, local_path, file_size, file_mtime, drive_file_id, drive_folder_id, web_view_link, srt_file_id, srt_web_view_link, remote_name, local_deleted_at, created_at FROM drive_uploads WHERE chapter_id = ? ORDER BY rowid DESC",
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let local_path: String = row.get("local_path");
        let recorded_size = row.get::<i64, _>("file_size").max(0) as u64;
        let recorded_mtime = row.get::<i64, _>("file_mtime");
        let cur = file_size_and_mtime(Path::new(&local_path));
        out.push(DriveUploadRecord {
            id: row.get("id"),
            chapter_id: row.get("chapter_id"),
            kind: row.get("kind"),
            clip_id: row.get("clip_id"),
            local_path,
            file_size: recorded_size,
            drive_file_id: row.get("drive_file_id"),
            drive_folder_id: row.get("drive_folder_id"),
            web_view_link: row.get("web_view_link"),
            srt_file_id: row.get("srt_file_id"),
            srt_web_view_link: row.get("srt_web_view_link"),
            remote_name: row.get("remote_name"),
            local_exists: cur.is_some(),
            local_matches_uploaded: cur == Some((recorded_size, recorded_mtime)),
            local_deleted_at: row.get("local_deleted_at"),
            created_at: row.get("created_at"),
        });
    }
    Ok(out)
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total += dir_bytes(&p);
        } else if let Ok(m) = entry.metadata() {
            total += m.len();
        }
    }
    total
}

fn cache_dirs_for_chapter(render_dir: &Path, kind_filter: Option<&str>) -> Vec<PathBuf> {
    match kind_filter {
        Some("short") => vec![
            render_dir.join("shorts/frames"),
            render_dir.join("shorts/work"),
        ],
        Some("video") => vec![render_dir.join("parts"), render_dir.join("frames")],
        _ => vec![
            render_dir.join("parts"),
            render_dir.join("frames"),
            render_dir.join("shorts/frames"),
            render_dir.join("shorts/work"),
        ],
    }
}

struct CleanupCandidateRow {
    id: String,
    chapter_id: String,
    kind: String,
    clip_id: String,
    local_path: String,
    srt_local_path: Option<String>,
    file_size: u64,
    file_mtime: i64,
    has_uploaded_srt: bool,
    remote_name: String,
}

async fn load_latest_cleanup_candidates(
    pool: &SqlitePool,
    chapter_id: Option<&str>,
    kind_filter: Option<&str>,
) -> Result<Vec<CleanupCandidateRow>> {
    let rows = match (chapter_id, kind_filter) {
        (Some(cid), Some(kf)) => sqlx::query(
            "SELECT id, chapter_id, kind, clip_id, local_path, srt_local_path, file_size, file_mtime, srt_file_id, remote_name FROM drive_uploads WHERE chapter_id = ? AND kind = ? ORDER BY rowid DESC",
        )
        .bind(cid)
        .bind(kf)
        .fetch_all(pool)
        .await?,
        (Some(cid), None) => sqlx::query(
            "SELECT id, chapter_id, kind, clip_id, local_path, srt_local_path, file_size, file_mtime, srt_file_id, remote_name FROM drive_uploads WHERE chapter_id = ? ORDER BY rowid DESC",
        )
        .bind(cid)
        .fetch_all(pool)
        .await?,
        (None, Some(kf)) => sqlx::query(
            "SELECT id, chapter_id, kind, clip_id, local_path, srt_local_path, file_size, file_mtime, srt_file_id, remote_name FROM drive_uploads WHERE kind = ? ORDER BY rowid DESC",
        )
        .bind(kf)
        .fetch_all(pool)
        .await?,
        (None, None) => sqlx::query(
            "SELECT id, chapter_id, kind, clip_id, local_path, srt_local_path, file_size, file_mtime, srt_file_id, remote_name FROM drive_uploads ORDER BY rowid DESC",
        )
        .fetch_all(pool)
        .await?,
    };

    let mut seen_paths = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let local_path: String = row.get("local_path");
        if !seen_paths.insert(local_path.clone()) {
            continue;
        }
        let srt_file_id: Option<String> = row.get("srt_file_id");
        out.push(CleanupCandidateRow {
            id: row.get("id"),
            chapter_id: row.get("chapter_id"),
            kind: row.get("kind"),
            clip_id: row.get("clip_id"),
            local_path,
            srt_local_path: row.get("srt_local_path"),
            file_size: row.get::<i64, _>("file_size").max(0) as u64,
            file_mtime: row.get("file_mtime"),
            has_uploaded_srt: srt_file_id.is_some(),
            remote_name: row.get("remote_name"),
        });
    }
    Ok(out)
}

/// Scans how much local storage can be safely freed from verified Google Drive uploads
/// (or from all idle local chapter/compilation videos when `include_unuploaded` is true).
pub async fn preview_uploaded_local_cleanup(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: Option<&str>,
    include_render_cache: bool,
    include_unuploaded: bool,
) -> Result<LocalCleanupPreview> {
    if include_unuploaded {
        return preview_all_local_cleanup(pool, ws, chapter_id, include_render_cache).await;
    }
    let candidates = load_latest_cleanup_candidates(pool, chapter_id, None).await?;
    let mut preview = LocalCleanupPreview::default();
    let mut eligible_video_chapters: HashSet<String> = HashSet::new();
    let mut eligible_short_chapters: HashSet<String> = HashSet::new();

    for c in candidates {
        let p = Path::new(&c.local_path);
        let Some((cur_size, cur_mtime)) = file_size_and_mtime(p) else {
            continue;
        };
        if cur_size != c.file_size
            || cur_mtime != c.file_mtime
            || !entry_has_youtube_upload(pool, &c.chapter_id, &c.kind, &c.clip_id).await?
            || chapter_is_busy_for_cleanup(pool, &c.chapter_id, &c.kind, &c.clip_id).await?
        {
            preview.skipped_busy_or_changed += 1;
            continue;
        }
        if c.kind == "short" {
            eligible_short_chapters.insert(c.chapter_id.clone());
            preview.short_files += 1;
            preview.short_bytes += cur_size;
        } else {
            eligible_video_chapters.insert(c.chapter_id.clone());
            preview.video_files += 1;
            preview.video_bytes += cur_size;
        }
        if c.has_uploaded_srt
            && let Some(ref srt_str) = c.srt_local_path
            && let Some((srt_sz, _)) = file_size_and_mtime(Path::new(srt_str))
        {
            preview.srt_files += 1;
            if c.kind == "short" {
                preview.short_bytes += srt_sz;
            } else {
                preview.video_bytes += srt_sz;
            }
        }
    }

    if include_render_cache {
        for cid in eligible_video_chapters {
            if let Ok(render_dir) = chapter_render_dir(pool, ws, &cid).await {
                for dir in cache_dirs_for_chapter(&render_dir, Some("video")) {
                    preview.cache_bytes += dir_bytes(&dir);
                }
            }
        }
        for cid in eligible_short_chapters {
            if let Ok(render_dir) = chapter_render_dir(pool, ws, &cid).await {
                for dir in cache_dirs_for_chapter(&render_dir, Some("short")) {
                    preview.cache_bytes += dir_bytes(&dir);
                }
            }
        }
    }
    preview.total_bytes = preview.video_bytes + preview.short_bytes + preview.cache_bytes;
    Ok(preview)
}

async fn chapter_is_busy_any(pool: &SqlitePool, chapter_id: &str) -> Result<bool> {
    let active: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM auto_runs WHERE chapter_id = ? AND status IN ('queued', 'running')) + (SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND status = 'running')",
    )
    .bind(chapter_id)
    .bind(chapter_id)
    .fetch_one(pool)
    .await?;
    if active > 0 || crate::youtube::upload::is_uploading(chapter_id) {
        return Ok(true);
    }
    chapter_has_pending_compilation(pool, chapter_id).await
}

async fn collect_all_chapter_render_dirs(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: Option<&str>,
) -> Result<Vec<(Option<String>, PathBuf)>> {
    let rows = if let Some(cid) = chapter_id {
        sqlx::query("SELECT c.id, c.number, s.slug FROM chapters c JOIN series s ON s.id = c.series_id WHERE c.id = ?")
            .bind(cid)
            .fetch_all(pool)
            .await?
    } else {
        sqlx::query("SELECT c.id, c.number, s.slug FROM chapters c JOIN series s ON s.id = c.series_id")
            .fetch_all(pool)
            .await?
    };

    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<(Option<String>, PathBuf)> = Vec::new();
    for r in rows {
        let cid: String = r.get("id");
        let number: String = r.get("number");
        let slug: String = r.get("slug");
        let render_dir = ws.chapter_dir(&slug, &slugify(&number)).join("render");
        if render_dir.is_dir() && seen_dirs.insert(render_dir.clone()) {
            out.push((Some(cid), render_dir));
        }
    }

    if chapter_id.is_none() {
        let series_root = ws.root().join("series");
        if let Ok(series_entries) = std::fs::read_dir(series_root) {
            for s_entry in series_entries.flatten() {
                let chapters_root = s_entry.path().join("chapters");
                if let Ok(ch_entries) = std::fs::read_dir(chapters_root) {
                    for ch_entry in ch_entries.flatten() {
                        let render_dir = ch_entry.path().join("render");
                        if render_dir.is_dir() && seen_dirs.insert(render_dir.clone()) {
                            out.push((None, render_dir));
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

async fn preview_all_local_cleanup(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: Option<&str>,
    include_render_cache: bool,
) -> Result<LocalCleanupPreview> {
    let mut preview = LocalCleanupPreview::default();
    let targets = collect_all_chapter_render_dirs(pool, ws, chapter_id).await?;

    for (cid_opt, render_dir) in targets {
        if let Some(ref cid) = cid_opt
            && chapter_is_busy_any(pool, cid).await?
        {
            preview.skipped_busy_or_changed += 1;
            continue;
        }

        for name in ["final_1080p.mp4", "preview_540p.mp4"] {
            if let Some((sz, _)) = file_size_and_mtime(&render_dir.join(name)) {
                preview.video_files += 1;
                preview.video_bytes += sz;
            }
        }
        if let Some((sz, _)) = file_size_and_mtime(&render_dir.join("subs.srt")) {
            preview.srt_files += 1;
            preview.video_bytes += sz;
        }

        let shorts_dir = render_dir.join("shorts");
        if let Ok(entries) = std::fs::read_dir(&shorts_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                match path.extension().and_then(|e| e.to_str()) {
                    Some(ext) if ext.eq_ignore_ascii_case("mp4") => {
                        if let Some((sz, _)) = file_size_and_mtime(&path) {
                            preview.short_files += 1;
                            preview.short_bytes += sz;
                        }
                    }
                    Some(ext) if ext.eq_ignore_ascii_case("srt") => {
                        if let Some((sz, _)) = file_size_and_mtime(&path) {
                            preview.srt_files += 1;
                            preview.short_bytes += sz;
                        }
                    }
                    _ => {}
                }
            }
        }

        if include_render_cache {
            for dir in cache_dirs_for_chapter(&render_dir, None) {
                preview.cache_bytes += dir_bytes(&dir);
            }
        }
    }

    if chapter_id.is_none() {
        let comp_rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, status, video_path FROM compilations WHERE video_path IS NOT NULL",
        )
        .fetch_all(pool)
        .await?;
        for (_comp_id, status, video_path) in comp_rows {
            let Some(vp) = video_path else { continue };
            if status == "waiting" || status == "merging" {
                preview.skipped_busy_or_changed += 1;
                continue;
            }
            if let Some((sz, _)) = file_size_and_mtime(Path::new(&vp)) {
                preview.video_files += 1;
                preview.video_bytes += sz;
            }
        }
    }

    preview.total_bytes = preview.video_bytes + preview.short_bytes + preview.cache_bytes;
    Ok(preview)
}

async fn cleanup_all_local_files(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: Option<&str>,
    include_render_cache: bool,
    kind_filter: Option<&str>,
) -> Result<LocalCleanupResult> {
    let mut result = LocalCleanupResult::default();
    let targets = collect_all_chapter_render_dirs(pool, ws, chapter_id).await?;
    let clean_video = kind_filter.is_none() || kind_filter == Some("video");
    let clean_short = kind_filter.is_none() || kind_filter == Some("short");

    for (cid_opt, render_dir) in targets {
        if let Some(ref cid) = cid_opt
            && chapter_is_busy_any(pool, cid).await?
        {
            result.skipped.push(format!(
                "{} (chương đang chạy, đăng YouTube hoặc chờ gộp tập)",
                render_dir.display()
            ));
            continue;
        }

        if clean_video {
            for name in ["final_1080p.mp4", "preview_540p.mp4"] {
                let p = render_dir.join(name);
                if let Some((sz, _)) = file_size_and_mtime(&p)
                    && std::fs::remove_file(&p).is_ok()
                {
                    result.deleted_videos += 1;
                    result.freed_bytes += sz;
                    let p_str = p.display().to_string();
                    let _ = sqlx::query(
                        "UPDATE drive_uploads SET local_deleted_at = COALESCE(local_deleted_at, datetime('now')) WHERE local_path = ?",
                    )
                    .bind(&p_str)
                    .execute(pool)
                    .await;
                    if let Some(ref cid) = cid_opt {
                        let _ = sqlx::query(
                            "UPDATE auto_runs SET video_path = NULL WHERE chapter_id = ? AND video_path LIKE ?",
                        )
                        .bind(cid)
                        .bind(format!("%{name}"))
                        .execute(pool)
                        .await;
                    }
                }
            }
            let srt = render_dir.join("subs.srt");
            if let Some((sz, _)) = file_size_and_mtime(&srt)
                && std::fs::remove_file(&srt).is_ok()
            {
                result.deleted_srts += 1;
                result.freed_bytes += sz;
            }
        }

        if clean_short {
            let shorts_dir = render_dir.join("shorts");
            if let Ok(entries) = std::fs::read_dir(&shorts_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    match path.extension().and_then(|e| e.to_str()) {
                        Some(ext) if ext.eq_ignore_ascii_case("mp4") => {
                            if let Some((sz, _)) = file_size_and_mtime(&path)
                                && std::fs::remove_file(&path).is_ok()
                            {
                                result.deleted_shorts += 1;
                                result.freed_bytes += sz;
                                let hash_sidecar = path.with_extension("hash");
                                if hash_sidecar.is_file() {
                                    let _ = std::fs::remove_file(&hash_sidecar);
                                }
                                let _ = sqlx::query(
                                    "UPDATE drive_uploads SET local_deleted_at = COALESCE(local_deleted_at, datetime('now')) WHERE local_path = ?",
                                )
                                .bind(path.display().to_string())
                                .execute(pool)
                                .await;
                            }
                        }
                        Some(ext) if ext.eq_ignore_ascii_case("srt") => {
                            if let Some((sz, _)) = file_size_and_mtime(&path)
                                && std::fs::remove_file(&path).is_ok()
                            {
                                result.deleted_srts += 1;
                                result.freed_bytes += sz;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if include_render_cache {
            for dir in cache_dirs_for_chapter(&render_dir, kind_filter) {
                if dir.is_dir() {
                    let bytes = dir_bytes(&dir);
                    if std::fs::remove_dir_all(&dir).is_ok() {
                        result.deleted_cache_dirs += 1;
                        result.freed_bytes += bytes;
                    }
                }
            }
        }
    }

    if chapter_id.is_none() && clean_video {
        let comp_rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, status, video_path FROM compilations WHERE video_path IS NOT NULL",
        )
        .fetch_all(pool)
        .await?;
        for (comp_id, status, video_path) in comp_rows {
            let Some(vp) = video_path else { continue };
            if status == "waiting" || status == "merging" {
                result.skipped.push(format!("{vp} (tập gộp đang xử lý)"));
                continue;
            }
            let p = Path::new(&vp);
            if let Some((sz, _)) = file_size_and_mtime(p)
                && std::fs::remove_file(p).is_ok()
            {
                result.deleted_videos += 1;
                result.freed_bytes += sz;
                let _ = sqlx::query("UPDATE compilations SET video_path = NULL WHERE id = ?")
                    .bind(&comp_id)
                    .execute(pool)
                    .await;
            }
        }
    }

    Ok(result)
}

/// Safely removes local MP4/SRT files that match verified Google Drive uploads (or all idle local
/// videos when `include_unuploaded` is true), plus optional intermediate render cache directories.
pub async fn cleanup_uploaded_local_files(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: Option<&str>,
    include_render_cache: bool,
    kind_filter: Option<&str>,
    include_unuploaded: bool,
) -> Result<LocalCleanupResult> {
    if include_unuploaded {
        return cleanup_all_local_files(pool, ws, chapter_id, include_render_cache, kind_filter).await;
    }
    let candidates = load_latest_cleanup_candidates(pool, chapter_id, kind_filter).await?;
    let mut result = LocalCleanupResult::default();
    let mut cleaned_video_chapters: HashSet<String> = HashSet::new();
    let mut cleaned_short_chapters: HashSet<String> = HashSet::new();

    for c in candidates {
        let local_path = Path::new(&c.local_path);
        let Some((cur_size, cur_mtime)) = file_size_and_mtime(local_path) else {
            continue;
        };
        if cur_size != c.file_size || cur_mtime != c.file_mtime {
            result.skipped.push(format!(
                "{} (file đã thay đổi sau khi đẩy Drive)",
                c.remote_name
            ));
            continue;
        }
        if !entry_has_youtube_upload(pool, &c.chapter_id, &c.kind, &c.clip_id).await? {
            result.skipped.push(format!(
                "{} (giữ lại vì chưa đăng lên YouTube)",
                c.remote_name
            ));
            continue;
        }
        if chapter_is_busy_for_cleanup(pool, &c.chapter_id, &c.kind, &c.clip_id).await? {
            result.skipped.push(format!(
                "{} (đang bận chạy, đăng YouTube hoặc chờ gộp tập)",
                c.remote_name
            ));
            continue;
        }

        let srt_path = c.srt_local_path.as_deref().map(Path::new);
        let (deleted, freed, deleted_srt) = try_delete_uploaded_local_entry(
            pool,
            &c.id,
            local_path,
            srt_path,
            &c.kind,
            c.file_size,
            c.file_mtime,
            c.has_uploaded_srt,
        )
        .await?;
        if deleted {
            result.freed_bytes += freed;
            if c.kind == "short" {
                cleaned_short_chapters.insert(c.chapter_id.clone());
                result.deleted_shorts += 1;
            } else {
                cleaned_video_chapters.insert(c.chapter_id.clone());
                result.deleted_videos += 1;
                let _ = sqlx::query(
                    "UPDATE auto_runs SET video_path = NULL WHERE chapter_id = ? AND video_path = ?",
                )
                .bind(&c.chapter_id)
                .bind(&c.local_path)
                .execute(pool)
                .await;
            }
            if deleted_srt {
                result.deleted_srts += 1;
            }
        }
    }

    if include_render_cache {
        for cid in cleaned_video_chapters {
            if chapter_is_busy_for_cleanup(pool, &cid, "video", "").await? {
                continue;
            }
            if let Ok(render_dir) = chapter_render_dir(pool, ws, &cid).await {
                for dir in cache_dirs_for_chapter(&render_dir, Some("video")) {
                    if dir.is_dir() {
                        let bytes = dir_bytes(&dir);
                        if std::fs::remove_dir_all(&dir).is_ok() {
                            result.deleted_cache_dirs += 1;
                            result.freed_bytes += bytes;
                        }
                    }
                }
            }
        }
        for cid in cleaned_short_chapters {
            if chapter_is_busy_for_cleanup(pool, &cid, "short", "").await? {
                continue;
            }
            if let Ok(render_dir) = chapter_render_dir(pool, ws, &cid).await {
                // Only remove shorts work/frames cache when no local short MP4 remains in this chapter.
                let any_short_left = std::fs::read_dir(render_dir.join("shorts"))
                    .ok()
                    .is_some_and(|entries| {
                        entries.flatten().any(|e| {
                            e.path().is_file()
                                && e.path()
                                    .extension()
                                    .and_then(|ext| ext.to_str())
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
                        })
                    });
                if any_short_left {
                    continue;
                }
                for dir in cache_dirs_for_chapter(&render_dir, Some("short")) {
                    if dir.is_dir() {
                        let bytes = dir_bytes(&dir);
                        if std::fs::remove_dir_all(&dir).is_ok() {
                            result.deleted_cache_dirs += 1;
                            result.freed_bytes += bytes;
                        }
                    }
                }
            }
        }
    }

    Ok(result)
}

/// Record the complete upload, including OAuth and optional subtitles, through the job engine.
/// Upload errors are permanent here: retrying the entire operation could create duplicate files.
async fn execute_drive_upload<F, Fut>(
    engine: &JobEngine,
    job_id: &str,
    chapter_id: &str,
    item_key: &str,
    mut upload: F,
) -> Result<GoogleDriveUploadResult>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<GoogleDriveUploadResult>>,
{
    let output = engine
        .execute_job(
            job_id,
            chapter_id,
            PipelineStep::PublishYoutube,
            item_key,
            ResourceKind::Api,
            |_token| {
                let pending = upload();
                async move {
                    let result = pending
                        .await
                        .map_err(|error| JobError::Permanent(error.to_string()))?;
                    serde_json::to_string(&result)
                        .map_err(|error| JobError::Permanent(error.to_string()))
                }
            },
        )
        .await
        .map_err(|error| anyhow!(error.to_string()))?;
    serde_json::from_str(&output).context("Không đọc được kết quả upload Google Drive")
}
