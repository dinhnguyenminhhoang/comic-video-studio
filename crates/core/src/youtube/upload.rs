//! Resumable upload of a chapter's video, followed by its thumbnail.
use super::auth::{
    ApiConfig, Credentials, SESSION_EXPIRED_MESSAGE, forget_expired_token, http_client,
    refresh_access_token, saved_connection,
};
use super::{
    Privacy, PublishDocument, THUMBNAIL_FILE, VIDEO_FILE, YoutubePlaylist, api_error_message,
    load_compilation_publish_document, load_publish_document, load_short_publish_document,
    short_owner_key, validate_for_upload,
};
use crate::db::SqlitePool;
use crate::job::{JobEngine, JobError, ResourceKind, is_transient_error};
use crate::models::{JobStatus, PipelineStep};
use crate::timeline::chapter_render_dir;
use crate::workspace::{Workspace, sha256_hex};
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::{Client, RequestBuilder, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::HashSet;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const ITEM_KEY: &str = "youtube_upload";
const MAX_RETRIES: u32 = 5;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(120);
const MAX_THUMBNAIL_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeUploadResult {
    pub video_id: String,
    pub watch_url: String,
    pub studio_url: String,
    /// The privacy YouTube applied.
    pub privacy: String,
    pub thumbnail_set: bool,
    /// True when the video was added to `document.playlist_id` (or was already inside it).
    #[serde(default)]
    pub playlist_added: bool,
    /// The video is online, but something about it needs the user's attention.
    pub warnings: Vec<String>,
    /// An earlier interrupted upload was continued.
    pub resumed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchShortPublishItemResult {
    pub clip_id: String,
    pub index: usize,
    pub title: String,
    pub ok: bool,
    pub result: Option<YoutubeUploadResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchShortPublishResult {
    pub succeeded: usize,
    pub failed: usize,
    pub items: Vec<BatchShortPublishItemResult>,
}

static ACTIVE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

fn compilation_active_key(compilation_id: &str) -> String {
    format!("compilation:{compilation_id}")
}

fn short_active_key(chapter_id: &str, clip_id: &str) -> String {
    format!("short:{chapter_id}:{clip_id}")
}

pub fn is_uploading(chapter_id: &str) -> bool {
    ACTIVE.lock().unwrap().contains(chapter_id)
}

pub fn is_uploading_compilation(compilation_id: &str) -> bool {
    ACTIVE
        .lock()
        .unwrap()
        .contains(&compilation_active_key(compilation_id))
}

pub fn is_uploading_short(chapter_id: &str, clip_id: &str) -> bool {
    ACTIVE
        .lock()
        .unwrap()
        .contains(&short_active_key(chapter_id, clip_id))
}

/// One upload per target at a time, released even when the future is dropped.
struct ActiveUpload(String);

impl ActiveUpload {
    fn claim(key: &str, busy_message: &str) -> Result<Self> {
        ensure!(
            ACTIVE.lock().unwrap().insert(key.to_string()),
            "{busy_message}"
        );
        Ok(Self(key.to_string()))
    }
}

impl Drop for ActiveUpload {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().remove(&self.0);
    }
}

enum ApiError {
    /// Worth trying again after a pause.
    Transient {
        message: String,
        retry_after: Option<Duration>,
    },
    Fatal(anyhow::Error),
}

impl ApiError {
    fn into_error(self) -> anyhow::Error {
        match self {
            Self::Transient { message, .. } => anyhow!(message),
            Self::Fatal(error) => error,
        }
    }
}

fn backoff(config: &ApiConfig, failures: u32, retry_after: Option<Duration>) -> Duration {
    retry_after
        .unwrap_or_else(|| {
            config
                .retry_delay
                .saturating_mul(1 << failures.saturating_sub(1).min(10))
        })
        .min(MAX_RETRY_DELAY)
}

#[derive(Deserialize)]
struct Video {
    id: String,
    #[serde(default)]
    status: VideoStatus,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct VideoStatus {
    privacy_status: String,
    upload_status: String,
    rejection_reason: String,
    failure_reason: String,
}

/// What the upload session says about itself.
enum SessionStep {
    Complete(Video),
    /// Number of bytes the server holds.
    Incomplete(u64),
    /// The session can no longer be used.
    Gone(String),
}

/// An authorised client that renews its access token when it runs out.
struct Api<'a> {
    client: Client,
    config: &'a ApiConfig,
    credentials: &'a Credentials,
    token: Option<String>,
}

impl<'a> Api<'a> {
    fn new(config: &'a ApiConfig, credentials: &'a Credentials) -> Result<Self> {
        Ok(Self {
            client: http_client()?,
            config,
            credentials,
            token: None,
        })
    }

    /// Returns every answer except those worth retrying; the caller reads the status.
    async fn send(
        &mut self,
        build: impl Fn(&Client) -> RequestBuilder,
    ) -> std::result::Result<Response, ApiError> {
        let mut renewed = false;
        loop {
            if self.token.is_none() {
                let token = refresh_access_token(&self.client, self.config, self.credentials)
                    .await
                    .map_err(|error| {
                        let message = format!("{error:#}");
                        if is_transient_error(&message) {
                            ApiError::Transient {
                                message,
                                retry_after: None,
                            }
                        } else {
                            ApiError::Fatal(error)
                        }
                    })?;
                self.token = Some(token);
            }
            let token = self.token.as_deref().unwrap_or_default();
            let response = build(&self.client)
                .bearer_auth(token)
                .send()
                .await
                // The URL of an upload session works like a password, so it is left out.
                .map_err(|error| ApiError::Transient {
                    message: format!("Lỗi kết nối YouTube: {}", error.without_url()),
                    retry_after: None,
                })?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !renewed {
                self.token = None;
                renewed = true;
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                let retry_after = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .map(Duration::from_secs);
                return Err(ApiError::Transient {
                    message: format!("YouTube tạm thời lỗi (HTTP {})", status.as_u16()),
                    retry_after,
                });
            }
            return Ok(response);
        }
    }

    /// Opens an upload session. No video exists until all bytes have arrived.
    async fn start_session(&mut self, request: &Value, notify: bool, size: u64) -> Result<String> {
        let url = format!("{}/videos", self.config.upload_url);
        let mut failures = 0;
        let response = loop {
            let sent = self
                .send(|client| {
                    client
                        .post(&url)
                        .query(&[
                            ("uploadType", "resumable"),
                            ("part", "snippet,status"),
                            ("notifySubscribers", if notify { "true" } else { "false" }),
                        ])
                        .header("X-Upload-Content-Length", size)
                        .header("X-Upload-Content-Type", "video/mp4")
                        .json(request)
                })
                .await;
            match sent {
                Ok(response) => break response,
                Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                    failures += 1;
                    tokio::time::sleep(backoff(self.config, failures, retry_after)).await;
                }
                Err(error) => return Err(error.into_error()),
            }
        };
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!(api_error_message(status.as_u16(), &body));
        }
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .context("YouTube không trả về địa chỉ phiên tải lên.")
    }

    /// Sends one chunk, or asks for the state of the session when `chunk` is `None`.
    async fn session_step(
        &mut self,
        session_uri: &str,
        size: u64,
        chunk: Option<(u64, &[u8])>,
    ) -> std::result::Result<SessionStep, ApiError> {
        let (range, body) = match chunk {
            Some((offset, bytes)) => (
                format!("bytes {offset}-{}/{size}", offset + bytes.len() as u64 - 1),
                bytes,
            ),
            None => (format!("bytes */{size}"), &[][..]),
        };
        let response = self
            .send(|client| {
                client
                    .put(session_uri)
                    .header(header::CONTENT_TYPE, "video/mp4")
                    .header(header::CONTENT_LENGTH, body.len())
                    .header(header::CONTENT_RANGE, &range)
                    .body(body.to_vec())
            })
            .await?;
        read_session_step(response, size).await
    }
}

