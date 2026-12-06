//! Project authoring settings and the dialogue-based script path.
use crate::db::{self, SqlitePool};
use crate::models::*;
use anyhow::{Context, Result, ensure};

/// AI-only drafts can be rebuilt after Vision changes the kept panels. Preserve reviewed
/// text/audio and require confirmation for an audio-mode switch.
pub fn script_replacement_needs_confirmation(chapter: &Chapter, mode: AudioMode, segments: &[ScriptSegmentRecord]) -> bool {
    !segments.is_empty() && (chapter.script_audio_mode != mode
        || (chapter.story_revision != chapter.script_story_revision
            && segments.iter().any(|s| s.edited || s.audio_file.is_some())))
}

pub fn validate_tts(config: &TtsConfig) -> Result<()> {
    ensure!(
        config.speed.is_finite() && (0.25..=4.0).contains(&config.speed),
        "Tốc độ phải từ 0.25 đến 4."
    );
    ensure!(
        config.backend != TtsBackend::Local || (0.5..=2.0).contains(&config.speed),
        "Tốc độ Edge/local phải từ 0.5 đến 2."
    );
    ensure!(
        config.pitch.is_finite() && (-12.0..=12.0).contains(&config.pitch),
        "Cao độ phải từ -12 đến 12 bán cung."
    );
    ensure!(
        config.volume.is_finite() && (0.0..=2.0).contains(&config.volume),
        "Âm lượng phải từ 0 đến 2."
    );
    Ok(())
}

pub fn parse_daily_slots(raw: &str) -> Result<Vec<(u8, u8)>> {
    let mut slots = Vec::new();
    for part in raw.split([',', ';', '\n']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (hh_str, mm_str) = trimmed
            .split_once(':')
            .context("Khung giờ vàng phải có dạng HH:MM (ví dụ: 11:30, 19:30).")?;
        let hh: u8 = hh_str
            .trim()
            .parse()
            .ok()
            .filter(|&h| h < 24)
            .context("Giờ trong khung giờ vàng phải từ 00 đến 23.")?;
        let mm: u8 = mm_str
            .trim()
            .parse()
            .ok()
            .filter(|&m| m < 60)
            .context("Phút trong khung giờ vàng phải từ 00 đến 59.")?;
        if !slots.contains(&(hh, mm)) {
            slots.push((hh, mm));
        }
    }
    slots.sort_unstable();
    Ok(slots)
}

pub fn validate_automation(settings: &AutomationSettings) -> Result<()> {
    ensure!(
        settings.target_minutes.is_finite() && (1.0..=30.0).contains(&settings.target_minutes),
        "Thời lượng mục tiêu phải từ 1 đến 30 phút."
    );
    ensure!(
        settings.bgm_volume.is_finite() && (0.0..=1.0).contains(&settings.bgm_volume),
        "Âm lượng nhạc nền phải từ 0 đến 1."
    );
    ensure!(
        settings.logo_opacity.is_finite() && (0.1..=1.0).contains(&settings.logo_opacity),
        "Độ rõ của logo phải từ 0.1 đến 1."
    );
    ensure!(
        matches!(
            settings.youtube_privacy.as_str(),
            "private" | "unlisted" | "public"
        ),
        "Chế độ hiển thị YouTube tự động không hợp lệ."
    );
    ensure!(
        !settings.youtube_category_id.is_empty()
            && settings.youtube_category_id.bytes().all(|b| b.is_ascii_digit()),
        "Danh mục YouTube tự động không hợp lệ."
    );
    ensure!(
        settings.youtube_schedule_interval_hours.is_finite()
            && (0.25..=168.0).contains(&settings.youtube_schedule_interval_hours),
        "Khoảng cách hẹn giờ đăng YouTube phải từ 0.25 đến 168 giờ."
    );
    if (settings.upload_youtube || settings.upload_youtube_shorts)
        && settings.youtube_schedule_mode == YoutubeScheduleMode::DailySlots
    {
        let slots = parse_daily_slots(&settings.youtube_daily_slots)?;
        ensure!(
            !slots.is_empty(),
            "Nhập ít nhất một khung giờ vàng hợp lệ (ví dụ: 11:30, 19:30)."
        );
    }
    let ac = &settings.auto_crop;
    ensure!(
        ac.first_page_top_pct.is_finite()
            && (0.0..=80.0).contains(&ac.first_page_top_pct)
            && ac.last_page_bottom_pct.is_finite()
            && (0.0..=80.0).contains(&ac.last_page_bottom_pct)
            && ac.all_pages_top_pct.is_finite()
            && (0.0..=45.0).contains(&ac.all_pages_top_pct)
            && ac.all_pages_bottom_pct.is_finite()
            && (0.0..=45.0).contains(&ac.all_pages_bottom_pct)
            && (ac.all_pages_top_pct + ac.all_pages_bottom_pct) <= 80.0,
        "Tỷ lệ tự cắt ảnh không hợp lệ (đầu/cuối trang riêng 0–80%, mọi trang 0–45%)."
    );
    Ok(())
}

