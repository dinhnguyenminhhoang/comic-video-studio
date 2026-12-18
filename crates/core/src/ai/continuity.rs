//! Chapter-wide identity corrections. Dialogue text and panel order are immutable.
use super::character_guard::{
    BibleCharacter, CharacterBible, contains_raw_character_id, is_raw_id_or_uuid, normalize_name,
};
use crate::models::ScenePanelSummary;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SpeakerCorrection {
    pub dialogue_index: usize,
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SceneCorrection {
    pub panel_id: String,
    pub scene_summary: String,
    pub characters: Vec<String>,
    pub speakers: Vec<SpeakerCorrection>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VisualIdentityGroup {
    pub character: String,
    #[serde(default)]
    pub visual_traits: String,
    #[serde(default)]
    pub panel_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ChapterReview {
    #[serde(default)]
    pub visual_identities: Vec<VisualIdentityGroup>,
    pub state_notes: String,
    pub inactive_intervals: Vec<InactiveInterval>,
    pub corrections: Vec<SceneCorrection>,
    pub uncertainties: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InactiveInterval {
    pub character: String,
    pub from_panel_id: String,
    pub to_panel_id: Option<String>,
    pub evidence: String,
}

fn active_statement(name: &str, text: &str) -> bool {
    let text = normalize_name(text);
    if text.contains("hồi tưởng") || text.contains("trong ký ức") {
        return false;
    }
    let pattern = format!(
        r"(?i){}(?:\s+và\s+[^.,;:!?]{{1,45}})?\s+(?:(?:tiếp tục|cùng|lập tức|vẫn|đã)\s+)?(?:ra lệnh|giơ tay ra lệnh|đứng dậy|đứng giữa|bước vào|bước ra|tung đòn|vận công|ngồi đối diện|nói|hét|nhờ|yêu cầu|thúc mọi người|đối chưởng|tập luyện|hỗ trợ|chứng kiến)",
        regex::escape(&normalize_name(name))
    );
    regex::Regex::new(&pattern).unwrap().is_match(&text)
}

fn missing_state_qualification(name: &str, text: &str) -> bool {
    let text = normalize_name(text);
    text.contains(&normalize_name(name))
        && ![
            "hồi tưởng",
            "trong ký ức",
            "bất tỉnh",
            "hôn mê",
            "ngất",
            "thi thể",
            "đã chết",
            "hy sinh",
            "được bế",
            "được đỡ",
            "được cứu",
            "được khiêng",
            "được cõng",
            "đang được chữa",
            "trọng thương",
            "bị thương",
            "gục ngã",
            "ngã quỵ",
            "suy kiệt",
            "hấp hối",
            "mất ý thức",
            "liệt giường",
            "nằm liệt",
            "nằm bất động",
            "chưa xác định",
            "không thể xác định",
        ]
        .iter()
        .any(|term| text.contains(term))
}

fn is_neutral_role_label(name: &str) -> bool {
    let norm = normalize_name(name);
    if norm.is_empty() || is_raw_id_or_uuid(&norm) || contains_raw_character_id(&norm) {
        return false;
    }
    if norm == "người chưa xác định"
        || crate::story_memory::is_generic_appearance_name(&norm)
        || crate::story_memory::is_unnamed_generic_speaker(&norm)
    {
        return true;
    }
    const QUANTIFIERS: &[&str] = &[
        "một ",
        "hai ",
        "ba ",
        "bốn ",
        "năm ",
        "các ",
        "những ",
        "nhóm ",
        "đám ",
        "đội ",
        "bọn ",
        "vài ",
        "nhiều ",
        "mấy ",
        "toàn bộ ",
        "cặp ",
    ];
    let stripped = QUANTIFIERS
        .iter()
        .find_map(|q| norm.strip_prefix(q))
        .unwrap_or(&norm)
        .trim();
    const NEUTRAL_ROLE_NOUNS: &[&str] = &[
        "sứ giả",
        "người đưa tin",
        "người báo tin",
        "học viên",
        "nam học viên",
        "nữ học viên",
        "binh sĩ",
        "nam binh sĩ",
        "binh lính",
        "quân sĩ",
        "quân lính",
        "lính",
        "tướng lĩnh",
        "tướng sĩ",
        "chiến binh",
        "thành vệ",
        "nam thành vệ",
        "vệ binh",
        "cận vệ",
        "gia nhân",
        "người hầu",
        "phục vụ",
        "nhân viên",
        "bồi bàn",
        "chủ quán",
        "thương nhân",
        "nông dân",
        "công nhân",
        "thợ",
        "tù nhân",
        "nô lệ",
        "tân nương",
        "cô dâu",
        "chú rể",
        "quý tộc",
        "khách",
        "vị khách",
        "khách mời",
        "khách khứa",
        "đám đông",
        "dân chúng",
        "bách tính",
        "lão giả",
        "lão nhân",
        "người đàn ông",
        "người phụ nữ",
        "nam nhân",
        "nam tử",
        "nữ nhân",
        "nữ tử",
        "thiếu niên",
        "thiếu nữ",
        "cô gái",
        "cậu bé",
        "đứa trẻ",
        "thanh niên",
        "bóng người",
        "hình bóng",
        "bóng dáng",
        "người qua đường",
        "người lạ",
        "kỵ sĩ",
        "võ sĩ",
        "đối thủ",
        "kẻ địch",
        "quái vật",
        "sinh vật",
        "yêu thú",
        "nhân vật",
    ];
    if NEUTRAL_ROLE_NOUNS
        .iter()
        .any(|noun| stripped == *noun || stripped.starts_with(&format!("{noun} ")))
    {
        return true;
    }
    const DESCRIPTIVE_CUES: &[&str] = &[
        "(ẩn dụ)",
        "(hồi tưởng)",
        "bị xích",
        "bị trói",
        "bị thương",
        "vô danh",
        "chưa xác định",
        "không rõ",
    ];
    if DESCRIPTIVE_CUES.iter().any(|cue| norm.contains(cue)) {
        return true;
    }
    // Any multi-word common-noun description (e.g. "Một quý tộc", "Quý tộc áo đỏ",
    // "Lính canh của Tử tước") contains lowercase words and does not end in a
    // multi-word proper name.
    let trimmed = name.trim();
    if !crate::ai::character_guard::is_impostor_or_relational_alias(trimmed) {
        let words: Vec<&str> = trimmed
            .split_whitespace()
            .filter(|w| !w.starts_with('(') && !w.ends_with(')'))
            .collect();
        let has_lowercase_word = words.iter().any(|w| {
            w.chars()
                .find(|c| c.is_alphabetic())
                .is_some_and(char::is_lowercase)
        });
        let trailing_title_words = words
            .iter()
            .rev()
            .take_while(|w| {
                w.chars()
                    .find(|c| c.is_alphabetic())
                    .is_some_and(char::is_uppercase)
            })
            .count();
        if words.len() >= 2 && has_lowercase_word && trailing_title_words < 2 {
            return true;
        }
    }
    false
}

pub(crate) fn validate_narration(
    review: &ChapterReview,
    scenes: &[ScenePanelSummary],
    segments: &[(String, Vec<String>)],
) -> std::result::Result<(), String> {
    let positions: HashMap<_, _> = scenes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.panel_id.as_str(), i))
        .collect();
    for state in &review.inactive_intervals {
        let Some(&start) = positions.get(state.from_panel_id.as_str()) else {
            continue;
        };
        let end = state
            .to_panel_id
            .as_deref()
            .and_then(|id| positions.get(id).copied())
            .unwrap_or(scenes.len().saturating_sub(1));
        for (text, ids) in segments {
            if !ids.is_empty()
                && ids.iter().all(|id| {
                    positions
                        .get(id.as_str())
                        .is_some_and(|&i| i >= start && i <= end)
                })
                && (active_statement(&state.character, text)
                    || missing_state_qualification(&state.character, text))
            {
                return Err(format!(
                    "Lời kể gán hành động cho {} trong khoảng bất tỉnh/đã chết. Đối chiếu chapter_state, ảnh và thoại để sửa người thực hiện trước khi tạo giọng.",
                    state.character
                ));
            }
        }
    }
    Ok(())
}

fn is_unknown_speaker_placeholder(sp: &str) -> bool {
    matches!(
        normalize_name(sp).as_str(),
        "" | "người chưa xác định" | "chưa xác định" | "không rõ" | "null" | "none" | "unknown"
    )
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

pub(crate) fn apply(
    bible: &CharacterBible,
    scenes: &[ScenePanelSummary],
    review: &ChapterReview,
) -> Result<Vec<ScenePanelSummary>> {
    ensure!(
        review.state_notes.chars().count() <= 3500,
        "Ghi chú trạng thái quá dài (tối đa 3500 ký tự)."
    );
    ensure!(
        review.uncertainties.len() <= 32,
        "Quá nhiều ghi chú chưa xác định (tối đa 32 mục)."
    );
    let lookup: HashMap<_, _> = scenes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.panel_id.as_str(), i))
        .collect();
    let existing_names: HashSet<_> = scenes
        .iter()
        .flat_map(|s| {
            s.characters
                .iter()
                .map(String::as_str)
                .chain(s.dialogues.iter().filter_map(|d| d.speaker.as_deref()))
        })
        .map(normalize_name)
        .filter(|n| !n.is_empty())
        .collect();
    let known = |name: &str| {
        bible.resolve_name(name).is_some() || existing_names.contains(&normalize_name(name))
    };
    let prior_pool: Vec<&BibleCharacter> = bible
        .characters
        .iter()
        .filter(|c| !c.is_generic && (c.appeared_before || c.manual_authored))
        .collect();
    let mut result = scenes.to_vec();
    let mut seen = HashSet::new();
    for correction in &review.corrections {
        ensure!(
            seen.insert(&correction.panel_id),
            "Một khung bị sửa hai lần ({}).",
            correction.panel_id
        );
        let i = *lookup
            .get(correction.panel_id.as_str())
            .ok_or_else(|| anyhow::anyhow!("Không có panel_id {}.", correction.panel_id))?;
        ensure!(
            !correction.scene_summary.trim().is_empty()
                && correction.scene_summary.chars().count() <= 700,
            "Mô tả cảnh không hợp lệ tại khung {}.",
            correction.panel_id
        );
        let mut invalid_chars = Vec::new();
        let mut normalized_chars = Vec::with_capacity(correction.characters.len());
        for name in &correction.characters {
            if is_raw_id_or_uuid(name) || contains_raw_character_id(name) {
                if let Some(bc) = bible.resolve_name(name) {
                    normalized_chars.push(bc.canonical_name.clone());
                } else {
                    invalid_chars.push(name.as_str());
                }
                continue;
            }
            if known(name) {
                normalized_chars.push(name.clone());
                continue;
            }
            if is_neutral_role_label(name) {
                if crate::story_memory::is_generic_appearance_name(name)
                    && let Some(matched) = bible.resolve_generic_by_appearance(name, &prior_pool)
                {
                    anyhow::bail!(
                        "Khung {} đang ghi mô tả chung `{}` nhưng ngoại hình khớp với nhân vật đã biết `{}` (ngoại hình: `{}`). Hãy dùng đúng tên `{}`.",
                        correction.panel_id,
                        name,
                        matched.canonical_name,
                        matched.appearance,
                        matched.canonical_name
                    );
                }
                normalized_chars.push(name.clone());
                continue;
            }
            invalid_chars.push(name.as_str());
        }
        ensure!(
            invalid_chars.is_empty(),
            "Tên nhân vật chưa có bằng chứng trong chương hoặc hồ sơ tại khung {}: {}. Chỉ dùng tên trong hồ sơ/chương hoặc mô tả vai trò trung tính.",
            correction.panel_id,
            invalid_chars.join(", ")
        );
        let mut dialogue_indices = HashSet::new();
        for speaker in &correction.speakers {
            ensure!(
                dialogue_indices.insert(speaker.dialogue_index),
                "Sửa lặp người nói tại khung {}.",
                correction.panel_id
            );
            let dlg_count = result[i].dialogues.len();
            if dlg_count == 0 {
                anyhow::bail!(
                    "Khung {} không có câu thoại nào (dialogues = 0), không thể sửa dialogue_index {}. Hãy để `speakers: []`.",
                    correction.panel_id,
                    speaker.dialogue_index
                );
            }
            ensure!(
                speaker.dialogue_index < dlg_count,
                "Không có câu thoại dialogue_index {} tại khung {}: khung này chỉ có {} câu thoại (chỉ số 0-based hợp lệ: 0..={}).",
                speaker.dialogue_index,
                correction.panel_id,
                dlg_count,
                dlg_count - 1
            );
            if let Some(sp) = speaker.speaker.as_deref()
                && !is_unknown_speaker_placeholder(sp)
            {
                ensure!(
                    known(sp),
                    "Người nói chưa có trong hồ sơ tại khung {} (dialogue_index {}): {}. Hãy dùng đúng tên/ID trong hồ sơ hoặc null.",
                    correction.panel_id,
                    speaker.dialogue_index,
                    sp
                );
            }
        }
        result[i].scene_summary = correction.scene_summary.clone();
        result[i].characters = normalized_chars;
        for speaker in &correction.speakers {
            result[i].dialogues[speaker.dialogue_index].speaker = speaker
                .speaker
                .as_deref()
                .filter(|sp| !is_unknown_speaker_placeholder(sp))
                .map(str::to_string);
        }
    }
    // This catches explicit contradictions only. It does not infer who the
    // correct replacement is, or prohibit appearances while someone is carried.
    for state in &review.inactive_intervals {
        ensure!(
            known(&state.character),
            "Nhân vật trong khoảng trạng thái chưa có trong chương hoặc hồ sơ: {}.",
            state.character
        );
        let start = *lookup
            .get(state.from_panel_id.as_str())
            .ok_or_else(|| anyhow::anyhow!("Không có khung đầu của trạng thái."))?;
        let end = match state.to_panel_id.as_deref() {
            Some(id) => *lookup
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("Không có khung cuối của trạng thái."))?,
            None => result.len() - 1,
        };
        ensure!(start <= end, "Khoảng trạng thái bị đảo thứ tự.");
        let canonical = normalize_name(&state.character);
        let subject = bible.resolve_name(&state.character);
        for scene in &result[start..=end] {
            let summary = normalize_name(&scene.scene_summary);
            if summary.contains("hồi tưởng") || summary.contains("trong ký ức") {
                continue;
            }
            let same_person = |name: &str| {
                normalize_name(name) == canonical
                    || subject
                        .zip(bible.resolve_name(name))
                        .is_some_and(|(a, b)| a.id.is_some() && a.id == b.id)
            };
            ensure!(
                !scene
                    .dialogues
                    .iter()
                    .any(|d| d.speaker.as_deref().is_some_and(same_person)),
                "Khung {} vẫn gán lời nói cho {} đang bất tỉnh/đã chết. Sửa speaker hoặc làm rõ hồi tưởng, hoặc thu hẹp/bỏ inactive_intervals nếu tại khung này {} vẫn còn tỉnh táo/chưa chết.",
                scene.panel_id,
                state.character,
                state.character
            );
            ensure!(
                !active_statement(&state.character, &summary),
                "Khung {} vẫn mô tả {} hành động khi không thể hành động. Bổ sung correction cho khung này, hoặc thu hẹp/bỏ inactive_intervals nếu tại khung này {} vẫn còn hành động được.",
                scene.panel_id,
                state.character,
                state.character
            );
            ensure!(
                !missing_state_qualification(&state.character, &summary),
                "Khung {} nhắc {} nhưng bỏ mất trạng thái bất tỉnh/đã chết. Kiểm tra ai đang được cứu và ai thực hiện để sửa mô tả cho rõ, hoặc thu hẹp/bỏ inactive_intervals nếu tại khung này {} chưa bất tỉnh/chưa chết.",
                scene.panel_id,
                state.character,
                state.character
            );
        }
    }

    // Cross-check the reviewer's own visual identity clustering against the corrected scenes:
    // if the reviewer confirmed that a named character appears at panel #idx on the contact sheets,
    // that panel must actually include that character after corrections (preventing partial fixes
    // that patch 1-2 panels while leaving adjacent identical-face panels with the wrong name).
    let mut missing_visual_fixes = Vec::new();
    for group in &review.visual_identities {
        let char_name = group.character.trim();
        if char_name.is_empty()
            || is_neutral_role_label(char_name)
            || is_raw_id_or_uuid(char_name)
            || contains_raw_character_id(char_name)
        {
            continue;
        }
        let canonical = normalize_name(char_name);
        let subject = bible.resolve_name(char_name);
        let same_person = |name: &str| {
            normalize_name(name) == canonical
                || subject
                    .zip(bible.resolve_name(name))
                    .is_some_and(|(a, b)| {
                        (a.id.is_some() && a.id == b.id)
                            || normalize_name(&a.canonical_name)
                                == normalize_name(&b.canonical_name)
                    })
        };
        for &idx in &group.panel_indices {
            let Some(scene) = result.get(idx) else {
                continue;
            };
            if !scene.is_story {
                continue;
            }
            let present = scene.characters.iter().any(|c| same_person(c))
                || scene
                    .dialogues
                    .iter()
                    .any(|d| d.speaker.as_deref().is_some_and(same_person));
            if !present {
                missing_visual_fixes.push(format!(
                    "#{} (panel_id={}): thiếu {} (hiện đang ghi: [{}])",
                    idx,
                    scene.panel_id,
                    char_name,
                    scene.characters.join(", ")
                ));
                if missing_visual_fixes.len() >= 8 {
                    break;
                }
            }
        }
        if missing_visual_fixes.len() >= 8 {
            break;
        }
    }
    ensure!(
        missing_visual_fixes.is_empty(),
        "Các khung sau đã được bạn xác nhận trong `visual_identities` nhưng chưa có `correction` đồng bộ lại `characters`/`scene_summary`/`speakers`: {}. Hãy bổ sung `correction` cho các khung này (hoặc bỏ chỉ số khung khỏi `visual_identities` nếu nhân vật không thật sự xuất hiện ở khung đó).",
        missing_visual_fixes.join("; ")
    );
    Ok(result)
}