async fn read_session_step(
    response: Response,
    size: u64,
) -> std::result::Result<SessionStep, ApiError> {
    let status = response.status();
    if status == StatusCode::PERMANENT_REDIRECT {
        // No `Range` header means that nothing has been stored yet.
        let Some(range) = response.headers().get(header::RANGE) else {
            return Ok(SessionStep::Incomplete(0));
        };
        return range
            .to_str()
            .ok()
            .and_then(|r| r.strip_prefix("bytes=0-"))
            .and_then(|end| end.parse::<u64>().ok())
            .filter(|end| *end < size)
            .map(|end| SessionStep::Incomplete(end + 1))
            .ok_or_else(|| ApiError::Fatal(anyhow!("YouTube trả vị trí tải lên không hợp lệ.")));
    }
    let body = response.text().await.map_err(|error| ApiError::Transient {
        message: format!(
            "Mất kết nối khi đọc phản hồi YouTube: {}",
            error.without_url()
        ),
        retry_after: None,
    })?;
    match status.as_u16() {
        200 | 201 => serde_json::from_str(&body)
            .map(SessionStep::Complete)
            .map_err(|_| ApiError::Fatal(anyhow!("Phản hồi hoàn tất upload không hợp lệ."))),
        code @ (400 | 404 | 410) => Ok(SessionStep::Gone(api_error_message(code, &body))),
        code => Err(ApiError::Fatal(anyhow!(api_error_message(code, &body)))),
    }
}

#[derive(Clone, Copy)]
enum UploadTarget<'a> {
    Chapter {
        chapter_id: &'a str,
    },
    Compilation {
        compilation_id: &'a str,
        job_chapter_id: &'a str,
    },
    Short {
        short_key: &'a str,
        chapter_id: &'a str,
        clip_id: &'a str,
    },
}

impl<'a> UploadTarget<'a> {
    fn table(self) -> &'static str {
        match self {
            Self::Chapter { .. } => "uploads",
            Self::Compilation { .. } => "compilation_uploads",
            Self::Short { .. } => "short_uploads",
        }
    }

    fn owner_column(self) -> &'static str {
        match self {
            Self::Chapter { .. } => "chapter_id",
            Self::Compilation { .. } => "compilation_id",
            Self::Short { .. } => "short_key",
        }
    }

    fn owner_id(self) -> &'a str {
        match self {
            Self::Chapter { chapter_id } => chapter_id,
            Self::Compilation { compilation_id, .. } => compilation_id,
            Self::Short { short_key, .. } => short_key,
        }
    }

    fn job_chapter_id(self) -> &'a str {
        match self {
            Self::Chapter { chapter_id } => chapter_id,
            Self::Compilation { job_chapter_id, .. } => job_chapter_id,
            Self::Short { chapter_id, .. } => chapter_id,
        }
    }
}

struct Upload<'a> {
    pool: &'a SqlitePool,
    engine: &'a JobEngine,
    target: UploadTarget<'a>,
    item_key: &'a str,
    channel_id: &'a str,
    job_id: &'a str,
    video_path: PathBuf,
    thumbnail_path: PathBuf,
    document: PublishDocument,
    allow_duplicate: bool,
}

/// An upload that was started and has not been confirmed as finished.
struct OpenUpload {
    id: String,
    status: String,
    session_uri: String,
    request_hash: String,
    channel_id: String,
}

enum Transfer {
    Complete(Video),
    Gone(String),
}

