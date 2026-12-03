//! Step 10: publishing a chapter's 1080p video to YouTube.
//! `render/publish.json` keeps the metadata the user reviewed; the `uploads` table keeps what
//! was sent, so an interrupted upload resumes and a finished one is not repeated by accident.
pub mod auth;
pub mod upload;

use crate::db::{SqlitePool, get_chapter_by_id, get_series_by_id};
use crate::models::ChapterMetadataSuggestion;
use crate::secrets::redact_secrets;
use crate::timeline::chapter_render_dir;
use crate::workspace::{Workspace, write_atomic};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use std::path::PathBuf;

const PUBLISH_FILE: &str = "publish.json";
pub const VIDEO_FILE: &str = "final_1080p.mp4";
pub const THUMBNAIL_FILE: &str = "thumbnail.jpg";
pub const MAX_TITLE_CHARS: usize = 100;
pub const MAX_DESCRIPTION_BYTES: usize = 5000;
pub const MAX_TAGS_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    #[default]
    Private,
    Unlisted,
    Public,
}

impl Privacy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Unlisted => "unlisted",
            Self::Public => "public",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishDocument {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub category_id: String,
    pub privacy: Privacy,
    /// RFC 3339 time at which a private video becomes public.
    pub publish_at: Option<String>,
    /// A legal declaration by the channel owner, so there is no default answer.
    pub made_for_kids: Option<bool>,
    /// YouTube's "altered or synthetic content" disclosure.
    pub contains_synthetic_media: bool,
    pub notify_subscribers: bool,
    pub upload_thumbnail: bool,
}

