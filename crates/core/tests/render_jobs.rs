//! Final-render job regression tests use only short videos in an isolated workspace.
use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    LogoPosition, MotionPreset, ReadingDirection, TimelineClip, TimelineDocument, TimelineSegment,
};
use pipeline_core::render::render_chapter_video;
use pipeline_core::timeline::{chapter_render_dir, save_chapter_timeline};
use std::path::PathBuf;
use std::time::Duration;

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    engine: JobEngine,
    timeline: TimelineDocument,
    render_dir: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("render-jobs-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Render fixture", "auto", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "1", "").await.unwrap();
        sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text) VALUES ('segment', ?, 0, 'Render fixture.')")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        let image_path = ws.root().join("source.png");
        image::RgbImage::from_pixel(128, 96, image::Rgb([40, 80, 140]))
            .save(&image_path)
            .unwrap();
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('source-page', ?, 0, 'source.png', 'hash', 128, 96)")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        let timeline = TimelineDocument {
            chapter_id: chapter.id,
            fps: 24,
            width: 320,
            height: 180,
            bgm_path: None,
            bgm_volume: 0.2,
            burn_subtitles: false,
            logo_path: None,
            logo_position: LogoPosition::TopRight,
            logo_opacity: 0.85,
            segments: vec![TimelineSegment {
                segment_id: "segment".into(),
                idx: 0,
                text: "Render fixture.".into(),
                audio_abs_path: None,
                duration_ms: 1000,
                pause_ms: 0,
                motion: MotionPreset::Static,
                clips: vec![TimelineClip {
                    panel_id: "visual".into(),
                    image_abs_path: image_path.display().to_string(),
                    bbox: None,
                    duration_ms: 1000,
                    motion: MotionPreset::Static,
                }],
            }],
        };
        let render_dir = chapter_render_dir(&pool, &ws, &timeline.chapter_id)
            .await
            .unwrap();
        save_chapter_timeline(&pool, &ws, &timeline).await.unwrap();
        let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
        Self {
            pool,
            ws,
            engine,
            timeline,
            render_dir,
        }
    }

    async fn latest_job(
        &self,
        item: &str,
    ) -> (String, i64, Option<String>, Option<String>, Option<String>) {
        sqlx::query_as("SELECT status, attempts, output_ref, error, finished_at FROM jobs WHERE chapter_id = ? AND item_key = ? ORDER BY rowid DESC LIMIT 1")
            .bind(&self.timeline.chapter_id).bind(item).fetch_one(&self.pool).await.unwrap()
    }

    async fn close(self) {
        self.pool.close().await;
        assert_eq!(
            self.ws.root().parent(),
            Some(std::env::temp_dir().as_path())
        );
        for _ in 0..5 {
            if std::fs::remove_dir_all(self.ws.root()).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
#[ignore = "Requires FFmpeg; renders short local videos, no network or provider keys"]
async fn final_and_preview_jobs_finish_after_the_output_is_written() {
    let mut fixture = Fixture::new().await;
    for (preview, burn_subtitles) in [(false, false), (true, false), (false, true)] {
        fixture.timeline.burn_subtitles = burn_subtitles;
        save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
            .await
            .unwrap();
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            render_chapter_video(
                &fixture.pool,
                &fixture.ws,
                &fixture.engine,
                &fixture.timeline.chapter_id,
                preview,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let item = if preview {
            "preview_540p.mp4"
        } else {
            "final_1080p.mp4"
        };
        let (status, attempts, output_ref, error, finished_at) = fixture.latest_job(item).await;
        assert_eq!(status, "succeeded");
        assert_eq!(attempts, 1);
        assert_eq!(output_ref.as_deref(), Some(output.output_abs_path.as_str()));
        assert!(error.is_none());
        assert!(finished_at.is_some());
        assert!(std::fs::metadata(output.output_abs_path).unwrap().len() > 1024);
        if !preview {
            assert!(
                output.thumbnail_warning.is_none(),
                "{:?}",
                output.thumbnail_warning
            );
            assert!(fixture.render_dir.join("thumbnail.jpg").is_file());
        }
    }
    fixture.close().await;
}

#[tokio::test]
#[ignore = "Requires FFmpeg; tests failed final concatenation and postprocessing locally"]
async fn failed_final_concat_and_postprocessing_are_saved_as_failed() {
    let mut fixture = Fixture::new().await;
    render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap();
    let invalid_logo = fixture.ws.root().join("invalid-logo.png");
    std::fs::write(&invalid_logo, b"invalid image").unwrap();
    fixture.timeline.logo_path = Some(invalid_logo.display().to_string());
    save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();
    assert!(
        render_chapter_video(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.timeline.chapter_id,
            false
        )
        .await
        .is_err()
    );
    let (status, attempts, _, error, finished_at) = fixture.latest_job("final_1080p.mp4").await;
    assert_eq!(status, "failed");
    assert_eq!(attempts, 1);
    assert!(error.unwrap().contains("FFmpeg exited"));
    assert!(finished_at.is_some());

    fixture.timeline.logo_path = None;
    save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();
    for entry in std::fs::read_dir(fixture.render_dir.join("parts")).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("seg_")
        {
            std::fs::write(path, vec![0_u8; 2048]).unwrap();
        }
    }
    assert!(
        render_chapter_video(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.timeline.chapter_id,
            false
        )
        .await
        .is_err()
    );
    let (status, attempts, _, error, finished_at) = fixture.latest_job("final_1080p.mp4").await;
    assert_eq!(status, "failed");
    assert_eq!(attempts, 1);
    assert!(error.unwrap().contains("FFmpeg exited"));
    assert!(finished_at.is_some());
    fixture.close().await;
}
