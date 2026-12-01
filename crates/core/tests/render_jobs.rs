//! Final-render job regression tests use only short videos in an isolated workspace.
use pipeline_core::Workspace;
use pipeline_core::db::{SqlitePool, connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    LogoPosition, MotionPreset, ReadingDirection, TimelineClip, TimelineDocument, TimelineSegment,
    VideoCard,
};
use pipeline_core::process_group::HideWindow;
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
            intro: VideoCard::default(),
            outro: VideoCard::default(),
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
#[ignore = "Requires FFmpeg; renders multi-clip segments and verifies completed-part caching"]
async fn multi_clip_segments_finish_after_all_clips_and_audio_are_written() {
    let mut fixture = Fixture::new().await;
    fixture.timeline.segments[0].duration_ms = 1200;
    fixture.timeline.segments[0].clips[0].duration_ms = 600;
    let mut second_clip = fixture.timeline.segments[0].clips[0].clone();
    second_clip.panel_id = "second-visual".into();
    fixture.timeline.segments[0].clips.push(second_clip);

    for preview in [false, true] {
        save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
            .await
            .unwrap();
        let output = render_chapter_video(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.timeline.chapter_id,
            preview,
        )
        .await
        .unwrap();
        assert_eq!(output.segments_rendered, 1);
        assert_eq!(output.segments_reused_from_cache, 0);
        let (status, attempts, output_ref, error, finished_at) =
            fixture.latest_job("part_0001").await;
        assert_eq!(status, "succeeded");
        assert_eq!(attempts, 1);
        assert!(error.is_none());
        assert!(finished_at.is_some());
        let part_path = PathBuf::from(output_ref.unwrap());
        assert!(part_path.starts_with(fixture.render_dir.join("parts")));
        assert!(std::fs::metadata(part_path).unwrap().len() > 1024);
        assert!(std::fs::metadata(&output.output_abs_path).unwrap().len() > 1024);

        let cached = render_chapter_video(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.timeline.chapter_id,
            preview,
        )
        .await
        .unwrap();
        assert_eq!(cached.segments_rendered, 0);
        assert_eq!(cached.segments_reused_from_cache, 1);
    }
    fixture.close().await;
}

#[tokio::test]
#[ignore = "Requires FFmpeg; verifies clip-local subtitle timing, logo pixels and stream-copy assembly"]
async fn decorations_are_encoded_once_with_correct_times_for_static_zoom_and_scroll() {
    let mut fixture = Fixture::new().await;
    let logo = fixture.ws.root().join("logo.png");
    image::RgbaImage::from_pixel(80, 40, image::Rgba([255, 0, 0, 255]))
        .save(&logo)
        .unwrap();
    fixture.timeline.logo_path = Some(logo.display().to_string());
    fixture.timeline.logo_opacity = 1.0;
    fixture.timeline.burn_subtitles = true;
    fixture.timeline.segments[0].duration_ms = 1200;
    fixture.timeline.segments[0].clips[0].duration_ms = 600;
    let second = fixture.timeline.segments[0].clips[0].clone();
    fixture.timeline.segments[0].clips.push(second);
    let (ffmpeg, ffprobe) = pipeline_core::render::resolve_ffmpeg_binaries();
    let ffmpeg = ffmpeg.unwrap();
    let ffprobe = ffprobe.unwrap();
    for motion in [
        MotionPreset::Static,
        MotionPreset::ZoomIn,
        MotionPreset::ScrollDown,
    ] {
        for clip in &mut fixture.timeline.segments[0].clips {
            clip.motion = motion;
        }
        let image_path = PathBuf::from(&fixture.timeline.segments[0].clips[0].image_abs_path);
        if motion == MotionPreset::ScrollDown {
            image::RgbImage::from_pixel(128, 1000, image::Rgb([40, 80, 140]))
                .save(image_path)
                .unwrap();
        }
        save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
            .await
            .unwrap();
        let output = render_chapter_video(
            &fixture.pool,
            &fixture.ws,
            &fixture.engine,
            &fixture.timeline.chapter_id,
            false,
        )
        .await
        .unwrap();
        let (file, timing) = if motion == MotionPreset::Static {
            (
                "frames/seg_0001_static.srt",
                "00:00:00,000 --> 00:00:01,200",
            )
        } else {
            (
                "frames/seg_0001_clip_01.srt",
                "00:00:00,000 --> 00:00:00,600",
            )
        };
        let subtitle = std::fs::read_to_string(fixture.render_dir.join(file)).unwrap();
        assert!(subtitle.contains(timing), "{subtitle}");
        let decoded = std::process::Command::new(&ffmpeg)
            .hide_window()
            .args([
                "-v",
                "error",
                "-ss",
                "0.2",
                "-i",
                &output.output_abs_path,
                "-frames:v",
                "1",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        let pixel = (40 * 320 + 160) * 3;
        assert!(
            decoded.stdout[pixel] > 180
                && decoded.stdout[pixel + 1] < 80
                && decoded.stdout[pixel + 2] < 80,
            "logo missing for {motion:?}"
        );
        let part = fixture.latest_job("part_0001").await.2.unwrap();
        let hashes = |path: &str| {
            let result = std::process::Command::new(&ffprobe)
                .hide_window()
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_packets",
                    "-show_data_hash",
                    "sha256",
                    "-show_entries",
                    "packet=data_hash",
                    "-of",
                    "json",
                    path,
                ])
                .output()
                .unwrap();
            assert!(result.status.success());
            let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            value["packets"].clone()
        };
        assert_eq!(
            hashes(&part),
            hashes(&output.output_abs_path),
            "final assembly must preserve encoded video packets"
        );
    }
    fixture.close().await;
}