pub fn validate_video_card(label: &str, card: &VideoCard) -> Result<()> {
    ensure!(
        card.pause_ms <= 60_000,
        "{label}: thời gian chờ/giữ ảnh phải từ 0 đến 60000 ms."
    );
    ensure!(
        card.text.chars().count() <= 1_000,
        "{label}: lời thoại không được vượt quá 1000 ký tự."
    );
    Ok(())
}

pub fn validate_shorts_settings(settings: &ShortsSettings) -> Result<()> {
    ensure!(
        (10..=120).contains(&settings.min_duration_sec),
        "Video Short: thời lượng tối thiểu phải từ 10 đến 120 giây."
    );
    ensure!(
        (15..=180).contains(&settings.max_duration_sec),
        "Video Short: thời lượng tối đa phải từ 15 đến 180 giây."
    );
    ensure!(
        settings.min_duration_sec <= settings.max_duration_sec,
        "Video Short: thời lượng tối thiểu không được lớn hơn tối đa."
    );
    ensure!(
        (settings.min_duration_sec..=settings.max_duration_sec)
            .contains(&settings.target_duration_sec),
        "Video Short: thời lượng mục tiêu phải nằm trong khoảng tối thiểu – tối đa."
    );
    ensure!(
        (1..=10).contains(&settings.max_highlights),
        "Video Short: số đoạn highlight tối đa phải từ 1 đến 10."
    );
    validate_video_card("Mở đầu Video Short", &settings.intro)?;
    validate_video_card("Kết thúc Video Short", &settings.outro)?;
    Ok(())
}