impl Default for PublishDocument {
    fn default() -> Self {
        Self {
            title: String::new(),
            description: String::new(),
            tags: Vec::new(),
            // Entertainment.
            category_id: "24".into(),
            privacy: Privacy::Private,
            publish_at: None,
            made_for_kids: None,
            contains_synthetic_media: true,
            notify_subscribers: true,
            upload_thumbnail: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PublishVideo {
    pub abs_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeUploadRecord {
    pub video_id: Option<String>,
    pub status: String,
    pub title: String,
    pub privacy: String,
    pub bytes_sent: i64,
    pub total_bytes: i64,
    pub thumbnail_set: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublishState {
    pub document: PublishDocument,
    pub video: Option<PublishVideo>,
    pub thumbnail_abs_path: Option<String>,
    /// Newest first.
    pub uploads: Vec<YoutubeUploadRecord>,
    /// An upload of this chapter is running right now.
    pub uploading: bool,
}

/// Length as YouTube counts it: separators count, and a tag with a space is quoted.
pub fn tags_length(tags: &[String]) -> usize {
    tags.iter()
        .map(|tag| tag.chars().count() + if tag.contains(' ') { 2 } else { 0 })
        .sum::<usize>()
        + tags.len().saturating_sub(1)
}

fn strip_angle_brackets(text: &str) -> String {
    text.replace(['<', '>'], "")
}

fn truncate_bytes(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Cuts generated metadata down to what YouTube accepts.
pub fn fit_metadata(meta: ChapterMetadataSuggestion) -> ChapterMetadataSuggestion {
    let title: String = strip_angle_brackets(meta.title.trim())
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    let description = strip_angle_brackets(meta.description.trim());
    let mut tags: Vec<String> = Vec::new();
    for tag in meta.tags {
        let tag = strip_angle_brackets(&tag)
            .replace(',', " ")
            .trim_start_matches(['#', ' '])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if tag.is_empty() || tags.contains(&tag) {
            continue;
        }
        tags.push(tag);
        if tags_length(&tags) > MAX_TAGS_CHARS {
            tags.pop();
        }
    }
    ChapterMetadataSuggestion {
        title: title.trim().to_string(),
        description: truncate_bytes(&description, MAX_DESCRIPTION_BYTES).to_string(),
        tags,
    }
}

/// Limits that apply even to a saved draft.
fn validate_draft(doc: &PublishDocument) -> Result<()> {
    ensure!(
        doc.title.chars().count() <= MAX_TITLE_CHARS,
        "Tiêu đề tối đa {MAX_TITLE_CHARS} ký tự."
    );
    ensure!(
        doc.description.len() <= MAX_DESCRIPTION_BYTES,
        "Mô tả tối đa {MAX_DESCRIPTION_BYTES} byte (chữ có dấu tốn nhiều byte hơn)."
    );
    ensure!(
        ![&doc.title, &doc.description]
            .into_iter()
            .chain(&doc.tags)
            .any(|text| text.contains(['<', '>'])),
        "YouTube không cho dùng ký tự < hoặc > trong tiêu đề, mô tả và thẻ."
    );
    ensure!(
        doc.tags
            .iter()
            .all(|t| !t.trim().is_empty() && !t.contains(',')),
        "Thẻ không được rỗng hoặc chứa dấu phẩy."
    );
    ensure!(
        tags_length(&doc.tags) <= MAX_TAGS_CHARS,
        "Tổng độ dài thẻ tối đa {MAX_TAGS_CHARS} ký tự."
    );
    ensure!(
        !doc.category_id.is_empty() && doc.category_id.bytes().all(|c| c.is_ascii_digit()),
        "Danh mục video không hợp lệ."
    );
    Ok(())
}

/// Everything that must hold before a video is sent.
pub(crate) async fn validate_for_upload(pool: &SqlitePool, doc: &PublishDocument) -> Result<()> {
    validate_draft(doc)?;
    ensure!(!doc.title.trim().is_empty(), "Chưa nhập tiêu đề video.");
    ensure!(
        doc.made_for_kids.is_some(),
        "Chọn video có dành cho trẻ em hay không trước khi đăng."
    );
    if let Some(publish_at) = &doc.publish_at {
        ensure!(
            doc.privacy == Privacy::Private,
            "Hẹn giờ đăng chỉ dùng được với video ở chế độ Riêng tư."
        );
        let pattern = regex::Regex::new(
            r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})$",
        )?;
        ensure!(
            pattern.is_match(publish_at),
            "Thời gian hẹn đăng không hợp lệ."
        );
        let future: Option<bool> = sqlx::query_scalar("SELECT julianday(?) > julianday('now')")
            .bind(publish_at)
            .fetch_one(pool)
            .await?;
        ensure!(future == Some(true), "Thời gian hẹn đăng phải ở tương lai.");
    }
    Ok(())
}

fn map_upload_row(row: &sqlx::sqlite::SqliteRow) -> YoutubeUploadRecord {
    YoutubeUploadRecord {
        video_id: row.get("video_id"),
        status: row.get("status"),
        title: row.get("title"),
        privacy: row.get("privacy"),
        bytes_sent: row.get("bytes_sent"),
        total_bytes: row.get("total_bytes"),
        thumbnail_set: row.get("thumbnail_set"),
        updated_at: row.get("updated_at"),
    }
}

async fn default_document(pool: &SqlitePool, chapter_id: &str) -> Result<PublishDocument> {
    let chapter = get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")?;
    let series = get_series_by_id(pool, &chapter.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: format!("{} - Chương {}", series.name, chapter.number),
        description: chapter.summary,
        tags: vec![series.name],
    });
    Ok(PublishDocument {
        title: fitted.title,
        description: fitted.description,
        tags: fitted.tags,
        ..PublishDocument::default()
    })
}

async fn default_compilation_document(
    pool: &SqlitePool,
    compilation_id: &str,
) -> Result<PublishDocument> {
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let series = get_series_by_id(pool, &compilation.series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let range_label =
        crate::compilation::range_label(&compilation.from_number, &compilation.to_number);
    let mut descriptions = Vec::new();
    for cid in &compilation.chapter_ids {
        let Some(chapter) = get_chapter_by_id(pool, cid).await? else {
            continue;
        };
        let summary = chapter.summary.trim();
        if summary.is_empty() {
            continue;
        }
        if compilation.chapter_ids.len() == 1 {
            descriptions.push(summary.to_string());
        } else {
            descriptions.push(format!("Chương {}: {}", chapter.number, summary));
        }
    }
    let fitted = fit_metadata(ChapterMetadataSuggestion {
        title: format!("{} - {}", series.name, range_label),
        description: descriptions.join("\n\n"),
        tags: vec![series.name],
    });
    Ok(PublishDocument {
        title: fitted.title,
        description: fitted.description,
        tags: fitted.tags,
        ..PublishDocument::default()
    })
}

fn read_publish_file(path: &std::path::Path) -> Result<Option<PublishDocument>> {
    match std::fs::read(path) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map(Some)
            .with_context(|| format!("File {} bị hỏng. Sửa hoặc xóa file này.", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("Không đọc được publish.json"),
    }
}

/// The saved metadata, or a starting point built from the chapter.
pub async fn load_publish_document(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<PublishDocument> {
    let path = chapter_render_dir(pool, ws, chapter_id)
        .await?
        .join(PUBLISH_FILE);
    match read_publish_file(&path)? {
        Some(doc) => Ok(doc),
        None => default_document(pool, chapter_id).await,
    }
}

/// The saved metadata, or a starting point built from the compilation's chapters.
pub async fn load_compilation_publish_document(
    pool: &SqlitePool,
    ws: &Workspace,
    compilation_id: &str,
) -> Result<PublishDocument> {
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let path = crate::compilation::compilation_dir(pool, ws, &compilation)
        .await?
        .join(PUBLISH_FILE);
    match read_publish_file(&path)? {
        Some(doc) => Ok(doc),
        None => default_compilation_document(pool, compilation_id).await,
    }
}

pub async fn save_publish_document(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
    document: &PublishDocument,
) -> Result<()> {
    validate_draft(document)?;
    let path = chapter_render_dir(pool, ws, chapter_id)
        .await?
        .join(PUBLISH_FILE);
    write_atomic(&path, &serde_json::to_vec_pretty(document)?)
}

pub async fn save_compilation_publish_document(
    pool: &SqlitePool,
    ws: &Workspace,
    compilation_id: &str,
    document: &PublishDocument,
) -> Result<()> {
    validate_draft(document)?;
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let path = crate::compilation::compilation_dir(pool, ws, &compilation)
        .await?
        .join(PUBLISH_FILE);
    write_atomic(&path, &serde_json::to_vec_pretty(document)?)
}

fn non_empty_file(path: &PathBuf) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file() && m.len() > 0)
        .map(|m| m.len())
}

pub async fn get_publish_state(
    pool: &SqlitePool,
    ws: &Workspace,
    chapter_id: &str,
) -> Result<PublishState> {
    let document = load_publish_document(pool, ws, chapter_id).await?;
    let render_dir = chapter_render_dir(pool, ws, chapter_id).await?;
    let video_path = render_dir.join(VIDEO_FILE);
    let thumbnail_path = render_dir.join(THUMBNAIL_FILE);
    let rows = sqlx::query(
        "SELECT video_id, status, title, privacy, bytes_sent, total_bytes, thumbnail_set, updated_at FROM uploads WHERE chapter_id = ? ORDER BY rowid DESC",
    )
    .bind(chapter_id)
    .fetch_all(pool)
    .await?;
    Ok(PublishState {
        document,
        video: non_empty_file(&video_path).map(|size_bytes| PublishVideo {
            abs_path: video_path.display().to_string(),
            size_bytes,
        }),
        thumbnail_abs_path: non_empty_file(&thumbnail_path)
            .map(|_| thumbnail_path.display().to_string()),
        uploads: rows.iter().map(map_upload_row).collect(),
        uploading: upload::is_uploading(chapter_id),
    })
}

pub async fn get_compilation_publish_state(
    pool: &SqlitePool,
    ws: &Workspace,
    compilation_id: &str,
) -> Result<PublishState> {
    let compilation = crate::compilation::get_compilation(pool, compilation_id).await?;
    let document = load_compilation_publish_document(pool, ws, compilation_id).await?;
    let comp_dir = crate::compilation::compilation_dir(pool, ws, &compilation).await?;
    let video_path = crate::compilation::compilation_video_path(pool, ws, &compilation).await?;
    let thumbnail_path = comp_dir.join(THUMBNAIL_FILE);
    let rows = sqlx::query(
        "SELECT video_id, status, title, privacy, bytes_sent, total_bytes, thumbnail_set, updated_at FROM compilation_uploads WHERE compilation_id = ? ORDER BY rowid DESC",
    )
    .bind(compilation_id)
    .fetch_all(pool)
    .await?;
    let video = if compilation.status == "merging" {
        None
    } else {
        non_empty_file(&video_path).map(|size_bytes| PublishVideo {
            abs_path: video_path.display().to_string(),
            size_bytes,
        })
    };
    Ok(PublishState {
        document,
        video,
        thumbnail_abs_path: non_empty_file(&thumbnail_path)
            .map(|_| thumbnail_path.display().to_string()),
        uploads: rows.iter().map(map_upload_row).collect(),
        uploading: upload::is_uploading_compilation(compilation_id),
    })
}

/// The machine-readable `reason` of a YouTube API error body.
fn api_error_reason(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value["error"]["errors"][0]["reason"]
        .as_str()
        .map(String::from)
}

/// A message that tells the user what to do about a failed API call.
pub(crate) fn api_error_message(status: u16, body: &str) -> String {
    let hint = match api_error_reason(body).as_deref() {
        Some("quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded") => Some(
            "Đã hết hạn mức YouTube API. Thử lại sau, hoặc xem Quotas trong Google Cloud Console.",
        ),
        Some("uploadLimitExceeded") => {
            Some("Kênh đã đạt giới hạn số video được tải lên. Thử lại sau 24 giờ.")
        }
        Some("youtubeSignupRequired") => Some("Tài khoản Google này chưa có kênh YouTube."),
        Some("accessNotConfigured") => {
            Some("Chưa bật “YouTube Data API v3” cho dự án trong Google Cloud Console.")
        }
        Some("insufficientPermissions") => {
            Some("Thiếu quyền. Ngắt kết nối YouTube rồi kết nối lại và cấp đủ quyền.")
        }
        _ => None,
    };
    let detail = redact_secrets(&body.chars().take(600).collect::<String>());
    match hint {
        Some(hint) => format!("{hint} (HTTP {status})"),
        None => format!("YouTube trả lỗi HTTP {status}: {detail}"),
    }
}
