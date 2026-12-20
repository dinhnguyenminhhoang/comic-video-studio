use crate::db::{get_chapter_api_spend, get_daily_api_spend};
use crate::models::{
    BudgetConfig, JobProgressEvent, JobRecord, JobStatus, PipelineStep, RunnerOrigin,
};
use crate::secrets::redact_secrets;
use crate::workspace::Workspace;
use crate::concurrency::{ConcurrencyPool, PoolPermit};
use anyhow::Result;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Gpu,
    Ffmpeg,
    Api,
    Tts,
    TtsGpu,
    Cpu,
}

#[derive(Debug, Error)]
pub enum JobError {
    #[error("retryable error: {message}")]
    FallbackRetry {
        message: String,
        retry_after_secs: Option<u64>,
        max_attempts: u32,
    },
    #[error("retryable error: {message}")]
    Retryable {
        message: String,
        retry_after_secs: Option<u64>,
    },
    #[error("permanent error: {0}")]
    Permanent(String),
    #[error("cancelled")]
    Cancelled,
}

/// Whether the request got no answer at all, for example while a proxy is unreachable.
pub fn is_connection_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "error sending request",
        "error decoding response body",
        "connection reset",
        "connection refused",
        "connection closed",
        "cannot connect",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Failures that usually pass on their own: no answer, a time-out, a rate limit or a server error.
pub fn is_transient_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    is_connection_error(message)
        || ["http 429", "http 5", "timeout", "timed out"]
            .iter()
            .any(|marker| lower.contains(marker))
}

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay_ms: 800,
            max_delay_ms: 15_000,
        }
    }
}

impl RetryPolicy {
    /// Computes exponential backoff with lightweight deterministic jitter, respecting Retry-After.
    pub fn delay_for_attempt(&self, attempt: u32, retry_after_secs: Option<u64>) -> Duration {
        if let Some(secs) = retry_after_secs {
            return Duration::from_secs(secs.min(120));
        }
        let exp = 1u64.checked_shl(attempt.saturating_sub(1).min(10)).unwrap_or(1024);
        let raw = self.base_delay_ms.saturating_mul(exp).min(self.max_delay_ms);
        let jitter = (attempt as u64 * 137) % (self.base_delay_ms / 2).max(1);
        Duration::from_millis(raw.saturating_add(jitter))
    }
}

/// Resource semaphores sized for a single Windows workstation (e.g. RTX 3050 4 GB VRAM).
#[derive(Debug, Clone)]
pub struct ResourceLimits {
    /// Strict serialization for GPU workloads (OCR, inpainting, local TTS).
    pub gpu: Arc<ConcurrencyPool>,
    /// Single active FFmpeg render process at a time.
    pub ffmpeg: Arc<ConcurrencyPool>,
    /// Concurrent external AI API calls (configurable per provider; default 3).
    pub api: Arc<ConcurrencyPool>,
    pub tts: Arc<ConcurrencyPool>,
    /// CPU-bound tasks (num_cpus - 1, min 1).
    pub cpu: Arc<ConcurrencyPool>,
}

impl ResourceLimits {
    pub fn with_api_concurrency(api_concurrency: usize) -> Self {
        Self::with_concurrency(api_concurrency, crate::models::default_concurrency())
    }

    pub fn with_concurrency(api_concurrency: usize, tts_concurrency: usize) -> Self {
        crate::ai::rate_limit::set_api_concurrency(api_concurrency);
        let cpu_permits = std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(1).max(1))
            .unwrap_or(2);

        Self {
            gpu: Arc::new(ConcurrencyPool::new(1)),
            ffmpeg: Arc::new(ConcurrencyPool::new(1)),
            api: Arc::new(ConcurrencyPool::new(api_concurrency.max(1))),
            tts: Arc::new(ConcurrencyPool::new(tts_concurrency.max(1))),
            cpu: Arc::new(ConcurrencyPool::new(cpu_permits)),
        }
    }

    pub fn semaphore_for(&self, kind: ResourceKind) -> Arc<ConcurrencyPool> {
        match kind {
            ResourceKind::Gpu => Arc::clone(&self.gpu),
            ResourceKind::Ffmpeg => Arc::clone(&self.ffmpeg),
            ResourceKind::Api => Arc::clone(&self.api),
            ResourceKind::Tts | ResourceKind::TtsGpu => Arc::clone(&self.tts),
            ResourceKind::Cpu => Arc::clone(&self.cpu),
        }
    }
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self::with_api_concurrency(crate::models::default_concurrency())
    }
}