impl Upload<'_> {
    fn progress(&self, pct: u8, message: String) {
        self.engine.emit_progress(
            self.job_id,
            self.target.job_chapter_id(),
            PipelineStep::PublishYoutube.as_str(),
            self.item_key,
            JobStatus::Running,
            pct,
            Some(message),
            false,
        );
    }

    async fn set_state(&self, upload_id: &str, status: &str, bytes_sent: u64) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET status = ?, bytes_sent = ?, updated_at = datetime('now') WHERE id = ?",
            self.target.table()
        );
        sqlx::query(&sql)
            .bind(status)
            .bind(bytes_sent as i64)
            .bind(upload_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    async fn set_status(&self, upload_id: &str, status: &str) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET status = ?, updated_at = datetime('now') WHERE id = ?",
            self.target.table()
        );
        sqlx::query(&sql)
            .bind(status)
            .bind(upload_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Size and content hash, which identify the exact file across restarts.
    async fn fingerprint(&self, file: &mut File, size: u64) -> Result<String> {
        self.progress(2, "Đang kiểm tra file video".into());
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1024 * 1024];
        loop {
            let read = file.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(format!("{size}:{digest}"))
    }

    async fn published_video(&self, fingerprint: &str) -> Result<Option<String>> {
        let sql = format!(
            "SELECT video_id FROM {} WHERE {} = ? AND file_fingerprint = ? AND status = 'completed' AND video_id IS NOT NULL ORDER BY rowid DESC LIMIT 1",
            self.target.table(),
            self.target.owner_column()
        );
        Ok(sqlx::query_scalar(&sql)
            .bind(self.target.owner_id())
            .bind(fingerprint)
            .fetch_optional(self.pool)
            .await?)
    }

    async fn open_upload(&self, fingerprint: &str) -> Result<Option<OpenUpload>> {
        let sql = format!(
            "SELECT id, status, session_uri, request_hash, channel_id FROM {} WHERE {} = ? AND file_fingerprint = ? AND status IN ('uploading', 'finalizing') AND session_uri IS NOT NULL ORDER BY rowid DESC LIMIT 1",
            self.target.table(),
            self.target.owner_column()
        );
        let row = sqlx::query(&sql)
            .bind(self.target.owner_id())
            .bind(fingerprint)
            .fetch_optional(self.pool)
            .await?;
        Ok(row.map(|row| OpenUpload {
            id: row.get("id"),
            status: row.get("status"),
            session_uri: row.get("session_uri"),
            request_hash: row.get("request_hash"),
            channel_id: row.get("channel_id"),
        }))
    }

    /// All bytes may have arrived without an answer, so only the user can tell whether the
    /// video exists.
    async fn ensure_outcome_checked(&self, fingerprint: &str) -> Result<()> {
        if self.allow_duplicate {
            return Ok(());
        }
        let sql = format!(
            "SELECT COUNT(*) FROM {} WHERE {} = ? AND file_fingerprint = ? AND status = 'unknown'",
            self.target.table(),
            self.target.owner_column()
        );
        let unknown: i64 = sqlx::query_scalar(&sql)
            .bind(self.target.owner_id())
            .bind(fingerprint)
            .fetch_one(self.pool)
            .await?;
        ensure!(
            unknown == 0,
            "Lần tải trước đã gửi hết file nhưng không nhận được xác nhận. Kiểm tra YouTube Studio; nếu chưa có video, bật “Đăng thêm bản mới” rồi đăng lại."
        );
        Ok(())
    }

    async fn transfer(
        &self,
        api: &mut Api<'_>,
        upload_id: &str,
        session_uri: &str,
        file: &mut File,
        size: u64,
        mut offset: u64,
    ) -> Result<Transfer> {
        let mut failures = 0u32;
        let mut ask_state = false;
        let mut buffer = Vec::new();
        loop {
            let step = if ask_state || offset >= size {
                api.session_step(session_uri, size, None).await
            } else {
                let length = (size - offset).min(api.config.chunk_size as u64);
                buffer.resize(length as usize, 0);
                file.seek(SeekFrom::Start(offset)).await?;
                file.read_exact(&mut buffer)
                    .await
                    .context("File video đã thay đổi trong lúc tải lên. Hãy đăng lại.")?;
                if offset + length == size {
                    // Recorded first: from here on the video may exist even if no answer comes.
                    self.set_status(upload_id, "finalizing").await?;
                }
                api.session_step(session_uri, size, Some((offset, &buffer)))
                    .await
            };
            match step {
                Ok(SessionStep::Complete(video)) => return Ok(Transfer::Complete(video)),
                Ok(SessionStep::Gone(detail)) => return Ok(Transfer::Gone(detail)),
                Ok(SessionStep::Incomplete(stored)) => {
                    if stored > offset {
                        failures = 0;
                    } else if !ask_state {
                        failures += 1;
                        ensure!(
                            failures <= MAX_RETRIES,
                            "YouTube không nhận thêm dữ liệu. Bấm đăng lại để tiếp tục."
                        );
                        tokio::time::sleep(backoff(api.config, failures, None)).await;
                    }
                    offset = stored;
                    ask_state = false;
                    self.set_state(upload_id, "uploading", offset).await?;
                    let pct = 5 + (offset as f64 / size as f64 * 85.0) as u8;
                    self.progress(
                        pct,
                        format!(
                            "Đã tải {:.1} / {:.1} MB lên YouTube",
                            offset as f64 / 1_048_576.0,
                            size as f64 / 1_048_576.0
                        ),
                    );
                }
                Err(ApiError::Transient {
                    message,
                    retry_after,
                }) => {
                    failures += 1;
                    ensure!(
                        failures <= MAX_RETRIES,
                        "{message}. Bấm đăng lại để tiếp tục phần còn dở."
                    );
                    self.progress(5, format!("{message}. Đang thử lại lần {failures}"));
                    tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
                    ask_state = true;
                }
                Err(ApiError::Fatal(error)) => return Err(error),
            }
        }
    }

    /// Records a dead session and explains what the user can safely do next.
    async fn close_dead_session(&self, upload_id: &str, detail: &str) -> Result<String> {
        let sql = format!("SELECT status FROM {} WHERE id = ?", self.target.table());
        let status: String = sqlx::query_scalar(&sql)
            .bind(upload_id)
            .fetch_one(self.pool)
            .await?;
        let outcome = if status == "finalizing" {
            "unknown"
        } else {
            "expired"
        };
        self.set_status(upload_id, outcome).await?;
        Ok(format!("Phiên tải lên không còn dùng được: {detail}"))
    }

    async fn complete(&self, upload_id: &str, video: &Video, size: u64) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET status = 'completed', video_id = ?, privacy = ?, bytes_sent = ?, session_uri = NULL, updated_at = datetime('now') WHERE id = ?",
            self.target.table()
        );
        sqlx::query(&sql)
            .bind(&video.id)
            .bind(&video.status.privacy_status)
            .bind(size as i64)
            .bind(upload_id)
            .execute(self.pool)
            .await?;
        Ok(())
    }

    /// Resumes the open session for this file, or starts a new one, until the video exists.
    /// The flags say whether an earlier upload was continued and whether it carries the
    /// metadata that is saved now.
    async fn send_video(&self, api: &mut Api<'_>) -> Result<(String, Video, bool, bool)> {
        let mut file = File::open(&self.video_path)
            .await
            .with_context(|| format!("Không đọc được video {}", self.video_path.display()))?;
        let size = file.metadata().await?.len();
        ensure!(size > 0, "File video rỗng. Hãy render lại.");
        let fingerprint = self.fingerprint(&mut file, size).await?;

        if !self.allow_duplicate
            && let Some(video_id) = self.published_video(&fingerprint).await?
        {
            bail!(
                "Video này đã được đăng: https://www.youtube.com/watch?v={video_id}. Bật “Đăng thêm bản mới” nếu muốn tạo bản trùng."
            );
        }

        let request = request_body(&self.document);
        let notify = self.document.notify_subscribers;
        let request_hash = sha256_hex(format!("{request}|{notify}").as_bytes());

        if let Some(open) = self.open_upload(&fingerprint).await? {
            let same_request = open.request_hash == request_hash;
            if open.channel_id != self.channel_id {
                ensure!(
                    open.status != "finalizing" || self.allow_duplicate,
                    "Lần tải dở sang kênh khác có thể đã tạo video. Kiểm tra YouTube Studio của kênh đó, rồi bật “Đăng thêm bản mới” để đăng."
                );
                self.set_status(&open.id, "abandoned").await?;
            } else {
                // Asked before anything else: the earlier upload may already be a video.
                match session_state(api, &open.session_uri, size).await? {
                    SessionStep::Complete(video) => {
                        self.complete(&open.id, &video, size).await?;
                        return Ok((open.id, video, true, same_request));
                    }
                    SessionStep::Incomplete(stored) if same_request => {
                        self.set_state(&open.id, "uploading", stored).await?;
                        match self
                            .transfer(api, &open.id, &open.session_uri, &mut file, size, stored)
                            .await?
                        {
                            Transfer::Complete(video) => {
                                self.complete(&open.id, &video, size).await?;
                                return Ok((open.id, video, true, true));
                            }
                            Transfer::Gone(detail) => {
                                let message = self.close_dead_session(&open.id, &detail).await?;
                                bail!("{message}. Bấm đăng lại.");
                            }
                        }
                    }
                    // The metadata changed, so the unfinished session is left to expire.
                    SessionStep::Incomplete(_) => self.set_status(&open.id, "abandoned").await?,
                    SessionStep::Gone(detail) => {
                        self.close_dead_session(&open.id, &detail).await?;
                    }
                }
            }
        }
        self.ensure_outcome_checked(&fingerprint).await?;

        let session_uri = api.start_session(&request, notify, size).await?;
        let upload_id = uuid::Uuid::new_v4().to_string();
        match self.target {
            UploadTarget::Short {
                short_key,
                chapter_id,
                clip_id,
            } => {
                sqlx::query(
                    "INSERT INTO short_uploads (id, short_key, chapter_id, clip_id, session_uri, status, file_fingerprint, request_hash, total_bytes, channel_id, title, updated_at) VALUES (?, ?, ?, ?, ?, 'uploading', ?, ?, ?, ?, ?, datetime('now'))",
                )
                .bind(&upload_id)
                .bind(short_key)
                .bind(chapter_id)
                .bind(clip_id)
                .bind(&session_uri)
                .bind(&fingerprint)
                .bind(&request_hash)
                .bind(size as i64)
                .bind(self.channel_id)
                .bind(&self.document.title)
                .execute(self.pool)
                .await?;
            }
            _ => {
                let insert_sql = format!(
                    "INSERT INTO {} (id, {}, session_uri, status, file_fingerprint, request_hash, total_bytes, channel_id, title, updated_at) VALUES (?, ?, ?, 'uploading', ?, ?, ?, ?, ?, datetime('now'))",
                    self.target.table(),
                    self.target.owner_column()
                );
                sqlx::query(&insert_sql)
                    .bind(&upload_id)
                    .bind(self.target.owner_id())
                    .bind(&session_uri)
                    .bind(&fingerprint)
                    .bind(&request_hash)
                    .bind(size as i64)
                    .bind(self.channel_id)
                    .bind(&self.document.title)
                    .execute(self.pool)
                    .await?;
            }
        }
        match self
            .transfer(api, &upload_id, &session_uri, &mut file, size, 0)
            .await?
        {
            Transfer::Complete(video) => {
                self.complete(&upload_id, &video, size).await?;
                Ok((upload_id, video, false, true))
            }
            Transfer::Gone(detail) => {
                let message = self.close_dead_session(&upload_id, &detail).await?;
                bail!("{message}. Bấm đăng lại.");
            }
        }
    }

    async fn run(
        &self,
        config: &ApiConfig,
        credentials: &Credentials,
    ) -> Result<YoutubeUploadResult> {
        let mut api = Api::new(config, credentials)?;
        let (upload_id, video, resumed, current_metadata) = self.send_video(&mut api).await?;

        // The video is online from here on: problems below are warnings, never failures.
        let mut warnings = Vec::new();
        let status = &video.status;
        if !current_metadata {
            warnings.push("Video đã được tạo từ lần tải trước, với thông tin cũ. Sửa tiêu đề/mô tả trong YouTube Studio.".to_string());
        } else if !status.privacy_status.is_empty()
            && status.privacy_status != self.document.privacy.as_str()
        {
            warnings.push(format!(
                "YouTube đặt video ở chế độ “{}” thay vì “{}”. Dự án API chưa được Google kiểm duyệt có thể bị khóa ở chế độ riêng tư; kiểm tra trong YouTube Studio.",
                status.privacy_status,
                self.document.privacy.as_str()
            ));
        }
        if matches!(status.upload_status.as_str(), "rejected" | "failed") {
            warnings.push(format!(
                "YouTube báo video không đạt ({} {}{}). Kiểm tra trong YouTube Studio.",
                status.upload_status, status.rejection_reason, status.failure_reason
            ));
        }
        let mut thumbnail_set = false;
        if self.document.upload_thumbnail {
            self.progress(95, "Đang đặt thumbnail".into());
            match send_thumbnail(&mut api, &video.id, &self.thumbnail_path).await {
                Ok(()) => {
                    thumbnail_set = true;
                    mark_thumbnail_in(self.pool, self.target.table(), &upload_id).await?;
                }
                Err(error) => warnings.push(format!("Chưa đặt được thumbnail: {error:#}")),
            }
        }
        let mut playlist_added = false;
        if let Some(playlist_id) = self
            .document
            .playlist_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.progress(98, "Đang thêm video vào danh sách phát".into());
            match add_video_to_playlist_api(&mut api, playlist_id, &video.id).await {
                Ok(()) => playlist_added = true,
                Err(error) => {
                    warnings.push(format!("Chưa thêm được vào danh sách phát: {error:#}"));
                }
            }
        }
        let watch_url = match self.target {
            UploadTarget::Short { .. } => format!("https://www.youtube.com/shorts/{}", video.id),
            _ => format!("https://www.youtube.com/watch?v={}", video.id),
        };
        Ok(YoutubeUploadResult {
            watch_url,
            studio_url: format!("https://studio.youtube.com/video/{}/edit", video.id),
            privacy: video.status.privacy_status,
            video_id: video.id,
            thumbnail_set,
            playlist_added,
            warnings,
            resumed,
        })
    }
}

