//! Project/audio regression tests: isolated SQLite/workspaces, no paid provider requests.
use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{RunMode, run_generate_script_confirmed};
use pipeline_core::ai::prompts::load_prompt;
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::*;
use pipeline_core::project::*;
use pipeline_core::tts::{delivery_config, openai_speech_body, pronunciation_text, tts_cache_key};

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
    chapter: Chapter,
}
impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("project-audio-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(
            &pool,
            "Test series",
            "ko",
            ReadingDirection::Rtl,
            "Giữ nhịp kể",
        )
        .await
        .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "1", "").await.unwrap();
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page', ?, 0, 'page.png', 'hash', 800, 1200)")
            .bind(&chapter.id).execute(&pool).await.unwrap();
        for (idx, id) in ["silent-start", "talk", "sfx", "silent-end"]
            .into_iter()
            .enumerate()
        {
            sqlx::query("INSERT INTO panels (id, page_id, idx, bbox_json) VALUES (?, 'page', ?, '{\"x\":0,\"y\":0,\"w\":800,\"h\":300}')")
                .bind(id).bind(idx as i64).execute(&pool).await.unwrap();
        }
        Self {
            pool,
            ws,
            series,
            chapter,
        }
    }
    async fn dialogues(&self) -> CharacterRecord {
        let character = upsert_character(
            &self.pool,
            None,
            &self.series.id,
            "Sung Jin-Woo",
            &["Jin".into()],
            "Thợ săn",
            &[],
        )
        .await
        .unwrap();
        let profile = CharacterProfile {
            vietnamese_name: "Sung Jin Woo".into(),
            pronunciation: "Xung Chin U".into(),
            voice: Some(CharacterVoice {
                backend: Some(TtsBackend::Local),
                voice: "vi-VN-HoaiMyNeural".into(),
                speed: 1.0,
                pitch: 2.0,
            }),
            ..Default::default()
        };
        save_character_profile(&self.pool, &character.id, &profile)
            .await
            .unwrap();
        let dialogues = vec![
            SceneDialogue {
                region_id: None,
                speaker: Some("Jin".into()),
                text_original: "first".into(),
                text_vi: "Sung Jin-Woo xuất hiện.".into(),
                emotion: "hồi hộp".into(),
                text_kind: "dialogue".into(),
            },
            SceneDialogue {
                region_id: None,
                speaker: Some(character.id.clone()),
                text_original: "second".into(),
                text_vi: "Ta đã trở lại!".into(),
                emotion: "giận".into(),
                text_kind: "dialogue".into(),
            },
        ];
        apply_vision_dialogues(
            &self.pool,
            &[VisionPanelDialogues {
                page_id: "page".into(),
                panel_id: Some("talk".into()),
                dialogues,
            }],
        )
        .await
        .unwrap();
        apply_vision_dialogues(
            &self.pool,
            &[VisionPanelDialogues {
                page_id: "page".into(),
                panel_id: Some("sfx".into()),
                dialogues: vec![SceneDialogue {
                    region_id: None,
                    speaker: None,
                    text_original: "boom".into(),
                    text_vi: "Ầm!".into(),
                    emotion: "".into(),
                    text_kind: "sfx".into(),
                }],
            }],
        )
        .await
        .unwrap();
        character
    }
    async fn generate(&self, confirm: bool) -> anyhow::Result<Vec<ScriptSegmentRecord>> {
        let engine = JobEngine::new(self.pool.clone(), ResourceLimits::default());
        run_generate_script_confirmed(
            &self.pool,
            &self.ws,
            &engine,
            &self.chapter.id,
            5.0,
            RunMode::MissingOnly,
            confirm,
        )
        .await
    }
    async fn close(self) {
        self.pool.close().await;
        assert_eq!(
            self.ws.root().parent(),
            Some(std::env::temp_dir().as_path())
        );
        // Windows may release SQLite WAL file handles shortly after pool.close resolves.
        for _ in 0..5 {
            if std::fs::remove_dir_all(self.ws.root()).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn settings_roundtrip_inheritance_and_validation_preserve_existing_content() {
    let f = Fixture::new().await;
    assert_eq!(f.series.audio_mode, AudioMode::Narration);
    assert_eq!(f.chapter.audio_mode, None);
    assert_eq!(f.series.project_settings.emotion_level, 3);
    let config = ProjectSettings {
        genre: "Tu tiên".into(),
        plot_summary: "Đi tìm chân tướng".into(),
        ..Default::default()
    };
    let saved = save_project(
        &f.pool,
        &f.series.id,
        "Tên mới",
        "zh",
        ReadingDirection::Ltr,
        "Cổ trang",
        AudioMode::Dubbing,
        &config,
    )
    .await
    .unwrap();
    assert_eq!(saved.slug, f.series.slug);
    assert_eq!(saved.name, "Tên mới");
    assert_eq!(saved.project_settings.genre, "Tu tiên");
    assert_eq!(saved.audio_mode, AudioMode::Dubbing);
    assert_eq!(
        get_series_by_slug(&f.pool, &f.series.slug)
            .await
            .unwrap()
            .unwrap()
            .project_settings
            .plot_summary,
        "Đi tìm chân tướng"
    );
    let chapter = set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Narration))
        .await
        .unwrap();
    assert_eq!(chapter.audio_mode, Some(AudioMode::Narration));
    assert_eq!(
        set_chapter_audio_mode(&f.pool, &f.chapter.id, None)
            .await
            .unwrap()
            .audio_mode,
        None
    );
    let mut invalid = config.clone();
    invalid.tts.speed = f32::NAN;
    assert!(
        save_project(
            &f.pool,
            &f.series.id,
            "Lost",
            "en",
            ReadingDirection::Ltr,
            "",
            AudioMode::Narration,
            &invalid
        )
        .await
        .is_err()
    );
    assert_eq!(
        get_series_by_id(&f.pool, &f.series.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Tên mới"
    );
    f.close().await;
}

#[tokio::test]
async fn dubbing_needs_no_ai_key_and_keeps_every_frame_while_excluding_sfx() {
    let f = Fixture::new().await;
    let character = f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let rows = f.generate(false).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r.speaker_id.as_ref() == Some(&character.id))
    );
    assert_eq!(rows[0].emotion, "hồi hộp");
    assert_eq!(rows[1].text, "Ta đã trở lại!");
    let frames = rows
        .iter()
        .flat_map(|r| r.panel_ids.clone())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(frames.len(), 4);
    let order = ["silent-start", "talk", "sfx", "silent-end"];
    let positions = rows
        .iter()
        .flat_map(|r| r.panel_ids.iter())
        .map(|id| order.iter().position(|p| p == id).unwrap())
        .collect::<Vec<_>>();
    assert!(
        positions.windows(2).all(|p| p[0] <= p[1]),
        "silent frames must never make the video jump back before remaining dialogue"
    );
    let calls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_calls")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
    let repeated = f.generate(false).await.unwrap();
    assert_eq!(
        rows.iter().map(|r| &r.id).collect::<Vec<_>>(),
        repeated.iter().map(|r| &r.id).collect::<Vec<_>>()
    );
    f.close().await;
}