/// Throttles progress updates to at most 4 events/second per job (Plan Section 5).
#[derive(Debug, Default)]
pub struct ProgressThrottler {
    last_emit: HashMap<String, Instant>,
}

impl ProgressThrottler {
    const MIN_INTERVAL: Duration = Duration::from_millis(250);

    pub fn should_emit(&mut self, job_id: &str, force: bool) -> bool {
        let now = Instant::now();
        if force {
            self.last_emit.insert(job_id.to_string(), now);
            return true;
        }
        match self.last_emit.get(job_id) {
            Some(prev) if now.duration_since(*prev) < Self::MIN_INTERVAL => false,
            _ => {
                self.last_emit.insert(job_id.to_string(), now);
                true
            }
        }
    }
}

pub fn can_transition(from: JobStatus, to: JobStatus) -> bool {
    use JobStatus::*;
    matches!(
        (from, to),
        (Queued, Running)
            | (Queued, Cancelled)
            | (Running, Succeeded)
            | (Running, Failed)
            | (Running, Cancelled)
            | (Running, Queued) // crash recovery or retry
            | (Succeeded, Stale)
            | (Stale, Queued)
            | (Failed, Queued)
            | (Cancelled, Queued)
    )
}

#[derive(Clone)]
pub struct JobEngine {
    pool: SqlitePool,
    limits: ResourceLimits,
    retry_policy: RetryPolicy,
    runner: RunnerOrigin,
    workspace: Option<Workspace>,
    tokens: Arc<Mutex<HashMap<String, CancellationToken>>>,
    throttler: Arc<Mutex<ProgressThrottler>>,
    events_tx: broadcast::Sender<JobProgressEvent>,
    chapter_operations: Arc<Mutex<HashMap<String, String>>>,
    cache_locks: Arc<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>>,
    pub(crate) speech_workers: crate::worker::WorkerPool,
    pub(crate) image_workers: crate::worker::WorkerPool,
}

/// Holds both the in-process semaphore permit and any cross-process hardware lock (`ffmpeg`/`gpu`).
pub struct ResourcePermit {
    _sem: PoolPermit,
    _hw_lock: Option<std::fs::File>,
}

/// Ownership spans an entire manual workflow or automatic chapter, not individual requests.
#[derive(Debug)]
pub struct ChapterOperationGuard {
    chapter_id: String,
    operations: Arc<Mutex<HashMap<String, String>>>,
    _file_lock: Option<std::fs::File>,
}

impl Drop for ChapterOperationGuard {
    fn drop(&mut self) { self.operations.lock().unwrap().remove(&self.chapter_id); }
}

struct JobExecutionGuard {
    id: String,
    tokens: Arc<Mutex<HashMap<String, CancellationToken>>>,
    engine: JobEngine,
    chapter_id: String,
    step: PipelineStep,
    key: String,
}
impl Drop for JobExecutionGuard {
    fn drop(&mut self) {
        let token = self.tokens.lock().unwrap().remove(&self.id);
        if let Some(token) = token {
            token.cancel();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let (engine,id,chapter_id,step,key) = (self.engine.clone(),self.id.clone(),self.chapter_id.clone(),self.step,self.key.clone());
                runtime.spawn(async move {
                    let stopped = sqlx::query("UPDATE jobs SET status = 'cancelled', finished_at = datetime('now') WHERE id = ? AND status IN ('queued','running')")
                        .bind(&id).execute(&engine.pool).await;
                    if stopped.is_ok_and(|r|r.rows_affected()>0) {
                        engine.emit_progress(&id,&chapter_id,step.as_str(),&key,JobStatus::Cancelled,0,Some("Tác vụ đã dừng; kết quả hoàn tất vẫn được giữ.".into()),true);
                    }
                });
            }
        }
    }
}

