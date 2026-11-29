//! Language style regression tests: prompt rules, speech rules and save_project validation.
//! Pure functions plus an isolated temp workspace/SQLite; no providers, keyring, FFmpeg or Python.
use pipeline_core::Workspace;
use pipeline_core::db::*;
use pipeline_core::language::{WritingTask, instructions, is_active, spoken_rules, system_prompt};
use pipeline_core::models::*;
use pipeline_core::project::save_project;
use pipeline_core::tts::pronunciation_text;

const SAFETY_MARKERS: [&str; 4] = [
    "miệt thị vùng miền, dân tộc, giới tính, tôn giáo hay khuyết tật",
    "không tả tình dục",
    "không nhắc hoặc xúc phạm người thật",
    "không dùng lời lẽ tục tĩu nhắm vào trẻ em",
];

const BOTH_TASKS: [WritingTask; 2] = [WritingTask::Translation, WritingTask::Narration];

// ---------- helpers ----------

fn single_option_styles() -> Vec<(&'static str, LanguageStyle)> {
    vec![
        (
            "region northern",
            LanguageStyle {
                region: Region::Northern,
                ..Default::default()
            },
        ),
        (
            "region central",
            LanguageStyle {
                region: Region::Central,
                ..Default::default()
            },
        ),
        (
            "region southern",
            LanguageStyle {
                region: Region::Southern,
                ..Default::default()
            },
        ),
        (
            "region mekong",
            LanguageStyle {
                region: Region::Mekong,
                ..Default::default()
            },
        ),
        (
            "trend_slang",
            LanguageStyle {
                trend_slang: true,
                ..Default::default()
            },
        ),
        (
            "teencode",
            LanguageStyle {
                teencode: true,
                ..Default::default()
            },
        ),
        (
            "cheeky",
            LanguageStyle {
                cheeky: true,
                ..Default::default()
            },
        ),
        (
            "profanity 1",
            LanguageStyle {
                profanity: 1,
                ..Default::default()
            },
        ),
        (
            "profanity 3",
            LanguageStyle {
                profanity: 3,
                ..Default::default()
            },
        ),
        (
            "one phrase",
            LanguageStyle {
                phrases: vec![TrendPhrase {
                    phrase: "flex".into(),
                    meaning: String::new(),
                }],
                ..Default::default()
            },
        ),
        (
            "avoid word",
            LanguageStyle {
                avoid: "đéo".into(),
                ..Default::default()
            },
        ),
    ]
}

fn combined_style() -> LanguageStyle {
    LanguageStyle {
        region: Region::Mekong,
        trend_slang: true,
        teencode: true,
        cheeky: true,
        profanity: 3,
        phrases: vec![TrendPhrase {
            phrase: "flex".into(),
            meaning: "khoe khoang".into(),
        }],
        avoid: "đéo".into(),
    }
}

/// Parses the abbreviation list that the teencode instruction offers to the model.
fn offered_abbreviations(text: &str) -> Vec<String> {
    let (_, rest) = text
        .split_once("Chỉ dùng các chữ viết tắt sau để giọng đọc phát âm đúng: ")
        .unwrap_or_else(|| panic!("teencode abbreviation list missing from: {text}"));
    let (list, _) = rest
        .split_once(". Không viết tắt")
        .expect("abbreviation list terminator");
    list.split(", ").map(str::to_string).collect()
}

fn pairs(rules: &[Pronunciation]) -> Vec<(String, String)> {
    rules
        .iter()
        .map(|r| (r.written.clone(), r.spoken.clone()))
        .collect()
}

fn rule(written: &str, spoken: &str) -> Pronunciation {
    Pronunciation {
        written: written.into(),
        spoken: spoken.into(),
    }
}

fn character(name: &str, pronunciation: &str, aliases: &[&str]) -> CharacterRecord {
    CharacterRecord {
        id: format!("char-{name}"),
        series_id: "series".into(),
        name: name.into(),
        aliases: aliases.iter().map(|a| a.to_string()).collect(),
        description: String::new(),
        ref_panel_ids: Vec::new(),
        profile: CharacterProfile {
            pronunciation: pronunciation.into(),
            ..Default::default()
        },
        created_at: String::new(),
    }
}

