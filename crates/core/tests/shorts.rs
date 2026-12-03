use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::AiShortClipProposal;
use pipeline_core::db::{connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{
    LogoPosition, MotionPreset, ReadingDirection, ShortAspect, ShortCutMode, ShortsSettings,
    TimelineClip, TimelineDocument, TimelineSegment, VideoCard,
};
use pipeline_core::process_group::HideWindow;
use pipeline_core::project::validate_shorts_settings;
use pipeline_core::render::{render_chapter_video, resolve_ffmpeg_binaries};
use pipeline_core::shorts::{
    build_heuristic_shorts, build_short_ass_content, escape_ass_text, normalize_ai_proposals,
    plan_chapter_shorts, render_chapter_shorts, save_chapter_shorts_plan,
};
use pipeline_core::timeline::save_chapter_timeline;
use std::path::Path;
use std::time::Duration;

fn make_seg(idx: i64, text: &str, duration_ms: u64, img: &str) -> TimelineSegment {
    TimelineSegment {
        segment_id: format!("seg-{idx}"),
        idx,
        text: text.to_string(),
        audio_abs_path: None,
        duration_ms,
        pause_ms: 0,
        motion: MotionPreset::Static,
        clips: vec![TimelineClip {
            panel_id: format!("panel-{idx}"),
            image_abs_path: img.to_string(),
            bbox: None,
            duration_ms,
            motion: MotionPreset::Static,
        }],
    }
}

fn sample_timeline(chapter_id: &str, segs: Vec<TimelineSegment>) -> TimelineDocument {
    TimelineDocument {
        chapter_id: chapter_id.to_string(),
        fps: 24,
        width: 1280,
        height: 720,
        bgm_path: None,
        bgm_volume: 0.12,
        burn_subtitles: true,
        logo_path: None,
        logo_position: LogoPosition::TopRight,
        logo_opacity: 0.85,
        intro: VideoCard::default(),
        outro: VideoCard::default(),
        segments: segs,
    }
}

#[test]
fn shorts_settings_defaults_validation_and_placeholders() {
    let defaults = ShortsSettings::default();
    assert!(!defaults.auto_generate);
    assert_eq!(defaults.aspect, ShortAspect::Vertical9x16);
    assert_eq!(defaults.mode, ShortCutMode::Sequential);
    assert_eq!(defaults.target_duration_sec, 55);
    assert!(validate_shorts_settings(&defaults).is_ok());

    assert_eq!(
        serde_json::to_value(ShortAspect::Vertical9x16).unwrap(),
        serde_json::json!("vertical9x16")
    );
    assert_eq!(
        serde_json::to_value(ShortAspect::Horizontal16x9).unwrap(),
        serde_json::json!("horizontal16x9")
    );

    let mut invalid = defaults.clone();
    invalid.min_duration_sec = 50;
    invalid.max_duration_sec = 40;
    assert!(validate_shorts_settings(&invalid).is_err());

    let card = VideoCard {
        enabled: true,
        text: "  {series} C{chapter} - Phần {part}/{total}: {hook}  ".into(),
        image_path: None,
        pause_ms: 500,
    };
    assert_eq!(
        card.expanded_short_text("Đại Quản Gia", "557", 2, 4, "Cú lật kèo"),
        "Đại Quản Gia C557 - Phần 2/4: Cú lật kèo"
    );
}

#[test]
fn heuristic_sequential_cuts_cleanly_at_cliffhangers_and_covers_all_segments() {
    let segs = vec![
        make_seg(0, "Mọi người đều nghĩ hắn chỉ là tên phế vật vô dụng và", 15_000, "p1.png"),
        make_seg(1, "không ngờ ngay lúc đó thanh kiếm cổ bất ngờ phát sáng?", 15_000, "p1.png"),
        make_seg(2, "Cả đại điện chấn động kinh hoàng trước sức mạnh ẩn giấu.", 15_000, "p2.png"),
        make_seg(3, "Hắn bước lên một bước, ánh mắt lạnh băng nhìn thẳng trưởng lão,", 15_000, "p2.png"),
        make_seg(4, "hóa ra thân phận thật sự của hắn lại là Ma Tôn chuyển thế!", 15_000, "p3.png"),
        make_seg(5, "Chương sau trận chiến sinh tử sẽ chính thức bùng nổ.", 15_000, "p3.png"),
    ];
    let tl = sample_timeline("ch1", segs);
    let settings = ShortsSettings {
        mode: ShortCutMode::Sequential,
        min_duration_sec: 25,
        target_duration_sec: 30,
        max_duration_sec: 45,
        ..Default::default()
    };
    let clips = build_heuristic_shorts(&tl, "Test Series", "10", &settings);
    assert!(clips.len() >= 2);
    assert_eq!(clips.first().unwrap().start_segment_idx, 0);
    assert_eq!(clips.last().unwrap().end_segment_idx, tl.segments.len() - 1);
    for pair in clips.windows(2) {
        assert_eq!(pair[0].end_segment_idx + 1, pair[1].start_segment_idx);
    }
    // Should prefer cutting at cliffhanger segment 1 ("...phát sáng?") rather than mid-sentence segment 0 ("...và")
    assert_eq!(clips[0].end_segment_idx, 1);
}

#[test]
fn heuristic_highlights_picks_non_overlapping_dramatic_arcs() {
    let segs = vec![
        make_seg(0, "Buổi sáng yên bình trôi qua trong sân viện.", 15_000, "p1.png"),
        make_seg(1, "Bất ngờ kẻ phản bội lộ diện và ra tay tập kích!", 18_000, "p2.png"),
        make_seg(2, "Không ngờ hắn lại phản kích lật kèo ngoạn mục?", 18_000, "p2.png"),
        make_seg(3, "Mọi người thu dọn đồ đạc rồi đi bộ về làng.", 15_000, "p3.png"),
        make_seg(4, "Đêm khuya tiếng bước chân vang lên ngoài cửa.", 15_000, "p4.png"),
        make_seg(5, "Sốc toàn tập khi bí mật kinh hoàng năm xưa được hé lộ!", 20_000, "p5.png"),
        make_seg(6, "Khoan đã, tại sao hắn lại biết mật mã này?", 16_000, "p5.png"),
    ];
    let tl = sample_timeline("ch1", segs);
    let settings = ShortsSettings {
        mode: ShortCutMode::Highlights,
        min_duration_sec: 25,
        target_duration_sec: 35,
        max_duration_sec: 45,
        max_highlights: 2,
        ..Default::default()
    };
    let clips = build_heuristic_shorts(&tl, "Highlight Series", "1", &settings);
    assert_eq!(clips.len(), 2);
    assert!(clips[0].end_segment_idx < clips[1].start_segment_idx);
    // Highlight 1 should cover the betrayal/counterattack arc (1..=2)
    assert!(clips.iter().any(|c| c.start_segment_idx <= 1 && c.end_segment_idx >= 2));
}

#[test]
fn ai_proposals_are_validated_and_repaired() {
    let segs: Vec<TimelineSegment> = (0..6)
        .map(|i| make_seg(i, &format!("Đoạn số {i} cực kỳ kịch tính!"), 15_000, "p1.png"))
        .collect();
    let tl = sample_timeline("ch1", segs);
    let settings = ShortsSettings {
        mode: ShortCutMode::Sequential,
        min_duration_sec: 20,
        target_duration_sec: 30,
        max_duration_sec: 45,
        ..Default::default()
    };
    // Intentionally overlapping / out-of-bounds / uncleaned proposals
    let bad_proposals = vec![
        AiShortClipProposal {
            start_segment_idx: 1, // gap at 0
            end_segment_idx: 3,
            hook_title: "<b>Hook</b> #sốc cực mạnh".into(),
            caption: "".into(),
            cut_reason: "".into(),
        },
        AiShortClipProposal {
            start_segment_idx: 2, // overlaps previous
            end_segment_idx: 99,  // exceeds max_idx
            hook_title: "Phần kết cực đỉnh".into(),
            caption: "Caption riêng".into(),
            cut_reason: "Cliffhanger".into(),
        },
    ];
    let repaired = normalize_ai_proposals(bad_proposals, &tl, "Truyện A", "5", &settings);
    assert_eq!(repaired.first().unwrap().start_segment_idx, 0);
    assert_eq!(repaired.last().unwrap().end_segment_idx, 5);
    for pair in repaired.windows(2) {
        assert_eq!(pair[0].end_segment_idx + 1, pair[1].start_segment_idx);
    }
    assert!(!repaired[0].hook_title.contains('<'));
    assert!(!repaired[0].hook_title.contains('#'));
}

#[test]
fn ass_output_escapes_special_chars_and_uses_safe_margins() {
    let segs = vec![make_seg(0, "Cú sốc {bất ngờ}\\lớn\nnhất chương!", 2500, "p1.png")];
    let (ass, timings) = build_short_ass_content(
        ShortAspect::Vertical9x16,
        1080,
        1920,
        &segs,
        1000,
        2500,
        Some("PHẦN 1/2"),
        Some("Cú {hook} cực căng!"),
        true,
    );
    assert!(!timings.is_empty());
    assert!(ass.contains("PlayResX: 1080"));
    assert!(ass.contains("PlayResY: 1920"));
    assert!(ass.contains(",350,1")); // Bottom safe MarginV=350 for 9:16
    assert!(ass.contains("\\{hook\\}"));
    assert!(ass.contains("\\{bất ngờ\\}\\\\lớn\\Nnhất chương!"));
    assert_eq!(escape_ass_text("a{b}\\c\nd"), "a\\{b\\}\\\\c\\Nd");
}

fn probe_video_stream(ffprobe: &Path, path: &Path) -> (u32, u32, bool, f64) {
    let out = std::process::Command::new(ffprobe)
        .hide_window()
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,width,height:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let streams = json["streams"].as_array().unwrap();
    let v = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
    let has_audio = streams.iter().any(|s| s["codec_type"] == "audio");
    let dur: f64 = json["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    (
        v["width"].as_u64().unwrap() as u32,
        v["height"].as_u64().unwrap() as u32,
        has_audio,
        dur,
    )
}

#[tokio::test]
#[ignore = "Requires FFmpeg; renders vertical 9:16 and horizontal 16:9 Shorts and verifies caching"]
async fn live_ffmpeg_renders_vertical_9x16_and_horizontal_16x9_shorts_with_custom_cards_and_cache() {
    let Some((_, Some(ffprobe))) = Some(resolve_ffmpeg_binaries()).filter(|(f, _)| f.is_some()) else {
        panic!("FFmpeg / ffprobe not found");
    };
    let root = std::env::temp_dir().join(format!("shorts-live-{}", uuid::Uuid::new_v4()));
    let ws = Workspace::new(&root);
    ws.ensure_initialized().unwrap();
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let series = create_series(&pool, "Shorts Test", "vi", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    let chapter = upsert_chapter(&pool, &series.id, "9", "").await.unwrap();

    let img1_rel = "p1.png";
    let img1 = root.join(img1_rel);
    let img2 = root.join("p2.png");
    let card_img = root.join("short_card.png");
    image::RgbImage::from_pixel(320, 480, image::Rgb([40, 100, 180]))
        .save(&img1)
        .unwrap();
    image::RgbImage::from_pixel(320, 480, image::Rgb([180, 60, 60]))
        .save(&img2)
        .unwrap();
    image::RgbImage::from_pixel(320, 320, image::Rgb([30, 150, 90]))
        .save(&card_img)
        .unwrap();

    sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page-1', ?, 0, ?, 'h1', 320, 480)")
        .bind(&chapter.id)
        .bind(img1_rel)
        .execute(&pool)
        .await
        .unwrap();

    let seg_texts = [
        (0i64, "Đoạn kịch tính số 1!", img1.display().to_string()),
        (1i64, "Cú lật kèo bất ngờ?", img1.display().to_string()),
        (2i64, "Hắn rút kiếm phản công!", img2.display().to_string()),
        (3i64, "Kết thúc mở đầy hồi hộp.", img2.display().to_string()),
    ];
    for (idx, text, _) in &seg_texts {
        sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text) VALUES (?, ?, ?, ?)")
            .bind(format!("seg-{idx}"))
            .bind(&chapter.id)
            .bind(idx)
            .bind(text)
            .execute(&pool)
            .await
            .unwrap();
    }

    let timeline = TimelineDocument {
        chapter_id: chapter.id.clone(),
        fps: 24,
        width: 640,
        height: 360,
        bgm_path: None,
        bgm_volume: 0.12,
        burn_subtitles: true,
        logo_path: None,
        logo_position: LogoPosition::TopRight,
        logo_opacity: 0.85,
        intro: VideoCard {
            enabled: true,
            text: String::new(),
            image_path: Some(card_img.display().to_string()),
            pause_ms: 2000,
        },
        outro: VideoCard::default(),
        segments: seg_texts
            .iter()
            .map(|(idx, text, img)| make_seg(*idx, text, 1200, img))
            .collect(),
    };
    save_chapter_timeline(&pool, &ws, &timeline).await.unwrap();

    let engine = JobEngine::new(pool.clone(), ResourceLimits::default());

    // 1. Render Vertical 9:16 Shorts with independent Short intro & outro (different pause duration from main intro)
    let short_settings = ShortsSettings {
        auto_generate: true,
        aspect: ShortAspect::Vertical9x16,
        mode: ShortCutMode::Sequential,
        min_duration_sec: 10,
        target_duration_sec: 10,
        max_duration_sec: 15,
        use_ai_cuts: false,
        show_hook_banner: true,
        show_part_badge: true,
        burn_subtitles: true,
        intro: VideoCard {
            enabled: true,
            text: String::new(),
            image_path: Some(card_img.display().to_string()),
            pause_ms: 1000, // 1s Short intro (different from main video's 2s intro)
        },
        outro: VideoCard {
            enabled: true,
            text: String::new(),
            image_path: Some(card_img.display().to_string()),
            pause_ms: 1000,
        },
        ..Default::default()
    };

    let mut plan = plan_chapter_shorts(
        &pool,
        &ws,
        &engine,
        &chapter.id,
        Some(short_settings.clone()),
        false,
    )
    .await
    .unwrap();
    // Force 2 clips: [0..=1] (2.4s body) and [2..=3] (2.4s body)
    plan.clips = vec![
        pipeline_core::models::ShortClipSpec {
            id: "short_01".into(),
            index: 1,
            enabled: true,
            hook_title: "Hook 1".into(),
            caption: "Cap 1".into(),
            cut_reason: "Cliff".into(),
            start_segment_idx: 0,
            end_segment_idx: 1,
            body_duration_ms: 2400,
            intro_override: None,
            outro_override: None,
            output_abs_path: None,
            srt_abs_path: None,
            rendered_duration_ms: None,
            rendered_at: None,
        },
        pipeline_core::models::ShortClipSpec {
            id: "short_02".into(),
            index: 2,
            enabled: true,
            hook_title: "Hook 2".into(),
            caption: "Cap 2".into(),
            cut_reason: "End".into(),
            start_segment_idx: 2,
            end_segment_idx: 3,
            body_duration_ms: 2400,
            intro_override: None,
            outro_override: None,
            output_abs_path: None,
            srt_abs_path: None,
            rendered_duration_ms: None,
            rendered_at: None,
        },
    ];
    let mut plan = save_chapter_shorts_plan(&pool, &ws, &plan).await.unwrap();

    let res1 = tokio::time::timeout(
        Duration::from_secs(45),
        render_chapter_shorts(&pool, &ws, &engine, &chapter.id, None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(res1.rendered_count, 2);
    assert_eq!(res1.reused_count, 0);
    for clip in &res1.clips {
        let mp4 = Path::new(clip.output_abs_path.as_ref().unwrap());
        let srt = Path::new(clip.srt_abs_path.as_ref().unwrap());
        assert!(mp4.is_file());
        assert!(srt.is_file());
        let (w, h, has_audio, dur) = probe_video_stream(&ffprobe, mp4);
        assert_eq!((w, h), (1080, 1920));
        assert!(has_audio);
        // 1.0s Short intro + 2.4s body + 1.0s Short outro = 4.4s
        assert!((dur - 4.4).abs() < 0.8, "unexpected short duration: {dur}");
    }

    // 2. Second render with no changes -> 100% cache reuse
    let res2 = render_chapter_shorts(&pool, &ws, &engine, &chapter.id, None)
        .await
        .unwrap();
    assert_eq!(res2.rendered_count, 0);
    assert_eq!(res2.reused_count, 2);

    // 3. Edit only clip 1 hook_title -> only 1 re-rendered, 1 reused
    plan.clips[0].hook_title = "Hook 1 mới toanh".into();
    save_chapter_shorts_plan(&pool, &ws, &plan).await.unwrap();
    let res3 = render_chapter_shorts(&pool, &ws, &engine, &chapter.id, None)
        .await
        .unwrap();
    assert_eq!(res3.rendered_count, 1);
    assert_eq!(res3.reused_count, 1);

    // 4. Test Horizontal 16:9 stream-copy fast path after main video render
    let mut main_tl = timeline.clone();
    main_tl.intro = VideoCard::default();
    save_chapter_timeline(&pool, &ws, &main_tl).await.unwrap();
    render_chapter_video(&pool, &ws, &engine, &chapter.id, false)
        .await
        .unwrap();

    plan.settings.aspect = ShortAspect::Horizontal16x9;
    plan.settings.show_hook_banner = false;
    plan.settings.show_part_badge = false;
    plan.settings.intro = VideoCard::default();
    plan.settings.outro = VideoCard::default();
    save_chapter_shorts_plan(&pool, &ws, &plan).await.unwrap();
    let res_16_9 = render_chapter_shorts(&pool, &ws, &engine, &chapter.id, None)
        .await
        .unwrap();
    assert_eq!(res_16_9.rendered_count, 2);
    for clip in &res_16_9.clips {
        let mp4 = Path::new(clip.output_abs_path.as_ref().unwrap());
        let (w, h, has_audio, dur) = probe_video_stream(&ffprobe, mp4);
        assert_eq!((w, h), (640, 360));
        assert!(has_audio);
        assert!((dur - 2.4).abs() < 0.8, "unexpected 16:9 duration: {dur}");
    }

    pool.close().await;
    for _ in 0..5 {
        if std::fs::remove_dir_all(&root).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