impl JobEngine {
    pub fn new(pool: SqlitePool, limits: ResourceLimits) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        Self {
            pool,
            limits,
            retry_policy: RetryPolicy::default(),
            runner: RunnerOrigin::App,
            workspace: None,
            tokens: Arc::new(Mutex::new(HashMap::new())),
            throttler: Arc::new(Mutex::new(ProgressThrottler::default())),
            events_tx,
            chapter_operations: Arc::new(Mutex::new(HashMap::new())),
            cache_locks: Arc::new(Mutex::new(HashMap::new())),
            speech_workers: crate::worker::WorkerPool::default(),
            image_workers: crate::worker::WorkerPool::default(),
        }
    }

    pub fn with_runner(mut self, runner: RunnerOrigin) -> Self {
        self.runner = runner;
        self
    }

    pub fn with_workspace(mut self, ws: Workspace) -> Self {
        self.workspace = Some(ws);
        self
    }

    pub fn runner(&self) -> RunnerOrigin {
        self.runner
    }

    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    pub fn api_concurrency(&self) -> usize { self.limits.api.limit() }
    pub fn tts_concurrency(&self) -> usize { self.limits.tts.limit() }
    pub async fn wait_tts_limit_change(&self, previous: usize) { self.limits.tts.wait_limit_change(previous).await; }
    pub async fn apply_settings(&self, settings: &crate::models::AppSettings) {
        self.limits.api.resize(settings.api_concurrency);
        crate::ai::rate_limit::set_api_concurrency(settings.api_concurrency);
        self.limits.tts.resize(settings.tts_concurrency);
        self.speech_workers.resize_pool("vieneu", settings.tts_concurrency).await;
        self.speech_workers.resize_pool("edge_tts", settings.tts_concurrency).await;
    }

    pub fn chapter_is_busy(&self, chapter_id: &str) -> bool {
        self.chapter_operations.lock().unwrap().contains_key(chapter_id)
            || self
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.is_chapter_locked_cross_process(chapter_id))
    }

    /// Non-job work such as joining videos must use the same resource pool as jobs,
    /// including cross-process hardware coordination for FFmpeg and GPU workloads.
    pub(crate) async fn acquire_resource(&self, resource: ResourceKind) -> Result<ResourcePermit> {
        let sem = self.limits.semaphore_for(resource).acquire_owned().await?;
        let hw_lock = match (&self.workspace, resource) {
            (Some(ws), ResourceKind::Ffmpeg) => Some(ws.acquire_hardware_lock("ffmpeg").await?),
            (Some(ws), ResourceKind::Gpu) => Some(ws.acquire_hardware_lock("gpu").await?),
            (Some(ws), ResourceKind::TtsGpu) => Some(ws.acquire_shared_hardware_lock("gpu").await?),
            _ => None,
        };
        Ok(ResourcePermit {
            _sem: sem,
            _hw_lock: hw_lock,
        })
    }

    /// Identical TTS requests across chapters share one cache writer and one paid request.
    pub async fn lock_cache(&self, key: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let lock = {
            let mut locks = self.cache_locks.lock().unwrap();
            locks.retain(|_, value| value.strong_count() > 0);
            if let Some(lock) = locks.get(key).and_then(Weak::upgrade) { lock }
            else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(key.to_string(),Arc::downgrade(&lock));
                lock
            }
        };
        Ok(lock.lock_owned().await)
    }

    pub fn try_begin_chapter_operation(&self, chapter_id: &str, label: &str) -> Result<ChapterOperationGuard> {
        let mut operations = self.chapter_operations.lock().unwrap();
        if let Some(active) = operations.get(chapter_id) {
            anyhow::bail!("Chương đang {active}. Chờ tác vụ hiện tại xong hoặc hủy trong Tiến trình tự động / Nhật ký tác vụ trước khi chạy lại.");
        }
        let file_lock = match &self.workspace {
            Some(ws) => Some(ws.try_acquire_chapter_lock(chapter_id)?),
            None => None,
        };
        operations.insert(chapter_id.to_string(), label.to_string());
        Ok(ChapterOperationGuard {
            chapter_id: chapter_id.to_string(),
            operations: self.chapter_operations.clone(),
            _file_lock: file_lock,
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<JobProgressEvent> {
        self.events_tx.subscribe()
    }

    /// Checks whether a job for `(chapter_id, step, item_key)` already succeeded with the same `input_hash`.
    pub async fn find_matching_succeeded(
        &self,
        chapter_id: &str,
        step: PipelineStep,
        item_key: &str,
        input_hash: &str,
    ) -> Result<Option<JobRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, chapter_id, step, item_key, runner, status, attempts, input_hash, output_ref, error, started_at, finished_at, created_at
            FROM jobs
            WHERE chapter_id = ? AND step = ? AND item_key = ? AND status = 'succeeded' AND input_hash = ?
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(chapter_id)
        .bind(step.as_str())
        .bind(item_key)
        .bind(input_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| JobRecord {
            id: r.get("id"),
            chapter_id: r.get("chapter_id"),
            series_name: None,
            chapter_number: None,
            step: r.get("step"),
            item_key: r.get("item_key"),
            runner: RunnerOrigin::from_db(r.get::<String, _>("runner").as_str()),
            status: JobStatus::from_db(r.get::<String, _>("status").as_str()),
            attempts: r.get("attempts"),
            input_hash: r.get("input_hash"),
            output_ref: r.get("output_ref"),
            error: r.get("error"),
            started_at: r.get("started_at"),
            finished_at: r.get("finished_at"),
            created_at: r.get("created_at"),
        }))
    }

    /// Output of the most recent job for this exact input, only if that run succeeded.
    /// Used to resume a partially failed step without paying for finished requests again.
    pub async fn latest_succeeded_output(
        &self,
        chapter_id: &str,
        step: PipelineStep,
        item_key: &str,
        input_hash: &str,
    ) -> Result<Option<String>> {
        let row = sqlx::query(
            r#"
            SELECT status, output_ref
            FROM jobs
            WHERE chapter_id = ? AND step = ? AND item_key = ? AND input_hash = ?
            ORDER BY rowid DESC
            LIMIT 1
            "#,
        )
        .bind(chapter_id)
        .bind(step.as_str())
        .bind(item_key)
        .bind(input_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.and_then(|r| {
            let succeeded =
                JobStatus::from_db(r.get::<String, _>("status").as_str()) == JobStatus::Succeeded;
            succeeded
                .then(|| r.get::<Option<String>, _>("output_ref"))
                .flatten()
        }))
    }

    /// A valid HTTP/JSON response can still omit required items. Do not leave that output as
    /// a successful cache entry, otherwise MissingOnly would replay it forever.
    pub async fn reject_cached_output(&self, chapter_id: &str, step: PipelineStep, key: &str, hash: &str, reason: &str) -> Result<()> {
        let id: Option<String> = sqlx::query_scalar("SELECT id FROM jobs WHERE chapter_id = ? AND step = ? AND item_key = ? AND input_hash = ? AND status IN ('succeeded', 'stale') ORDER BY rowid DESC LIMIT 1")
            .bind(chapter_id).bind(step.as_str()).bind(key).bind(hash).fetch_optional(&self.pool).await?;
        if let Some(id) = id {
            let message = redact_secrets(reason);
            self.set_job_terminal(&id,JobStatus::Failed,None,Some(&message)).await?;
            self.emit_progress(&id,chapter_id,step.as_str(),key,JobStatus::Failed,0,Some(message),true);
        }
        Ok(())
    }

    pub async fn enqueue_job(
        &self,
        chapter_id: &str,
        step: PipelineStep,
        item_key: &str,
        input_hash: &str,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            r#"
            INSERT INTO jobs (id, chapter_id, step, item_key, runner, status, attempts, input_hash)
            VALUES (?, ?, ?, ?, ?, 'queued', 0, ?)
            "#,
        )
        .bind(&id)
        .bind(chapter_id)
        .bind(step.as_str())
        .bind(item_key)
        .bind(self.runner.as_str())
        .bind(input_hash)
        .execute(&self.pool)
        .await?;

        self.emit_progress(&id, chapter_id, step.as_str(), item_key, JobStatus::Queued, 0, None, true);
        Ok(id)
    }

    pub async fn cancel_job(&self, job_id: &str) -> Result<bool> {
        if let Some(token) = self.tokens.lock().unwrap().get(job_id) {
            token.cancel();
        }
        let res = sqlx::query(
            "UPDATE jobs SET status = 'cancelled', finished_at = datetime('now') WHERE id = ? AND status IN ('queued', 'running')",
        )
        .bind(job_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn retry_job(&self, job_id: &str) -> Result<bool> {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE id = ?")
            .bind(job_id).fetch_one(&self.pool).await?;
        if exists == 0 { return Ok(false); }
        anyhow::bail!("Mở bước bị lỗi và bấm Chạy phần thiếu, hoặc Chạy tiếp trong Tiến trình tự động. Tác vụ nhỏ không thể tự chạy lại chỉ bằng đổi trạng thái.")
    }

    /// Marks downstream succeeded jobs for a chapter as `stale` whenever an upstream step is modified.
    pub async fn mark_downstream_stale(
        &self,
        chapter_id: &str,
        changed_step: PipelineStep,
    ) -> Result<u64> {
        let mut total = 0u64;
        for step in changed_step.downstream_steps() {
            let res = sqlx::query(
                "UPDATE jobs SET status = 'stale' WHERE chapter_id = ? AND step = ? AND status = 'succeeded'",
            )
            .bind(chapter_id)
            .bind(step.as_str())
            .execute(&self.pool)
            .await?;
            total += res.rows_affected();
        }
        Ok(total)
    }

    /// Checks whether API spending has exceeded configured daily or per-chapter budget limits.
    pub async fn check_api_budget(
        &self,
        chapter_id: &str,
        budget: &BudgetConfig,
    ) -> Result<()> {
        if !budget.pause_on_exceed {
            return Ok(());
        }
        let daily = get_daily_api_spend(&self.pool).await?;
        if budget.daily_limit_usd > 0.0 && daily >= budget.daily_limit_usd {
            let _ = self.events_tx.send(JobProgressEvent::BudgetExceeded {
                scope: "daily".into(),
                spent_usd: daily,
                limit_usd: budget.daily_limit_usd,
            });
            return Err(anyhow::anyhow!(
                "Daily API budget exceeded (${daily:.4} / ${:.2})",
                budget.daily_limit_usd
            ));
        }

        let chapter_spent = get_chapter_api_spend(&self.pool, chapter_id).await?;
        if budget.chapter_limit_usd > 0.0 && chapter_spent >= budget.chapter_limit_usd {
            let _ = self.events_tx.send(JobProgressEvent::BudgetExceeded {
                scope: format!("chapter:{chapter_id}"),
                spent_usd: chapter_spent,
                limit_usd: budget.chapter_limit_usd,
            });
            return Err(anyhow::anyhow!(
                "Chapter API budget exceeded (${chapter_spent:.4} / ${:.2})",
                budget.chapter_limit_usd
            ));
        }

        Ok(())
    }

    /// Limit an execution attempt only after its resource permit is acquired. Local queue
    /// waits and retry backoff must never consume the processing allowance.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_job_with_deadline<F, Fut>(
        &self, job_id: &str, chapter_id: &str, step: PipelineStep, item_key: &str,
        resource: ResourceKind, deadline: Duration, mut task: F,
    ) -> std::result::Result<String, JobError>
    where F: FnMut(CancellationToken) -> Fut,
          Fut: Future<Output = std::result::Result<String, JobError>>,
    {
        self.execute_job(job_id,chapter_id,step,item_key,resource,move |token| {
            let work = task(token);
            async move {
                tokio::time::timeout(deadline,work).await.map_err(|_| {
                    let label = if step == PipelineStep::StoryMemory { "Ghi Bộ nhớ truyện" } else { "Xử lý tác vụ" };
                    JobError::Permanent(format!("{label} quá {} giây xử lý sau khi được cấp lượt. Kết quả đã xong vẫn được giữ; có thể chạy lại riêng phần này.",deadline.as_secs().max(1)))
                })?
            }
        }).await
    }

    /// Executes an async task under the specified resource semaphore with retries & cancellation.
    pub async fn execute_job<F, Fut>(
        &self,
        job_id: &str,
        chapter_id: &str,
        step: PipelineStep,
        item_key: &str,
        resource: ResourceKind,
        mut task: F,
    ) -> std::result::Result<String, JobError>
    where
        F: FnMut(CancellationToken) -> Fut,
        Fut: Future<Output = std::result::Result<String, JobError>>,
    {
        let token = CancellationToken::new();
        let context: Option<(String, String)> = sqlx::query_as(
            "SELECT s.name, c.number FROM chapters c JOIN series s ON s.id = c.series_id WHERE c.id = ?"
        ).bind(chapter_id).fetch_optional(&self.pool).await.unwrap_or(None);
        let (series_name, chapter_number) = context.unwrap_or_else(|| ("Không rõ truyện".into(), chapter_id.into()));
        self.tokens
            .lock()
            .unwrap()
            .insert(job_id.to_string(), token.clone());
        let _registration = JobExecutionGuard { id: job_id.to_string(), tokens: self.tokens.clone(), engine: self.clone(), chapter_id: chapter_id.to_string(), step, key: item_key.to_string() };

        let sem = self.limits.semaphore_for(resource);
        let permit = tokio::select! {
            _ = token.cancelled() => {
                self.cleanup_token(job_id);
                let _ = self.set_job_terminal(job_id, JobStatus::Cancelled, None, None).await;
                return Err(JobError::Cancelled);
            }
            p = sem.acquire_owned() => p.map_err(|e| JobError::Permanent(e.to_string()))?,
        };
        let hw_lock = match (&self.workspace, resource) {
            (Some(ws), ResourceKind::Ffmpeg) => {
                let lock = tokio::select! {
                    _ = token.cancelled() => {
                        drop(permit);
                        self.cleanup_token(job_id);
                        let _ = self.set_job_terminal(job_id, JobStatus::Cancelled, None, None).await;
                        return Err(JobError::Cancelled);
                    }
                    r = ws.acquire_hardware_lock("ffmpeg") => r.map_err(|e| JobError::Permanent(e.to_string()))?,
                };
                Some(lock)
            }
            (Some(ws), ResourceKind::Gpu) => {
                let lock = tokio::select! {
                    _ = token.cancelled() => {
                        drop(permit);
                        self.cleanup_token(job_id);
                        let _ = self.set_job_terminal(job_id, JobStatus::Cancelled, None, None).await;
                        return Err(JobError::Cancelled);
                    }
                    r = ws.acquire_hardware_lock("gpu") => r.map_err(|e| JobError::Permanent(e.to_string()))?,
                };
                Some(lock)
            }
            (Some(ws), ResourceKind::TtsGpu) => {
                Some(tokio::select! {
                    _ = token.cancelled() => return Err(JobError::Cancelled),
                    lock = ws.acquire_shared_hardware_lock("gpu") => lock.map_err(|e| JobError::Permanent(e.to_string()))?,
                })
            }
            _ => None,
        };

        let mut max_attempts = self.retry_policy.max_attempts.max(1);
        let mut attempt: u32 = 0;
        let final_result = loop {
            attempt += 1;
            let claimed = sqlx::query(
                "UPDATE jobs SET status = 'running', attempts = ?, started_at = datetime('now'), error = NULL WHERE id = ? AND status IN ('queued', 'running')",
            )
            .bind(attempt as i64)
            .bind(job_id)
            .execute(&self.pool)
            .await.map_err(|e| JobError::Permanent(e.to_string()))?;
            if claimed.rows_affected() == 0 {
                return Err(JobError::Cancelled);
            }

            self.emit_progress(
                job_id,
                chapter_id,
                step.as_str(),
                item_key,
                JobStatus::Running,
                10,
                Some(format!("Attempt {attempt}/{max_attempts}")),
                true,
            );

            let res = tokio::select! {
                _ = token.cancelled() => Err(JobError::Cancelled),
                r = task(token.clone()) => r,
            };

            // Only a primary with a configured fallback may extend its retry budget.
            // This also keeps the budget consistent with the task's settings snapshot.
            let res = match res {
                Err(JobError::FallbackRetry { message, retry_after_secs, max_attempts: required }) => {
                    max_attempts = max_attempts.max(required.min(crate::models::MAX_FALLBACK_RETRIES + 3));
                    Err(JobError::Retryable { message, retry_after_secs })
                }
                other => other,
            };

            match res {
                Ok(output_ref) => {
                    let _ = self
                        .set_job_terminal(job_id, JobStatus::Succeeded, Some(&output_ref), None)
                        .await;
                    self.emit_progress(
                        job_id,
                        chapter_id,
                        step.as_str(),
                        item_key,
                        JobStatus::Succeeded,
                        100,
                        None,
                        true,
                    );
                    break Ok(output_ref);
                }
                Err(JobError::Cancelled) => {
                    let _ = self
                        .set_job_terminal(job_id, JobStatus::Cancelled, None, None)
                        .await;
                    self.emit_progress(
                        job_id,
                        chapter_id,
                        step.as_str(),
                        item_key,
                        JobStatus::Cancelled,
                        0,
                        None,
                        true,
                    );
                    break Err(JobError::Cancelled);
                }
                Err(JobError::Retryable {
                    message,
                    retry_after_secs,
                }) if attempt < max_attempts => {
                    let delay = self
                        .retry_policy
                        .delay_for_attempt(attempt, retry_after_secs);
                    let clean_msg = redact_secrets(&message);
                    self.emit_progress(job_id, chapter_id, step.as_str(), item_key,
                        JobStatus::Running, 10,
                        Some(format!("Chờ {:.1} giây rồi thử lại: {clean_msg}", delay.as_secs_f64())), true);
                    tracing::warn!(
                        job_id,
                        chapter_id,
                        series_name = %series_name,
                        chapter_number = %chapter_number,
                        attempt,
                        delay_ms = delay.as_millis() as u64,
                        "Retryable job error: {clean_msg}"
                    );
                    tokio::select! {
                        _ = token.cancelled() => {
                            let _ = self.set_job_terminal(job_id, JobStatus::Cancelled, None, None).await;
                            break Err(JobError::Cancelled);
                        }
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
                Err(err) => {
                    let clean_msg = redact_secrets(&err.to_string());
                    tracing::error!(job_id, chapter_id, series_name = %series_name,
                        chapter_number = %chapter_number, step = step.as_str(), item_key,
                        "Tác vụ thất bại: {clean_msg}");
                    let _ = self
                        .set_job_terminal(job_id, JobStatus::Failed, None, Some(&clean_msg))
                        .await;
                    self.emit_progress(
                        job_id,
                        chapter_id,
                        step.as_str(),
                        item_key,
                        JobStatus::Failed,
                        0,
                        Some(clean_msg.clone()),
                        true,
                    );
                    break Err(JobError::Permanent(clean_msg));
                }
            }
        };

        drop(hw_lock);
        drop(permit);
        self.cleanup_token(job_id);
        final_result
    }

    async fn set_job_terminal(
        &self,
        job_id: &str,
        status: JobStatus,
        output_ref: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE jobs SET status = ?, output_ref = COALESCE(?, output_ref), error = ?, finished_at = datetime('now') WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(output_ref)
        .bind(error)
        .bind(job_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    fn cleanup_token(&self, job_id: &str) {
        self.tokens.lock().unwrap().remove(job_id);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit_progress(
        &self,
        job_id: &str,
        chapter_id: &str,
        step: &str,
        item_key: &str,
        status: JobStatus,
        pct: u8,
        message: Option<String>,
        force: bool,
    ) {
        let allow = self.throttler.lock().unwrap().should_emit(job_id, force);
        if allow {
            let _ = self.events_tx.send(JobProgressEvent::Updated {
                job_id: job_id.to_string(),
                chapter_id: chapter_id.to_string(),
                step: step.to_string(),
                item_key: item_key.to_string(),
                status,
                pct,
                message,
            });
        }
    }
}