/// The state of a session, waiting out temporary failures.
async fn session_state(api: &mut Api<'_>, session_uri: &str, size: u64) -> Result<SessionStep> {
    let mut failures = 0;
    loop {
        match api.session_step(session_uri, size, None).await {
            Ok(step) => return Ok(step),
            Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                failures += 1;
                tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
            }
            Err(error) => return Err(error.into_error()),
        }
    }
}

fn request_body(document: &PublishDocument) -> Value {
    let mut body = json!({
        "snippet": {
            "title": document.title.trim(),
            "description": document.description,
            "tags": document.tags,
            "categoryId": document.category_id,
            "defaultLanguage": crate::output_labels::YOUTUBE_DEFAULT_LANGUAGE,
            "defaultAudioLanguage": crate::output_labels::YOUTUBE_DEFAULT_AUDIO_LANGUAGE,
        },
        "status": {
            "privacyStatus": document.privacy.as_str(),
            "selfDeclaredMadeForKids": document.made_for_kids.unwrap_or(false),
            "containsSyntheticMedia": document.contains_synthetic_media,
        },
    });
    if let Some(publish_at) = &document.publish_at {
        body["status"]["publishAt"] = json!(publish_at);
    }
    body
}

async fn send_thumbnail(api: &mut Api<'_>, video_id: &str, path: &Path) -> Result<()> {
    let image = tokio::fs::read(path)
        .await
        .context("Chưa có thumbnail.jpg. Hãy tạo thumbnail trước khi đăng.")?;
    ensure!(
        !image.is_empty() && image.len() as u64 <= MAX_THUMBNAIL_BYTES,
        "Thumbnail phải nhỏ hơn 2 MB"
    );
    let url = format!("{}/thumbnails/set", api.config.upload_url);
    let mut failures = 0;
    let response = loop {
        let sent = api
            .send(|client| {
                client
                    .post(&url)
                    .query(&[("videoId", video_id), ("uploadType", "media")])
                    .header(header::CONTENT_TYPE, "image/jpeg")
                    .body(image.clone())
            })
            .await;
        match sent {
            Ok(response) => break response,
            Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                failures += 1;
                tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
            }
            Err(error) => return Err(error.into_error()),
        }
    };
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    let hint = if status == StatusCode::FORBIDDEN {
        "Kênh cần xác minh số điện thoại (youtube.com/verify) để dùng thumbnail riêng. "
    } else {
        ""
    };
    bail!("{hint}{}", api_error_message(status.as_u16(), &body))
}

