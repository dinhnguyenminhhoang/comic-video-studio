//! Real queue dispatch against a loopback API that holds requests until cancelled.
//! Each test owns its SQLite library; credentials and all paid services are mocked.
use pipeline_core::Workspace;
use pipeline_core::automation::Automation;
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

struct Credentials;
impl keyring::credential::CredentialBuilderApi for Credentials {
    fn build(
        &self,
        _: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<keyring::credential::Credential>> {
        assert_eq!(service, "com.comicvideo.studio");
        assert!(user.starts_with("api_key:custom:series-queue-"));
        let credential = keyring::mock::MockCredential::default();
        keyring::credential::CredentialApi::set_password(&credential, "offline-placeholder")?;
        Ok(Box::new(credential))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn persistence(&self) -> keyring::credential::CredentialPersistence {
        keyring::credential::CredentialPersistence::EntryOnly
    }
}

struct HeldApi {
    base: String,
    requests: Arc<AtomicUsize>,
    server: JoinHandle<()>,
}
impl HeldApi {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let received = requests.clone();
        let server = tokio::spawn(async move {
            let mut handlers = JoinSet::new();
            loop {
                tokio::select! {
                    connection = listener.accept() => {
                        let Ok((mut stream, _)) = connection else { break };
                        let received = received.clone();
                        handlers.spawn(async move {
                            let mut data = Vec::new();
                            let mut buffer = [0_u8; 8192];
                            loop {
                                let Ok(n) = stream.read(&mut buffer).await else { return };
                                if n == 0 { return; }
                                data.extend_from_slice(&buffer[..n]);
                                assert!(data.len() < 2_000_000);
                                let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                                let header = String::from_utf8_lossy(&data[..end]);
                                assert!(header.starts_with("POST /v1/chat/completions "));
                                let length: usize = header.lines().filter_map(|line| line.split_once(':'))
                                    .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                                    .unwrap().1.trim().parse().unwrap();
                                if data.len() >= end + 4 + length { break; }
                            }
                            received.fetch_add(1, Ordering::SeqCst);
                            // Hold the response, but release the handler when cancellation closes it.
                            while stream.read(&mut buffer).await.is_ok_and(|n| n > 0) {}
                            let _ = stream.shutdown().await;
                        });
                    }
                    Some(result) = handlers.join_next(), if !handlers.is_empty() => { result.unwrap(); }
                }
            }
        });
        Self {
            base,
            requests,
            server,
        }
    }
}
impl Drop for HeldApi {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Fixture {
    ws: Workspace,
    pool: SqlitePool,
    series: Series,
    limits: ResourceLimits,
    engine: JobEngine,
    auto: Automation,
}
impl Fixture {
    async fn new(api: &HeldApi, concurrency: usize) -> Self {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| keyring::set_default_credential_builder(Box::new(Credentials)));
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("series-queue-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Series A", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let mut project = series.project_settings.clone();
        project.automation.split_panels = false;
        project.automation.clean_text = false;
        project.automation.upload_drive = false;
        project.tts.backend = TtsBackend::Custom;
        project.tts.voice = "alloy".into();
        project.tts.model = "fixture".into();
        sqlx::query("UPDATE series SET project_settings_json=? WHERE id=?")
            .bind(serde_json::to_string(&project).unwrap())
            .bind(&series.id)
            .execute(&pool)
            .await
            .unwrap();
        let series = get_series_by_id(&pool, &series.id).await.unwrap().unwrap();
        let id = format!("series-queue-{}", uuid::Uuid::new_v4());
        let mut settings = AppSettings::default();
        settings.api_concurrency = concurrency;
        settings.custom_providers.push(CustomProviderConfig {
            id: id.clone(),
            name: "Loopback".into(),
            base_url: api.base.clone(),
        });
        for task in ["vision_scene", "translate", "script", "tts"] {
            settings.task_profiles.insert(
                task.into(),
                TaskProfile {
                    provider: ProviderId::Custom,
                    custom_provider_id: Some(id.clone()),
                    model: "fixture".into(),
                    temperature: 0.1,
                },
            );
        }
        pipeline_core::settings::save_settings(&pool, &settings)
            .await
            .unwrap();
        let limits = ResourceLimits::with_api_concurrency(concurrency);
        let engine = JobEngine::new(pool.clone(), limits.clone());
        let auto = Automation::new(pool.clone(), ws.clone(), engine.clone());
        Self {
            ws,
            pool,
            series,
            limits,
            engine,
            auto,
        }
    }