#[tokio::test]
async fn same_panel_regeneration_preserves_one_edited_line_and_updates_the_other() {
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let before = f.generate(false).await.unwrap();
    update_script_segment(&f.pool, &before[0].id, "Lời sửa tay", None, "edited")
        .await
        .unwrap();
    sqlx::query("UPDATE text_regions SET translation = 'Câu dịch mới' WHERE id = ?")
        .bind(before[1].source_region_id.as_ref().unwrap())
        .execute(&f.pool)
        .await
        .unwrap();
    let after = f.generate(false).await.unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].id, before[0].id);
    assert_eq!(after[0].text, "Lời sửa tay");
    assert_eq!(after[1].text, "Câu dịch mới");
    assert_eq!(after.iter().map(|s| s.idx).collect::<Vec<_>>(), vec![0, 1]);
    f.close().await;
}

#[tokio::test]
async fn mode_switch_requires_confirmation_and_retains_translations() {
    let f = Fixture::new().await;
    f.dialogues().await;
    replace_script_segments_for_panels(
        &f.pool,
        &f.chapter.id,
        &["talk".into()],
        &["talk".into()],
        &[("Lời kể".into(), vec!["talk".into()], "old".into())],
    )
    .await
    .unwrap();
    let old = list_script_segments(&f.pool, &f.chapter.id).await.unwrap();
    update_script_segment(&f.pool, &old[0].id, "Review sửa tay", None, "edited")
        .await
        .unwrap();
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let err = f.generate(false).await.unwrap_err().to_string();
    assert!(err.contains("xác nhận"));
    assert_eq!(
        list_script_segments(&f.pool, &f.chapter.id).await.unwrap()[0].text,
        "Review sửa tay"
    );
    let translations = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let new = f.generate(true).await.unwrap();
    assert_eq!(new.len(), 2);
    assert!(new.iter().all(|s| s.id != old[0].id));
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .len(),
        translations.len()
    );
    assert_eq!(
        get_chapter_by_id(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .unwrap()
            .script_audio_mode,
        AudioMode::Dubbing
    );
    f.close().await;
}