async fn mark_thumbnail_in(pool: &SqlitePool, table: &str, upload_id: &str) -> Result<()> {
    let sql = format!("UPDATE {table} SET thumbnail_set = 1, updated_at = datetime('now') WHERE id = ?");
    sqlx::query(&sql)
        .bind(upload_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_upload(
    pool: &SqlitePool,
    engine: &JobEngine,
    target: UploadTarget<'_>,
    item_key: &str,
    video_path: PathBuf,
    thumbnail_path: PathBuf,
    document: PublishDocument,
    allow_duplicate: bool,
    config: &ApiConfig,
    credentials: &Credentials,
    channel_id: &str,
) -> Result<YoutubeUploadResult> {
    let job_chapter_id = target.job_chapter_id();
    let job_id = engine
        .enqueue_job(
            job_chapter_id,
            PipelineStep::PublishYoutube,
            item_key,
            &sha256_hex(request_body(&document).to_string().as_bytes()),
        )
        .await?;
    let upload = Upload {
        pool,
        engine,
        target,
        item_key,
        channel_id,
        job_id: &job_id,
        video_path,
        thumbnail_path,
        document,
        allow_duplicate,
    };
    let upload = &upload;
    let output = engine
        .execute_job(
            &job_id,
            job_chapter_id,
            PipelineStep::PublishYoutube,
            item_key,
            ResourceKind::Api,
            // Never retried as a whole: the transfer retries itself without duplicating videos.
            move |_| async move {
                let result = upload
                    .run(config, credentials)
                    .await
                    .map_err(|error| JobError::Permanent(format!("{error:#}")))?;
                serde_json::to_string(&result)
                    .map_err(|error| JobError::Permanent(error.to_string()))
            },
        )
        .await
        .map_err(|error| match error {
            JobError::Cancelled => {
                anyhow!("Đã hủy tải lên YouTube. Bấm đăng lại để tiếp tục phần còn dở.")
            }
            other => {
                let message = other.to_string();
                anyhow!("{}", message.trim_start_matches("permanent error: "))
            }
        })?;
    serde_json::from_str(&output).context("Không đọc được kết quả upload YouTube")
}

/// Publishes with an explicit account and API location.
#[allow(clippy::too_many_arguments)]
pub async fn publish_chapter_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    allow_duplicate: bool,
    config: &ApiConfig,
    credentials: &Credentials,
    channel_id: &str,
) -> Result<YoutubeUploadResult> {
    let _active = ActiveUpload::claim(chapter_id, "Chương này đang được tải lên YouTube.")?;
    let document = load_publish_document(pool, ws, chapter_id).await?;
    validate_for_upload(pool, &document).await?;
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let video_path = render_dir.join(VIDEO_FILE);
    let thumbnail_path = render_dir.join(THUMBNAIL_FILE);
    ensure!(
        video_path.is_file(),
        "Chưa có video 1080p. Hãy render ở bước Xuất video trước."
    );
    let rendering: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND step = ? AND status = 'running'",
    )
    .bind(chapter_id)
    .bind(PipelineStep::TimelineRender.as_str())
    .fetch_one(pool)
    .await?;
    ensure!(
        rendering == 0,
        "Chương đang render. Chờ render xong rồi đăng."
    );

    execute_upload(
        pool,
        engine,
        UploadTarget::Chapter { chapter_id },
        ITEM_KEY,
        video_path,
        thumbnail_path,
        document,
        allow_duplicate,
        config,
        credentials,
        channel_id,
    )
    .await
}

