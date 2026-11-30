//! Regression cases from a partial script, a changed Vision selection and duplicate UI runs.
//! Each fixture uses an isolated temporary database; no provider requests are made.
use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{RunMode, run_generate_script_confirmed};
use pipeline_core::automation::Automation;
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, JobError, ResourceKind, ResourceLimits, RetryPolicy};
use pipeline_core::models::*;
use pipeline_core::project::set_chapter_audio_mode;
use pipeline_core::story::save_visual_decisions;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture {
    ws: Workspace,
    pool: SqlitePool,
    chapter: Chapter,
    engine: JobEngine,
}
impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("pipeline-recovery-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Recovery fixture", "zh", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "0", "").await.unwrap();
        sqlx::query("INSERT INTO pages(id,chapter_id,idx,file,hash,width,height) VALUES('page',?,0,'fixture.png','fixture',800,1200)")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        let panels = ["intro", "story"]
            .into_iter()
            .enumerate()
            .map(|(idx, id)| PanelRecord {
                id: id.into(),
                page_id: "page".into(),
                idx: idx as i64,
                bbox: PanelBbox {
                    x: 0,
                    y: (idx * 500) as i32,
                    w: 800,
                    h: 500,
                },
                locked: false,
            })
            .collect::<Vec<_>>();
        save_page_panels(&pool, "page", &panels).await.unwrap();
        for id in ["intro", "story"] {
            apply_vision_dialogues(
                &pool,
                &[VisionPanelDialogues {
                    page_id: "page".into(),
                    panel_id: Some(id.into()),
                    dialogues: vec![SceneDialogue {
                        region_id: None,
                        speaker: None,
                        text_original: format!("source {id}"),
                        text_vi: format!("Bản dịch {id}"),
                        emotion: "trung tính".into(),
                        text_kind: "narration".into(),
                    }],
                }],
            )
            .await
            .unwrap();
        }
        set_chapter_audio_mode(&pool, &chapter.id, Some(AudioMode::Dubbing))
            .await
            .unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
        Self {
            ws,
            pool,
            chapter,
            engine,
        }
    }
    async fn script(&self) -> anyhow::Result<Vec<ScriptSegmentRecord>> {
        run_generate_script_confirmed(
            &self.pool,
            &self.ws,
            &self.engine,
            &self.chapter.id,
            1.0,
            RunMode::MissingOnly,
            false,
        )
        .await
    }
    async fn exclude_intro(&self) {
        save_visual_decisions(
            &self.pool,
            &self.chapter.id,
            &[VisualDecision {
                visual_id: "intro".into(),
                page_id: "page".into(),
                panel_id: Some("intro".into()),
                excluded: true,
                manual: false,
                reason: "AI loại intro".into(),
            }],
        )
        .await
        .unwrap();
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
                .starts_with("pipeline-recovery-")
        );
        for _ in 0..10 {
            if std::fs::remove_dir_all(&path).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }
}

#[tokio::test]
async fn unedited_partial_script_can_resume_after_vision_changes_the_story_selection() {
    let f = Fixture::new().await;
    let old = f.script().await.unwrap();
    assert_eq!(old.len(), 2);
    f.exclude_intro().await;
    let updated = f
        .script()
        .await
        .expect("AI-only drafts without audio must rebuild automatically");
    assert_eq!(updated.len(), 1);
    assert!(updated[0].text.contains("story"));
    assert!(!updated[0].panel_ids.contains(&"intro".to_string()));
    assert!(!old.iter().any(|s| s.id == updated[0].id));
    let chapter = get_chapter_by_id(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chapter.story_revision, chapter.script_story_revision);
    f.close().await;
}

