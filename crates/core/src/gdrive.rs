use crate::db::{get_chapter_by_id, get_series_by_id, slugify, SqlitePool};
use crate::job::{JobEngine, JobError, ResourceKind};
use crate::models::{
    GoogleDriveCheckResult, GoogleDriveStatus, GoogleDriveUploadResult, JobStatus, PipelineStep,
};
use crate::secrets::{get_named_secret, mask_last4, redact_secrets, set_named_secret};
use crate::settings::load_settings;
use crate::timeline::chapter_render_dir;
use crate::workspace::Workspace;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;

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

async fn upload_single_resumable(
    client: &Client,
    token: &str,
    local_path: &Path,
    remote_name: &str,
    mime_type: &str,
    folder_id: &str,
    progress_cb: Option<(&JobEngine, &str, &str)>,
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

    // 1. Initiate resumable upload session
    let init_resp = client
        .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&supportsAllDrives=true&fields=id,name,size,webViewLink")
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
        if let Some((engine, job_id, chapter_id)) = progress_cb {
            let pct = (((offset as f64 / total_size as f64) * 95.0).round() as u8).min(98);
            engine.emit_progress(
                job_id,
                chapter_id,
                PipelineStep::PublishYoutube.as_str(),
                "gdrive_upload",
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

/// Uploads the chapter's rendered MP4 (1080p or 540p) + optional `.srt` subtitle directly to Google Drive.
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
            if p540.exists() {
                p540
            } else {
                p1080
            }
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
    let quality_tag = if is_540 { "540p" } else { "1080p" };
    let base_stem = format!("{}_chap_{}", series.slug, slugify(&chapter.number));
    let remote_video_name = format!("{base_stem}_{quality_tag}.mp4");

    let job_id = engine
        .enqueue_job(
            chapter_id,
            PipelineStep::PublishYoutube,
            "gdrive_upload",
            &remote_video_name,
        )
        .await?;

    execute_drive_upload(engine, &job_id, chapter_id, || async {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(600))
            .build()?;
        let token = refresh_access_token(&client, &cfg).await?;

        let (file_id, web_view_link, size_bytes) = upload_single_resumable(
            &client,
            &token,
            &video_path,
            &remote_video_name,
            "video/mp4",
            &cfg.folder_id,
            Some((engine, &job_id, chapter_id)),
        )
        .await?;

        // Optionally upload matching .srt subtitle alongside the video
        let mut srt_file_id = None;
        let mut srt_web_view_link = None;
        let srt_path = render_dir.join("subs.srt");
        if cfg.upload_srt
            && srt_path.exists()
            && std::fs::metadata(&srt_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        {
            let remote_srt_name = format!("{base_stem}.srt");
            if let Ok((sid, slink, _)) = upload_single_resumable(
                &client,
                &token,
                &srt_path,
                &remote_srt_name,
                "application/x-subrip",
                &cfg.folder_id,
                None,
            )
            .await
            {
                srt_file_id = Some(sid);
                srt_web_view_link = Some(slink);
            }
        }

        Ok(GoogleDriveUploadResult {
            file_id,
            file_name: remote_video_name.clone(),
            size_bytes,
            web_view_link,
            srt_file_id,
            srt_web_view_link,
        })
    })
    .await
}

/// Record the complete upload, including OAuth and optional subtitles, through the job engine.
/// Upload errors are permanent here: retrying the entire operation could create duplicate files.
async fn execute_drive_upload<F, Fut>(
    engine: &JobEngine,
    job_id: &str,
    chapter_id: &str,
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
            "gdrive_upload",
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn upload_fixture() -> (SqlitePool, JobEngine, String, String) {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("../../migrations").run(&pool).await.unwrap();
        let series = crate::db::create_series(
            &pool,
            "Upload fixture",
            "auto",
            crate::models::ReadingDirection::Ltr,
            "",
        )
        .await
        .unwrap();
        let chapter = crate::db::upsert_chapter(&pool, &series.id, "1", "")
            .await
            .unwrap();
        let engine = JobEngine::new(pool.clone(), crate::job::ResourceLimits::with_api_concurrency(1));
        let job = engine
            .enqueue_job(
                &chapter.id,
                PipelineStep::PublishYoutube,
                "gdrive_upload",
                "fixture.mp4",
            )
            .await
            .unwrap();
        (pool, engine, chapter.id, job)
    }

    fn uploaded_file() -> GoogleDriveUploadResult {
        GoogleDriveUploadResult {
            file_id: "fixture-file".into(),
            file_name: "fixture.mp4".into(),
            size_bytes: 1234,
            web_view_link: "https://drive.google.com/file/d/fixture-file/view".into(),
            srt_file_id: None,
            srt_web_view_link: None,
        }
    }

    #[tokio::test]
    async fn upload_success_is_persisted_with_the_result() {
        let (pool, engine, chapter, job) = upload_fixture().await;
        let result = execute_drive_upload(&engine, &job, &chapter, || async {
            let state: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = ?")
                .bind(&job)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(state, "running");
            Ok(uploaded_file())
        })
        .await
        .unwrap();
        let (status, attempts, output, finished): (String, i64, String, Option<String>) =
            sqlx::query_as(
                "SELECT status, attempts, output_ref, finished_at FROM jobs WHERE id = ?",
            )
            .bind(&job)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "succeeded");
        assert_eq!(attempts, 1);
        assert!(finished.is_some());
        let saved: GoogleDriveUploadResult = serde_json::from_str(&output).unwrap();
        assert_eq!(saved.web_view_link, result.web_view_link);
        assert_eq!(saved.file_id, result.file_id);
        pool.close().await;
    }

    #[tokio::test]
    async fn upload_error_is_saved_without_retrying_the_entire_upload() {
        let (pool, engine, chapter, job) = upload_fixture().await;
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let result = execute_drive_upload(&engine, &job, &chapter, || async {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(anyhow!("Google OAuth2 HTTP 500: sk-local-fixture-secret"))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        let (status, attempts, error, finished): (String, i64, String, Option<String>) =
            sqlx::query_as("SELECT status, attempts, error, finished_at FROM jobs WHERE id = ?")
                .bind(&job)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(attempts, 1);
        assert!(error.contains("Google OAuth2"));
        assert!(!error.contains("sk-local-fixture-secret"));
        assert!(finished.is_some());
        pool.close().await;
    }

    #[tokio::test]
    async fn cancelling_an_upload_persists_cancelled_and_releases_the_slot() {
        let (pool, engine, chapter, job) = upload_fixture().await;
        let started = tokio::sync::Notify::new();
        let upload = execute_drive_upload(&engine, &job, &chapter, || async {
            started.notify_one();
            std::future::pending::<Result<GoogleDriveUploadResult>>().await
        });
        tokio::pin!(upload);
        tokio::select! {
            result = &mut upload => panic!("Upload returned early: {result:?}"),
            _ = started.notified() => {},
        }
        engine.cancel_job(&job).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), &mut upload)
                .await
                .unwrap()
                .is_err()
        );
        let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id = ?")
            .bind(&job)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "cancelled");
        // A later upload can use the same API resource without waiting on the cancelled task.
        let next = engine
            .enqueue_job(
                &chapter,
                PipelineStep::PublishYoutube,
                "gdrive_upload",
                "next.mp4",
            )
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                execute_drive_upload(&engine, &next, &chapter, || async { Ok(uploaded_file()) })
            )
            .await
            .unwrap()
            .is_ok()
        );
        pool.close().await;
    }

    #[test]
    fn parses_dotenv_lines_cleanly() {
        let raw = r#"
# Storage - Google Drive
STORAGE_GOOGLE_DRIVE_ENABLED=true
GOOGLE_DRIVE_FOLDER_ID="abc_123"
GOOGLE_DRIVE_CLIENT_ID=cid.apps.googleusercontent.com
"#;
        let parsed = parse_dotenv_str(raw);
        assert_eq!(
            parsed
                .get("STORAGE_GOOGLE_DRIVE_ENABLED")
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(
            parsed.get("GOOGLE_DRIVE_FOLDER_ID").map(String::as_str),
            Some("abc_123")
        );
        assert_eq!(
            parsed.get("GOOGLE_DRIVE_CLIENT_ID").map(String::as_str),
            Some("cid.apps.googleusercontent.com")
        );
    }
}
