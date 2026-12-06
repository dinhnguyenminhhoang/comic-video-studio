//! Google OAuth for installed apps (loopback redirect + PKCE) and the connected channel.
use crate::db::{SqlitePool, get_setting, set_setting};
use crate::secrets::{get_named_secret, mask_last4, redact_secrets, set_named_secret};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

pub const SCOPE_UPLOAD: &str = "https://www.googleapis.com/auth/youtube.upload";
/// Needed to show which channel receives the videos.
pub const SCOPE_READONLY: &str = "https://www.googleapis.com/auth/youtube.readonly";
/// Needed to list/create playlists and insert uploaded videos into playlists.
pub const SCOPE_MANAGE: &str = "https://www.googleapis.com/auth/youtube";

pub const SESSION_EXPIRED_MESSAGE: &str =
    "Phiên đăng nhập YouTube đã hết hạn hoặc bị thu hồi. Vào Cài đặt để kết nối lại kênh.";

const SECRET_CLIENT_ID: &str = "youtube_client_id";
const SECRET_CLIENT_SECRET: &str = "youtube_client_secret";
const SECRET_REFRESH_TOKEN: &str = "youtube_refresh_token";
const CHANNEL_KEY: &str = "youtube_channel";
const CONSENT_TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Where requests go. Only tests change these.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub auth_url: String,
    pub token_url: String,
    pub api_url: String,
    pub upload_url: String,
    /// Must be a multiple of 256 KiB for the real API.
    pub chunk_size: usize,
    /// First delay of the exponential backoff.
    pub retry_delay: Duration,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            api_url: "https://www.googleapis.com/youtube/v3".into(),
            upload_url: "https://www.googleapis.com/upload/youtube/v3".into(),
            chunk_size: 8 * 1024 * 1024,
            retry_delay: Duration::from_secs(1),
        }
    }
}

/// Deliberately not `Debug` or `Serialize`: these never leave the Rust side.
#[derive(Clone)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YoutubeChannel {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeStatus {
    pub client_configured: bool,
    pub connected: bool,
    pub client_id_last4: Option<String>,
    pub channel: Option<YoutubeChannel>,
}

pub(crate) fn http_client() -> Result<Client> {
    Ok(Client::builder()
        // `308 Resume Incomplete` is an answer to read, never a redirect to follow.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .build()?)
}

fn client_pair() -> Result<Option<(String, String)>> {
    Ok(get_named_secret(SECRET_CLIENT_ID)?.zip(get_named_secret(SECRET_CLIENT_SECRET)?))
}

async fn load_channel(pool: &SqlitePool) -> Result<Option<YoutubeChannel>> {
    Ok(get_setting(pool, CHANNEL_KEY)
        .await?
        .and_then(|raw| serde_json::from_str(&raw).ok()))
}

pub async fn get_youtube_status(pool: &SqlitePool) -> Result<YoutubeStatus> {
    let client = client_pair()?;
    let connected = client.is_some() && get_named_secret(SECRET_REFRESH_TOKEN)?.is_some();
    let channel = if connected {
        load_channel(pool).await?
    } else {
        None
    };
    Ok(YoutubeStatus {
        client_configured: client.is_some(),
        connected,
        client_id_last4: client.map(|(id, _)| mask_last4(&id)),
        channel,
    })
}

/// The saved account, ready for API calls.
pub(crate) async fn saved_connection(pool: &SqlitePool) -> Result<(Credentials, YoutubeChannel)> {
    let (client_id, client_secret) = client_pair()?
        .context("Chưa nhập OAuth Client ID / Client Secret của YouTube. Vào Cài đặt để nhập.")?;
    let refresh_token = get_named_secret(SECRET_REFRESH_TOKEN)?
        .context("Chưa kết nối kênh YouTube. Vào Cài đặt để kết nối.")?;
    let channel = load_channel(pool)
        .await?
        .context("Thiếu thông tin kênh YouTube. Vào Cài đặt để kết nối lại.")?;
    Ok((
        Credentials {
            client_id,
            client_secret,
            refresh_token,
        },
        channel,
    ))
}

/// Saves the user's own OAuth "Desktop app" client. A different client needs a new consent.
pub async fn save_youtube_client(
    pool: &SqlitePool,
    client_id: &str,
    client_secret: &str,
) -> Result<YoutubeStatus> {
    let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
    ensure!(
        !client_id.is_empty() && !client_secret.is_empty(),
        "Cần nhập cả Client ID và Client Secret."
    );
    let changed = client_pair()?.is_none_or(|(id, _)| id != client_id);
    set_named_secret(SECRET_CLIENT_ID, client_id)?;
    set_named_secret(SECRET_CLIENT_SECRET, client_secret)?;
    if changed {
        forget_account(pool).await?;
    }
    get_youtube_status(pool).await
}

async fn forget_account(pool: &SqlitePool) -> Result<()> {
    set_named_secret(SECRET_REFRESH_TOKEN, "")?;
    set_setting(pool, CHANNEL_KEY, "").await
}

/// Removes the account from this machine. The token is not revoked at Google, because revoking
/// also cancels other access granted to the same Cloud project (such as Google Drive).
pub async fn disconnect_youtube(pool: &SqlitePool) -> Result<YoutubeStatus> {
    forget_account(pool).await?;
    get_youtube_status(pool).await
}

/// Drops a refresh token Google rejected, unless the user has reconnected in the meantime.
pub(crate) async fn forget_expired_token(pool: &SqlitePool, rejected: &str) -> Result<()> {
    if get_named_secret(SECRET_REFRESH_TOKEN)?.as_deref() == Some(rejected) {
        forget_account(pool).await?;
    }
    Ok(())
}

/// A random 96-character PKCE verifier or state value.
fn random_token() -> String {
    (0..3)
        .map(|_| uuid::Uuid::new_v4().simple().to_string())
        .collect()
}

pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    #[serde(default)]
    scope: String,
}