    async fn second_series(&self) -> Series {
        let series = create_series(&self.pool, "Series B", "en", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        sqlx::query("UPDATE series SET project_settings_json=? WHERE id=?")
            .bind(serde_json::to_string(&self.series.project_settings).unwrap())
            .bind(&series.id)
            .execute(&self.pool)
            .await
            .unwrap();
        series
    }

    async fn queue(&self, series: &Series, number: &str, pages: bool) -> (Chapter, AutoRun) {
        let chapter = upsert_chapter(&self.pool, &series.id, number, "")
            .await
            .unwrap();
        if pages {
            let id = uuid::Uuid::new_v4().to_string();
            let file = format!("{id}.png");
            image::RgbImage::new(32, 32)
                .save(self.ws.root().join(&file))
                .unwrap();
            sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES(?,?,0,?,?,32,32)")
                .bind(&id).bind(&chapter.id).bind(file).bind(&id).execute(&self.pool).await.unwrap();
        }
        let run = self.auto.start_run(&chapter.id, false).await.unwrap();
        (chapter, run)
    }

    async fn status(&self, run: &AutoRun) -> String {
        sqlx::query_scalar("SELECT status FROM auto_runs WHERE id=?")
            .bind(&run.id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn wait_status(&self, run: &AutoRun, status: &str) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.status(run).await != status {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("run {} did not reach {status}", run.id));
    }

    async fn wait_requests(&self, api: &HeldApi, expected: usize) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while api.requests.load(Ordering::SeqCst) < expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("eligible series did not send their API requests");
    }

    async fn close(self) {
        self.pool.close().await;
        let path = self.ws.root().canonicalize().unwrap();
        assert_eq!(
            path.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("series-queue-")
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) if tokio::time::Instant::now() >= deadline => {
                    eprintln!(
                        "Temporary workspace cleanup failed ({}): {error}",
                        path.display()
                    );
                    return;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

#[tokio::test]
async fn concurrent_queue_calls_claim_only_one_chapter_per_series() {
    if !require_ffmpeg().await {
        return;
    }
    let api = HeldApi::start().await;
    let f = Fixture::new(&api, 2).await;
    let (_, a1) = f.queue(&f.series, "1", true).await;
    let (_, a2) = f.queue(&f.series, "2", true).await;
    let series_b = f.second_series().await;
    let (_, b1) = f.queue(&series_b, "1", true).await;
    let mut workers = JoinSet::new();
    for _ in 0..3 {
        let auto = f.auto.clone();
        workers.spawn(async move { auto.run_next().await });
    }
    f.wait_requests(&api, 2).await;
    assert_eq!(f.status(&a1).await, "running");
    assert_eq!(f.status(&b1).await, "running");
    assert_eq!(f.status(&a2).await, "queued");
    // The third caller returns without taking A's second chapter.
    assert!(
        !tokio::time::timeout(Duration::from_secs(2), workers.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap()
    );
    for run in [&a1, &b1] {
        f.auto.cancel_run(&run.id).await.unwrap();
    }
    while let Some(result) = workers.join_next().await {
        assert!(result.unwrap().unwrap());
    }
    assert_eq!(f.status(&a1).await, "cancelled");
    assert_eq!(f.status(&b1).await, "cancelled");
    assert_eq!(f.status(&a2).await, "queued");
    f.close().await;
}

async fn require_ffmpeg() -> bool {
    let available = pipeline_core::render::detect_ffmpeg_capabilities()
        .await
        .ffmpeg_path
        .is_some();
    if !available {
        eprintln!("FFmpeg unavailable; cannot pass automatic preflight");
    }
    available
}

#[tokio::test]
async fn different_series_overlap_while_same_series_waits_and_cancellation_is_independent() {
    if !require_ffmpeg().await {
        return;
    }
    let api = HeldApi::start().await;
    let f = Fixture::new(&api, 2).await;
    let (_, a1) = f.queue(&f.series, "1", true).await;
    let (_, a2) = f.queue(&f.series, "2", true).await;
    let series_b = f.second_series().await;
    let (_, b1) = f.queue(&series_b, "1", true).await;
    let auto = f.auto.clone();
    let queue = tokio::spawn(async move { auto.run_queue_forever().await });
    f.wait_requests(&api, 2).await;
    assert_eq!(f.status(&a1).await, "running");
    assert_eq!(f.status(&b1).await, "running");
    assert_eq!(f.status(&a2).await, "queued");
    assert_eq!(f.limits.api.available_permits(), 0);

    f.auto.cancel_run(&a1.id).await.unwrap();
    f.wait_status(&a1, "cancelled").await;
    f.wait_requests(&api, 3).await;
    assert_eq!(f.status(&a2).await, "running");
    assert_eq!(
        f.status(&b1).await,
        "running",
        "cancelling A must not cancel B"
    );
    assert_eq!(f.limits.api.available_permits(), 0);
    for run in [&a2, &b1] {
        f.auto.cancel_run(&run.id).await.unwrap();
    }
    for run in [&a2, &b1] {
        f.wait_status(run, "cancelled").await;
    }
    queue.abort();
    let _ = queue.await;
    f.close().await;
}

#[tokio::test]
async fn all_series_share_one_api_limit_and_resume_interrupted_work() {
    if !require_ffmpeg().await {
        return;
    }
    let api = HeldApi::start().await;
    let f = Fixture::new(&api, 1).await;
    let (_, a1) = f.queue(&f.series, "1", true).await;
    let series_b = f.second_series().await;
    let (_, b1) = f.queue(&series_b, "1", true).await;
    sqlx::query("UPDATE auto_runs SET status='running' WHERE id=?")
        .bind(&a1.id)
        .execute(&f.pool)
        .await
        .unwrap();
    let auto = f.auto.clone();
    let queue = tokio::spawn(async move { auto.run_queue_forever().await });
    f.wait_requests(&api, 1).await;
    f.wait_status(&a1, "running").await;
    f.wait_status(&b1, "running").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE step='vision_scene' AND status IN ('queued','running')").fetch_one(&f.pool).await.unwrap();
            if jobs == 2 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(
        api.requests.load(Ordering::SeqCst),
        1,
        "two series must not double the configured API limit"
    );
    assert_eq!(f.limits.api.available_permits(), 0);
    for run in [&a1, &b1] {
        f.auto.cancel_run(&run.id).await.unwrap();
    }
    for run in [&a1, &b1] {
        f.wait_status(run, "cancelled").await;
    }
    queue.abort();
    let _ = queue.await;
    f.close().await;
}

#[tokio::test]
async fn a_manual_head_blocks_only_its_own_series_and_failures_allow_the_next_chapter() {
    if !require_ffmpeg().await {
        return;
    }
    let api = HeldApi::start().await;
    let f = Fixture::new(&api, 2).await;
    let (chapter_a, a1) = f.queue(&f.series, "1", false).await;
    let (_, a2) = f.queue(&f.series, "2", true).await;
    let series_b = f.second_series().await;
    let (_, b1) = f.queue(&series_b, "1", true).await;
    let manual = f
        .engine
        .try_begin_chapter_operation(&chapter_a.id, "dịch thoại")
        .unwrap();
    let auto = f.auto.clone();
    let queue = tokio::spawn(async move { auto.run_queue_forever().await });
    f.wait_requests(&api, 1).await;
    assert_eq!(f.status(&b1).await, "running");
    assert_eq!(f.status(&a1).await, "queued");
    assert_eq!(
        f.status(&a2).await,
        "queued",
        "later chapters cannot overtake a busy head"
    );
    drop(manual);
    f.wait_status(&a1, "failed").await;
    f.wait_requests(&api, 2).await;
    assert_eq!(f.status(&a2).await, "running");
    assert_eq!(f.status(&b1).await, "running");
    for run in [&a2, &b1] {
        f.auto.cancel_run(&run.id).await.unwrap();
    }
    for run in [&a2, &b1] {
        f.wait_status(run, "cancelled").await;
    }
    queue.abort();
    let _ = queue.await;
    f.close().await;
}
