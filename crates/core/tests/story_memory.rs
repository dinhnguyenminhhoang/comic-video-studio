//! Isolated SQLite/HTTP fixtures. No real stories, provider keys or paid AI requests.
use pipeline_core::Workspace;
use pipeline_core::db::*;
use pipeline_core::models::*;
use pipeline_core::story_memory::*;
use serde_json::json;

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
}
impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("story-memory-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Memory test", "zh", ReadingDirection::Ltr, "")
            .await
            .unwrap();
        Self { pool, ws, series }
    }
    async fn chapter(&self, number: &str) -> Chapter {
        upsert_chapter(&self.pool, &self.series.id, number, "")
            .await
            .unwrap()
    }
    async fn save(&self, chapter: &Chapter, doc: &MemoryDocument) {
        let revision = get_revision(&self.pool, &self.series.id).await.unwrap();
        save_memory(&self.pool, &chapter.id, doc, revision)
            .await
            .unwrap();
    }
    async fn page(&self, chapter: &Chapter) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO pages (id,chapter_id,idx,file,hash,width,height) VALUES (?,?,0,'fixture.png','fixture',800,1000)")
            .bind(&id).bind(&chapter.id).execute(&self.pool).await.unwrap();
        id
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
                .starts_with("story-memory-")
        );
        // SQLite's Windows worker can release its final handle just after Pool::close.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&path).is_ok() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        // Antivirus/indexing may retain a handle. Cleanup must not fail behavior assertions.
        let _ = std::fs::remove_dir_all(path);
    }
}
fn doc(label: &str) -> MemoryDocument {
    MemoryDocument {
        summary: format!("Tóm tắt {label}"),
        rolling_summary: format!("Mạch từ đầu: {label}"),
        characters: vec![MemoryCharacter {
            name: "Trác Phàm".into(),
            status: label.into(),
            ..Default::default()
        }],
        open_threads: vec!["Tìm lại sư phụ".into()],
        ..Default::default()
    }
}

#[tokio::test]
async fn summaries_are_numeric_predecessors_even_when_imported_backwards() {
    let f = Fixture::new().await;
    for n in ["10", "2", "9", "1", "4", "3", "2.5", "Ngoại truyện"] {
        let c = f.chapter(n).await;
        update_chapter_summary(&f.pool, &c.id, &format!("summary-{n}"))
            .await
            .unwrap();
    }
    let current = f.chapter("5").await;
    let previous = list_previous_chapter_summaries(&f.pool, &f.series.id, &current.id, 3)
        .await
        .unwrap();
    assert_eq!(
        previous.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["2.5", "3", "4"]
    );
    let special = f.chapter("Extra").await;
    assert!(
        list_previous_chapter_summaries(&f.pool, &f.series.id, &special.id, 3)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        list_previous_chapter_summaries(&f.pool, &f.series.id, &current.id, -1)
            .await
            .unwrap()
            .is_empty()
    );
    f.close().await;
}

#[test]
fn special_and_invalid_numbers_fail_closed() {
    for n in [
        "NaN",
        "inf",
        "-1",
        "Chương 2",
        "1a",
        "1.2.3",
        "",
        ".5",
        "2.",
    ] {
        assert_eq!(chapter_number(n), None, "{n}");
    }
    assert_eq!(chapter_number(" 02.5 "), Some(2.5));
    assert_eq!(chapter_number("2.10"), Some(2.1));
}