async fn request_token(
    client: &Client,
    config: &ApiConfig,
    form: &[(&str, &str)],
) -> Result<TokenResponse> {
    let response = client
        .post(&config.token_url)
        .form(form)
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("Không kết nối được tới Google OAuth2")?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let code = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from));
        match code.as_deref() {
            Some("invalid_grant") => bail!(SESSION_EXPIRED_MESSAGE),
            Some("invalid_client") => bail!(
                "Google từ chối OAuth Client. Kiểm tra lại Client ID / Client Secret (loại “Desktop app”)."
            ),
            _ => bail!(
                "Google OAuth2 trả lỗi HTTP {}: {}",
                status.as_u16(),
                redact_secrets(&body)
            ),
        }
    }
    // The body holds tokens, so it is never part of an error message.
    serde_json::from_str(&body).map_err(|_| anyhow!("Phản hồi OAuth2 không hợp lệ."))
}

pub async fn refresh_access_token(
    client: &Client,
    config: &ApiConfig,
    credentials: &Credentials,
) -> Result<String> {
    let token = request_token(
        client,
        config,
        &[
            ("client_id", credentials.client_id.as_str()),
            ("client_secret", credentials.client_secret.as_str()),
            ("refresh_token", credentials.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ],
    )
    .await?;
    Ok(token.access_token)
}

async fn fetch_channel(
    client: &Client,
    config: &ApiConfig,
    access_token: &str,
) -> Result<YoutubeChannel> {
    let response = client
        .get(format!(
            "{}/channels?part=snippet&mine=true",
            config.api_url
        ))
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("Không đọc được thông tin kênh YouTube")?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    ensure!(
        status.is_success(),
        "{}",
        super::api_error_message(status.as_u16(), &body)
    );
    let value: serde_json::Value =
        serde_json::from_str(&body).context("Phản hồi kênh YouTube không hợp lệ")?;
    let item = &value["items"][0];
    let id = item["id"].as_str().context(
        "Tài khoản Google này chưa có kênh YouTube. Tạo kênh trên youtube.com rồi kết nối lại.",
    )?;
    Ok(YoutubeChannel {
        id: id.to_string(),
        title: item["snippet"]["title"].as_str().unwrap_or(id).to_string(),
    })
}

/// Opens Google's consent page through `open_browser` and waits for the redirect to a local port.
/// Returns the new refresh token and the channel it controls; nothing is saved.
pub async fn authorize<F>(
    config: &ApiConfig,
    client_id: &str,
    client_secret: &str,
    open_browser: F,
    cancel: &CancellationToken,
) -> Result<(String, YoutubeChannel)>
where
    F: FnOnce(&str) -> Result<()>,
{
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("Không mở được cổng nội bộ để nhận kết quả đăng nhập")?;
    let redirect_uri = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    let verifier = random_token();
    let state = random_token();
    let scope = format!("{SCOPE_UPLOAD} {SCOPE_READONLY} {SCOPE_MANAGE}");
    let challenge = pkce_challenge(&verifier);
    let consent_url = Url::parse_with_params(
        &config.auth_url,
        &[
            ("client_id", client_id),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", scope.as_str()),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            // Without this Google omits the refresh token on a repeated consent.
            ("prompt", "consent"),
        ],
    )?;
    open_browser(consent_url.as_str()).context("Không mở được trình duyệt")?;

    let code = tokio::select! {
        _ = cancel.cancelled() => bail!("Đã hủy kết nối YouTube."),
        result = tokio::time::timeout(CONSENT_TIMEOUT, wait_for_code(listener, state)) => result
            .context("Hết thời gian chờ đăng nhập Google (5 phút). Hãy kết nối lại.")??,
    };

    let client = http_client()?;
    let exchange = async {
        let token = request_token(
            &client,
            config,
            &[
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("code", code.as_str()),
                ("code_verifier", verifier.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
            ],
        )
        .await?;
        let granted: Vec<&str> = token.scope.split_whitespace().collect();
        let has_upload = granted.contains(&SCOPE_UPLOAD) || granted.contains(&SCOPE_MANAGE);
        let has_manage = granted.contains(&SCOPE_MANAGE);
        ensure!(
            has_upload && has_manage,
            "Bạn chưa cấp đủ quyền xem kênh, tải video và quản lý danh sách phát. Kết nối lại và tích đủ các quyền YouTube."
        );
        let refresh_token = token
            .refresh_token
            .context("Google không trả refresh token. Hãy kết nối lại.")?;
        let channel = fetch_channel(&client, config, &token.access_token).await?;
        Ok((refresh_token, channel))
    };
    tokio::select! {
        _ = cancel.cancelled() => bail!("Đã hủy kết nối YouTube."),
        result = exchange => result,
    }
}

/// Runs the consent flow with the saved client and stores the account.
pub async fn connect_youtube<F>(
    pool: &SqlitePool,
    open_browser: F,
    cancel: &CancellationToken,
) -> Result<YoutubeStatus>
where
    F: FnOnce(&str) -> Result<()>,
{
    let (client_id, client_secret) =
        client_pair()?.context("Nhập và lưu Client ID / Client Secret trước khi kết nối.")?;
    let (refresh_token, channel) = authorize(
        &ApiConfig::default(),
        &client_id,
        &client_secret,
        open_browser,
        cancel,
    )
    .await?;
    set_named_secret(SECRET_REFRESH_TOKEN, &refresh_token)?;
    set_setting(pool, CHANNEL_KEY, &serde_json::to_string(&channel)?).await?;
    get_youtube_status(pool).await
}

/// Waits for the redirect that carries our `state`. Other local requests are ignored, and each
/// connection is read on its own task so an idle browser pre-connection cannot block the real one.
async fn wait_for_code(listener: TcpListener, state: String) -> Result<String> {
    let (sender, mut receiver) = mpsc::channel::<Result<String, String>>(1);
    loop {
        tokio::select! {
            Some(outcome) = receiver.recv() => {
                return outcome.map_err(|error| anyhow!("Google từ chối đăng nhập: {error}"));
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted.context("Lỗi nhận kết quả đăng nhập")?;
                let (sender, state) = (sender.clone(), state.clone());
                tokio::spawn(async move {
                    let handled = tokio::time::timeout(
                        REQUEST_READ_TIMEOUT,
                        handle_redirect(stream, &state),
                    )
                    .await;
                    if let Ok(Some(outcome)) = handled {
                        let _ = sender.send(outcome).await;
                    }
                });
            }
        }
    }
}

async fn handle_redirect(mut stream: TcpStream, state: &str) -> Option<Result<String, String>> {
    let mut request = Vec::new();
    let mut buffer = [0u8; 2048];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 || request.len() > 16 * 1024 {
            return None;
        }
        request.extend_from_slice(&buffer[..read]);
    }
    let outcome = parse_redirect(&String::from_utf8_lossy(&request), state);
    let (status, message) = match &outcome {
        Some(Ok(_)) => (
            "200 OK",
            "Đã nhận quyền truy cập. Đóng tab này và quay lại Comic Video Studio.",
        ),
        Some(Err(_)) => (
            "200 OK",
            "Đăng nhập chưa hoàn tất. Quay lại Comic Video Studio để thử lại.",
        ),
        None => ("404 Not Found", "Không tìm thấy."),
    };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Comic Video Studio</title><p>{message}</p>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
    outcome
}

/// Reads the request line. `None` means this is not the redirect we are waiting for.
fn parse_redirect(request: &str, state: &str) -> Option<Result<String, String>> {
    let target = request.lines().next()?.strip_prefix("GET ")?;
    let target = target.split_whitespace().next()?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if param("state").as_deref() != Some(state) {
        return None;
    }
    if let Some(error) = param("error") {
        return Some(Err(error));
    }
    param("code").filter(|c| !c.is_empty()).map(Ok)
}