#[tokio::test]
async fn changed_selection_still_protects_manual_text_and_existing_audio() {
    for manual in [true, false] {
        let f = Fixture::new().await;
        let old = f.script().await.unwrap();
        if manual {
            update_script_segment(&f.pool, &old[0].id, "Nội dung người dùng", None, "manual")
                .await
                .unwrap();
        } else {
            sqlx::query("UPDATE script_segments SET audio_file='already-created.wav' WHERE id=?")
                .bind(&old[0].id)
                .execute(&f.pool)
                .await
                .unwrap();
        }
        f.exclude_intro().await;
        assert!(
            f.script()
                .await
                .unwrap_err()
                .to_string()
                .contains("xác nhận")
        );
        let rows = list_script_segments(&f.pool, &f.chapter.id).await.unwrap();
        assert!(rows.iter().any(|s| s.id == old[0].id));
        f.close().await;
    }
}

#[tokio::test]
async fn chapter_guards_are_shared_by_clones_and_release_when_the_owner_exits() {
    let f = Fixture::new().await;
    let clone = f.engine.clone();
    let guard = f
        .engine
        .try_begin_chapter_operation(&f.chapter.id, "tạo video tự động")
        .unwrap();
    assert!(clone.chapter_is_busy(&f.chapter.id));
    assert!(
        clone
            .try_begin_chapter_operation(&f.chapter.id, "hiểu ảnh")
            .unwrap_err()
            .to_string()
            .contains("Chương đang")
    );
    let unrelated = clone
        .try_begin_chapter_operation("other-chapter", "dịch thoại")
        .unwrap();
    drop(guard);
    assert!(!clone.chapter_is_busy(&f.chapter.id));
    let again = clone
        .try_begin_chapter_operation(&f.chapter.id, "hiểu ảnh")
        .unwrap();
    drop(again);
    drop(unrelated);
    f.close().await;
}

#[tokio::test]
async fn automatic_queue_leaves_a_manually_processing_chapter_queued_without_spending_api_calls() {
    let f = Fixture::new().await;
    let automation = Automation::new(f.pool.clone(), f.ws.clone(), f.engine.clone());
    let run = automation.start_run(&f.chapter.id, false).await.unwrap();
    let guard = f
        .engine
        .try_begin_chapter_operation(&f.chapter.id, "hiểu ảnh và dịch")
        .unwrap();
    assert!(!automation.run_next().await.unwrap());
    let status: String = sqlx::query_scalar("SELECT status FROM auto_runs WHERE id=?")
        .bind(&run.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "queued");
    let calls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_calls")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
    drop(guard);
    f.close().await;
}

#[tokio::test]
async fn supplementary_memory_policy_records_one_failed_attempt_and_does_not_repeat_a_524() {
    let f = Fixture::new().await;
    let engine = f.engine.clone().with_retry_policy(RetryPolicy {
        max_attempts: 1,
        base_delay_ms: 1,
        max_delay_ms: 1,
    });
    let job = engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::StoryMemory,
            "chapter_memory",
            "test",
        )
        .await
        .unwrap();
    let calls = AtomicUsize::new(0);
    let result = engine
        .execute_job(
            &job,
            &f.chapter.id,
            PipelineStep::StoryMemory,
            "chapter_memory",
            ResourceKind::Api,
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(JobError::Retryable {
                    message: "Custom Proxy HTTP 524".into(),
                    retry_after_secs: None,
                })
            },
        )
        .await;
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (status, attempts, finished): (String, i64, Option<String>) =
        sqlx::query_as("SELECT status,attempts,finished_at FROM jobs WHERE id=?")
            .bind(&job)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(status, "failed");
    assert_eq!(attempts, 1);
    assert!(finished.is_some());
    f.close().await;
}

