//! Validation helpers for English AI output, per-field CJK/Vietnamese leak checks, and OCR noise.

pub use crate::ai::vietnamese::is_ocr_noise;

const VN_EXCLUSIVE_CHARS: &str = "ăâđêôơưĂÂĐÊÔƠƯạảấầẩẫậắằẳẵặẹẻẽếềểễệỉịọỏốồổỗộớờởỡợụủứừửữựỳỵỷỹẠẢẤẦẨẪẬẮẰẲẴẶẸẺẼẾỀỂỄỆỈỊỌỎỐỒỔỖỘỚỜỞỠỢỤỦỨỪỬỮỰỲỴỶỸ";
const SHARED_DIACRITIC_CHARS: &str = "áàéèíìóòúùýÁÀÉÈÍÌÓÒÚÙÝãõÃÕêôÊÔâîûÂÎÛ";

const ENGLISH_LOANWORD_ALLOWLIST: &[&str] = &[
    "café", "cafés", "cliché", "clichés", "naïve", "résumé", "résumés", "fiancé", "fiancée",
    "touché", "protégé", "façade", "attaché", "passé", "déjà", "soignée", "exposé", "blasé",
    "risqué", "entrée", "entrées", "matinée", "soirée", "mêlée", "tête",
];

const AI_META_LEAK_MARKERS: &[&str] = &[
    "as an ai language model",
    "as an ai,",
    "i cannot assist with",
    "sure, here is the json",
    "here is the english translation:",
    "here is the json:",
];

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x1100..=0x11FF
            | 0xAC00..=0xD7AF
            | 0xFF01..=0xFF60
    )
}

pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk_char)
}

pub fn contains_vietnamese_diacritics(text: &str) -> bool {
    if text.chars().any(|ch| VN_EXCLUSIVE_CHARS.contains(ch)) {
        return true;
    }
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| !c.is_alphabetic());
        if token.is_empty() {
            continue;
        }
        if token.chars().any(|ch| SHARED_DIACRITIC_CHARS.contains(ch)) {
            let lower = token.to_lowercase();
            if !ENGLISH_LOANWORD_ALLOWLIST.contains(&lower.as_str()) {
                return true;
            }
        }
    }
    false
}

fn has_garbage_pattern(text: &str) -> bool {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return true;
    }
    let non_ws: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if non_ws.len() >= 8 && !non_ws.iter().any(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    let mut run = 0usize;
    let mut prev: Option<char> = None;
    for ch in non_ws {
        if !ch.is_alphanumeric() && !matches!(ch, '.' | '-' | '_' | '!' | '?' | '~') {
            if prev == Some(ch) {
                run += 1;
                if run >= 6 {
                    return true;
                }
            } else {
                prev = Some(ch);
                run = 1;
            }
        } else {
            prev = None;
            run = 0;
        }
    }
    false
}

/// Validates prose/character fields generated for the English edition.
pub fn validate_english_text(text: &str) -> Result<(), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if crate::ai::character_guard::contains_raw_character_id(trimmed) {
        return Err(
            "Output must not contain raw IDs (`ai-...` or UUID). Use the character's English display name."
                .into(),
        );
    }
    if contains_cjk(trimmed) {
        let preview: String = trimmed.chars().take(60).collect();
        return Err(format!(
            "Prose text must be 100% English without CJK characters (found in: \"{preview}\")."
        ));
    }
    if contains_vietnamese_diacritics(trimmed) {
        let preview: String = trimmed.chars().take(60).collect();
        return Err(format!(
            "Prose text must be 100% English without Vietnamese diacritics (found in: \"{preview}\")."
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if AI_META_LEAK_MARKERS.iter().any(|m| lower.contains(m)) {
        return Err(
            "Output contains leaked AI assistant meta-commentary. Return only story content.".into(),
        );
    }
    if has_garbage_pattern(trimmed) {
        return Err(
            "Output contains invalid control characters or repeated symbol garbage.".into(),
        );
    }
    Ok(())
}

/// Validates Story Memory per-field: prose and canonical names must be clean English,
/// while `characters[].aliases` and `glossary[].term` intentionally allow original-script terms.
pub fn validate_memory_document_english(
    doc: &crate::story_memory::MemoryDocument,
) -> Result<(), String> {
    validate_english_text(&doc.summary)?;
    validate_english_text(&doc.rolling_summary)?;

    for event in &doc.events {
        validate_english_text(event)?;
    }
    for thread in &doc.open_threads {
        validate_english_text(thread)?;
    }
    for rel in &doc.relationships {
        validate_english_text(&rel.from)?;
        validate_english_text(&rel.to)?;
        validate_english_text(&rel.relation)?;
        validate_english_text(&rel.self_pronoun)?;
        validate_english_text(&rel.other_pronoun)?;
    }
    for c in &doc.characters {
        // Canonical name and prose fields must be English; `c.aliases` intentionally allows CJK/original scripts.
        validate_english_text(&c.name)?;
        validate_english_text(&c.faction)?;
        validate_english_text(&c.status)?;
        validate_english_text(&c.personality)?;
        validate_english_text(&c.speech_style)?;
        validate_english_text(&c.appearance)?;
    }
    for term in &doc.glossary {
        // `term.term` intentionally allows original-language CJK; `translation` and `kind` must be English.
        validate_english_text(&term.translation)?;
        validate_english_text(&term.kind)?;
    }
    Ok(())
}