#[tokio::test]
#[ignore = "Requires FFmpeg; checks audio mux failures and retry of only unfinished parts"]
async fn segment_mux_failures_are_recorded_and_finished_parts_survive_retry() {
    let mut fixture = Fixture::new().await;
    let invalid_audio = fixture.ws.root().join("invalid-audio.wav");
    std::fs::write(&invalid_audio, b"invalid audio").unwrap();
    sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text, audio_file) VALUES ('second-segment', ?, 1, 'Second segment.', 'invalid-audio.wav')")
        .bind(&fixture.timeline.chapter_id).execute(&fixture.pool).await.unwrap();
    let mut second_segment = fixture.timeline.segments[0].clone();
    second_segment.segment_id = "second-segment".into();
    second_segment.idx = 1;
    second_segment.text = "Second segment.".into();
    second_segment.audio_abs_path = Some(invalid_audio.display().to_string());
    fixture.timeline.segments.push(second_segment);
    save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();

    let failure = render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap_err();
    assert!(failure.to_string().contains("FFmpeg exited"));
    let (status, _, output_ref, error, finished_at) = fixture.latest_job("part_0002").await;
    assert_eq!(status, "failed");
    assert!(output_ref.is_none());
    assert!(error.unwrap().contains("FFmpeg exited"));
    assert!(finished_at.is_some());
    assert_eq!(fixture.latest_job("part_0001").await.0, "succeeded");

    fixture.timeline.segments[1].audio_abs_path = None;
    sqlx::query("UPDATE script_segments SET audio_file = NULL WHERE id = 'second-segment'")
        .execute(&fixture.pool)
        .await
        .unwrap();
    save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();
    let output = render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap();
    assert_eq!(output.segments_rendered, 1);
    assert_eq!(output.segments_reused_from_cache, 1);
    assert_eq!(fixture.latest_job("part_0002").await.0, "succeeded");
    fixture.close().await;
}

#[tokio::test]
#[ignore = "Requires FFmpeg; tests failed final concatenation and postprocessing locally"]
async fn failed_segment_decorations_and_final_concat_are_saved_as_failed() {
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
    let (status, attempts, _, error, finished_at) = fixture.latest_job("part_0001").await;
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

#[tokio::test]
#[ignore = "Requires FFmpeg; tests intro & outro cards end-to-end with caching and shifted subtitles"]
async fn renders_intro_and_outro_cards_with_cached_parts_and_shifted_srt() {
    let mut fixture = Fixture::new().await;
    let intro_img = fixture.ws.root().join("intro.png");
    let outro_img = fixture.ws.root().join("outro.png");
    image::RgbImage::from_pixel(128, 96, image::Rgb([180, 60, 60]))
        .save(&intro_img)
        .unwrap();
    image::RgbImage::from_pixel(128, 96, image::Rgb([60, 160, 80]))
        .save(&outro_img)
        .unwrap();

    fixture.timeline.burn_subtitles = true;
    fixture.timeline.intro = VideoCard {
        enabled: true,
        text: String::new(),
        image_path: Some(intro_img.display().to_string()),
        pause_ms: 1200,
    };
    fixture.timeline.outro = VideoCard {
        enabled: true,
        text: String::new(),
        image_path: Some(outro_img.display().to_string()),
        pause_ms: 1200,
    };
    save_chapter_timeline(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();

    let first = render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap();
    assert_eq!(first.segments_rendered, 3);
    assert_eq!(first.segments_reused_from_cache, 0);
    assert_eq!(first.total_duration_ms, 3400);
    assert_eq!(fixture.latest_job("part_intro").await.0, "succeeded");
    assert_eq!(fixture.latest_job("part_0001").await.0, "succeeded");
    assert_eq!(fixture.latest_job("part_outro").await.0, "succeeded");

    let srt = std::fs::read_to_string(&first.srt_abs_path).unwrap();
    assert!(srt.contains("00:00:01,200 --> 00:00:02,200"), "srt:\n{srt}");
    assert!(srt.contains("Render fixture."), "srt:\n{srt}");

    let probe = ffprobe_duration_secs(&PathBuf::from(&first.output_abs_path));
    assert!(
        probe >= 3.1 && probe <= 3.8,
        "expected ~3.4s final video with intro+story+outro, got {probe}"
    );

    let second = render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap();
    assert_eq!(second.segments_rendered, 0);
    assert_eq!(second.segments_reused_from_cache, 3);

    // Changing only the intro image file bytes invalidates only the intro part.
    image::RgbImage::from_pixel(128, 96, image::Rgb([220, 200, 40]))
        .save(&intro_img)
        .unwrap();
    let third = render_chapter_video(
        &fixture.pool,
        &fixture.ws,
        &fixture.engine,
        &fixture.timeline.chapter_id,
        false,
    )
    .await
    .unwrap();
    assert_eq!(third.segments_rendered, 1);
    assert_eq!(third.segments_reused_from_cache, 2);
    pipeline_core::timeline::validate_timeline_sources(&fixture.pool, &fixture.ws, &fixture.timeline)
        .await
        .unwrap();
    fixture.close().await;
}

fn ffprobe_duration_secs(video: &std::path::Path) -> f64 {
    let (_, ffprobe) = pipeline_core::render::resolve_ffmpeg_binaries();
    let bin = ffprobe.unwrap_or_else(|| PathBuf::from("ffprobe"));
    let out = std::process::Command::new(bin)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            &video.display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "ffprobe failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}