#[tokio::test]
async fn queue_wait_does_not_consume_the_memory_processing_deadline() {
    let f = Fixture::new().await;
    let limits = ResourceLimits::with_api_concurrency(1);
    let busy = limits.api.clone().acquire_owned().await.unwrap();
    let engine = JobEngine::new(f.pool.clone(), limits);
    let job = engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::StoryMemory,
            "chapter_memory",
            "deadline",
        )
        .await
        .unwrap();
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let (runner_engine, runner_job, chapter_id, counter) = (
        engine.clone(),
        job.clone(),
        f.chapter.id.clone(),
        calls.clone(),
    );
    let running = tokio::spawn(async move {
        runner_engine
            .execute_job_with_deadline(
                &runner_job,
                &chapter_id,
                PipelineStep::StoryMemory,
                "chapter_memory",
                ResourceKind::Api,
                std::time::Duration::from_millis(10),
                |_| async {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Ok("ready".to_string())
                },
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let (status, attempts): (String, i64) =
        sqlx::query_as("SELECT status,attempts FROM jobs WHERE id=?")
            .bind(&job)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(status, "queued");
    assert_eq!(attempts, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    drop(busy);
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result, "ready");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=?")
        .bind(&job)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "succeeded");
    assert!(!engine.cancel_job(&job).await.unwrap());
    f.close().await;
}

#[tokio::test]
async fn processing_deadline_still_stops_an_attempt_after_it_gets_a_permit() {
    let f = Fixture::new().await;
    let job = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::StoryMemory,
            "chapter_memory",
            "processing-deadline",
        )
        .await
        .unwrap();
    let result = f
        .engine
        .execute_job_with_deadline(
            &job,
            &f.chapter.id,
            PipelineStep::StoryMemory,
            "chapter_memory",
            ResourceKind::Api,
            std::time::Duration::from_millis(10),
            |_| std::future::pending::<Result<String, JobError>>(),
        )
        .await;
    assert!(matches!(result, Err(JobError::Permanent(_))));
    let (status, attempts, finished): (String, i64, Option<String>) =
        sqlx::query_as("SELECT status,attempts,finished_at FROM jobs WHERE id=?")
            .bind(job)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(status, "failed");
    assert_eq!(attempts, 1);
    assert!(finished.is_some());
    f.close().await;
}

#[tokio::test]
async fn two_app_instances_cannot_recover_or_process_the_same_library_together() {
    let f = Fixture::new().await;
    let installed = f.ws.acquire_application_lock().unwrap();
    let dev = Workspace::new(f.ws.root());
    assert!(
        dev.acquire_application_lock()
            .unwrap_err()
            .to_string()
            .contains("Chỉ mở một cửa sổ")
    );
    drop(installed);
    let restarted = dev
        .acquire_application_lock()
        .expect("an exited app must release the OS lock");
    drop(restarted);
    f.close().await;
}

#[tokio::test]
async fn a_cancelled_queued_job_never_runs_and_never_becomes_running_again() {
    let f = Fixture::new().await;
    let job = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::Translate,
            "page_001_1",
            "cancel-before-start",
        )
        .await
        .unwrap();
    assert!(f.engine.cancel_job(&job).await.unwrap());
    let calls = AtomicUsize::new(0);
    let result = f
        .engine
        .execute_job(
            &job,
            &f.chapter.id,
            PipelineStep::Translate,
            "page_001_1",
            ResourceKind::Api,
            |_| async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            },
        )
        .await;
    assert!(matches!(result, Err(JobError::Cancelled)));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=?")
        .bind(&job)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "cancelled");
    f.close().await;
}

#[tokio::test]
async fn restart_cancels_orphan_leaf_jobs_but_retains_completed_outputs() {
    let f = Fixture::new().await;
    let queued = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::Translate,
            "page_001_1",
            "queued",
        )
        .await
        .unwrap();
    let running = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::VisionScene,
            "page_001_1",
            "running",
        )
        .await
        .unwrap();
    let done = f
        .engine
        .enqueue_job(&f.chapter.id, PipelineStep::Script, "page_001_1", "done")
        .await
        .unwrap();
    sqlx::query("UPDATE jobs SET status='running' WHERE id=?")
        .bind(&running)
        .execute(&f.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE jobs SET status='succeeded',output_ref='saved' WHERE id=?")
        .bind(&done)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(recover_interrupted_jobs(&f.pool).await.unwrap(), 2);
    for id in [queued, running] {
        let (status, finished): (String, Option<String>) =
            sqlx::query_as("SELECT status,finished_at FROM jobs WHERE id=?")
                .bind(id)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(status, "cancelled");
        assert!(finished.is_some());
    }
    let output: String =
        sqlx::query_scalar("SELECT output_ref FROM jobs WHERE id=? AND status='succeeded'")
            .bind(done)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(output, "saved");
    f.close().await;
}

