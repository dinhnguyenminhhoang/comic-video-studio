//! How the AI should talk in Vietnamese: regional words, trend slang, teencode and swearing.
//!
//! A series with the default style gets no extra instructions, so its prompts and the request
//! cache stay exactly as they were.
use crate::models::{CharacterRecord, LanguageStyle, Pronunciation, Region};
use anyhow::{Result, ensure};

pub const MAX_PROFANITY: u8 = 3;
const MAX_PHRASES: usize = 100;
const MAX_PHRASE_CHARS: usize = 80;
const MAX_MEANING_CHARS: usize = 200;
const MAX_AVOID_CHARS: usize = 1000;

/// Abbreviations a Vietnamese voice would spell out or misread, with how they are said.
const SPOKEN_ABBREVIATIONS: &[(&str, &str)] = &[
    ("ko", "không"),
    ("hok", "hông"),
    ("đc", "được"),
    ("dc", "được"),
    ("vk", "vợ"),
    ("ck", "chồng"),
    ("ny", "người yêu"),
    ("mn", "mọi người"),
    ("ae", "anh em"),
    ("cx", "cũng"),
    ("vs", "với"),
    ("bh", "bây giờ"),
    ("trc", "trước"),
    ("ntn", "như thế nào"),
    ("j", "gì"),
    ("z", "vậy"),
    ("qtqđ", "quá trời quá đất"),
    ("clgt", "cái gì thế"),
    ("vl", "vãi"),
    ("vcl", "vãi cả lúa"),
    ("vkl", "vãi cả lúa"),
    ("đm", "đờ mờ"),
    ("dm", "đờ mờ"),
    ("đcm", "đờ cờ mờ"),
    ("cmn", "con mẹ nó"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritingTask {
    /// Lines spoken by characters; their meaning must not change.
    Translation,
    /// Review narration, where the narrator may comment.
    Narration,
}

fn has_tone_modifiers(style: &LanguageStyle) -> bool {
    style.region != Region::Standard
        || style.trend_slang
        || style.teencode
        || style.cheeky
        || style.profanity > 0
        || style.phrases.iter().any(|p| !p.phrase.trim().is_empty())
}

pub fn is_active(style: &LanguageStyle) -> bool {
    has_tone_modifiers(style) || !style.avoid.trim().is_empty()
}

pub fn validate(style: &LanguageStyle) -> Result<()> {
    ensure!(
        style.profanity <= MAX_PROFANITY,
        "Mức độ chửi thề phải từ 0 đến {MAX_PROFANITY}."
    );
    ensure!(
        style.phrases.len() <= MAX_PHRASES,
        "Tối đa {MAX_PHRASES} từ/câu trend."
    );
    ensure!(
        style.phrases.iter().all(|p| {
            p.phrase.chars().count() <= MAX_PHRASE_CHARS
                && p.meaning.chars().count() <= MAX_MEANING_CHARS
        }),
        "Mỗi từ trend tối đa {MAX_PHRASE_CHARS} ký tự, phần giải nghĩa tối đa {MAX_MEANING_CHARS} ký tự."
    );
    ensure!(
        style.avoid.chars().count() <= MAX_AVOID_CHARS,
        "Danh sách từ cần tránh tối đa {MAX_AVOID_CHARS} ký tự."
    );
    Ok(())
}

fn region_rule(region: Region) -> Option<&'static str> {
    match region {
        Region::Standard => None,
        Region::Northern => Some(
            "Giọng miền Bắc (Hà Nội): dùng từ như thế, đấy, nhé, cơ mà, chả, ối giời ơi, thôi xong.",
        ),
        Region::Central => Some(
            "Giọng miền Trung (Huế, Nghệ Tĩnh): dùng từ như mô, tê, răng, rứa, chi, ni, nớ, hỉ; giữ câu đủ dễ hiểu cho người vùng khác.",
        ),
        Region::Southern => Some(
            "Giọng miền Nam (Sài Gòn): dùng từ như tui, hông, hen, nghen, dữ thần, quá xá, bà con ơi.",
        ),
        Region::Mekong => Some(
            "Giọng miền Tây sông nước: dùng từ như hổng, qua, bậu, chèn đét ơi, mèn ơi, quá trời quá đất, dữ hôn.",
        ),
    }
}

pub fn instructions(style: &LanguageStyle, task: WritingTask) -> Option<String> {
    if !is_active(style) {
        return None;
    }
    if !has_tone_modifiers(style) {
        return Some(format!(
            "## Từ ngữ cấm dùng bắt buộc\n- TUYỆT ĐỐI không dùng các từ/câu sau trong lời kể và bản dịch: {}.\n- Viết đầy đủ chữ tiếng Việt có dấu để giọng đọc phát âm chuẩn, không teencode, không từ tục và không lặp lại câu cửa miệng sáo mòn.",
            style.avoid.trim()
        ));
    }
    let mut rules = Vec::new();
    rules.push(match task {
        WritingTask::Translation => "BẮT BUỘC dịch ĐỦ Ý và SÁT NGHĨA câu gốc (đủ chủ ngữ, vị ngữ, điều kiện, sắc thái khẳng/phủ định), không tóm tắt lược vế, không thêm sự kiện hay lời bình. Mức độ suồng sã chỉ dùng khi hợp tính cách, tuổi và vai vế người nói; nhân vật trang nghiêm hoặc trẻ em nói nhẹ hơn hẳn. Tính cách (`personality`), kiểu nói (`speech_style`) và xưng hô gốc (`pronouns`) được ưu tiên tuyệt đối hơn tiếng lóng, giọng cà khịa hay chửi thề. Giữ nhất quán thuật ngữ hệ thống/chiêu thức suốt chương. SFX và chú thích nhóm dịch (`TL/N:`) không áp dụng.",
        WritingTask::Narration => "Áp dụng cho lời kể trong `segments`. `chapter_summary` phải viết trung tính, đầy đủ chữ, không từ lóng và không từ tục. Giọng cà khịa hoặc tiếng lóng chỉ dành cho giọng kể tự nhiên khi hợp cảnh, TUYỆT ĐỐI không làm méo mó tính cách, thái độ, cách xưng hô hay tên gọi chuẩn của từng nhân vật, và TUYỆT ĐỐI không viết chữ meta như 'Người kể bình', 'Câu bình'.",
    }.to_string());
    if let Some(rule) = region_rule(style.region) {
        rules.push(rule.to_string());
    }
    if style.cheeky {
        rules.push("Giọng điệu sắc sảo, châm biếm hóm hỉnh: trêu chọc, mỉa mai tinh tế về toan tính hay sự ngạo mạn của nhân vật, luôn biến hóa cách ví von thay vì lặp lại kiểu đùa cũ.".into());
    }
    if style.trend_slang {
        rules.push("Chỉ điểm xuyết từ ngữ đời thường hoặc câu trend thật tiết chế (tối đa 1–2 lần trong toàn bộ một phần kịch bản ở đúng khoảnh khắc hài hước đắt giá nhất); TUYỆT ĐỐI không lặp lại bất kỳ từ lóng hay câu cảm thán nào đã xuất hiện ở phần trước, không dùng sai ngữ cảnh và tránh các cụm sáo mòn gây nhàm chán như 'vãi cả nho', 'out trình', 'ao trình'.".into());
    }
    if !style.trend_slang {
        rules.push("Tắt trend. Tránh tiếng lóng mạng và câu cửa miệng lan truyền. Mức chửi thề được đặt riêng, độc lập với trend và teencode.".into());
    }
    match (task, style.profanity) {
        (WritingTask::Narration, 3) => rules.push(
            "Chửi thề mức 3 – NẶNG ĐÔ. Chỉ dùng khi thật sự đúng khoảnh khắc phản bội trắng trợn, bắt nạt kẻ yếu, gáy sớm rồi bị quật ngược hoặc một cú thoát chết khó tin: lột tả hành động và hậu quả trước rồi mới buông một câu gọn, gắt tự nhiên (như “đéo”, “mẹ kiếp”, “khốn nạn”) hòa vào giọng kể — không nói giảm hay che chữ, không lặp kiểu chửi, không gán vào thoại nhân vật. TUYỆT ĐỐI không nhét từ tục vào cảnh hồi tưởng cảm động, cảnh đối thoại gia đình/thầy trò nghiêm túc, cảnh giải thích hay mất mát; không ép cho đủ lượt và không viết chữ meta kiểu 'Người kể bình', 'Câu bình'.".into()
        ),
        (WritingTask::Narration, 2) => rules.push(
            "Chửi thề mức VỪA. Khi gặp hành động đáng giận hay cú lật kèo, dùng lời bình gắt vừa đủ như “mẹ nó” hoặc “khốn nạn”. Giữ khoảng lặng cho cảnh buồn và đoạn giải thích.".into()
        ),
        (WritingTask::Translation, 2 | 3) => rules.push(format!(
            "Mức chửi thề {}/3. Giữ độ gắt của lời mắng trong bản gốc nếu hợp vai, không tự thêm lời chửi vào câu trung tính. Không đưa lời bình của người kể vào thoại.", style.profanity
        )),
        (_, 1) => rules.push("Chửi thề mức NHẸ. Chỉ cảm thán như “trời đất ơi”, “má ơi”, không chửi thẳng mặt.".into()),
        _ => rules.push("Không chửi thề, không từ tục.".into()),
    }
    rules.push(if style.teencode && task == WritingTask::Narration {
        let allowed = SPOKEN_ABBREVIATIONS
            .iter()
            // Swear abbreviations are only offered when swearing is allowed.
            .filter(|(short, _)| style.profanity >= 2 || !is_swear_abbreviation(short))
            .map(|(short, _)| *short)
            .collect::<Vec<_>>()
            .join(", ");
        format!("Viết kiểu teencode vừa phải để phụ đề lời kể có chất mạng. Chỉ dùng các chữ viết tắt sau để giọng đọc phát âm đúng: {allowed}. Không viết tắt tên nhân vật và thuật ngữ. Mọi từ khác vẫn bắt buộc viết tiếng Việt có dấu đầy đủ và đúng chính tả; tuyệt đối không viết tiếng Việt không dấu hoặc gõ lỗi Telex.")
    } else {
        "Viết đầy đủ chữ tiếng Việt có dấu (như `không`, `được`, `cũng`, `trước`) để giọng đọc phát âm chuẩn và giữ đúng nghĩa gốc, không teencode, không viết tắt kiểu vl, đm, ko, đc.".into()
    });
    let phrases = style
        .phrases
        .iter()
        .filter(|p| !p.phrase.trim().is_empty())
        .map(|p| match p.meaning.trim() {
            "" => format!("“{}”", p.phrase.trim()),
            meaning => format!("“{}” ({meaning})", p.phrase.trim()),
        })
        .collect::<Vec<_>>();
    if !phrases.is_empty() {
        rules.push(format!(
            "Từ/câu người dùng muốn có, ưu tiên dùng khi hợp cảnh, không gượng ép: {}.",
            phrases.join("; ")
        ));
    }
    if !style.avoid.trim().is_empty() {
        rules.push(format!(
            "TUYỆT ĐỐI không dùng các từ/câu sau: {}.",
            style.avoid.trim()
        ));
    }
    rules.push("Giới hạn luôn áp dụng: không miệt thị vùng miền, dân tộc, giới tính, tôn giáo hay khuyết tật; không tả tình dục; không nhắc hoặc xúc phạm người thật; không dùng lời lẽ tục tĩu nhắm vào trẻ em. Giữ đúng tên riêng và Glossary.".into());
    Some(format!(
        "## Ngôn ngữ và giọng điệu (ưu tiên hơn mọi quy tắc về từ lóng, Hán Việt/thuần Việt và văn phong ở trên)\n{}",
        rules
            .iter()
            .map(|r| format!("- {r}"))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

/// The task prompt followed by the series' language style.
pub fn system_prompt(base: &str, style: &LanguageStyle, task: WritingTask) -> String {
    match instructions(style, task) {
        Some(extra) => format!("{base}\n\n{extra}"),
        None => base.to_string(),
    }
}

fn is_swear_abbreviation(short: &str) -> bool {
    matches!(
        short,
        "vl" | "vcl" | "vkl" | "đm" | "dm" | "đcm" | "cmn" | "clgt"
    )
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Pronunciation rules for speech: the user's rules, plus abbreviation expansions when a language
/// style is on. User rules and character names are never overridden.
pub fn spoken_rules(
    style: &LanguageStyle,
    user_rules: &[Pronunciation],
    characters: &[CharacterRecord],
) -> Vec<Pronunciation> {
    let mut rules = user_rules.to_vec();
    if !(style.teencode || style.trend_slang) {
        return rules;
    }
    // Matching is case-sensitive, so only the exact spelling the user declared is reserved.
    let reserved: Vec<&str> = user_rules
        .iter()
        .map(|r| r.written.as_str())
        .chain(characters.iter().flat_map(|c| {
            [c.name.as_str(), c.profile.vietnamese_name.as_str()]
                .into_iter()
                .chain(c.aliases.iter().map(String::as_str))
        }))
        .map(str::trim)
        .collect();
    for (short, spoken) in SPOKEN_ABBREVIATIONS {
        let mut variants = vec![((*short).to_string(), (*spoken).to_string())];
        // A lone capital such as "Z" is more often a rank or a name than teencode.
        if short.chars().count() > 1 {
            variants.push((capitalized(short), capitalized(spoken)));
        }
        // Swear abbreviations are also shouted; others ("DC", "NY") mean something else.
        if is_swear_abbreviation(short) {
            variants.push((short.to_uppercase(), (*spoken).to_string()));
        }
        rules.extend(
            variants
                .into_iter()
                .filter(|(written, _)| !reserved.contains(&written.as_str()))
                .map(|(written, spoken)| Pronunciation { written, spoken }),
        );
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_adds_no_instructions_or_spoken_abbreviations() {
        let style = LanguageStyle::default();
        assert!(!is_active(&style));
        assert!(instructions(&style, WritingTask::Narration).is_none());
        assert!(spoken_rules(&style, &[], &[]).is_empty());
    }

    #[test]
    fn strong_narration_works_without_trends_or_teencode() {
        let mut style = LanguageStyle {
            profanity: 3,
            cheeky: true,
            avoid: "hết nước chấm".into(),
            ..LanguageStyle::default()
        };
        let prompt = system_prompt("Kể chuyện", &style, WritingTask::Narration);
        for expected in ["NẶNG ĐÔ", "Tắt trend", "không teencode", "hết nước chấm", "đéo"] {
            assert!(prompt.contains(expected));
        }
        let translation = system_prompt("", &style, WritingTask::Translation);
        assert!(!translation.contains("đéo"));
        assert!(translation.contains("không tự thêm lời chửi"));
        style.profanity = 0;
        let clean = system_prompt("", &style, WritingTask::Narration);
        assert!(clean.contains("Không chửi thề"));
        assert!(!clean.contains("đéo"));
    }

    #[test]
    fn avoid_only_emits_banned_words_without_override_or_abbreviations() {
        let style = LanguageStyle {
            avoid: "vãi cả nho, out trình".into(),
            ..LanguageStyle::default()
        };
        assert!(is_active(&style));
        let text = instructions(&style, WritingTask::Narration).expect("avoid instructions");
        assert!(text.contains("## Từ ngữ cấm dùng bắt buộc"));
        assert!(text.contains("vãi cả nho, out trình"));
        assert!(!text.contains("ưu tiên hơn mọi quy tắc"));
        assert!(spoken_rules(&style, &[], &[]).is_empty());
    }

    #[test]
    fn teencode_enables_spoken_abbreviations() {
        let style = LanguageStyle {
            teencode: true,
            ..LanguageStyle::default()
        };
        let rules = spoken_rules(&style, &[], &[]);
        assert!(rules.iter().any(|r| r.written == "ko" && r.spoken == "không"));
        let translation = system_prompt("", &style, WritingTask::Translation);
        assert!(translation.contains("không teencode"));
        let narration = system_prompt("", &style, WritingTask::Narration);
        assert!(narration.contains("Viết kiểu teencode"));
    }
}