#[tokio::test]
async fn context_keeps_old_facts_and_filters_future_chapters_and_other_series() {
    let f = Fixture::new().await;
    let mut first = doc("bị thương từ chương 1");
    first.characters[0].aliases.push("Cổ Nhất Phàm".into());
    first.relationships.push(MemoryRelationship {
        from: "Trác Phàm".into(),
        to: "Sư phụ".into(),
        relation: "đệ tử".into(),
        self_pronoun: "đệ tử".into(),
        other_pronoun: "sư phụ".into(),
    });
    first.glossary.push(MemoryTerm {
        term: "Thiên Ma Chưởng".into(),
        translation: "Thiên Ma Chưởng".into(),
        kind: "chiêu thức".into(),
    });
    let c1 = f.chapter("1").await;
    f.save(&c1, &first).await;
    for n in ["2", "3", "4"] {
        let c = f.chapter(n).await;
        let mut d = doc(n);
        d.characters.clear();
        f.save(&c, &d).await;
    }
    let future = f.chapter("9").await;
    f.save(&future, &doc("FUTURE_SECRET chết ở chương 9")).await;
    let current = f.chapter("5").await;
    let context = retrieve_context(
        &f.pool,
        &f.series.id,
        &current.id,
        "Cổ Nhất Phàm thi triển Thiên Ma Chưởng",
    )
    .await
    .unwrap();
    let raw = context.to_string();
    assert!(raw.contains("bị thương từ chương 1"));
    assert!(raw.contains("đệ tử"));
    assert!(raw.contains("Thiên Ma Chưởng"));
    assert!(!raw.contains("FUTURE_SECRET"));
    assert!(raw.contains("Mạch từ đầu: 4"));
    let other = create_series(&f.pool, "Other", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    assert!(
        retrieve_context(&f.pool, &other.id, &current.id, "")
            .await
            .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn editing_deleting_and_rebuilding_an_old_memory_invalidates_later_snapshots() {
    let f = Fixture::new().await;
    let one = f.chapter("1").await;
    let two = f.chapter("2").await;
    let three = f.chapter("3").await;
    f.save(&one, &doc("one")).await;
    f.save(&two, &doc("old two")).await;
    f.save(&one, &doc("corrected one")).await;
    let rows = list_memories(&f.pool, &f.series.id).await.unwrap();
    assert!(!rows.iter().find(|m| m.chapter_id == one.id).unwrap().stale);
    assert!(rows.iter().find(|m| m.chapter_id == two.id).unwrap().stale);
    let context = retrieve_context(&f.pool, &f.series.id, &three.id, "")
        .await
        .unwrap()
        .to_string();
    assert!(context.contains("corrected one"));
    assert!(!context.contains("old two"));
    let revision = get_revision(&f.pool, &f.series.id).await.unwrap();
    delete_memory(&f.pool, &one.id, revision).await.unwrap();
    assert!(
        get_chapter_by_id(&f.pool, &one.id)
            .await
            .unwrap()
            .unwrap()
            .summary
            .is_empty()
    );
    assert!(
        !retrieve_context(&f.pool, &f.series.id, &three.id, "")
            .await
            .unwrap()
            .to_string()
            .contains("corrected one")
    );
    f.close().await;
}

#[tokio::test]
async fn source_changes_invalidate_current_and_future_but_keep_earlier_memory() {
    let f = Fixture::new().await;
    let one = f.chapter("1").await;
    let two = f.chapter("2").await;
    let three = f.chapter("3").await;
    let page = f.page(&two).await;
    sqlx::query("INSERT INTO text_regions(id,page_id,polygon_json,src_text,translation) VALUES('line',?,'[]','a','b')").bind(&page).execute(&f.pool).await.unwrap();
    for c in [&one, &two, &three] {
        f.save(c, &doc(&c.number)).await;
    }
    update_text_region(&f.pool, "line", "a", Some("bản dịch mới"))
        .await
        .unwrap();
    let rows = list_memories(&f.pool, &f.series.id).await.unwrap();
    for m in rows {
        assert_eq!(m.stale, m.chapter_id != one.id);
    }
    for c in [&two, &three] {
        f.save(c, &doc(&c.number)).await;
    }
    sqlx::query("UPDATE pages SET hash='new-image' WHERE id=?")
        .bind(&page)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(
        list_memories(&f.pool, &f.series.id)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.chapter_id != one.id)
            .all(|m| m.stale)
    );
    f.close().await;
}

#[tokio::test]
async fn renumber_delete_and_foreign_keys_are_safe() {
    let f = Fixture::new().await;
    let one = f.chapter("1").await;
    let two = f.chapter("2").await;
    f.save(&one, &doc("one")).await;
    f.save(&two, &doc("two")).await;
    sqlx::query("UPDATE chapters SET number='10' WHERE id=?")
        .bind(&one.id)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(
        list_memories(&f.pool, &f.series.id)
            .await
            .unwrap()
            .iter()
            .all(|m| m.stale)
    );
    f.save(&two, &doc("two")).await;
    sqlx::query("DELETE FROM chapters WHERE id=?")
        .bind(&two.id)
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(list_memories(&f.pool, &f.series.id).await.unwrap().len(), 1);
    sqlx::query("DELETE FROM series WHERE id=?")
        .bind(&f.series.id)
        .execute(&f.pool)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM story_memories")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    f.close().await;
}

#[tokio::test]
async fn stale_editor_cannot_overwrite_or_delete_newer_changes() {
    let f = Fixture::new().await;
    let c = f.chapter("1").await;
    let old = get_revision(&f.pool, &f.series.id).await.unwrap();
    f.save(&c, &doc("first")).await;
    assert!(
        save_memory(&f.pool, &c.id, &doc("overwritten"), old)
            .await
            .is_err()
    );
    assert!(delete_memory(&f.pool, &c.id, old).await.is_err());
    assert_eq!(
        list_memories(&f.pool, &f.series.id).await.unwrap()[0]
            .document
            .summary,
        "Tóm tắt first"
    );
    let mut invalid = doc("invalid");
    invalid.rolling_summary = "x".repeat(4001);
    assert!(validate_document(&invalid).is_err());
    invalid = doc("invalid");
    invalid.relationships.push(MemoryRelationship::default());
    assert!(validate_document(&invalid).is_err());
    f.close().await;
}

#[tokio::test]
async fn retrieval_is_bounded_and_json_remains_valid_for_long_series() {
    let f = Fixture::new().await;
    for n in 1..=30 {
        let c = f.chapter(&n.to_string()).await;
        let mut d = doc(&n.to_string());
        d.rolling_summary = "m".repeat(4000);
        d.characters = (0..24)
            .map(|i| MemoryCharacter {
                name: format!("Nhân vật {n}-{i}"),
                faction: "f".repeat(500),
                status: "s".repeat(500),
                personality: "p".repeat(500),
                speech_style: "v".repeat(500),
                aliases: vec![],
                appearance: String::new(),
            })
            .collect();
        d.open_threads = vec!["o".repeat(500); 20];
        d.events = vec!["e".repeat(500); 12];
        f.save(&c, &d).await;
    }
    let current = f.chapter("31").await;
    let context = retrieve_context(
        &f.pool,
        &f.series.id,
        &current.id,
        "Nhân vật 1-0 Nhân vật 30-1",
    )
    .await
    .unwrap();
    let serialized = context.to_string();
    assert!(
        serialized.chars().count() <= MAX_CONTEXT_CHARS,
        "{}",
        serialized.chars().count()
    );
    assert!(serde_json::from_str::<serde_json::Value>(&serialized).is_ok());
    assert_eq!(context["rolling_summary"].as_str().unwrap().len(), 4000);
    f.close().await;
}

#[tokio::test]
async fn ai_characters_from_future_chapters_are_not_sent_to_vision_context() {
    let f = Fixture::new().await;
    let current = f.chapter("2").await;
    let future = f.chapter("9").await;
    let page = f.page(&future).await;
    apply_vision_dialogues(
        &f.pool,
        &[VisionPanelDialogues {
            page_id: page,
            panel_id: None,
            dialogues: vec![SceneDialogue {
                region_id: None,
                speaker: Some("Future villain".into()),
                text_original: "Hi".into(),
                text_vi: "Chào".into(),
                emotion: "vui".into(),
                text_kind: "dialogue".into(),
            }],
        }],
    )
    .await
    .unwrap();
    let context = prompt_context(&f.pool, &f.series, &current.id, "")
        .await
        .unwrap()
        .to_string();
    assert!(!context.contains("Future villain"));
    f.close().await;
}

#[tokio::test]
async fn merge_moves_dialogue_voice_references_pronouns_and_facts_without_losing_edits() {
    let f = Fixture::new().await;
    let chapter = f.chapter("1").await;
    let page = f.page(&chapter).await;
    let source = upsert_character(
        &f.pool,
        None,
        &f.series.id,
        "Cổ Nhất Phàm",
        &[],
        "nguồn",
        &[],
    )
    .await
    .unwrap();
    let target = upsert_character(&f.pool, None, &f.series.id, "Trác Phàm", &[], "đích", &[])
        .await
        .unwrap();
    let mut profile = CharacterProfile::default();
    profile.voice = Some(CharacterVoice {
        backend: Some(TtsBackend::Local),
        voice: "keep-target-voice".into(),
        speed: 1.0,
        pitch: 0.0,
    });
    pipeline_core::project::save_character_profile(&f.pool, &target.id, &profile)
        .await
        .unwrap();
    let third = upsert_character(&f.pool, None, &f.series.id, "Sư phụ", &[], "", &[])
        .await
        .unwrap();
    profile = CharacterProfile::default();
    profile.pronouns.push(PronounPair {
        target_id: source.id.clone(),
        self_pronoun: "ta".into(),
        other_pronoun: "con".into(),
    });
    pipeline_core::project::save_character_profile(&f.pool, &third.id, &profile)
        .await
        .unwrap();
    sqlx::query("INSERT INTO text_regions(id,page_id,polygon_json,src_text,translation,speaker_id,edited,delivery_edited) VALUES('line',?,'[]','a','Lời sửa tay',?,1,1)")
        .bind(&page).bind(&source.id).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO script_segments(id,chapter_id,idx,text,speaker_id,audio_file) VALUES('seg',?,0,'Giữ lời kịch bản',?,'old.wav')")
        .bind(&chapter.id).bind(&source.id).execute(&f.pool).await.unwrap();
    let mut d = doc("test");
    d.characters[0].name = source.name.clone();
    d.relationships.push(MemoryRelationship {
        from: source.name.clone(),
        to: third.name.clone(),
        relation: "đệ tử".into(),
        ..Default::default()
    });
    f.save(&chapter, &d).await;
    let revision = get_revision(&f.pool, &f.series.id).await.unwrap();
    let merged = merge_characters(&f.pool, &f.series.id, &source.id, &target.id, revision)
        .await
        .unwrap();
    assert!(merged.aliases.contains(&source.name));
    assert_eq!(merged.profile.voice.unwrap().voice, "keep-target-voice");
    let lines = list_text_regions(&f.pool, &page).await.unwrap();
    assert_eq!(lines[0].speaker_id.as_deref(), Some(target.id.as_str()));
    assert_eq!(lines[0].translation, "Lời sửa tay");
    assert!(lines[0].edited && lines[0].delivery_edited);
    let segments = list_script_segments(&f.pool, &chapter.id).await.unwrap();
    assert_eq!(segments[0].speaker_id.as_deref(), Some(target.id.as_str()));
    assert!(segments[0].audio_file.is_none());
    assert_eq!(segments[0].text, "Giữ lời kịch bản");
    let chars = list_characters(&f.pool, &f.series.id).await.unwrap();
    assert_eq!(chars.len(), 2);
    assert_eq!(
        chars
            .iter()
            .find(|c| c.id == third.id)
            .unwrap()
            .profile
            .pronouns[0]
            .target_id,
        target.id
    );
    let memory = &list_memories(&f.pool, &f.series.id).await.unwrap()[0];
    assert!(memory.edited);
    assert_eq!(memory.document.characters[0].name, "Trác Phàm");
    assert_eq!(memory.document.relationships[0].from, "Trác Phàm");
    // A cached scene carrying the deleted ID must resolve to the kept character, never recreate it.
    sqlx::query("UPDATE text_regions SET delivery_edited=0 WHERE id='line'")
        .execute(&f.pool)
        .await
        .unwrap();
    apply_ai_translations(
        &f.pool,
        &chapter.id,
        &[DialogueTranslation {
            region_id: "line".into(),
            translation: "AI should not replace edit".into(),
            speaker: Some(source.id.clone()),
            emotion: "trung tính".into(),
            text_kind: "dialogue".into(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        list_text_regions(&f.pool, &page).await.unwrap()[0]
            .speaker_id
            .as_deref(),
        Some(target.id.as_str())
    );
    let other = create_series(&f.pool, "Other", "en", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    let outsider = upsert_character(&f.pool, None, &other.id, "Other", &[], "", &[])
        .await
        .unwrap();
    let revision = get_revision(&f.pool, &f.series.id).await.unwrap();
    assert!(
        merge_characters(&f.pool, &f.series.id, &target.id, &outsider.id, revision)
            .await
            .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn automatic_updates_preserve_manual_memory_and_require_review_when_stale() {
    let f = Fixture::new().await;
    let c = f.chapter("1").await;
    f.save(&c, &doc("sửa tay")).await;
    let engine = pipeline_core::job::JobEngine::new(
        f.pool.clone(),
        pipeline_core::job::ResourceLimits::default(),
    );
    // No provider is configured. An approved manual snapshot must not make any AI request.
    let memory = generate_memory(&f.pool, &f.ws, &engine, &c.id, false)
        .await
        .unwrap();
    assert!(memory.edited);
    invalidate_source(&f.pool, &c.id).await.unwrap();
    let error = generate_memory(&f.pool, &f.ws, &engine, &c.id, false)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("sửa tay"));
    assert_eq!(
        list_memories(&f.pool, &f.series.id).await.unwrap()[0]
            .document
            .summary,
        "Tóm tắt sửa tay"
    );
    f.close().await;
}

#[tokio::test]
async fn manual_context_retrieves_relevant_profiles_pronoun_targets_and_terms_with_a_fixed_budget()
{
    let f = Fixture::new().await;
    let chapter = f.chapter("1").await;
    let mentor = upsert_character(&f.pool, None, &f.series.id, "Mentor", &[], "Sư phụ", &[])
        .await
        .unwrap();
    let mut profile = CharacterProfile::default();
    profile.pronouns.push(PronounPair {
        target_id: mentor.id.clone(),
        self_pronoun: "đệ tử".into(),
        other_pronoun: "sư phụ".into(),
    });
    upsert_character_with_profile(
        &f.pool,
        None,
        &f.series.id,
        "Hero",
        &[],
        &"d".repeat(50_000),
        &[],
        Some(&profile),
    )
    .await
    .unwrap();
    upsert_character(
        &f.pool,
        None,
        &f.series.id,
        "UNRELATED_CHARACTER",
        &[],
        "Không xuất hiện",
        &[],
    )
    .await
    .unwrap();
    let mut series = f.series.clone();
    series.project_settings.plot_summary = "p".repeat(50_000);
    series.glossary_json =
        json!({"天魔掌":"Thiên Ma Chưởng","UNRELATED_TERM":"Không cần lấy"}).to_string();
    let context = prompt_context(&f.pool, &series, &chapter.id, "Hero dùng Thiên Ma Chưởng")
        .await
        .unwrap();
    let raw = context.to_string();
    assert!(raw.chars().count() <= MAX_PROMPT_CONTEXT_CHARS);
    assert!(raw.contains("Hero") && raw.contains("Mentor") && raw.contains("天魔掌"));
    assert!(!raw.contains("UNRELATED_CHARACTER") && !raw.contains("UNRELATED_TERM"));
    f.close().await;
}

#[tokio::test]
async fn retained_scenes_respect_panel_selection_and_manual_restore_without_using_old_whole_page_scenes()
 {
    use pipeline_core::story::{restore_visual, save_visual_decisions};
    let f = Fixture::new().await;
    let chapter = f.chapter("1").await;
    let page = f.page(&chapter).await;
    let inputs = [0, 500]
        .into_iter()
        .enumerate()
        .map(|(idx, y)| PanelRecord {
            id: uuid::Uuid::new_v4().to_string(),
            page_id: page.clone(),
            idx: idx as i64,
            bbox: PanelBbox {
                x: 0,
                y,
                w: 800,
                h: 500,
            },
            locked: false,
        })
        .collect::<Vec<_>>();
    let panels = save_page_panels(&f.pool, &page, &inputs).await.unwrap();
    let scenes = [
        (page.clone(), true),
        (panels[0].id.clone(), true),
        (panels[1].id.clone(), false),
    ]
    .map(|(panel_id, is_story)| ScenePanelSummary {
        panel_id,
        scene_summary: "fixture".into(),
        characters: vec![],
        dialogues: vec![],
        emotion: "trung tính".into(),
        is_story,
        skip_reason: String::new(),
    });
    let dir = f.ws.ensure_chapter_dirs(&f.series.slug, "1").unwrap();
    std::fs::write(
        dir.join("ai/scenes.json"),
        serde_json::to_vec(&scenes).unwrap(),
    )
    .unwrap();
    save_visual_decisions(
        &f.pool,
        &chapter.id,
        &[VisualDecision {
            visual_id: panels[1].id.clone(),
            page_id: page.clone(),
            panel_id: Some(panels[1].id.clone()),
            excluded: true,
            manual: false,
            reason: "AI bỏ nhầm".into(),
        }],
    )
    .await
    .unwrap();
    let active = retained_scenes(&f.pool, &f.ws, &chapter.id).await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].panel_id, panels[0].id);
    restore_visual(&f.pool, &chapter.id, &panels[1].id)
        .await
        .unwrap();
    let active = retained_scenes(&f.pool, &f.ws, &chapter.id).await.unwrap();
    assert_eq!(active.len(), 2);
    assert!(active.iter().any(|s| s.panel_id == panels[1].id));
    std::fs::write(dir.join("ai/scenes.json"), "broken JSON").unwrap();
    assert!(
        chapter_hints(&f.pool, &f.ws, &chapter.id).await.is_ok(),
        "optional hints must allow Vision to repair the source file"
    );
    assert!(
        retained_scenes(&f.pool, &f.ws, &chapter.id).await.is_err(),
        "memory generation must reject a damaged source"
    );
    f.close().await;
}

#[cfg(windows)]
#[tokio::test]
async fn automatic_text_only_memory_covers_both_audio_modes_cache_and_budget() {
    use pipeline_core::ai::pipeline::{
        RunMode, run_generate_script_confirmed, run_translate_chapter,
    };
    use pipeline_core::job::{JobEngine, ResourceLimits};
    use pipeline_core::secrets::{delete_provider_api_key, set_provider_api_key};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    struct Credential(String);
    impl Drop for Credential {
        fn drop(&mut self) {
            let _ = delete_provider_api_key(ProviderId::Custom, Some(&self.0));
        }
    }
    let credential = Credential(format!("qa-memory-{}", uuid::Uuid::new_v4()));
    set_provider_api_key(ProviderId::Custom, Some(&credential.0), "local-fixture-key").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let received = requests.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buffer = [0_u8; 8192];
            let (body_start, length) = loop {
                let count = stream.read(&mut buffer).await.unwrap();
                if count == 0 {
                    return;
                }
                data.extend_from_slice(&buffer[..count]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&data[..end]);
                    let length = header
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    break (end + 4, length);
                }
            };
            while data.len() < body_start + length {
                let count = stream.read(&mut buffer).await.unwrap();
                if count == 0 {
                    return;
                }
                data.extend_from_slice(&buffer[..count]);
            }
            let request: serde_json::Value =
                serde_json::from_slice(&data[body_start..body_start + length]).unwrap();
            received.lock().unwrap().push(request);
            let response=json!({"choices":[{"message":{"content":serde_json::to_string(&doc("fixture AI")).unwrap()},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":60}}).to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).as_bytes()).await.unwrap();
        }
    });
    let f = Fixture::new().await;
    let mut settings = AppSettings::default();
    settings.custom_providers.push(CustomProviderConfig {
        id: credential.0.clone(),
        name: "Fixture".into(),
        base_url: format!("http://{address}/v1"),
    });
    settings.task_profiles.insert(
        "translate".into(),
        TaskProfile {
            provider: ProviderId::Custom,
            custom_provider_id: Some(credential.0.clone()),
            model: "fixture-model".into(),
            temperature: 0.1,
        },
    );
    pipeline_core::settings::save_settings(&f.pool, &settings)
        .await
        .unwrap();
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    for (index, mode) in [AudioMode::Narration, AudioMode::Dubbing]
        .into_iter()
        .enumerate()
    {
        let chapter = f.chapter(&(index + 1).to_string()).await;
        let page = f.page(&chapter).await;
        pipeline_core::project::set_chapter_audio_mode(&f.pool, &chapter.id, Some(mode))
            .await
            .unwrap();
        // All dialogue has already been reviewed, so no translation HTTP call is required.
        sqlx::query("INSERT INTO text_regions(id,page_id,polygon_json,src_text,translation,edited,delivery_edited,reading_order) VALUES(?,?,'[]','a','Bản dịch đã duyệt',1,1,0)")
            .bind(format!("line-{index}")).bind(&page).execute(&f.pool).await.unwrap();
        let dir =
            f.ws.ensure_chapter_dirs(&f.series.slug, &chapter.number)
                .unwrap();
        let scenes = vec![ScenePanelSummary {
            panel_id: page.clone(),
            scene_summary: "Nhân vật xuất hiện.".into(),
            characters: vec![],
            emotion: "trung tính".into(),
            dialogues: vec![],
            is_story: true,
            skip_reason: String::new(),
        }];
        std::fs::write(
            dir.join("ai/scenes.json"),
            serde_json::to_vec(&scenes).unwrap(),
        )
        .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            run_translate_chapter(&f.pool, &f.ws, &engine, &chapter.id, RunMode::MissingOnly),
        )
        .await
        .unwrap()
        .unwrap();
        let memory = list_memories(&f.pool, &f.series.id)
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.chapter_id == chapter.id)
            .unwrap();
        assert!(!memory.edited && !memory.stale);
        assert!(
            list_characters(&f.pool, &f.series.id)
                .await
                .unwrap()
                .iter()
                .any(|c| c.name == "Trác Phàm"),
            "memory discoveries must be available for voice profiles and merging"
        );
        assert_eq!(memory.document.summary, "Tóm tắt fixture AI");
        let count = requests.lock().unwrap().len();
        assert_eq!(count, index + 1);
        generate_memory(&f.pool, &f.ws, &engine, &chapter.id, false)
            .await
            .unwrap();
        if mode == AudioMode::Dubbing {
            run_generate_script_confirmed(
                &f.pool,
                &f.ws,
                &engine,
                &chapter.id,
                1.0,
                RunMode::MissingOnly,
                false,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            requests.lock().unwrap().len(),
            count,
            "unchanged input must not pay for another AI request"
        );
    }
    let captured = requests.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    assert!(
        captured
            .iter()
            .all(|r| !r.to_string().contains("image_url"))
    );
    assert!(
        captured[1].to_string().contains("Tóm tắt fixture AI"),
        "next chapter receives past memory"
    );
    let calls: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_calls a JOIN jobs j ON a.job_id=j.id WHERE j.step='story_memory'",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(calls, 2);
    settings.budgets.daily_limit_usd = 0.000001;
    settings.budgets.chapter_limit_usd = 0.000001;
    settings.budgets.pause_on_exceed = true;
    pipeline_core::settings::save_settings(&f.pool, &settings)
        .await
        .unwrap();
    let chapter = f.chapter("1").await;
    assert!(
        generate_memory(&f.pool, &f.ws, &engine, &chapter.id, true)
            .await
            .is_err()
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        2,
        "budget checked before HTTP"
    );
    server.abort();
    f.close().await;
}

#[tokio::test]
async fn appearance_and_short_names_survive_folding_merging_and_prompt_context() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    let c2 = f.chapter("2").await;
    let mut d1 = doc("ch1");
    d1.characters = vec![MemoryCharacter {
        name: "Cổ Tam Thông".into(),
        aliases: vec!["Tiểu Tam Tử".into()],
        appearance: "Cậu bé tóc xanh lục, vóc dáng nhỏ nhắn".into(),
        ..Default::default()
    }];
    f.save(&c1, &d1).await;

    let ctx = prompt_context(&f.pool, &f.series, &c2.id, "Tam Thông chạy mau đi!")
        .await
        .unwrap();
    let raw = ctx.to_string();
    assert!(raw.contains("Cậu bé tóc xanh lục"), "{raw}");
    assert!(raw.contains("Cổ Tam Thông"), "{raw}");
    assert!(raw.contains("Tiểu Tam Tử"), "{raw}");

    let dup = upsert_character(&f.pool, None, &f.series.id, "Thiếu niên tóc xanh", &[], "", &[])
        .await
        .unwrap();
    let target = list_characters(&f.pool, &f.series.id)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Cổ Tam Thông")
        .unwrap();
    let rev = get_revision(&f.pool, &f.series.id).await.unwrap();
    merge_characters(&f.pool, &f.series.id, &dup.id, &target.id, rev)
        .await
        .unwrap();
    let memories = list_memories(&f.pool, &f.series.id).await.unwrap();
    assert_eq!(
        memories[0].document.characters[0].appearance,
        "Cậu bé tóc xanh lục, vóc dáng nhỏ nhắn"
    );
    f.close().await;
}

#[tokio::test]
async fn recent_characters_and_named_profiles_are_retained_and_prioritized() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    let c2 = f.chapter("2").await;
    let mut d1 = doc("ch1");
    d1.characters = vec![
        MemoryCharacter {
            name: "Trác Phàm".into(),
            appearance: "Thanh niên tóc đen".into(),
            ..Default::default()
        },
        MemoryCharacter {
            name: "Cổ Tam Thông".into(),
            appearance: "Cậu bé tóc xanh".into(),
            ..Default::default()
        },
    ];
    let page = f.page(&c1).await;
    apply_vision_dialogues(
        &f.pool,
        &[VisionPanelDialogues {
            page_id: page,
            panel_id: None,
            dialogues: vec![SceneDialogue {
                region_id: None,
                speaker: Some("Thiếu niên tóc xanh".into()),
                text_original: "Cô ơi!".into(),
                text_vi: "Cô ơi!".into(),
                emotion: "hồi hộp".into(),
                text_kind: "dialogue".into(),
            }],
        }],
    )
    .await
    .unwrap();
    f.save(&c1, &d1).await;

    // Even when hints only mention Trác Phàm, recent character Cổ Tam Thông stays in context.
    let retrieved = retrieve_context(&f.pool, &f.series.id, &c2.id, "Trác Phàm ra tay")
        .await
        .unwrap()
        .to_string();
    assert!(retrieved.contains("Cổ Tam Thông"), "{retrieved}");
    let ctx = prompt_context(&f.pool, &f.series, &c2.id, "Trác Phàm nói")
        .await
        .unwrap();
    let chars = ctx["characters"].as_array().unwrap();
    assert!(chars.iter().any(|c| c["name"] == "Cổ Tam Thông"));
    let named_pos = chars.iter().position(|c| c["name"] == "Cổ Tam Thông").unwrap();
    if let Some(generic_pos) = chars
        .iter()
        .position(|c| c["name"] == "Thiếu niên tóc xanh")
    {
        assert!(named_pos < generic_pos);
    }
    f.close().await;
}

#[tokio::test]
async fn short_name_speaker_resolves_to_existing_character_without_duplicating() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    let page = f.page(&c1).await;
    let tam_thong = upsert_character(&f.pool, None, &f.series.id, "Cổ Tam Thông", &[], "", &[])
        .await
        .unwrap();
    sqlx::query("INSERT INTO text_regions(id,page_id,polygon_json,src_text,translation) VALUES('r1',?,'[]','a','b')")
        .bind(&page)
        .execute(&f.pool)
        .await
        .unwrap();
    apply_ai_translations(
        &f.pool,
        &c1.id,
        &[DialogueTranslation {
            region_id: "r1".into(),
            translation: "Chạy mau!".into(),
            speaker: Some("Tam Thông".into()),
            emotion: "hồi hộp".into(),
            text_kind: "dialogue".into(),
        }],
    )
    .await
    .unwrap();
    let chars = list_characters(&f.pool, &f.series.id).await.unwrap();
    assert_eq!(chars.len(), 1);
    assert_eq!(chars[0].id, tam_thong.id);
    assert_eq!(
        list_text_regions(&f.pool, &page).await.unwrap()[0]
            .speaker_id
            .as_deref(),
        Some(tam_thong.id.as_str())
    );
    f.close().await;
}

#[tokio::test]
async fn approve_stale_memories_clears_stale_with_revision_check() {
    let f = Fixture::new().await;
    let c1 = f.chapter("1").await;
    let c2 = f.chapter("2").await;
    f.save(&c1, &doc("one")).await;
    f.save(&c2, &doc("two")).await;
    invalidate_source(&f.pool, &c1.id).await.unwrap();
    assert!(
        list_memories(&f.pool, &f.series.id)
            .await
            .unwrap()
            .iter()
            .all(|m| m.stale)
    );
    let rev = get_revision(&f.pool, &f.series.id).await.unwrap();
    assert!(approve_stale_memories(&f.pool, &f.series.id, rev - 1).await.is_err());
    let cleared = approve_stale_memories(&f.pool, &f.series.id, rev)
        .await
        .unwrap();
    assert_eq!(cleared, 2);
    assert!(
        list_memories(&f.pool, &f.series.id)
            .await
            .unwrap()
            .iter()
            .all(|m| !m.stale)
    );
    f.close().await;
}