pub async fn save_project(
    pool: &SqlitePool,
    series_id: &str,
    name: &str,
    source_lang: &str,
    reading_dir: ReadingDirection,
    style_prompt: &str,
    audio_mode: AudioMode,
    settings: &ProjectSettings,
) -> Result<Series> {
    ensure!(
        !name.trim().is_empty(),
        "Tên bộ truyện không được để trống."
    );
    ensure!(
        (1..=5).contains(&settings.emotion_level),
        "Mức cảm xúc phải từ 1 đến 5."
    );
    ensure!(
        settings.english_title.trim().chars().count() <= 120,
        "Tên tiếng Anh tối đa 120 ký tự."
    );
    validate_tts(&settings.tts)?;
    validate_automation(&settings.automation)?;
    validate_video_card("Mở đầu video", &settings.intro)?;
    validate_video_card("Kết thúc video", &settings.outro)?;
    validate_shorts_settings(&settings.shorts)?;
    crate::language::validate(&settings.language)?;
    let previous = db::get_series_by_id(pool, series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")?;
    let json = serde_json::to_string(settings)?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE series SET name = ?, source_lang = ?, reading_dir = ?, style_prompt = ?, audio_mode = ?, project_settings_json = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(name.trim()).bind(source_lang).bind(reading_dir.as_str()).bind(style_prompt)
        .bind(audio_mode.as_str()).bind(json).bind(series_id).execute(&mut *tx).await?;
    // Retain scripts/translations and user edits; changed inputs must be processed again.
    sqlx::query("UPDATE jobs SET status = 'stale' WHERE chapter_id IN (SELECT id FROM chapters WHERE series_id = ?) AND step IN ('tts', 'timeline_render', 'publish_youtube') AND status = 'succeeded'")
        .bind(series_id).execute(&mut *tx).await?;
    if previous.project_settings.emotion_level != settings.emotion_level
        || serde_json::to_value(&previous.project_settings.tts)?
            != serde_json::to_value(&settings.tts)?
        || serde_json::to_value(&previous.project_settings.pronunciations)?
            != serde_json::to_value(&settings.pronunciations)?
        // Turning a style on or off changes how abbreviations are spoken.
        || crate::language::is_active(&previous.project_settings.language)
            != crate::language::is_active(&settings.language)
    {
        sqlx::query("UPDATE script_segments SET audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE chapter_id IN (SELECT id FROM chapters WHERE series_id = ?)")
            .bind(series_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    db::get_series_by_id(pool, series_id)
        .await?
        .context("Không tìm thấy bộ truyện.")
}

pub async fn set_chapter_audio_mode(
    pool: &SqlitePool,
    chapter_id: &str,
    mode: Option<AudioMode>,
) -> Result<Chapter> {
    sqlx::query("UPDATE chapters SET audio_mode = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(mode.map(AudioMode::as_str))
        .bind(chapter_id)
        .execute(pool)
        .await?;
    db::get_chapter_by_id(pool, chapter_id)
        .await?
        .context("Không tìm thấy chương.")
}

pub async fn save_character_profile(
    pool: &SqlitePool,
    id: &str,
    profile: &CharacterProfile,
) -> Result<()> {
    let series_id: String = sqlx::query_scalar("SELECT series_id FROM characters WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    validate_character_profile(pool, &series_id, Some(id), profile).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE characters SET profile_json = ? WHERE id = ?")
        .bind(serde_json::to_string(profile)?)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE script_segments SET audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE chapter_id IN (SELECT c.id FROM chapters c JOIN characters ch ON c.series_id = ch.series_id WHERE ch.id = ?)")
        .bind(id).execute(&mut *tx).await?;
    sqlx::query("UPDATE jobs SET status = 'stale' WHERE chapter_id IN (SELECT c.id FROM chapters c JOIN characters ch ON c.series_id = ch.series_id WHERE ch.id = ?) AND status = 'succeeded' AND step IN ('tts', 'timeline_render', 'publish_youtube')")
        .bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn validate_character_profile(
    pool: &SqlitePool,
    series_id: &str,
    id: Option<&str>,
    profile: &CharacterProfile,
) -> Result<()> {
    if let Some(voice) = &profile.voice {
        ensure!(
            voice.speed.is_finite() && (0.25..=4.0).contains(&voice.speed),
            "Tốc độ nhân vật phải từ 0.25 đến 4."
        );
        ensure!(
            voice.backend != Some(TtsBackend::Local) || (0.5..=2.0).contains(&voice.speed),
            "Tốc độ nhân vật dùng Edge/local phải từ 0.5 đến 2."
        );
        ensure!(
            voice.pitch.is_finite() && (-12.0..=12.0).contains(&voice.pitch),
            "Cao độ nhân vật phải từ -12 đến 12."
        );
    }
    let mut targets = std::collections::HashSet::new();
    for pair in &profile.pronouns {
        ensure!(
            !pair.self_pronoun.trim().is_empty() && !pair.other_pronoun.trim().is_empty(),
            "Điền đầy đủ từ tự xưng và cách gọi đối phương."
        );
        ensure!(
            Some(pair.target_id.as_str()) != id && targets.insert(&pair.target_id),
            "Cặp xưng hô trùng hoặc tự trỏ về chính nhân vật."
        );
        let valid: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM characters WHERE id = ? AND series_id = ?")
                .bind(&pair.target_id)
                .bind(series_id)
                .fetch_one(pool)
                .await?;
        ensure!(
            valid == 1,
            "Chọn đối phương trong cùng bộ truyện cho cặp xưng hô."
        );
    }
    Ok(())
}

/// Resolve only unambiguous names/aliases. An uncertain speaker uses the narrator's voice.
pub fn resolve_speaker(value: Option<&str>, characters: &[CharacterRecord]) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    let norm = crate::ai::character_guard::normalize_name(value);
    let matches = characters
        .iter()
        .filter(|c| {
            c.id == value
                || crate::ai::character_guard::normalize_name(&c.name) == norm
                || (!c.profile.vietnamese_name.is_empty()
                    && crate::ai::character_guard::normalize_name(&c.profile.vietnamese_name)
                        == norm)
                || c.aliases
                    .iter()
                    .any(|alias| crate::ai::character_guard::normalize_name(alias) == norm)
        })
        .collect::<Vec<_>>();
    if matches.len() == 1 {
        return Some(matches[0].id.clone());
    }
    if matches.is_empty() {
        let folded = crate::ai::character_guard::strip_vietnamese_diacritics(&norm);
        if folded.chars().count() >= 4 {
            let folded_matches = characters
                .iter()
                .filter(|c| {
                    crate::ai::character_guard::strip_vietnamese_diacritics(&c.name) == folded
                        || (!c.profile.vietnamese_name.is_empty()
                            && crate::ai::character_guard::strip_vietnamese_diacritics(
                                &c.profile.vietnamese_name,
                            ) == folded)
                        || c.aliases.iter().any(|alias| {
                            crate::ai::character_guard::strip_vietnamese_diacritics(alias) == folded
                        })
                })
                .collect::<Vec<_>>();
            if folded_matches.len() == 1 {
                return Some(folded_matches[0].id.clone());
            }
        }
    }
    None
}

pub fn ai_context(series: &Series) -> serde_json::Value {
    let p = &series.project_settings;
    serde_json::json!({
        "series": series.name, "source_lang": series.source_lang, "genre": p.genre, "setting": p.setting, "plot_summary": p.plot_summary,
        "style_preset": p.style_preset, "emotion_level": p.emotion_level,
        "word_choice": p.word_choice, "allow_slang": p.allow_slang,
        "style_prompt": series.style_prompt, "sample_lines": p.sample_lines,
        "reading_direction": series.reading_dir,
    })
}

/// Audio-only edits should not force another translation/vision request.
pub fn ai_characters(characters: &[CharacterRecord]) -> Vec<serde_json::Value> {
    characters.iter().map(|c| serde_json::json!({
        "id": c.id, "name": c.name, "aliases": c.aliases, "description": c.description,
        "vietnamese_name": c.profile.vietnamese_name, "gender": c.profile.gender, "age": c.profile.age,
        "personality": c.profile.personality, "speech_style": c.profile.speech_style, "pronouns": c.profile.pronouns,
    })).collect()
}

/// Learned names are outputs, so they must not invalidate the request that discovered them.
/// User-authored profile changes still invalidate AI caches; voice-only edits do not.
pub fn manual_ai_characters(characters: &[CharacterRecord]) -> Vec<serde_json::Value> {
    let manual = characters.iter().filter(|c| {
        let original_id = format!("ai-{}", crate::workspace::sha256_hex(serde_json::json!([
            c.series_id, c.name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
        ]).to_string().as_bytes()));
        c.id != original_id || !c.aliases.is_empty()
            || !crate::output_labels::is_default_ai_description(&c.description)
            || !c.profile.vietnamese_name.is_empty() || !c.profile.gender.is_empty()
            || !c.profile.age.is_empty() || !c.profile.personality.is_empty()
            || !c.profile.speech_style.is_empty() || !c.profile.pronouns.is_empty()
    }).cloned().collect::<Vec<_>>();
    ai_characters(&manual)
}

/// Keep every visual frame, including silent/SFX-only frames, without reading sound effects.
pub fn dubbing_rows(
    regions: &[TextRegionRecord],
    panel_ids: &[String],
) -> Result<Vec<NewScriptSegment>> {
    let mut rows = Vec::<NewScriptSegment>::new();
    for region in regions {
        if region.text_kind == "sfx" {
            continue;
        }
        ensure!(
            region.src_text.trim().is_empty() || !region.translation.trim().is_empty(),
            "Còn câu chưa dịch. Hãy dịch hoặc đánh dấu SFX trước khi tạo lồng tiếng."
        );
        if region.translation.trim().is_empty() {
            continue;
        }
        let panel_id = region
            .panel_id
            .as_ref()
            .filter(|id| panel_ids.contains(id))
            .cloned()
            .unwrap_or_else(|| region.page_id.clone());
        ensure!(
            panel_ids.contains(&panel_id),
            "Có câu thoại chưa gắn khung. Hãy chạy lại Hiểu ảnh để xác định thứ tự đọc."
        );
        rows.push(NewScriptSegment {
            text: region.translation.clone(),
            input_hash: crate::workspace::sha256_hex(region.translation.as_bytes()),
            panel_ids: vec![panel_id],
            speaker_id: if region.text_kind == "narration" {
                None
            } else {
                region.speaker_id.clone()
            },
            emotion: region.emotion.clone(),
            source_region_id: Some(region.id.clone()),
        });
    }
    ensure!(
        !rows.is_empty(),
        "Chương chưa có câu dịch để lồng tiếng. Hãy dịch thoại hoặc chọn Kể chuyện."
    );
    let anchors = rows
        .iter()
        .map(|row| {
            panel_ids
                .iter()
                .position(|id| row.panel_ids.first() == Some(id))
                .unwrap_or(0)
        })
        .collect::<Vec<_>>();
    for (pos, id) in panel_ids.iter().enumerate() {
        if rows.iter().any(|r| r.panel_ids.contains(id)) {
            continue;
        }
        // Put silent frames after the LAST line of the preceding panel. Attaching them to
        // its first line would show later frames, then jump back for its remaining dialogue.
        let nearest = anchors
            .iter()
            .enumerate()
            .rev()
            .find(|(_, anchor)| **anchor < pos)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        rows[nearest].panel_ids.push(id.clone());
        rows[nearest]
            .panel_ids
            .sort_by_key(|id| panel_ids.iter().position(|p| p == id));
    }
    Ok(rows)
}

pub async fn update_dialogue_delivery(
    pool: &SqlitePool,
    chapter_id: &str,
    region_id: &str,
    speaker_id: Option<&str>,
    emotion: &str,
    text_kind: &str,
) -> Result<()> {
    ensure!(
        ["dialogue", "narration", "sfx"].contains(&text_kind),
        "Loại chữ không hợp lệ."
    );
    validate_speaker(pool, chapter_id, speaker_id).await?;
    let changed = sqlx::query("UPDATE text_regions SET speaker_id = ?, emotion = ?, text_kind = ?, delivery_edited = 1 WHERE id = ? AND page_id IN (SELECT id FROM pages WHERE chapter_id = ?)")
        .bind(speaker_id).bind(emotion).bind(text_kind).bind(region_id).bind(chapter_id).execute(pool).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Không tìm thấy câu thoại trong chương."
    );
    Ok(())
}

pub async fn update_segment_delivery(
    pool: &SqlitePool,
    chapter_id: &str,
    segment_id: &str,
    speaker_id: Option<&str>,
    emotion: &str,
) -> Result<()> {
    validate_speaker(pool, chapter_id, speaker_id).await?;
    let changed = sqlx::query("UPDATE script_segments SET speaker_id = ?, emotion = ?, edited = 1, audio_file = NULL, duration_ms = NULL, audio_engine = NULL, audio_voice = NULL, audio_config_json = NULL WHERE id = ? AND chapter_id = ?")
        .bind(speaker_id).bind(emotion).bind(segment_id).bind(chapter_id).execute(pool).await?;
    ensure!(
        changed.rows_affected() == 1,
        "Không tìm thấy đoạn trong chương."
    );
    Ok(())
}

async fn validate_speaker(
    pool: &SqlitePool,
    chapter_id: &str,
    speaker_id: Option<&str>,
) -> Result<()> {
    if let Some(id) = speaker_id {
        let valid: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM characters ch JOIN chapters c ON c.series_id = ch.series_id WHERE ch.id = ? AND c.id = ?")
            .bind(id).bind(chapter_id).fetch_one(pool).await?;
        ensure!(valid == 1, "Nhân vật không thuộc bộ truyện của chương.");
    }
    Ok(())
}
