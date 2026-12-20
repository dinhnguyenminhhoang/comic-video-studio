use pipeline_core::{
    db,
    job::{JobEngine, JobError, ResourceKind, ResourceLimits, RetryPolicy},
    models::{AppSettings, PipelineStep, ReadingDirection},
    settings::save_settings,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

async fn fixture() -> anyhow::Result<(sqlx::SqlitePool, String)> {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::migrate!("../../migrations").run(&pool).await?;
    let series =
        db::create_series(&pool, "Truyện kiểm tra", "en", ReadingDirection::Ltr, "").await?;
    let chapter = db::upsert_chapter(&pool, &series.id, "12.5", "").await?;
    Ok((pool, chapter.id))
}

#[tokio::test]
async fn four_api_and_four_tts_jobs_execute_together_and_include_story_context()
-> anyhow::Result<()> {
    let (pool, chapter) = fixture().await?;
    let engine = JobEngine::new(pool.clone(), ResourceLimits::with_concurrency(4, 4));
    let barrier = Arc::new(tokio::sync::Barrier::new(9));
    let mut handles = Vec::new();
    for index in 0..8 {
        let (step, resource) = if index < 4 {
            (PipelineStep::Translate, ResourceKind::Api)
        } else {
            (PipelineStep::Tts, ResourceKind::Tts)
        };
        let key = format!("test-{index}");
        let job = engine.enqueue_job(&chapter, step, &key, "test").await?;
        let (engine, chapter, barrier) = (engine.clone(), chapter.clone(), barrier.clone());
        handles.push(tokio::spawn(async move {
            engine
                .execute_job(&job, &chapter, step, &key, resource, |_| {
                    let barrier = barrier.clone();
                    async move {
                        barrier.wait().await;
                        Ok("done".into())
                    }
                })
                .await
        }));
    }
    tokio::time::timeout(Duration::from_secs(5), barrier.wait()).await?;
    for handle in handles {
        handle.await??;
    }
    let jobs = db::list_jobs(&pool, None, None).await?;
    assert_eq!(jobs.len(), 8);
    assert!(
        jobs.iter()
            .all(|job| job.series_name.as_deref() == Some("Truyện kiểm tra")
                && job.chapter_number.as_deref() == Some("12.5"))
    );
    Ok(())
}

#[tokio::test]
async fn retry_budget_reaches_configured_fallback_and_unset_fallback_still_fails_normally()
-> anyhow::Result<()> {
    let (pool, chapter) = fixture().await?;
    let mut settings = AppSettings::default();
    settings.fallback_retries = 5;
    let mut fallback = settings.task_profiles["script"].clone();
    fallback.model = "explicit-fallback".into();
    settings
        .task_profiles
        .insert("script_fallback".into(), fallback);
    save_settings(&pool, &settings).await?;
    let engine =
        JobEngine::new(pool.clone(), ResourceLimits::default()).with_retry_policy(RetryPolicy {
            max_attempts: 3,
            base_delay_ms: 0,
            max_delay_ms: 0,
        });
    for configured in [true, false] {
        if !configured {
            settings.task_profiles.remove("script_fallback");
            save_settings(&pool, &settings).await?;
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let key = format!("retry-{configured}");
        let job = engine
            .enqueue_job(&chapter, PipelineStep::Script, &key, "test")
            .await?;
        let result = engine
            .execute_job(
                &job,
                &chapter,
                PipelineStep::Script,
                &key,
                ResourceKind::Api,
                |_| {
                    let calls = calls.clone();
                    async move {
                        if calls.fetch_add(1, Ordering::Relaxed) < 5 {
                            if configured {
                                Err(JobError::FallbackRetry {
                                    message: "HTTP 502 test".into(),
                                    retry_after_secs: None,
                                    max_attempts: 8,
                                })
                            } else {
                                Err(JobError::Retryable {
                                    message: "HTTP 502 test".into(),
                                    retry_after_secs: None,
                                })
                            }
                        } else {
                            Ok("fallback succeeded".into())
                        }
                    }
                },
            )
            .await;
        assert_eq!(result.is_ok(), configured);
        assert_eq!(
            calls.load(Ordering::Relaxed),
            if configured { 6 } else { 3 }
        );
    }
    let failed = db::list_jobs(&pool, None, None)
        .await?
        .into_iter()
        .find(|job| job.error.is_some())
        .unwrap();
    assert!(failed.error.unwrap().contains("HTTP 502 test"));
    assert_eq!(failed.series_name.as_deref(), Some("Truyện kiểm tra"));
    Ok(())
}

#[tokio::test]
async fn speech_gpu_locks_allow_parallel_speech_and_exclude_image_jobs() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!("tts-lock-test-{}", uuid::Uuid::new_v4()));
    let workspace = pipeline_core::Workspace::new(&root);
    let first = workspace.acquire_shared_hardware_lock("gpu").await?;
    let second = tokio::time::timeout(
        Duration::from_secs(1),
        workspace.acquire_shared_hardware_lock("gpu"),
    )
    .await??;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            workspace.acquire_hardware_lock("gpu")
        )
        .await
        .is_err()
    );
    drop((first, second));
    let exclusive = workspace.acquire_hardware_lock("gpu").await?;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            workspace.acquire_shared_hardware_lock("gpu")
        )
        .await
        .is_err()
    );
    drop(exclusive);
    std::fs::remove_dir_all(root)?;
    Ok(())
}