/// Fallback sanitizer used only after strict retries fail: preserves all valid identity fixes
/// (upgrading disguised generic labels to known characters and dropping fabricated names or
/// contradicted intervals) so a single minor formatting/offset glitch never halts the chapter.
pub(crate) fn sanitize_and_apply(
    bible: &CharacterBible,
    scenes: &[ScenePanelSummary],
    review: &mut ChapterReview,
) -> Result<Vec<ScenePanelSummary>> {
    review.state_notes = clip_chars(review.state_notes.trim(), 3500);
    review.uncertainties.truncate(30);

    let lookup: HashMap<_, _> = scenes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.panel_id.as_str(), i))
        .collect();
    let existing_names: HashSet<_> = scenes
        .iter()
        .flat_map(|s| {
            s.characters
                .iter()
                .map(String::as_str)
                .chain(s.dialogues.iter().filter_map(|d| d.speaker.as_deref()))
        })
        .map(normalize_name)
        .filter(|n| !n.is_empty())
        .collect();
    let known = |name: &str| {
        bible.resolve_name(name).is_some() || existing_names.contains(&normalize_name(name))
    };
    let prior_pool: Vec<&BibleCharacter> = bible
        .characters
        .iter()
        .filter(|c| !c.is_generic && (c.appeared_before || c.manual_authored))
        .collect();

    let mut seen_panels = HashSet::new();
    let mut kept_corrections = Vec::with_capacity(review.corrections.len());
    for mut corr in std::mem::take(&mut review.corrections) {
        let Some(&idx) = lookup.get(corr.panel_id.as_str()) else {
            continue;
        };
        if !seen_panels.insert(corr.panel_id.clone()) {
            continue;
        }
        corr.scene_summary = clip_chars(corr.scene_summary.trim(), 700);
        if corr.scene_summary.is_empty() {
            corr.scene_summary = scenes[idx].scene_summary.clone();
        }
        let mut clean_chars = Vec::new();
        for name in &corr.characters {
            if is_raw_id_or_uuid(name) || contains_raw_character_id(name) {
                if let Some(bc) = bible.resolve_name(name) {
                    clean_chars.push(bc.canonical_name.clone());
                }
            } else if known(name) {
                clean_chars.push(name.clone());
            } else if is_neutral_role_label(name) {
                if crate::story_memory::is_generic_appearance_name(name)
                    && let Some(matched) = bible.resolve_generic_by_appearance(name, &prior_pool)
                {
                    clean_chars.push(matched.canonical_name.clone());
                } else {
                    clean_chars.push(name.clone());
                }
            } else if review.uncertainties.len() < 32 {
                review.uncertainties.push(format!(
                    "Đã bỏ tên chưa có bằng chứng ở {}: {}",
                    corr.panel_id, name
                ));
            }
        }
        corr.characters = clean_chars;

        let dlg_len = scenes[idx].dialogues.len();
        let mut seen_dlg = HashSet::new();
        let mut clean_speakers = Vec::new();
        for mut sp in corr.speakers {
            if sp.dialogue_index >= dlg_len || !seen_dlg.insert(sp.dialogue_index) {
                continue;
            }
            if let Some(name) = sp.speaker.as_deref() {
                if is_unknown_speaker_placeholder(name) {
                    sp.speaker = None;
                } else if !known(name) {
                    if review.uncertainties.len() < 32 {
                        review.uncertainties.push(format!(
                            "Đã đặt speaker=null cho tên chưa rõ ở {}: {}",
                            corr.panel_id, name
                        ));
                    }
                    sp.speaker = None;
                }
            }
            clean_speakers.push(sp);
        }
        corr.speakers = clean_speakers;
        kept_corrections.push(corr);
    }
    review.corrections = kept_corrections;

    let mut candidate_scenes = scenes.to_vec();
    for corr in &review.corrections {
        if let Some(&idx) = lookup.get(corr.panel_id.as_str()) {
            candidate_scenes[idx].scene_summary = corr.scene_summary.clone();
            candidate_scenes[idx].characters = corr.characters.clone();
            for sp in &corr.speakers {
                candidate_scenes[idx].dialogues[sp.dialogue_index].speaker = sp.speaker.clone();
            }
        }
    }

    let mut kept_intervals = Vec::new();
    for state in std::mem::take(&mut review.inactive_intervals) {
        if !known(&state.character) {
            continue;
        }
        let Some(&start) = lookup.get(state.from_panel_id.as_str()) else {
            continue;
        };
        let end = match state.to_panel_id.as_deref() {
            Some(id) => match lookup.get(id) {
                Some(&e) => e,
                None => continue,
            },
            None => candidate_scenes.len() - 1,
        };
        if start > end {
            continue;
        }
        let canonical = normalize_name(&state.character);
        let subject = bible.resolve_name(&state.character);
        let contradicted = candidate_scenes[start..=end].iter().any(|scene| {
            let summary = normalize_name(&scene.scene_summary);
            if summary.contains("hồi tưởng") || summary.contains("trong ký ức") {
                return false;
            }
            let same_person = |name: &str| {
                normalize_name(name) == canonical
                    || subject
                        .zip(bible.resolve_name(name))
                        .is_some_and(|(a, b)| a.id.is_some() && a.id == b.id)
            };
            scene
                .dialogues
                .iter()
                .any(|d| d.speaker.as_deref().is_some_and(same_person))
                || active_statement(&state.character, &summary)
                || missing_state_qualification(&state.character, &summary)
        });
        if contradicted {
            if review.uncertainties.len() < 32 {
                review.uncertainties.push(format!(
                    "Đã bỏ khoảng inactive_intervals mâu thuẫn cho {} (có thể do lệch chương truyện chữ).",
                    state.character
                ));
            }
            continue;
        }
        kept_intervals.push(state);
    }
    review.inactive_intervals = kept_intervals;
    review.visual_identities.clear();
    review.uncertainties.truncate(32);

    apply(bible, scenes, review)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SceneDialogue;
    fn scene() -> ScenePanelSummary {
        ScenePanelSummary {
            panel_id: "p1".into(),
            scene_summary: "Vân Tiêu ra lệnh.".into(),
            characters: vec!["Lý Vân Tiêu".into(), "Tiêu Khinh Vương".into()],
            emotion: String::new(),
            dialogues: vec![SceneDialogue {
                region_id: Some("r1".into()),
                speaker: Some("Lý Vân Tiêu".into()),
                text_original: "Go!".into(),
                text_vi: "Đi!".into(),
                emotion: String::new(),
                text_kind: "dialogue".into(),
            }],
            is_story: true,
            skip_reason: String::new(),
        }
    }
    fn review() -> ChapterReview {
        ChapterReview {
            visual_identities: vec![],
            state_notes: "Vân Tiêu bất tỉnh. Tiêu Khinh Vương ra lệnh.".into(),
            inactive_intervals: vec![InactiveInterval {
                character: "Lý Vân Tiêu".into(),
                from_panel_id: "p1".into(),
                to_panel_id: None,
                evidence: "Đang được bế.".into(),
            }],
            corrections: vec![SceneCorrection {
                panel_id: "p1".into(),
                scene_summary: "Tiêu Khinh Vương bế Lý Vân Tiêu bất tỉnh và ra lệnh.".into(),
                characters: vec!["Tiêu Khinh Vương".into(), "Lý Vân Tiêu".into()],
                speakers: vec![SpeakerCorrection {
                    dialogue_index: 0,
                    speaker: Some("Tiêu Khinh Vương".into()),
                }],
                reason: "Người được bế không nói.".into(),
            }],
            uncertainties: vec![],
        }
    }
    #[test]
    fn unconscious_person_is_not_given_an_ordering_line() {
        let original = vec![scene()];
        let corrected = apply(&CharacterBible::default(), &original, &review()).unwrap();
        assert_eq!(
            corrected[0].dialogues[0].speaker.as_deref(),
            Some("Tiêu Khinh Vương")
        );
        assert_eq!(
            corrected[0].dialogues[0].text_vi,
            original[0].dialogues[0].text_vi
        );
        assert_eq!(
            corrected[0].dialogues[0].region_id,
            original[0].dialogues[0].region_id
        );
        assert_eq!(corrected[0].panel_id, original[0].panel_id);
        assert!(original[0].scene_summary.contains("ra lệnh"));
    }
    #[test]
    fn review_cannot_create_panels_people_or_dialogues() {
        let bible = CharacterBible::default();
        let original = vec![scene()];
        let mut changed = review();
        changed.corrections[0].panel_id = "missing".into();
        assert!(apply(&bible, &original, &changed).is_err());
        changed = review();
        changed.corrections[0]
            .characters
            .push("Huỳnh Dương Bịa".into());
        assert!(apply(&bible, &original, &changed).is_err());
        changed = review();
        changed.corrections[0].speakers[0].dialogue_index = 9;
        let dlg_err = apply(&bible, &original, &changed).unwrap_err().to_string();
        assert!(dlg_err.contains("0..=0"));
        changed = review();
        changed.corrections.push(changed.corrections[0].clone());
        assert!(apply(&bible, &original, &changed).is_err());
        assert_eq!(
            original[0].dialogues[0].speaker.as_deref(),
            Some("Lý Vân Tiêu")
        );
    }
    #[test]
    fn inactive_state_requires_fixing_every_later_contradiction() {
        let original = vec![scene()];
        let mut r = review();
        r.corrections.clear();
        assert!(apply(&CharacterBible::default(), &original, &r).is_err());
        r.corrections = review().corrections;
        r.corrections[0].scene_summary = "Lý Vân Tiêu và Hứa Hàn ngồi đối diện.".into();
        assert!(apply(&CharacterBible::default(), &original, &r).is_err());
        r.corrections[0].scene_summary = "Tiêu Khinh Vương bế Lý Vân Tiêu bất tỉnh.".into();
        assert!(apply(&CharacterBible::default(), &original, &r).is_ok());
        assert!(
            validate_narration(
                &r,
                &original,
                &[("Lý Vân Tiêu giơ tay ra lệnh.".into(), vec!["p1".into()])]
            )
            .is_err()
        );
        assert!(
            validate_narration(
                &r,
                &original,
                &[(
                    "Tiêu Khinh Vương bế Lý Vân Tiêu bất tỉnh.".into(),
                    vec!["p1".into()]
                )]
            )
            .is_ok()
        );
    }
    #[test]
    fn neutral_role_labels_work_while_known_appearances_and_fabricated_names_fail() {
        let mut bible = CharacterBible::default();
        bible.characters.push(BibleCharacter {
            id: Some("id-to-tuong".into()),
            canonical_name: "Tô Tường".into(),
            aliases: vec![],
            appearance: "Nam nhân cao lớn, tóc vàng dài, mặc áo xanh".into(),
            personality: String::new(),
            speech_style: String::new(),
            faction: String::new(),
            status: String::new(),
            gender: "Nam".into(),
            age: String::new(),
            pronouns: vec![],
            appeared_before: true,
            appearance_count: 2,
            last_seen_chapter: None,
            manual_authored: true,
            is_generic: false,
        });
        let original = vec![scene()];
        let mut ok_review = review();
        ok_review.corrections[0].characters = vec![
            "Tiêu Khinh Vương".into(),
            "Lý Vân Tiêu".into(),
            "Sứ giả".into(),
            "Các học viên".into(),
            "Hai binh sĩ".into(),
            "Tân nương".into(),
            "Người đàn ông bị xích (ẩn dụ)".into(),
            "Khách tóc xanh".into(),
            "Một quý tộc".into(),
            "Quý tộc trẻ tuổi".into(),
        ];
        assert!(apply(&bible, &original, &ok_review).is_ok());

        // Neutral generic appearance matching a known character must still be rejected with details.
        let mut disguised = review();
        disguised.corrections[0].characters = vec![
            "Tiêu Khinh Vương".into(),
            "Lý Vân Tiêu".into(),
            "Nam nhân tóc vàng dài mặc áo xanh trắng".into(),
        ];
        let err = apply(&bible, &original, &disguised).unwrap_err().to_string();
        assert!(err.contains("Tô Tường"));
        assert!(err.contains("p1"));

        // Fabricated proper names (and relational phrases ending in them) must be rejected.
        let mut fabricated = review();
        fabricated.corrections[0].characters.push("Huỳnh Dương Bịa".into());
        let err = apply(&bible, &original, &fabricated).unwrap_err().to_string();
        assert!(err.contains("p1"));
        assert!(err.contains("Huỳnh Dương Bịa"));

        let mut relational = review();
        relational.corrections[0].characters.push("Bạn của Huỳnh Dương Bịa".into());
        assert!(apply(&bible, &original, &relational).is_err());

        // Injured/rescued wording satisfies state qualification without false positive.
        let mut injured = review();
        injured.corrections[0].scene_summary = "Tiêu Khinh Vương đỡ Lý Vân Tiêu trọng thương rời đi.".into();
        assert!(apply(&bible, &original, &injured).is_ok());
    }
    #[test]
    fn sanitize_and_apply_preserves_valid_fixes_and_drops_contradictions() {
        let mut bible = CharacterBible::default();
        bible.characters.push(BibleCharacter {
            id: Some("id-to-tuong".into()),
            canonical_name: "Tô Tường".into(),
            aliases: vec![],
            appearance: "Nam nhân cao lớn, tóc vàng dài, mặc áo xanh".into(),
            personality: String::new(),
            speech_style: String::new(),
            faction: String::new(),
            status: String::new(),
            gender: "Nam".into(),
            age: String::new(),
            pronouns: vec![],
            appeared_before: true,
            appearance_count: 2,
            last_seen_chapter: None,
            manual_authored: true,
            is_generic: false,
        });
        let original = vec![scene()];
        let mut messy = ChapterReview {
            visual_identities: vec![],
            state_notes: "a".repeat(3600),
            inactive_intervals: vec![InactiveInterval {
                character: "Lý Vân Tiêu".into(),
                from_panel_id: "p1".into(),
                to_panel_id: None,
                evidence: "Lệch chương".into(),
            }],
            corrections: vec![SceneCorrection {
                panel_id: "p1".into(),
                scene_summary: "Tiêu Khinh Vương nói chuyện cùng Tô Tường và Lý Vân Tiêu.".into(),
                characters: vec![
                    "Tiêu Khinh Vương".into(),
                    "Nam nhân tóc vàng dài mặc áo xanh trắng".into(),
                    "Tên Bịa Hoàn Toàn".into(),
                ],
                speakers: vec![
                    SpeakerCorrection {
                        dialogue_index: 0,
                        speaker: Some("Người chưa xác định".into()),
                    },
                    SpeakerCorrection {
                        dialogue_index: 9,
                        speaker: Some("Tiêu Khinh Vương".into()),
                    },
                ],
                reason: "test".into(),
            }],
            uncertainties: vec![],
        };
        let corrected = sanitize_and_apply(&bible, &original, &mut messy).unwrap();
        assert_eq!(
            corrected[0].characters,
            vec!["Tiêu Khinh Vương".to_string(), "Tô Tường".to_string()]
        );
        assert_eq!(corrected[0].dialogues[0].speaker, None);
        assert!(messy.inactive_intervals.is_empty());
        assert!(messy.state_notes.chars().count() <= 3500);
        assert!(!messy.uncertainties.is_empty());
    }
    #[test]
    fn visual_identities_forces_correction_for_unfixed_mismatched_panels() {
        let mut bible = CharacterBible::default();
        bible.characters.push(BibleCharacter {
            id: Some("id-ly-dat".into()),
            canonical_name: "Lý Dật".into(),
            aliases: vec!["Lão Bát".into()],
            appeared_before: true,
            manual_authored: true,
            ..Default::default()
        });
        let original = vec![ScenePanelSummary {
            panel_id: "p38".into(),
            scene_summary: "Quảng Nguyên Giáp gào thét kinh hãi.".into(),
            characters: vec!["Quảng Nguyên Giáp".into()],
            emotion: "kinh hãi".into(),
            dialogues: vec![],
            is_story: true,
            skip_reason: String::new(),
        }];
        let mut r = ChapterReview {
            visual_identities: vec![VisualIdentityGroup {
                character: "Lý Dật".into(),
                visual_traits: "Tóc nâu rẽ ngôi giữa, áo tím, khăn cổ xám".into(),
                panel_indices: vec![0],
            }],
            state_notes: "Lý Dật xuất hiện ở #0.".into(),
            inactive_intervals: vec![],
            corrections: vec![],
            uncertainties: vec![],
        };
        let err = apply(&bible, &original, &r).unwrap_err().to_string();
        assert!(err.contains("p38") && err.contains("Lý Dật"), "got: {err}");

        r.corrections.push(SceneCorrection {
            panel_id: "p38".into(),
            scene_summary: "Lý Dật gào thét kinh hãi.".into(),
            characters: vec!["Lý Dật".into()],
            speakers: vec![],
            reason: "Cùng khuôn mặt tóc nâu rẽ ngôi giữa áo tím.".into(),
        });
        let fixed = apply(&bible, &original, &r).unwrap();
        assert_eq!(fixed[0].characters, vec!["Lý Dật".to_string()]);
    }
}