/// Publishes the chapter's 1080p video to the connected channel using the saved metadata.
pub async fn publish_chapter(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult> {
    let (credentials, channel) = saved_connection(pool).await?;
    let result = publish_chapter_with(
        pool,
        ws,
        engine,
        chapter_id,
        allow_duplicate,
        &ApiConfig::default(),
        &credentials,
        &channel.id,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

/// Publishes a compiled multi-chapter video with an explicit account and API location.
#[allow(clippy::too_many_arguments)]
pub async fn publish_compilation_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    compilation_id: &str,
    allow_duplicate: bool,
    config: &ApiConfig,
    credentials: &Credentials,
    channel_id: &str,
) -> Result<YoutubeUploadResult> {
    let _active = ActiveUpload::claim(
        &compilation_active_key(compilation_id),
        "Tập gộp này đang được tải lên YouTube.",
    )?;
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    ensure!(
        compilation.status != "merging",
        "Tập gộp đang ghép video. Chờ ghép xong rồi đăng."
    );
    let document = load_compilation_publish_document(pool, ws, compilation_id).await?;
    validate_for_upload(pool, &document).await?;
    let comp_dir = crate::compilation::compilation_dir(pool, ws, &compilation).await?;
    let video_path = crate::compilation::compilation_video_path(pool, ws, &compilation).await?;
    let thumbnail_path = comp_dir.join(THUMBNAIL_FILE);
    ensure!(
        video_path.is_file(),
        "Chưa có video tập gộp. Hãy ghép video trước khi đăng."
    );
    let job_chapter_id = crate::compilation::anchor_chapter_id(pool, &compilation).await?;
    let item_key = format!("compilation_upload:{compilation_id}");

    execute_upload(
        pool,
        engine,
        UploadTarget::Compilation {
            compilation_id,
            job_chapter_id: &job_chapter_id,
        },
        &item_key,
        video_path,
        thumbnail_path,
        document,
        allow_duplicate,
        config,
        credentials,
        channel_id,
    )
    .await
}

/// Publishes the compiled video to the connected channel using the saved metadata.
pub async fn publish_compilation(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    compilation_id: &str,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult> {
    let (credentials, channel) = saved_connection(pool).await?;
    let result = publish_compilation_with(
        pool,
        ws,
        engine,
        compilation_id,
        allow_duplicate,
        &ApiConfig::default(),
        &credentials,
        &channel.id,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

/// Publishes a single rendered Short clip with an explicit account and API location.
#[allow(clippy::too_many_arguments)]
pub async fn publish_short_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_id: &str,
    allow_duplicate: bool,
    config: &ApiConfig,
    credentials: &Credentials,
    channel_id: &str,
) -> Result<YoutubeUploadResult> {
    let _active = ActiveUpload::claim(
        &short_active_key(chapter_id, clip_id),
        "Video Short này đang được tải lên YouTube.",
    )?;
    let plan = crate::shorts::load_chapter_shorts_plan(pool, ws, chapter_id)
        .await?
        .context("Chương chưa có phương án Video Short.")?;
    let clip = plan
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .with_context(|| format!("Không tìm thấy Video Short: {clip_id}"))?;
    let video_path = clip
        .output_abs_path
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .context("Chưa có file MP4 của Video Short này. Hãy xuất ở Bước 9b · Video Short trước.")?;

    let render_item_key = format!("short_{:02}", clip.index);
    let rendering: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM jobs WHERE chapter_id = ? AND step = ? AND item_key = ? AND status = 'running'",
    )
    .bind(chapter_id)
    .bind(PipelineStep::TimelineRender.as_str())
    .bind(&render_item_key)
    .fetch_one(pool)
    .await?;
    ensure!(
        rendering == 0,
        "Video Short Phần {} đang được render. Chờ render xong rồi đăng.",
        clip.index
    );

    let document = load_short_publish_document(pool, ws, chapter_id, clip_id).await?;
    validate_for_upload(pool, &document).await?;
    let thumbnail_path = if document.upload_thumbnail {
        chapter_render_dir(pool, ws, chapter_id)
            .await?
            .join(THUMBNAIL_FILE)
    } else {
        PathBuf::new()
    };
    let short_key = short_owner_key(chapter_id, clip_id);
    let item_key = format!("short_upload:{clip_id}");

    execute_upload(
        pool,
        engine,
        UploadTarget::Short {
            short_key: &short_key,
            chapter_id,
            clip_id,
        },
        &item_key,
        video_path,
        thumbnail_path,
        document,
        allow_duplicate,
        config,
        credentials,
        channel_id,
    )
    .await
}

/// Publishes a single rendered Short clip to the connected YouTube channel.
pub async fn publish_short(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_id: &str,
    allow_duplicate: bool,
) -> Result<YoutubeUploadResult> {
    let (credentials, channel) = saved_connection(pool).await?;
    let result = publish_short_with(
        pool,
        ws,
        engine,
        chapter_id,
        clip_id,
        allow_duplicate,
        &ApiConfig::default(),
        &credentials,
        &channel.id,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

fn is_batch_abort_error(msg: &str) -> bool {
    msg.contains(SESSION_EXPIRED_MESSAGE)
        || msg.contains("đạt giới hạn số video")
        || msg.contains("hết hạn mức YouTube API")
}

/// Publishes multiple selected Short clips sequentially with an explicit account and API location.
#[allow(clippy::too_many_arguments)]
pub async fn publish_shorts_batch_with(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_ids: &[String],
    allow_duplicate: bool,
    config: &ApiConfig,
    credentials: &Credentials,
    channel_id: &str,
) -> Result<BatchShortPublishResult> {
    let mut ordered_ids = Vec::new();
    let mut seen = HashSet::new();
    for id in clip_ids {
        if seen.insert(id.clone()) {
            ordered_ids.push(id.clone());
        }
    }
    ensure!(
        !ordered_ids.is_empty(),
        "Hãy chọn ít nhất 1 Video Short để đăng hàng loạt."
    );

    let plan = crate::shorts::load_chapter_shorts_plan(pool, ws, chapter_id).await?;
    let mut items = Vec::with_capacity(ordered_ids.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut aborted_reason: Option<String> = None;

    for (pos, clip_id) in ordered_ids.iter().enumerate() {
        let clip_info = plan
            .as_ref()
            .and_then(|p| p.clips.iter().find(|c| &c.id == clip_id));
        let index = clip_info.map(|c| c.index).unwrap_or(pos + 1);
        let fallback_title = clip_info
            .map(|c| c.hook_title.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Phần {index}"));
        let title = load_short_publish_document(pool, ws, chapter_id, clip_id)
            .await
            .map(|d| d.title)
            .unwrap_or(fallback_title);

        if let Some(ref reason) = aborted_reason {
            failed += 1;
            items.push(BatchShortPublishItemResult {
                clip_id: clip_id.clone(),
                index,
                title,
                ok: false,
                result: None,
                error: Some(reason.clone()),
            });
            continue;
        }

        match publish_short_with(
            pool,
            ws,
            engine,
            chapter_id,
            clip_id,
            allow_duplicate,
            config,
            credentials,
            channel_id,
        )
        .await
        {
            Ok(res) => {
                succeeded += 1;
                items.push(BatchShortPublishItemResult {
                    clip_id: clip_id.clone(),
                    index,
                    title,
                    ok: true,
                    result: Some(res),
                    error: None,
                });
            }
            Err(err) => {
                let msg = format!("{err:#}");
                if is_batch_abort_error(&msg) {
                    aborted_reason = Some(msg.clone());
                }
                failed += 1;
                items.push(BatchShortPublishItemResult {
                    clip_id: clip_id.clone(),
                    index,
                    title,
                    ok: false,
                    result: None,
                    error: Some(msg),
                });
            }
        }
    }

    Ok(BatchShortPublishResult {
        succeeded,
        failed,
        items,
    })
}

/// Publishes multiple selected Short clips sequentially to the connected YouTube channel.
pub async fn publish_shorts_batch(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    clip_ids: &[String],
    allow_duplicate: bool,
) -> Result<BatchShortPublishResult> {
    let (credentials, channel) = saved_connection(pool).await?;
    let result = publish_shorts_batch_with(
        pool,
        ws,
        engine,
        chapter_id,
        clip_ids,
        allow_duplicate,
        &ApiConfig::default(),
        &credentials,
        &channel.id,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

async fn drop_rejected_token<T>(
    pool: &SqlitePool,
    credentials: &Credentials,
    result: Result<T>,
) -> Result<T> {
    if let Err(error) = &result
        && format!("{error:#}").contains(SESSION_EXPIRED_MESSAGE)
    {
        forget_expired_token(pool, &credentials.refresh_token).await?;
    }
    result
}

/// Sends the selected thumbnail again to a video this chapter uploaded earlier.
pub async fn set_video_thumbnail_with(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    video_id: &str,
    config: &ApiConfig,
    credentials: &Credentials,
) -> Result<()> {
    let upload_id: String = sqlx::query_scalar(
        "SELECT id FROM uploads WHERE chapter_id = ? AND video_id = ? AND status = 'completed' ORDER BY rowid DESC LIMIT 1",
    )
    .bind(chapter_id)
    .bind(video_id)
    .fetch_optional(pool)
    .await?
    .context("Video này không thuộc lịch sử đăng của chương.")?;
    let path = chapter_render_dir(pool, ws, chapter_id)
        .await?
        .join(THUMBNAIL_FILE);
    let mut api = Api::new(config, credentials)?;
    send_thumbnail(&mut api, video_id, &path).await?;
    mark_thumbnail_in(pool, "uploads", &upload_id).await
}

pub async fn set_video_thumbnail(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    video_id: &str,
) -> Result<()> {
    let (credentials, _) = saved_connection(pool).await?;
    let result = set_video_thumbnail_with(
        pool,
        ws,
        chapter_id,
        video_id,
        &ApiConfig::default(),
        &credentials,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

/// Sends the selected thumbnail again to a video a compilation uploaded earlier.
pub async fn set_compilation_thumbnail_with(
    pool: &SqlitePool,
    ws: &Workspace,
    compilation_id: &str,
    video_id: &str,
    config: &ApiConfig,
    credentials: &Credentials,
) -> Result<()> {
    let upload_id: String = sqlx::query_scalar(
        "SELECT id FROM compilation_uploads WHERE compilation_id = ? AND video_id = ? AND status = 'completed' ORDER BY rowid DESC LIMIT 1",
    )
    .bind(compilation_id)
    .bind(video_id)
    .fetch_optional(pool)
    .await?
    .context("Video này không thuộc lịch sử đăng của tập gộp.")?;
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let path = crate::compilation::compilation_dir(pool, ws, &compilation)
        .await?
        .join(THUMBNAIL_FILE);
    let mut api = Api::new(config, credentials)?;
    send_thumbnail(&mut api, video_id, &path).await?;
    mark_thumbnail_in(pool, "compilation_uploads", &upload_id).await
}

pub async fn set_compilation_thumbnail(
    pool: &SqlitePool,
    ws: &Workspace,
    compilation_id: &str,
    video_id: &str,
) -> Result<()> {
    let (credentials, _) = saved_connection(pool).await?;
    let result = set_compilation_thumbnail_with(
        pool,
        ws,
        compilation_id,
        video_id,
        &ApiConfig::default(),
        &credentials,
    )
    .await;
    drop_rejected_token(pool, &credentials, result).await
}

async fn list_playlists_api(api: &mut Api<'_>) -> Result<Vec<YoutubePlaylist>> {
    let url = format!("{}/playlists", api.config.api_url);
    let mut playlists = Vec::new();
    let mut page_token: Option<String> = None;

    for _ in 0..4 {
        let mut failures = 0;
        let response = loop {
            let token_ref = page_token.as_deref();
            let sent = api
                .send(|client| {
                    let mut req = client.get(&url).query(&[
                        ("part", "snippet,status,contentDetails"),
                        ("mine", "true"),
                        ("maxResults", "50"),
                    ]);
                    if let Some(pt) = token_ref {
                        req = req.query(&[("pageToken", pt)]);
                    }
                    req
                })
                .await;
            match sent {
                Ok(res) => break res,
                Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                    failures += 1;
                    tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
                }
                Err(err) => return Err(err.into_error()),
            }
        };

        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        ensure!(
            status.is_success(),
            "{}",
            api_error_message(status.as_u16(), &body)
        );
        let parsed: Value =
            serde_json::from_str(&body).context("Phản hồi danh sách phát YouTube không hợp lệ.")?;

        if let Some(items) = parsed["items"].as_array() {
            for item in items {
                let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) else {
                    continue;
                };
                let title = item["snippet"]["title"]
                    .as_str()
                    .unwrap_or(id)
                    .to_string();
                let privacy = item["status"]["privacyStatus"]
                    .as_str()
                    .unwrap_or("private")
                    .to_string();
                let item_count = item["contentDetails"]["itemCount"]
                    .as_u64()
                    .unwrap_or(0) as u32;
                playlists.push(YoutubePlaylist {
                    id: id.to_string(),
                    title,
                    privacy,
                    item_count,
                });
            }
        }

        page_token = parsed["nextPageToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from);
        if page_token.is_none() {
            break;
        }
    }

    Ok(playlists)
}

pub async fn list_playlists(pool: &SqlitePool) -> Result<Vec<YoutubePlaylist>> {
    let (credentials, _) = saved_connection(pool).await?;
    let config = ApiConfig::default();
    let mut api = Api::new(&config, &credentials)?;
    let result = list_playlists_api(&mut api).await;
    drop_rejected_token(pool, &credentials, result).await
}

async fn create_playlist_api(
    api: &mut Api<'_>,
    title: &str,
    description: &str,
    privacy: Privacy,
) -> Result<YoutubePlaylist> {
    let trimmed_title = title.trim();
    ensure!(!trimmed_title.is_empty(), "Hãy nhập tên danh sách phát (Playlist).");
    ensure!(
        trimmed_title.chars().count() <= 150,
        "Tên danh sách phát tối đa 150 ký tự."
    );
    ensure!(
        !trimmed_title.contains(['<', '>']) && !description.contains(['<', '>']),
        "YouTube không cho phép ký tự < hoặc > trong tên/mô tả danh sách phát."
    );

    let url = format!("{}/playlists", api.config.api_url);
    let payload = json!({
        "snippet": {
            "title": trimmed_title,
            "description": description.trim(),
            "defaultLanguage": crate::output_labels::YOUTUBE_DEFAULT_LANGUAGE,
        },
        "status": {
            "privacyStatus": privacy.as_str(),
        },
    });

    let mut failures = 0;
    let response = loop {
        let sent = api
            .send(|client| {
                client
                    .post(&url)
                    .query(&[("part", "snippet,status")])
                    .json(&payload)
            })
            .await;
        match sent {
            Ok(res) => break res,
            Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                failures += 1;
                tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
            }
            Err(err) => return Err(err.into_error()),
        }
    };

    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    ensure!(
        status.is_success(),
        "{}",
        api_error_message(status.as_u16(), &body)
    );
    let parsed: Value =
        serde_json::from_str(&body).context("Phản hồi tạo danh sách phát không hợp lệ.")?;
    let id = parsed["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("YouTube không trả về ID danh sách phát vừa tạo.")?;
    Ok(YoutubePlaylist {
        id: id.to_string(),
        title: parsed["snippet"]["title"]
            .as_str()
            .unwrap_or(trimmed_title)
            .to_string(),
        privacy: parsed["status"]["privacyStatus"]
            .as_str()
            .unwrap_or_else(|| privacy.as_str())
            .to_string(),
        item_count: 0,
    })
}

pub async fn create_playlist(
    pool: &SqlitePool,
    title: &str,
    description: &str,
    privacy: Privacy,
) -> Result<YoutubePlaylist> {
    let (credentials, _) = saved_connection(pool).await?;
    let config = ApiConfig::default();
    let mut api = Api::new(&config, &credentials)?;
    let result = create_playlist_api(&mut api, title, description, privacy).await;
    drop_rejected_token(pool, &credentials, result).await
}

async fn add_video_to_playlist_api(
    api: &mut Api<'_>,
    playlist_id: &str,
    video_id: &str,
) -> Result<()> {
    let pid = playlist_id.trim();
    let vid = video_id.trim();
    ensure!(!pid.is_empty() && !vid.is_empty(), "Thiếu mã danh sách phát hoặc mã video.");

    // Idempotent check (costs 1 quota unit vs 50 for insert): avoid duplicate entries in playlist.
    let check_url = format!("{}/playlistItems", api.config.api_url);
    if let Ok(check_res) = api
        .send(|client| {
            client.get(&check_url).query(&[
                ("part", "id"),
                ("playlistId", pid),
                ("videoId", vid),
                ("maxResults", "1"),
            ])
        })
        .await
        && check_res.status().is_success()
        && let Ok(text) = check_res.text().await
        && let Ok(val) = serde_json::from_str::<Value>(&text)
        && val["items"].as_array().is_some_and(|arr| !arr.is_empty())
    {
        return Ok(());
    }

    let payload = json!({
        "snippet": {
            "playlistId": pid,
            "resourceId": {
                "kind": "youtube#video",
                "videoId": vid,
            },
        },
    });

    let mut failures = 0;
    let response = loop {
        let sent = api
            .send(|client| {
                client
                    .post(&check_url)
                    .query(&[("part", "snippet")])
                    .json(&payload)
            })
            .await;
        match sent {
            Ok(res) => break res,
            Err(ApiError::Transient { retry_after, .. }) if failures < MAX_RETRIES => {
                failures += 1;
                tokio::time::sleep(backoff(api.config, failures, retry_after)).await;
            }
            Err(err) => return Err(err.into_error()),
        }
    };

    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    bail!(api_error_message(status.as_u16(), &body))
}

pub async fn add_video_to_playlist(
    pool: &SqlitePool,
    playlist_id: &str,
    video_id: &str,
) -> Result<()> {
    let (credentials, _) = saved_connection(pool).await?;
    let config = ApiConfig::default();
    let mut api = Api::new(&config, &credentials)?;
    let result = add_video_to_playlist_api(&mut api, playlist_id, video_id).await;
    drop_rejected_token(pool, &credentials, result).await
}