#[tokio::test]
async fn legacy_retry_cannot_create_a_queued_leaf_job_without_a_runner() {
    let f = Fixture::new().await;
    let job = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::Translate,
            "page_001_1",
            "failed",
        )
        .await
        .unwrap();
    sqlx::query("UPDATE jobs SET status='failed',error='fixture failure' WHERE id=?")
        .bind(&job)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.engine.retry_job(&job).await.is_err());
    let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=?")
        .bind(&job)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(status, "failed");
    f.close().await;
}

#[tokio::test]
async fn an_unresponsive_local_worker_is_stopped_at_the_rpc_deadline() {
    let Ok(python) = pipeline_core::image_ops::resolve_worker_python() else {
        eprintln!("Local Python unavailable; worker process acceptance skipped");
        return;
    };
    let script = "import json,sys,time\nprint(json.dumps({'event':'ready','device':'cpu','vram_free_mb':None,'worker_version':'fixture'}),flush=True)\nfor line in sys.stdin:\n time.sleep(60)\n";
    let mut client = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        pipeline_core::worker::WorkerClient::spawn(&python, &["-u", "-c", script]),
    )
    .await
    .unwrap()
    .unwrap();
    let error = client
        .call_with_timeout(
            WorkerRequest {
                id: "timeout-fixture".into(),
                method: "ping".into(),
                params: serde_json::json!({}),
            },
            std::time::Duration::from_millis(10),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Worker xử lý quá"));
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), client.ping())
            .await
            .unwrap()
            .is_err(),
        "the timed-out process must already be gone"
    );
}

#[tokio::test]
async fn concurrent_atomic_writes_never_share_a_temporary_file_or_leave_partial_content() {
    let f = Fixture::new().await;
    let target = f.ws.root().join("concurrent.json");
    let start = std::sync::Arc::new(std::sync::Barrier::new(8));
    let threads = (0..8_u8)
        .map(|byte| {
            let target = target.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                pipeline_core::workspace::write_atomic(&target, &vec![byte; 8192]).unwrap();
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.join().unwrap();
    }
    let bytes = std::fs::read(&target).unwrap();
    assert_eq!(bytes.len(), 8192);
    assert!(bytes.iter().all(|b| *b == bytes[0]));
    assert!(!std::fs::read_dir(f.ws.root()).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|e| e == "tmp")
    }));
    f.close().await;
}

#[tokio::test]
async fn dropping_a_running_future_does_not_leave_a_running_job_in_the_database() {
    let f = Fixture::new().await;
    let job = f
        .engine
        .enqueue_job(
            &f.chapter.id,
            PipelineStep::Translate,
            "page_001_1",
            "abort-future",
        )
        .await
        .unwrap();
    let (engine, chapter_id, job_id) = (f.engine.clone(), f.chapter.id.clone(), job.clone());
    let runner = tokio::spawn(async move {
        engine
            .execute_job(
                &job_id,
                &chapter_id,
                PipelineStep::Translate,
                "page_001_1",
                ResourceKind::Api,
                |_| std::future::pending::<Result<String, JobError>>(),
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=?")
                .bind(&job)
                .fetch_one(&f.pool)
                .await
                .unwrap();
            if status == "running" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    runner.abort();
    let _ = runner.await;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let status: String = sqlx::query_scalar("SELECT status FROM jobs WHERE id=?")
                .bind(&job)
                .fetch_one(&f.pool)
                .await
                .unwrap();
            if status == "cancelled" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    f.close().await;
}