/// Speech with the teencode style on, as the TTS path builds it.
fn speak(
    text: &str,
    style: &LanguageStyle,
    user: &[Pronunciation],
    chars: &[CharacterRecord],
) -> String {
    pronunciation_text(text, &spoken_rules(style, user, chars), chars)
}

fn teencode_style(profanity: u8) -> LanguageStyle {
    LanguageStyle {
        teencode: true,
        profanity,
        ..Default::default()
    }
}

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
    chapter: Chapter,
}

impl Fixture {
    async fn new() -> Self {
        let ws = Workspace::new(
            std::env::temp_dir().join(format!("language-style-{}", uuid::Uuid::new_v4())),
        );
        ws.ensure_initialized().unwrap();
        let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
        let series = create_series(&pool, "Test series", "ko", ReadingDirection::Rtl, "")
            .await
            .unwrap();
        let chapter = upsert_chapter(&pool, &series.id, "1", "").await.unwrap();
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES ('page', ?, 0, 'page.png', 'hash', 800, 1200)")
            .bind(&chapter.id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO panels (id, page_id, idx, bbox_json) VALUES ('talk', 'page', 0, '{\"x\":0,\"y\":0,\"w\":800,\"h\":300}')")
            .execute(&pool)
            .await
            .unwrap();
        Self {
            pool,
            ws,
            series,
            chapter,
        }
    }

    async fn stored_series(&self) -> Series {
        get_series_by_id(&self.pool, &self.series.id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn settings(&self) -> ProjectSettings {
        self.stored_series().await.project_settings
    }

    async fn save(&self, settings: &ProjectSettings) -> anyhow::Result<Series> {
        save_project(
            &self.pool,
            &self.series.id,
            &self.series.name,
            "ko",
            ReadingDirection::Rtl,
            "",
            AudioMode::Narration,
            settings,
        )
        .await
    }

    /// Whole series row as JSON, so any column change is visible.
    async fn snapshot(&self) -> serde_json::Value {
        serde_json::to_value(self.stored_series().await).unwrap()
    }

    async fn seed_audio(&self) {
        let rows = replace_script_segments_for_panels(
            &self.pool,
            &self.chapter.id,
            &["talk".into()],
            &["talk".into()],
            &[("Lời kể".into(), vec!["talk".into()], "hash".into())],
        )
        .await
        .unwrap();
        update_script_segment_audio(&self.pool, &rows[0].id, "audio.wav", 1000)
            .await
            .unwrap();
    }

    async fn segment(&self) -> ScriptSegmentRecord {
        list_script_segments(&self.pool, &self.chapter.id)
            .await
            .unwrap()
            .remove(0)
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

// ---------- criterion 1: default style changes nothing ----------

#[test]
fn default_style_is_inactive_and_adds_no_instructions() {
    let style = LanguageStyle::default();
    assert!(!is_active(&style));
    let base = "Dịch sang tiếng Việt, giữ xưng hô.\n\n  Dòng thứ hai  có khoảng trắng kép.\n";
    for task in BOTH_TASKS {
        assert_eq!(instructions(&style, task), None);
        assert_eq!(system_prompt(base, &style, task), base);
    }
    // The shipped project default is the same inactive style.
    assert_eq!(ProjectSettings::default().language, style);
}

#[test]
fn default_style_speech_rules_are_exactly_the_user_rules() {
    let user = vec![rule("Jin", "Chin"), rule("ko", "cô")];
    let chars = vec![character("Sung Jin-Woo", "Xung Chin U", &["Jin"])];
    let rules = spoken_rules(&LanguageStyle::default(), &user, &chars);
    assert_eq!(pairs(&rules), pairs(&user));
    assert_eq!(
        pairs(&spoken_rules(&LanguageStyle::default(), &[], &[])),
        vec![]
    );
}

#[test]
fn project_settings_json_without_language_loads_the_default_style() {
    let json = r#"{"genre":"Tu tiên","emotion_level":4,"pronunciations":[{"written":"Jin","spoken":"Chin"}]}"#;
    let settings: ProjectSettings = serde_json::from_str(json).unwrap();
    assert_eq!(settings.genre, "Tu tiên");
    assert_eq!(settings.emotion_level, 4);
    assert_eq!(settings.language, LanguageStyle::default());
    assert!(!is_active(&settings.language));
}

#[tokio::test]
async fn stored_series_without_language_key_loads_the_default_style() {
    let f = Fixture::new().await;
    sqlx::query("UPDATE series SET project_settings_json = ? WHERE id = ?")
        .bind(r#"{"genre":"Tu tiên","emotion_level":4}"#)
        .bind(&f.series.id)
        .execute(&f.pool)
        .await
        .unwrap();
    let stored = f.stored_series().await;
    assert_eq!(stored.project_settings.genre, "Tu tiên");
    assert_eq!(stored.project_settings.language, LanguageStyle::default());
    assert!(!is_active(&stored.project_settings.language));
    for task in BOTH_TASKS {
        assert_eq!(instructions(&stored.project_settings.language, task), None);
    }
    f.close().await;
}

// ---------- criterion 2: each option alone activates; blank text does not ----------

#[test]
fn each_option_alone_makes_the_style_active() {
    for (label, style) in single_option_styles() {
        assert!(is_active(&style), "{label} alone must activate the style");
        for task in BOTH_TASKS {
            assert!(
                instructions(&style, task).is_some(),
                "{label} alone must add instructions"
            );
        }
    }
}

#[test]
fn whitespace_only_phrase_or_avoid_text_does_not_activate_the_style() {
    let blank_phrase = LanguageStyle {
        phrases: vec![TrendPhrase {
            phrase: "  \t ".into(),
            meaning: String::new(),
        }],
        ..Default::default()
    };
    let blank_phrase_with_meaning = LanguageStyle {
        phrases: vec![TrendPhrase {
            phrase: "   ".into(),
            meaning: "nghĩa không có từ".into(),
        }],
        ..Default::default()
    };
    let blank_avoid = LanguageStyle {
        avoid: " \n\t ".into(),
        ..Default::default()
    };
    for (label, style) in [
        ("blank phrase", &blank_phrase),
        ("blank phrase with meaning", &blank_phrase_with_meaning),
        ("blank avoid", &blank_avoid),
    ] {
        assert!(!is_active(style), "{label} must not activate the style");
        for task in BOTH_TASKS {
            assert_eq!(instructions(style, task), None, "{label} must add nothing");
        }
    }
    // A real phrase next to a blank one still activates the style.
    let mixed = LanguageStyle {
        phrases: vec![
            TrendPhrase {
                phrase: " ".into(),
                meaning: String::new(),
            },
            TrendPhrase {
                phrase: "flex".into(),
                meaning: String::new(),
            },
        ],
        ..Default::default()
    };
    assert!(is_active(&mixed));
}

// ---------- criterion 3: instruction text ----------

#[test]
fn each_region_yields_its_own_dialect_instructions() {
    let regions = [
        (Region::Northern, "Giọng miền Bắc"),
        (Region::Central, "Giọng miền Trung"),
        (Region::Southern, "Giọng miền Nam"),
        (Region::Mekong, "Giọng miền Tây"),
    ];
    let mut texts = Vec::new();
    for (region, marker) in regions {
        let style = LanguageStyle {
            region,
            ..Default::default()
        };
        let text = instructions(&style, WritingTask::Translation).unwrap();
        assert!(text.contains(marker), "{region:?} must mention {marker}");
        for (other, other_marker) in regions {
            if other != region {
                assert!(
                    !text.contains(other_marker),
                    "{region:?} must not carry {other_marker}"
                );
            }
        }
        texts.push(text);
    }
    for i in 0..texts.len() {
        for j in (i + 1)..texts.len() {
            assert_ne!(texts[i], texts[j]);
        }
    }
    // Standard region adds no regional marker at all.
    let standard = LanguageStyle {
        profanity: 1,
        ..Default::default()
    };
    let text = instructions(&standard, WritingTask::Translation).unwrap();
    for (_, marker) in regions {
        assert!(!text.contains(marker));
    }
}

#[test]
fn each_profanity_level_yields_its_own_instructions() {
    let markers = [
        (0u8, "Không chửi thề"),
        (1, "mức NHẸ"),
        (2, "mức VỪA"),
        (3, "mức NẶNG ĐÔ"),
    ];
    for (level, marker) in markers {
        // Level 0 alone is inactive, so pair every level with cheeky to keep the style on.
        let style = LanguageStyle {
            profanity: level,
            cheeky: true,
            ..Default::default()
        };
        let text = instructions(&style, WritingTask::Narration).unwrap();
        assert!(text.contains(marker), "level {level} must contain {marker}");
        for (other, other_marker) in markers {
            if other != level {
                assert!(
                    !text.contains(other_marker),
                    "level {level} must not contain level {other} text"
                );
            }
        }
    }
}

#[test]
fn translation_and_narration_have_their_own_task_rules() {
    let style = LanguageStyle {
        trend_slang: true,
        ..Default::default()
    };
    let translation = instructions(&style, WritingTask::Translation).unwrap();
    let narration = instructions(&style, WritingTask::Narration).unwrap();
    assert!(translation.contains("giữ đúng nghĩa"));
    assert!(translation.contains("không thêm sự kiện"));
    assert!(!translation.contains("chapter_summary"));
    assert!(narration.contains("`chapter_summary`"));
    assert!(narration.contains("trung tính"));
    assert!(!narration.contains("giữ đúng nghĩa"));
}

#[test]
fn teencode_offers_swear_abbreviations_only_from_profanity_two() {
    const SAFE: [&str; 16] = [
        "ko", "hok", "đc", "dc", "vk", "ck", "ny", "mn", "ae", "cx", "vs", "bh", "trc", "ntn", "j",
        "z",
    ];
    const SWEAR: [&str; 7] = ["vl", "vcl", "vkl", "đm", "dm", "đcm", "cmn"];
    for profanity in 0..=3u8 {
        let offered = offered_abbreviations(
            &instructions(&teencode_style(profanity), WritingTask::Narration).unwrap(),
        );
        for s in SAFE {
            assert!(
                offered.iter().any(|o| o == s),
                "profanity {profanity}: {s} must be offered"
            );
        }
        for s in SWEAR {
            assert_eq!(
                offered.iter().any(|o| o == s),
                profanity >= 2,
                "profanity {profanity}: swear abbreviation {s} offered only from level 2"
            );
        }
    }
}

#[test]
fn without_teencode_the_text_asks_for_full_words() {
    for profanity in 0..=3u8 {
        let style = LanguageStyle {
            trend_slang: true,
            teencode: false,
            profanity,
            ..Default::default()
        };
        for task in BOTH_TASKS {
            let text = instructions(&style, task).unwrap();
            assert!(text.contains("Viết đầy đủ chữ để giọng đọc phát âm đúng"));
            assert!(text.contains("không teencode"));
            assert!(
                !text.contains("Chỉ dùng các chữ viết tắt sau"),
                "no abbreviation list may be offered without teencode"
            );
        }
    }
}

#[test]
fn custom_phrases_with_and_without_meaning_and_avoid_list_appear() {
    let style = LanguageStyle {
        phrases: vec![
            TrendPhrase {
                phrase: " flex ".into(),
                meaning: "khoe khoang".into(),
            },
            TrendPhrase {
                phrase: "out trình".into(),
                meaning: "  ".into(),
            },
            TrendPhrase {
                phrase: "   ".into(),
                meaning: "bỏ qua".into(),
            },
        ],
        avoid: " đéo, vãi nè \n".into(),
        ..Default::default()
    };
    let text = instructions(&style, WritingTask::Translation).unwrap();
    assert!(text.contains("“flex” (khoe khoang)"));
    assert!(text.contains("“out trình”"));
    assert!(
        !text.contains("“out trình” ("),
        "blank meaning adds no brackets"
    );
    assert!(
        !text.contains("bỏ qua"),
        "whitespace-only phrase must be dropped"
    );
    assert!(!text.contains("“”"));
    assert!(text.contains("TUYỆT ĐỐI không dùng các từ/câu sau: đéo, vãi nè."));

    let bare = LanguageStyle {
        trend_slang: true,
        ..Default::default()
    };
    let bare_text = instructions(&bare, WritingTask::Translation).unwrap();
    assert!(!bare_text.contains("Từ/câu người dùng muốn có"));
    assert!(!bare_text.contains("TUYỆT ĐỐI không dùng"));
}

#[test]
fn safety_limits_are_present_for_every_active_style() {
    let mut styles = single_option_styles();
    styles.push(("combined", combined_style()));
    for (label, style) in styles {
        for task in BOTH_TASKS {
            let text = instructions(&style, task).unwrap();
            for marker in SAFETY_MARKERS {
                assert!(text.contains(marker), "{label} / {task:?} lacks: {marker}");
            }
        }
    }
}

#[test]
fn system_prompt_appends_the_style_to_the_base_text_when_active() {
    let base = "Nhiệm vụ gốc.";
    let style = LanguageStyle {
        cheeky: true,
        ..Default::default()
    };
    let prompt = system_prompt(base, &style, WritingTask::Narration);
    assert!(prompt.starts_with(base));
    assert_eq!(
        prompt,
        format!(
            "{base}\n\n{}",
            instructions(&style, WritingTask::Narration).unwrap()
        )
    );
}

// ---------- criterion 4: speech ----------

#[test]
fn teencode_abbreviations_are_spoken_in_full() {
    let style = teencode_style(2);
    assert_eq!(speak("ko đc vk", &style, &[], &[]), "không được vợ");
    assert_eq!(speak("Ko", &style, &[], &[]), "Không");
    assert_eq!(speak("VL", &style, &[], &[]), "vãi");
    // Expansion keeps the words around the abbreviation intact.
    assert_eq!(
        speak("Hắn nói ko đc!", &style, &[], &[]),
        "Hắn nói không được!"
    );
}

#[test]
fn ambiguous_capitals_and_non_abbreviations_are_spoken_unchanged() {
    let style = teencode_style(2);
    for text in ["Z", "NY", "DC", "50 kg", "kokoro"] {
        assert_eq!(
            speak(text, &style, &[], &[]),
            text,
            "{text} must not change"
        );
    }
    // Same words inside a sentence that also contains a real abbreviation.
    assert_eq!(speak("kokoro ko", &style, &[], &[]), "kokoro không");
    assert_eq!(
        speak("Z và NY, DC 50 kg", &style, &[], &[]),
        "Z và NY, DC 50 kg"
    );
}

#[test]
fn user_pronunciation_rule_wins_over_builtin_expansion() {
    let style = teencode_style(2);
    let user = vec![rule("ko", "kô")];
    assert_eq!(speak("ko đc", &style, &user, &[]), "kô được");
}

#[test]
fn character_name_or_alias_equal_to_an_abbreviation_is_not_replaced() {
    let style = teencode_style(2);
    let chars = vec![
        character("Ny", "", &[]),
        character("Sung Jin-Woo", "", &["vk"]),
    ];
    // A character named "Ny" (no own pronunciation) keeps its name; "ny" is not expanded.
    assert_eq!(speak("Ny đi học", &style, &[], &chars), "Ny đi học");
    // An alias "vk" is a name too, so it is not expanded to "vợ".
    assert_eq!(speak("vk đi", &style, &[], &chars), "vk đi");
    // Other abbreviations still expand next to the names.
    assert_eq!(speak("Ny ko", &style, &[], &chars), "Ny không");
    // With its own pronunciation the name is read as set, never as the abbreviation expansion.
    let with_pron = vec![character("Ny", "Nờ-i", &["vk"])];
    assert_eq!(
        speak("Ny và vk ko", &style, &[], &with_pron),
        "Nờ-i và Nờ-i không"
    );
}

#[test]
fn user_rule_reserves_only_its_exact_spelling_for_lowercase_ko() {
    let style = teencode_style(2);
    let user = vec![rule("ko", "kô")];
    // The user's reading applies to the exact spelling they declared.
    assert_eq!(speak("ko", &style, &user, &[]), "kô");
    // "Ko" was never declared by the user, so the built-in expansion still applies.
    assert_eq!(speak("Ko", &style, &user, &[]), "Không");
    assert_eq!(speak("Ko đc", &style, &user, &[]), "Không được");
}

#[test]
fn user_rule_reserves_only_its_exact_spelling_for_uppercase_vl() {
    let style = teencode_style(2);
    let user = vec![rule("VL", "vê eo")];
    // The user's reading applies to the exact spelling "VL".
    assert_eq!(speak("VL", &style, &user, &[]), "vê eo");
    // "vl" was not declared by the user, so the built-in expansion still applies.
    assert_eq!(speak("vl", &style, &user, &[]), "vãi");
    assert_eq!(speak("VL vl", &style, &user, &[]), "vê eo vãi");
}

#[test]
fn character_named_ny_is_kept_while_lowercase_ny_expands() {
    let style = teencode_style(2);
    let chars = vec![character("Ny", "", &[])];
    // The character's exact spelling is kept.
    assert_eq!(speak("Ny", &style, &[], &chars), "Ny");
    // Lowercase "ny" was not declared by the character, so it expands.
    assert_eq!(speak("ny", &style, &[], &chars), "người yêu");
    assert_eq!(speak("Ny và ny", &style, &[], &chars), "Ny và người yêu");
}

// ---------- criterion 5: save_project ----------

#[tokio::test]
async fn save_rejects_invalid_language_style_and_changes_nothing() {
    let f = Fixture::new().await;
    f.seed_audio().await;
    let before = f.snapshot().await;
    let cases: Vec<(&str, LanguageStyle, &str)> = vec![
        (
            "profanity 4",
            LanguageStyle {
                profanity: 4,
                ..Default::default()
            },
            "Mức độ chửi thề",
        ),
        (
            "101 phrases",
            LanguageStyle {
                phrases: (0..101)
                    .map(|i| TrendPhrase {
                        phrase: format!("cụm {i}"),
                        meaning: String::new(),
                    })
                    .collect(),
                ..Default::default()
            },
            "Tối đa 100",
        ),
        (
            "phrase of 81 characters",
            LanguageStyle {
                phrases: vec![TrendPhrase {
                    phrase: "a".repeat(81),
                    meaning: String::new(),
                }],
                ..Default::default()
            },
            "Mỗi từ trend",
        ),
        (
            "meaning of 201 characters",
            LanguageStyle {
                phrases: vec![TrendPhrase {
                    phrase: "flex".into(),
                    meaning: "a".repeat(201),
                }],
                ..Default::default()
            },
            "Mỗi từ trend",
        ),
        (
            "avoid text of 1001 characters",
            LanguageStyle {
                avoid: "a".repeat(1001),
                ..Default::default()
            },
            "Danh sách từ cần tránh",
        ),
    ];
    for (label, language, expected) in cases {
        let mut settings = f.settings().await;
        settings.language = language;
        let err = f
            .save(&settings)
            .await
            .err()
            .unwrap_or_else(|| panic!("{label} must be rejected"))
            .to_string();
        assert!(err.contains(expected), "{label}: unexpected error {err}");
        assert_eq!(
            f.snapshot().await,
            before,
            "{label} must not change the series row"
        );
        assert_eq!(
            f.segment().await.audio_file.as_deref(),
            Some("audio.wav"),
            "{label} must not clear audio"
        );
    }
    f.close().await;
}

#[tokio::test]
async fn save_accepts_limit_values_and_persists_a_valid_style() {
    let f = Fixture::new().await;
    let limits = LanguageStyle {
        region: Region::Southern,
        trend_slang: true,
        teencode: true,
        cheeky: true,
        profanity: 3,
        phrases: (0..100)
            .map(|i| TrendPhrase {
                phrase: if i == 0 {
                    "á".repeat(80)
                } else {
                    format!("cụm {i}")
                },
                meaning: if i == 0 {
                    "ộ".repeat(200)
                } else {
                    String::new()
                },
            })
            .collect(),
        avoid: "ộ".repeat(1000),
    };
    let mut settings = f.settings().await;
    settings.language = limits.clone();
    f.save(&settings).await.unwrap();
    assert_eq!(f.stored_series().await.project_settings.language, limits);

    let json: String = sqlx::query_scalar("SELECT project_settings_json FROM series WHERE id = ?")
        .bind(&f.series.id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let persisted: ProjectSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(persisted.language, limits);
    assert_eq!(persisted.language.phrases.len(), 100);
    f.close().await;
}

#[tokio::test]
async fn switching_style_on_or_off_clears_existing_segment_audio() {
    let f = Fixture::new().await;
    f.seed_audio().await;
    let mut settings = f.settings().await;
    settings.language = LanguageStyle {
        teencode: true,
        ..Default::default()
    };
    f.save(&settings).await.unwrap();
    let segment = f.segment().await;
    assert_eq!(
        segment.audio_file, None,
        "inactive -> active must clear audio"
    );
    assert_eq!(segment.duration_ms, None);

    f.seed_audio().await;
    assert!(f.segment().await.audio_file.is_some());
    let mut settings = f.settings().await;
    settings.language = LanguageStyle::default();
    f.save(&settings).await.unwrap();
    let segment = f.segment().await;
    assert_eq!(
        segment.audio_file, None,
        "active -> inactive must clear audio"
    );
    assert_eq!(segment.duration_ms, None);
    f.close().await;
}

#[tokio::test]
async fn changing_between_active_styles_or_unrelated_settings_keeps_segment_audio() {
    let f = Fixture::new().await;
    // Unrelated setting while the style is inactive keeps audio.
    f.seed_audio().await;
    let mut settings = f.settings().await;
    settings.genre = "Tu tiên".into();
    f.save(&settings).await.unwrap();
    assert_eq!(f.segment().await.audio_file.as_deref(), Some("audio.wav"));

    // Turn the style on (this clears audio), then add audio again.
    let first = LanguageStyle {
        region: Region::Southern,
        teencode: true,
        profanity: 1,
        ..Default::default()
    };
    let mut settings = f.settings().await;
    settings.language = first;
    f.save(&settings).await.unwrap();
    f.seed_audio().await;
    assert_eq!(f.segment().await.audio_file.as_deref(), Some("audio.wav"));

    // Active -> different active style keeps audio.
    let second = LanguageStyle {
        region: Region::Mekong,
        trend_slang: true,
        profanity: 3,
        phrases: vec![TrendPhrase {
            phrase: "flex".into(),
            meaning: "khoe".into(),
        }],
        avoid: "đéo".into(),
        ..Default::default()
    };
    let mut settings = f.settings().await;
    settings.language = second.clone();
    f.save(&settings).await.unwrap();
    let segment = f.segment().await;
    assert_eq!(segment.audio_file.as_deref(), Some("audio.wav"));
    assert_eq!(segment.duration_ms, Some(1000));
    assert_eq!(f.stored_series().await.project_settings.language, second);

    // Unrelated setting while the style stays active keeps audio and the style.
    let mut settings = f.settings().await;
    settings.genre = "Kinh dị".into();
    f.save(&settings).await.unwrap();
    assert_eq!(f.segment().await.audio_file.as_deref(), Some("audio.wav"));
    let stored = f.stored_series().await.project_settings;
    assert_eq!(stored.genre, "Kinh dị");
    assert_eq!(stored.language, second);
    f.close().await;
}
