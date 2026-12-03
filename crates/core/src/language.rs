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

pub fn is_active(style: &LanguageStyle) -> bool {
    style.region != Region::Standard
        || style.trend_slang
        || style.teencode
        || style.cheeky
        || style.profanity > 0
        || style.phrases.iter().any(|p| !p.phrase.trim().is_empty())
        || !style.avoid.trim().is_empty()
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

fn profanity_rule(level: u8) -> &'static str {
    match level {
        0 => "Không chửi thề, không từ tục.",
        1 => {
            "Chửi thề mức NHẸ: chỉ cảm thán đời thường như vãi, đỉnh vãi chưởng, trời đất ơi, má ơi, toang thật rồi. Không chửi thẳng mặt."
        }
        2 => {
            "Chửi thề mức VỪA: được dùng từ gắt như vãi cả nồi, đậu má, mẹ nó, khốn nạn, thằng chó, ngu như bò khi cảnh đáng chửi. Khoảng vài câu một lần."
        }
        _ => {
            "Chửi thề mức NẶNG ĐÔ cho khán giả người lớn: được chửi thẳng như dân giang hồ nói chuyện (đéo, đệch mợ, vãi cả đái, mẹ kiếp, thằng chó đẻ) ở cao trào, cãi vã, đánh nhau. Không nhồi vào mọi câu."
        }
    }
}

/// Extra instructions for the writing model, or `None` for the default style.
pub fn instructions(style: &LanguageStyle, task: WritingTask) -> Option<String> {
    if !is_active(style) {
        return None;
    }
    let mut rules = Vec::new();
    rules.push(match task {
        WritingTask::Translation => "Chỉ đổi CÁCH NÓI của câu dịch: giữ đúng nghĩa, không thêm sự kiện hay lời bình. Mức độ suồng sã phải hợp tính cách, tuổi và vai vế người nói; nhân vật trang nghiêm hoặc trẻ em nói nhẹ hơn hẳn. Tính cách (`personality`), kiểu nói (`speech_style`) và xưng hô gốc của từng nhân vật được ưu tiên tuyệt đối hơn tiếng lóng, giọng cà khịa hay chửi thề. SFX không áp dụng.",
        WritingTask::Narration => "Áp dụng cho lời kể trong `segments`. `chapter_summary` phải viết trung tính, đầy đủ chữ, không từ lóng và không từ tục. Giọng cà khịa hoặc tiếng lóng chỉ dành cho lời bình của người kể, TUYỆT ĐỐI không làm méo mó tính cách, thái độ, cách xưng hô hay tên gọi chuẩn của từng nhân vật.",
    }.to_string());
    if let Some(rule) = region_rule(style.region) {
        rules.push(rule.to_string());
    }
    if style.cheeky {
        rules.push("Giọng điệu láo cá, cà khịa, tưng tửng: trêu chọc, mỉa mai, ví von bựa về hành động của nhân vật, như đang kể cho bạn thân nghe.".into());
    }
    if style.trend_slang {
        rules.push("Chêm tiếng lóng, câu trend của giới trẻ Việt đúng ngữ cảnh (ví dụ: u là trời, xỉu ngang, ét o ét, ô dề, flex, out trình, toang, gét gô, hết nước chấm). Không dùng quá một cụm trend mỗi một đến hai câu, không dùng sai nghĩa (ví dụ: hết nước chấm chỉ để khen hay/tuyệt vời, không dùng cho cảnh hoảng sợ).".into());
    }
    rules.push(profanity_rule(style.profanity).to_string());
    rules.push(if style.teencode {
        let allowed = SPOKEN_ABBREVIATIONS
            .iter()
            // Swear abbreviations are only offered when swearing is allowed.
            .filter(|(short, _)| style.profanity >= 2 || !is_swear_abbreviation(short))
            .map(|(short, _)| *short)
            .collect::<Vec<_>>()
            .join(", ");
        format!("Viết kiểu teencode vừa phải để phụ đề có chất mạng. Chỉ dùng các chữ viết tắt sau để giọng đọc phát âm đúng: {allowed}. Không viết tắt tên nhân vật và thuật ngữ. Mọi từ khác vẫn bắt buộc viết tiếng Việt có dấu đầy đủ và đúng chính tả; tuyệt đối không viết tiếng Việt không dấu hoặc gõ lỗi Telex.")
    } else {
        "Viết đầy đủ chữ để giọng đọc phát âm đúng, không teencode, không viết tắt kiểu vl, đm, ko, đc.".into()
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
    if !is_active(style) {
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