#[tokio::test]
async fn delivery_edits_validate_series_ownership_and_clear_audio() {
    let f = Fixture::new().await;
    let character = f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let segments = f.generate(false).await.unwrap();
    update_script_segment_audio(&f.pool, &segments[0].id, "old.wav", 1000)
        .await
        .unwrap();
    update_segment_delivery(
        &f.pool,
        &f.chapter.id,
        &segments[0].id,
        Some(&character.id),
        "buồn",
    )
    .await
    .unwrap();
    assert!(
        list_script_segments(&f.pool, &f.chapter.id).await.unwrap()[0]
            .audio_file
            .is_none()
    );
    let other = create_series(&f.pool, "Other", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    let stranger = upsert_character(&f.pool, None, &other.id, "Stranger", &[], "", &[])
        .await
        .unwrap();
    let region = segments[0].source_region_id.as_ref().unwrap();
    assert!(
        update_dialogue_delivery(
            &f.pool,
            &f.chapter.id,
            region,
            Some(&stranger.id),
            "giận",
            "dialogue"
        )
        .await
        .is_err()
    );
    update_dialogue_delivery(&f.pool, &f.chapter.id, region, None, "buồn", "narration")
        .await
        .unwrap();
    let edited = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let row = edited.iter().find(|r| &r.id == region).unwrap();
    assert!(
        !row.edited,
        "delivery corrections must still allow AI translation"
    );
    assert_eq!(row.speaker_id, None);
    assert_eq!(row.text_kind, "narration");
    f.close().await;
}

#[tokio::test]
async fn audio_identity_roundtrips_and_is_cleared_after_a_script_edit() {
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let rows = f.generate(false).await.unwrap();
    let cfg = TtsConfig {
        voice: "vi-VN-HoaiMyNeural".into(),
        ..Default::default()
    };
    update_script_segment_audio_metadata(
        &f.pool,
        &rows[0].id,
        "voice.wav",
        1000,
        Some("edge_tts"),
        Some(&cfg.voice),
        Some(&cfg),
    )
    .await
    .unwrap();
    let recorded = list_script_segments(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(recorded.audio_voice.as_deref(), Some("vi-VN-HoaiMyNeural"));
    assert_eq!(recorded.audio_engine.as_deref(), Some("edge_tts"));
    assert_eq!(recorded.audio_config.unwrap().voice, cfg.voice);
    let edited = update_script_segment(&f.pool, &recorded.id, "Lời khác", None, "new")
        .await
        .unwrap();
    assert!(
        edited.audio_file.is_none()
            && edited.audio_voice.is_none()
            && edited.audio_config.is_none()
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "Requires installed VieNeu model and FFmpeg; run with COMIC_WORKER_PYTHON and HF_HUB_OFFLINE=1"]
async fn live_vieneu_preset_uses_selected_voice_through_full_rust_pipeline() {
    let f = Fixture::new().await;
    let rows = replace_script_segments_for_panels(
        &f.pool,
        &f.chapter.id,
        &["talk".into()],
        &["talk".into()],
        &[(
              "Cả hai phe đều nghĩ mình nắm đằng chuôi, nhưng ván cờ này rốt cuộc là do ai sắp đặt? Giữa lúc căng thẳng tột độ, cả Trác Phàm lẫn Bách Lý Kinh Vĩ chợt giật mình nhận ra, đối phương căn bản không hề bày ra bố cục này.".into(),
            vec!["talk".into()],
            "live".into(),
        )],
    )
    .await
    .unwrap();
    let cfg = TtsConfig {
        voice: "vieneu:Trúc Ly".into(),
        speed: 1.15,
        ..Default::default()
    };
    update_segment_delivery(&f.pool, &f.chapter.id, &rows[0].id, None, "hồi hộp")
        .await
        .unwrap();
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    let result = pipeline_core::tts::synthesize_segment_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        &rows[0].id,
        &cfg,
    )
    .await
    .unwrap();
    assert_eq!(result.audio_voice.as_deref(), Some("vieneu:Trúc Ly"));
    assert_eq!(result.audio_engine.as_deref(), Some("vieneu_tts"));
    assert_eq!(result.audio_config.as_ref().unwrap().speed, 1.15);
    assert!(
        (5_000..22_000).contains(&result.duration_ms.unwrap()),
        "A 50-syllable segment must not be stretched to 37 seconds: {:?}",
        result.duration_ms
    );
    let audio = f.ws.root().join(result.audio_file.as_ref().unwrap());
    assert!(std::fs::metadata(audio).unwrap().len() > 1000);
    println!(
        "Live VieNeu preset verified offline, duration={}ms",
        result.duration_ms.unwrap()
    );
    f.close().await;
}

#[tokio::test]
async fn changing_project_pronunciation_invalidates_saved_audio() {
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let rows = f.generate(false).await.unwrap();
    update_script_segment_audio(&f.pool, &rows[0].id, "audio.wav", 1000)
        .await
        .unwrap();
    let mut settings = f.series.project_settings.clone();
    settings.pronunciations.push(Pronunciation {
        written: "Jin".into(),
        spoken: "Chin".into(),
    });
    save_project(
        &f.pool,
        &f.series.id,
        &f.series.name,
        "ko",
        ReadingDirection::Rtl,
        "",
        AudioMode::Narration,
        &settings,
    )
    .await
    .unwrap();
    assert!(
        list_script_segments(&f.pool, &f.chapter.id).await.unwrap()[0]
            .audio_file
            .is_none()
    );
    f.close().await;
}

#[test]
fn pronunciation_is_longest_match_without_cascading_or_changing_subtitle_text() {
    let original = "Sung Jin-Woo gặp Jin và Jina.";
    let rules = vec![
        Pronunciation {
            written: "Jin".into(),
            spoken: "Chin".into(),
        },
        Pronunciation {
            written: "Sung Jin-Woo".into(),
            spoken: "Xung Jin U".into(),
        },
    ];
    assert_eq!(
        pronunciation_text(original, &rules, &[]),
        "Xung Jin U gặp Chin và Jina."
    );
    assert_eq!(original, "Sung Jin-Woo gặp Jin và Jina.");
}

#[test]
fn expressive_requests_and_cache_include_every_delivery_setting() {
    let base = TtsConfig {
        backend: TtsBackend::OpenAi,
        voice: "alloy".into(),
        ..Default::default()
    };
    let emotional = delivery_config(&base, "hồi hộp", 4);
    assert!(
        openai_speech_body("Lời đọc", &emotional)["instructions"]
            .as_str()
            .unwrap()
            .contains("hồi hộp")
    );
    let legacy = TtsConfig {
        model: "tts-1".into(),
        ..emotional.clone()
    };
    assert!(
        openai_speech_body("Lời đọc", &legacy)
            .get("instructions")
            .is_none()
    );
    for changed in [
        TtsConfig {
            pitch: 1.0,
            ..base.clone()
        },
        TtsConfig {
            volume: 0.8,
            ..base.clone()
        },
        TtsConfig {
            speed: 1.151,
            ..base.clone()
        },
        emotional,
    ] {
        assert_ne!(
            tts_cache_key("Lời đọc", &base),
            tts_cache_key("Lời đọc", &changed)
        );
    }
    let sad = delivery_config(&TtsConfig::default(), "buồn", 5);
    assert!(sad.speed < TtsConfig::default().speed);
    assert!(sad.pitch < 0.0);
}

#[test]
fn shipped_prompts_include_full_vietnamese_instructions() {
    assert!(load_prompt("translate").text.contains("xưng hô"));
    assert_eq!(load_prompt("translate").version, "translate.v2");
    assert!(load_prompt("script").text.contains("Hook"));
    assert!(load_prompt("script").text.contains("emotion"));
}

#[tokio::test]
async fn ai_story_filter_keeps_sources_and_excludes_intro_from_dialogue_and_video() {
    use pipeline_core::story::*;
    use pipeline_core::timeline::build_chapter_timeline;
    let f = Fixture::new().await;
    f.dialogues().await;
    let banner = VisualDecision {
        visual_id: "silent-start".into(),
        page_id: "page".into(),
        panel_id: Some("silent-start".into()),
        excluded: true,
        manual: false,
        reason: "Banner nhóm dịch".into(),
    };
    assert!(
        save_visual_decisions(&f.pool, &f.chapter.id, std::slice::from_ref(&banner))
            .await
            .unwrap()
    );
    let revision = get_chapter_by_id(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .unwrap()
        .story_revision;
    assert!(
        !save_visual_decisions(&f.pool, &f.chapter.id, &[banner])
            .await
            .unwrap(),
        "cached decisions must not invalidate a fresh script again"
    );
    assert_eq!(
        get_chapter_by_id(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .unwrap()
            .story_revision,
        revision
    );
    assert_eq!(
        list_chapter_panels(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .len(),
        4,
        "source panels stay available for preview"
    );
    let selected = load_story_material(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    assert_eq!(selected.panels.len(), 3);
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let script = f.generate(false).await.unwrap();
    assert!(
        script
            .iter()
            .all(|s| !s.panel_ids.contains(&"silent-start".into()))
    );
    let timeline = build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    assert!(
        timeline
            .segments
            .iter()
            .flat_map(|s| &s.clips)
            .all(|c| c.panel_id != "silent-start")
    );
    f.close().await;
}

#[tokio::test]
async fn a_page_with_every_panel_excluded_never_falls_back_to_its_full_image() {
    use pipeline_core::story::*;
    let f = Fixture::new().await;
    let decisions = list_chapter_panels(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .into_iter()
        .map(|panel| VisualDecision {
            visual_id: panel.id.clone(),
            page_id: panel.page_id,
            panel_id: Some(panel.id),
            excluded: true,
            manual: false,
            reason: "Trang credit".into(),
        })
        .collect::<Vec<_>>();
    save_visual_decisions(&f.pool, &f.chapter.id, &decisions)
        .await
        .unwrap();
    let selected = load_story_material(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    assert!(selected.pages.is_empty() && selected.panels.is_empty());
    assert_eq!(
        list_pages(&f.pool, &f.chapter.id, f.ws.root())
            .await
            .unwrap()
            .len(),
        1
    );
    f.close().await;
}

#[tokio::test]
async fn restoring_a_visual_is_preserved_against_later_ai_decisions() {
    use pipeline_core::story::*;
    let f = Fixture::new().await;
    let decision = VisualDecision {
        visual_id: "talk".into(),
        page_id: "page".into(),
        panel_id: Some("talk".into()),
        excluded: true,
        manual: false,
        reason: "AI đoán nhầm".into(),
    };
    save_visual_decisions(&f.pool, &f.chapter.id, std::slice::from_ref(&decision))
        .await
        .unwrap();
    let restored = restore_visual(&f.pool, &f.chapter.id, "talk")
        .await
        .unwrap();
    assert!(!restored[0].excluded && restored[0].manual);
    assert!(
        !save_visual_decisions(&f.pool, &f.chapter.id, &[decision])
            .await
            .unwrap()
    );
    assert!(
        load_story_material(&f.pool, &f.ws, &f.chapter.id)
            .await
            .unwrap()
            .panels
            .iter()
            .any(|p| p.id == "talk")
    );
    f.close().await;
}

#[tokio::test]
async fn saving_or_reordering_panels_keeps_exclusion_and_dialogue_references() {
    use pipeline_core::story::*;
    let f = Fixture::new().await;
    f.dialogues().await;
    save_visual_decisions(
        &f.pool,
        &f.chapter.id,
        &[VisualDecision {
            visual_id: "silent-start".into(),
            page_id: "page".into(),
            panel_id: Some("silent-start".into()),
            excluded: true,
            manual: false,
            reason: "Credit".into(),
        }],
    )
    .await
    .unwrap();
    let mut panels = list_chapter_panels(&f.pool, &f.chapter.id).await.unwrap();
    panels.swap(1, 2);
    panels[0].locked = true;
    save_page_panels(&f.pool, "page", &panels).await.unwrap();
    assert!(list_visual_decisions(&f.pool, &f.chapter.id).await.unwrap()[0].excluded);
    let regions = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    assert!(
        regions.iter().all(|r| r.panel_id.is_some()),
        "saving stable panels must not detach their dialogue"
    );
    f.close().await;
}

#[tokio::test]
async fn changed_story_selection_requires_confirmation_and_rejects_old_audio_timeline() {
    use pipeline_core::story::*;
    use pipeline_core::timeline::{build_chapter_timeline, validate_timeline_sources};
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let old = f.generate(false).await.unwrap();
    update_script_segment(&f.pool, &old[0].id, "Lời sửa tay", None, "manual")
        .await
        .unwrap();
    let old_timeline = build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    save_visual_decisions(
        &f.pool,
        &f.chapter.id,
        &[VisualDecision {
            visual_id: "silent-start".into(),
            page_id: "page".into(),
            panel_id: Some("silent-start".into()),
            excluded: true,
            manual: false,
            reason: "Intro".into(),
        }],
    )
    .await
    .unwrap();
    assert!(
        f.generate(false)
            .await
            .unwrap_err()
            .to_string()
            .contains("xác nhận")
    );
    assert!(
        validate_timeline_sources(&f.pool, &f.ws, &old_timeline)
            .await
            .is_err()
    );
    let updated = f.generate(true).await.unwrap();
    assert!(updated.iter().all(|s| s.id != old[0].id));
    let chapter = get_chapter_by_id(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chapter.story_revision, chapter.script_story_revision);
    f.close().await;
}

#[tokio::test]
async fn excluded_regions_are_not_used_by_translation_or_dubbing_and_cannot_cross_chapters() {
    use pipeline_core::story::*;
    let f = Fixture::new().await;
    f.dialogues().await;
    let wrong = VisualDecision {
        visual_id: "talk".into(),
        page_id: "wrong-page".into(),
        panel_id: Some("talk".into()),
        excluded: true,
        manual: false,
        reason: "Invalid".into(),
    };
    assert!(
        save_visual_decisions(&f.pool, &f.chapter.id, &[wrong])
            .await
            .is_err()
    );
    save_visual_decisions(
        &f.pool,
        &f.chapter.id,
        &[VisualDecision {
            visual_id: "talk".into(),
            page_id: "page".into(),
            panel_id: Some("talk".into()),
            excluded: true,
            manual: false,
            reason: "Credit".into(),
        }],
    )
    .await
    .unwrap();
    let story = load_story_material(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    assert!(
        story
            .regions
            .iter()
            .all(|r| r.panel_id.as_deref() != Some("talk"))
    );
    assert!(
        dubbing_rows(
            &story.regions,
            &story
                .panels
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>()
        )
        .is_err(),
        "SFX-only chapter must not become narration"
    );
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()
            .len(),
        3
    );
    f.close().await;
}

#[tokio::test]
async fn vision_reruns_keep_dialogue_identity_and_order() {
    let f = Fixture::new().await;
    f.dialogues().await;
    let before = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let source = before
        .iter()
        .filter(|r| r.panel_id.as_deref() == Some("talk"))
        .collect::<Vec<_>>();
    apply_vision_dialogues(
        &f.pool,
        &[VisionPanelDialogues {
            page_id: "page".into(),
            panel_id: Some("talk".into()),
            dialogues: source
                .iter()
                .rev()
                .map(|r| SceneDialogue {
                    region_id: None,
                    speaker: r.speaker_id.clone(),
                    text_original: r.src_text.clone(),
                    text_vi: r.translation.clone(),
                    emotion: r.emotion.clone(),
                    text_kind: r.text_kind.clone(),
                })
                .collect(),
        }],
    )
    .await
    .unwrap();
    let after = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    assert_eq!(after[0].id, source[1].id);
    assert_eq!(after[1].id, source[0].id);
    assert_eq!(after[0].reading_order, Some(0));
    f.close().await;
}

#[tokio::test]
async fn corrected_delivery_survives_vision_without_locking_untranslated_text() {
    let f = Fixture::new().await;
    let character = f.dialogues().await;
    let before = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let region = &before[0];
    update_dialogue_delivery(
        &f.pool,
        &f.chapter.id,
        &region.id,
        None,
        "buồn",
        "narration",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE text_regions SET translation = '' WHERE id = ?")
        .bind(&region.id)
        .execute(&f.pool)
        .await
        .unwrap();
    apply_vision_dialogues(
        &f.pool,
        &[VisionPanelDialogues {
            page_id: "page".into(),
            panel_id: Some("talk".into()),
            dialogues: vec![SceneDialogue {
                region_id: Some(region.id.clone()),
                speaker: Some(character.id),
                text_original: region.src_text.clone(),
                text_vi: "".into(),
                emotion: "giận".into(),
                text_kind: "dialogue".into(),
            }],
        }],
    )
    .await
    .unwrap();
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let corrected = rows.iter().find(|r| r.id == region.id).unwrap();
    assert!(!corrected.edited);
    assert!(corrected.translation.is_empty());
    assert_eq!(corrected.speaker_id, None);
    assert_eq!(corrected.emotion, "buồn");
    assert_eq!(corrected.text_kind, "narration");
    f.close().await;
}

#[tokio::test]
async fn ai_discovers_speakers_without_a_character_sheet_and_reuses_the_same_identity() {
    let f = Fixture::new().await;
    let write = VisionPanelDialogues {
        page_id: "page".into(),
        panel_id: Some("talk".into()),
        dialogues: vec![SceneDialogue {
            region_id: None,
            speaker: Some("Thiếu niên tóc đen".into()),
            text_original: "come back".into(),
            text_vi: "Ta trở lại rồi!".into(),
            emotion: "kinh ngạc".into(),
            text_kind: "dialogue".into(),
        }],
    };
    apply_vision_dialogues(&f.pool, std::slice::from_ref(&write))
        .await
        .unwrap();
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let speaker = rows[0]
        .speaker_id
        .clone()
        .expect("AI must create the detected speaker");
    assert_eq!(rows[0].emotion, "kinh ngạc");
    let characters = list_characters(&f.pool, &f.series.id).await.unwrap();
    assert_eq!(characters.len(), 1);
    assert_eq!(characters[0].name, "Thiếu niên tóc đen");
    assert_eq!(characters[0].ref_panel_ids, vec!["talk"]);
    apply_vision_dialogues(&f.pool, &[write]).await.unwrap();
    assert_eq!(
        list_characters(&f.pool, &f.series.id).await.unwrap().len(),
        1
    );
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()[0]
            .speaker_id
            .as_ref(),
        Some(&speaker)
    );
    f.close().await;
}

#[tokio::test]
async fn translation_infers_delivery_even_when_the_translation_was_edited() {
    let f = Fixture::new().await;
    let character = f.dialogues().await;
    let regions = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let row = &regions[0];
    update_text_region(&f.pool, &row.id, &row.src_text, Some("Bản dịch tôi đã sửa"))
        .await
        .unwrap();
    let inference = DialogueTranslation {
        region_id: row.id.clone(),
        translation: "AI muốn ghi đè".into(),
        speaker: Some("Nữ pháp sư tóc bạc".into()),
        emotion: "buồn".into(),
        text_kind: "dialogue".into(),
    };
    apply_ai_translations(&f.pool, &f.chapter.id, std::slice::from_ref(&inference))
        .await
        .unwrap();
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let updated = rows.iter().find(|r| r.id == row.id).unwrap();
    assert_eq!(updated.translation, "Bản dịch tôi đã sửa");
    assert_eq!(updated.emotion, "buồn");
    assert_ne!(updated.speaker_id.as_ref(), Some(&character.id));
    assert!(!updated.delivery_edited);
    // Replaying a cached result must not duplicate characters or overwrite manual delivery.
    update_dialogue_delivery(
        &f.pool,
        &f.chapter.id,
        &row.id,
        Some(&character.id),
        "dịu dàng",
        "dialogue",
    )
    .await
    .unwrap();
    apply_ai_translations(&f.pool, &f.chapter.id, &[inference])
        .await
        .unwrap();
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    let manual = rows.iter().find(|r| r.id == row.id).unwrap();
    assert_eq!(manual.speaker_id.as_ref(), Some(&character.id));
    assert_eq!(manual.emotion, "dịu dàng");
    assert_eq!(manual.translation, "Bản dịch tôi đã sửa");
    assert_eq!(
        list_characters(&f.pool, &f.series.id).await.unwrap().len(),
        2
    );
    f.close().await;
}

#[tokio::test]
async fn ai_classifies_captions_and_sfx_without_creating_narrator_characters() {
    let f = Fixture::new().await;
    f.dialogues().await;
    let rows = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    apply_ai_translations(
        &f.pool,
        &f.chapter.id,
        &[
            DialogueTranslation {
                region_id: rows[0].id.clone(),
                translation: "Nhiều năm trước".into(),
                speaker: Some("Narrator".into()),
                emotion: "trung tính".into(),
                text_kind: "narration".into(),
            },
            DialogueTranslation {
                region_id: rows[1].id.clone(),
                translation: "Ầm!".into(),
                speaker: Some("Tiếng nổ".into()),
                emotion: "trung tính".into(),
                text_kind: "sfx".into(),
            },
        ],
    )
    .await
    .unwrap();
    let updated = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap();
    assert_eq!(updated[0].text_kind, "narration");
    assert_eq!(updated[1].text_kind, "sfx");
    assert!(updated[0].speaker_id.is_none() && updated[1].speaker_id.is_none());
    assert_eq!(
        list_characters(&f.pool, &f.series.id).await.unwrap().len(),
        1
    );
    f.close().await;
}

#[tokio::test]
async fn ai_keeps_truly_unknown_speakers_unknown_and_rejects_incomplete_analysis() {
    let f = Fixture::new().await;
    f.dialogues().await;
    let row = list_chapter_text_regions(&f.pool, &f.chapter.id)
        .await
        .unwrap()
        .remove(0);
    let inference = DialogueTranslation {
        region_id: row.id.clone(),
        translation: "Chạy thôi!".into(),
        speaker: Some("Unknown".into()),
        emotion: "hồi hộp".into(),
        text_kind: "dialogue".into(),
    };
    apply_ai_translations(&f.pool, &f.chapter.id, std::slice::from_ref(&inference))
        .await
        .unwrap();
    assert!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()[0]
            .speaker_id
            .is_none()
    );
    assert_eq!(
        list_characters(&f.pool, &f.series.id).await.unwrap().len(),
        1
    );
    let invalid = DialogueTranslation {
        emotion: "".into(),
        translation: "Không được lưu".into(),
        ..inference
    };
    assert!(
        apply_ai_translations(&f.pool, &f.chapter.id, &[invalid])
            .await
            .is_err()
    );
    assert_eq!(
        list_chapter_text_regions(&f.pool, &f.chapter.id)
            .await
            .unwrap()[0]
            .translation,
        "Chạy thôi!"
    );
    assert!(
        serde_json::from_value::<DialogueTranslation>(
            serde_json::json!({"region_id": row.id, "translation": "Thiếu metadata"})
        )
        .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn profile_validation_is_atomic_and_cannot_modify_another_series_character() {
    let f = Fixture::new().await;
    let character = f.dialogues().await;
    let mut profile = CharacterProfile::default();
    profile.pronouns.push(PronounPair {
        target_id: "does-not-exist".into(),
        self_pronoun: "ta".into(),
        other_pronoun: "ngươi".into(),
    });
    assert!(
        upsert_character_with_profile(
            &f.pool,
            Some(&character.id),
            &f.series.id,
            "Must not save",
            &[],
            "",
            &[],
            Some(&profile)
        )
        .await
        .is_err()
    );
    assert_eq!(
        list_characters(&f.pool, &f.series.id).await.unwrap()[0].name,
        "Sung Jin-Woo"
    );
    let other = create_series(&f.pool, "Other", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    assert!(
        upsert_character_with_profile(
            &f.pool,
            Some(&character.id),
            &other.id,
            "Wrong project",
            &[],
            "",
            &[],
            None
        )
        .await
        .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn timeline_rejects_superseded_audio_or_changed_mode() {
    use pipeline_core::timeline::{build_chapter_timeline, validate_timeline_sources};
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let rows = f.generate(false).await.unwrap();
    update_script_segment_audio(&f.pool, &rows[0].id, "original.wav", 1000)
        .await
        .unwrap();
    let timeline = build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id)
        .await
        .unwrap();
    validate_timeline_sources(&f.pool, &f.ws, &timeline)
        .await
        .unwrap();
    update_script_segment_audio(&f.pool, &rows[0].id, "new-voice-hash.wav", 1000)
        .await
        .unwrap();
    assert!(
        validate_timeline_sources(&f.pool, &f.ws, &timeline)
            .await
            .is_err()
    );
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Narration))
        .await
        .unwrap();
    assert!(
        build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id)
            .await
            .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn existing_v1_database_migrates_without_losing_content_or_audio() {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let root = std::env::temp_dir().join(format!("project-audio-upgrade-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("legacy.db");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../../migrations/0001_init.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO series (id, slug, name, style_prompt) VALUES ('old', 'old', 'Bộ truyện cũ', 'Giữ nguyên phong cách')").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO chapters (id, series_id, number) VALUES ('chapter', 'old', '1')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text, edited, audio_file, duration_ms) VALUES ('seg', 'chapter', 0, 'Lời sửa tay', 1, 'old.wav', 1234)").execute(&pool).await.unwrap();
    pool.close().await;
    let pool = connect_and_migrate(&path).await.unwrap();
    let series = get_series_by_id(&pool, "old").await.unwrap().unwrap();
    assert_eq!(series.style_prompt, "Giữ nguyên phong cách");
    assert_eq!(series.audio_mode, AudioMode::Narration);
    let segments = list_script_segments(&pool, "chapter").await.unwrap();
    assert!(segments[0].edited);
    assert_eq!(segments[0].audio_file.as_deref(), Some("old.wav"));
    assert_eq!(segments[0].duration_ms, Some(1234));
    pool.close().await;
    assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn video_card_settings_roundtrip_validation_and_preservation() {
    let f = Fixture::new().await;
    f.dialogues().await;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing))
        .await
        .unwrap();
    let segs = f.generate(false).await.unwrap();
    sqlx::query("UPDATE script_segments SET audio_file = 'keep_me.wav', duration_ms = 1800 WHERE id = ?")
        .bind(&segs[0].id)
        .execute(&f.pool)
        .await
        .unwrap();

    // Legacy JSON without intro/outro fields must deserialize cleanly.
    let legacy_settings: ProjectSettings = serde_json::from_str("{}").unwrap();
    assert!(!legacy_settings.intro.enabled);
    assert!(!legacy_settings.outro.enabled);
    assert_eq!(legacy_settings.intro.pause_ms, 500);

    // Placeholder expansion.
    let card = VideoCard {
        enabled: true,
        text: "Chào mừng đến với {series} - chương {chapter}!".into(),
        image_path: Some("C:/temp/intro.png".into()),
        pause_ms: 800,
    };
    assert_eq!(
        card.expanded_text("Đại Quản Gia", "15"),
        "Chào mừng đến với Đại Quản Gia - chương 15!"
    );

    // Validation bounds.
    let too_long_pause = VideoCard {
        pause_ms: 60_001,
        ..card.clone()
    };
    assert!(validate_video_card("Mở đầu", &too_long_pause).is_err());
    let too_long_text = VideoCard {
        text: "a".repeat(1001),
        ..card.clone()
    };
    assert!(validate_video_card("Mở đầu", &too_long_text).is_err());

    // Save project with intro & outro without wiping segment audio.
    let mut updated_cfg = f.series.project_settings.clone();
    updated_cfg.intro = card.clone();
    updated_cfg.outro = VideoCard {
        enabled: true,
        text: "Ủng hộ mình nhé!".into(),
        image_path: None,
        pause_ms: 1000,
    };
    let saved = save_project(
        &f.pool,
        &f.series.id,
        &f.series.name,
        &f.series.source_lang,
        f.series.reading_dir,
        &f.series.style_prompt,
        f.series.audio_mode,
        &updated_cfg,
    )
    .await
    .unwrap();
    assert_eq!(saved.project_settings.intro, card);
    assert_eq!(saved.project_settings.outro.text, "Ủng hộ mình nhé!");

    let segs_after = list_script_segments(&f.pool, &f.chapter.id).await.unwrap();
    assert_eq!(segs_after[0].audio_file.as_deref(), Some("keep_me.wav"));
    f.close().await;
}
