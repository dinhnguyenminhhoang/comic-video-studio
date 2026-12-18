//! Canonical character identity resolution, cumulative trait folding, and validation gates.
use crate::db::{self, SqlitePool};
use crate::models::{
    CharacterRecord, DialogueTranslation, ScenePanelSummary, TextRegionRecord,
};
use crate::story_memory::{MemoryCharacter, MemoryDocument, MemoryRelationship, is_generic_appearance_name};
use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

const DEFAULT_AI_DESCRIPTION: &str = "Nhân vật do AI nhận diện từ nội dung truyện.";

const HONORIFIC_PREFIXES: &[&str] = &[
    "đại quản gia ",
    "quản gia ",
    "tiểu thư ",
    "công tử ",
    "thiếu gia ",
    "trưởng lão ",
    "lão tổ ",
    "tông chủ ",
    "gia chủ ",
    "điện hạ ",
    "bệ hạ ",
    "sư phụ ",
    "tiền bối ",
    "tiểu ",
    "lão ",
];

const SHORT_NAME_DESCRIPTORS: &[&str] = &[
    "tóc", "áo", "nhân", "người", "nam", "nữ", "lão", "thiếu", "cậu", "cô", "tiểu", "đại",
    "trưởng", "gia", "phủ", "tông", "môn",
];

const HAIR_COLOR_CUES: &[&str] = &[
    "tóc xanh lục",
    "tóc xanh lam",
    "tóc xanh dương",
    "tóc xanh",
    "tóc đen",
    "tóc trắng",
    "tóc bạc",
    "tóc đỏ",
    "tóc vàng",
    "tóc nâu",
    "tóc tím",
    "tóc hồng",
    "tóc cam",
    "tóc xám",
];

const EXTRA_VISUAL_CUES: &[(&str, usize)] = &[
    ("áo choàng đen", 2),
    ("áo choàng trắng", 2),
    ("áo choàng xanh", 2),
    ("áo choàng đỏ", 2),
    ("áo đen", 2),
    ("áo trắng", 2),
    ("áo đỏ", 2),
    ("áo xanh", 2),
    ("áo vàng", 2),
    ("áo tím", 2),
    ("áo giáp", 2),
    ("y phục trắng", 2),
    ("y phục đen", 2),
    ("y phục xanh", 2),
    ("y phục đỏ", 2),
    ("váy trắng", 2),
    ("váy đen", 2),
    ("váy đỏ", 2),
    ("váy xanh", 2),
    ("mắt đỏ", 2),
    ("mắt xanh", 2),
    ("mắt vàng", 2),
    ("râu trắng", 2),
    ("râu dài", 2),
    ("vết sẹo", 2),
    ("đeo mặt nạ", 2),
    ("mặt nạ", 2),
    ("cầm kiếm", 1),
    ("cậu bé", 1),
    ("thiếu niên", 1),
    ("thiếu nữ", 1),
    ("lão giả", 1),
    ("phụ nữ", 1),
    ("cô gái", 1),
    ("nhỏ nhắn", 1),
];

pub fn normalize_name(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn strip_vietnamese_diacritics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let mapped = match ch {
            'á' | 'à' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ấ'
            | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'Á' | 'À' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ắ' | 'Ằ'
            | 'Ẳ' | 'Ẵ' | 'Ặ' | 'Â' | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' => 'a',
            'é' | 'è' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' | 'É' | 'È'
            | 'Ẻ' | 'Ẽ' | 'Ẹ' | 'Ê' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
            'í' | 'ì' | 'ỉ' | 'ĩ' | 'ị' | 'Í' | 'Ì' | 'Ỉ' | 'Ĩ' | 'Ị' => 'i',
            'ó' | 'ò' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ớ'
            | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'Ó' | 'Ò' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ố' | 'Ồ'
            | 'Ổ' | 'Ỗ' | 'Ộ' | 'Ơ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' => 'o',
            'ú' | 'ù' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' | 'Ú' | 'Ù'
            | 'Ủ' | 'Ũ' | 'Ụ' | 'Ư' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
            'ý' | 'ỳ' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ý' | 'Ỳ' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'y',
            'đ' | 'Đ' => 'd',
            other => other,
        };
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn strip_honorific_prefix(norm: &str) -> Option<&str> {
    for prefix in HONORIFIC_PREFIXES {
        if let Some(rest) = norm.strip_prefix(prefix) {
            let rest = rest.trim();
            if rest.split_whitespace().count() >= 2 && rest.chars().count() >= 5 {
                return Some(rest);
            }
        }
    }
    None
}

fn split_trait_clauses(text: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    for part in text.split([';', '.', '\n', '|', '•']) {
        let trimmed = part.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > 120 {
            for sub in trimmed.split(',') {
                let s = sub.trim();
                if !s.is_empty() {
                    clauses.push(s.to_string());
                }
            }
        } else {
            clauses.push(trimmed);
        }
    }
    clauses
}

fn is_meta_placeholder_trait(clause: &str) -> bool {
    let folded = strip_vietnamese_diacritics(clause);
    if folded.is_empty() {
        return true;
    }
    const PLACEHOLDERS: &[&str] = &[
        "chuong nay khong co du",
        "chuong nay chua co du",
        "khong co du loi thoai",
        "chua co du loi thoai",
        "chua co du chi tiet",
        "chua co du tinh tiet",
        "khong co hanh dong moi",
        "khong co du hanh dong",
        "khong co hanh dong truc tiep",
        "khong ro trong",
        "chua neu",
        "khong neu trong",
        "trong phan prose",
        "khong co hanh dong rieng noi bat",
    ];
    PLACEHOLDERS.iter().any(|p| folded.contains(p))
}

/// Non-destructively merges trait text (personality, speech_style, appearance) across chapters.
pub fn merge_trait_text(existing: &str, incoming: &str, max_chars: usize) -> String {
    let mut existing_clauses = split_trait_clauses(existing);
    existing_clauses.retain(|c| !is_meta_placeholder_trait(c));
    let mut incoming_clauses = split_trait_clauses(incoming);
    incoming_clauses.retain(|c| !is_meta_placeholder_trait(c));
    if existing_clauses.is_empty() {
        return clip_chars(&incoming_clauses.join("; "), max_chars);
    }
    if incoming_clauses.is_empty() {
        return clip_chars(&existing_clauses.join("; "), max_chars);
    }

    let mut kept = Vec::<String>::new();
    let mut seen_folded = Vec::<String>::new();

    for clause in existing_clauses.into_iter().chain(incoming_clauses) {
        let folded = strip_vietnamese_diacritics(&clause);
        if folded.is_empty() {
            continue;
        }
        if seen_folded.iter().any(|prev| prev == &folded || prev.contains(&folded)) {
            continue;
        }
        // If incoming is strictly richer (contains an existing clause) and we haven't locked too many,
        // keep earlier clauses first and avoid duplicating subsets.
        seen_folded.push(folded);
        kept.push(clause);
    }

    let mut result = String::new();
    for clause in kept {
        let next_len = if result.is_empty() {
            clause.chars().count()
        } else {
            result.chars().count() + 2 + clause.chars().count()
        };
        if next_len <= max_chars {
            if !result.is_empty() {
                result.push_str("; ");
            }
            result.push_str(&clause);
        } else if result.is_empty() {
            result = clip_chars(&clause, max_chars);
            break;
        }
    }
    result
}

/// Like `merge_trait_text`, but prioritizes the newest (`incoming`) clauses first so recent
/// manhua appearance changes (hair, outfit, missing limb, transformation) are never pushed
/// past downstream char caps by outdated early-chapter or novel descriptions.
pub fn merge_recent_first_trait_text(existing: &str, incoming: &str, max_chars: usize) -> String {
    merge_trait_text(incoming, existing, max_chars)
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

pub fn extract_appearance_tokens(text: &str) -> HashSet<String> {
    let norm = normalize_name(text);
    let mut tokens = HashSet::new();
    if norm.is_empty() {
        return tokens;
    }
    for cue in HAIR_COLOR_CUES {
        if norm.contains(cue) {
            tokens.insert((*cue).to_string());
        }
    }
    for (cue, _) in EXTRA_VISUAL_CUES {
        if norm.contains(cue) {
            tokens.insert((*cue).to_string());
        }
    }
    tokens
}

pub fn appearance_overlap_score(generic_label: &str, appearance: &str) -> usize {
    let label_tokens = extract_appearance_tokens(generic_label);
    let app_tokens = extract_appearance_tokens(appearance);
    if label_tokens.is_empty() || app_tokens.is_empty() {
        return 0;
    }
    let mut score = 0usize;
    for tok in label_tokens.intersection(&app_tokens) {
        if HAIR_COLOR_CUES.contains(&tok.as_str()) {
            score += 2;
        } else if let Some((_, weight)) = EXTRA_VISUAL_CUES.iter().find(|(c, _)| c == &tok.as_str()) {
            score += *weight;
        } else {
            score += 1;
        }
    }
    score
}

fn gender_hint(text: &str) -> Option<bool> {
    let text = format!(" {} ", normalize_name(text));
    let female = [" nữ ", " nữ tử ", " thiếu nữ ", " phụ nữ ", " cô gái ", " bà lão ", " nữ nhân "]
        .iter().any(|term| text.contains(term));
    let male = [" nam ", " nam tử ", " nam nhân ", " chàng trai ", " ông lão ", " lão giả "]
        .iter().any(|term| text.contains(term));
    (female != male).then_some(female)
}

// One garment, hair colour or age label is not enough for an automatic speaker change.
fn reliable_match(label: &str, c: &BibleCharacter) -> bool {
    if let (Some(a), Some(b)) = (gender_hint(label), gender_hint(&c.gender))
        && a != b
    {
        return false;
    }
    let cues = extract_appearance_tokens(label);
    let profile = extract_appearance_tokens(&c.appearance);
    let categories: HashSet<_> = cues.intersection(&profile).filter_map(|cue| {
        if cue.contains("tóc") { Some("hair") }
        else if cue.contains("mặt nạ") { Some("mask") }
        else if cue.contains("mắt") { Some("eyes") }
        else if cue.contains("râu") { Some("beard") }
        else if cue.contains("sẹo") { Some("scar") }
        else if cue.contains("áo") || cue.contains("váy") || cue.contains("y phục") { Some("clothes") }
        else { None }
    }).collect();
    categories.len() >= 2
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedPronoun {
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relation: String,
    pub self_pronoun: String,
    pub other_pronoun: String,
}

#[derive(Debug, Clone, Default)]
pub struct BibleCharacter {
    pub id: Option<String>,
    pub canonical_name: String,
    pub aliases: Vec<String>,
    pub appearance: String,
    pub personality: String,
    pub speech_style: String,
    pub faction: String,
    pub status: String,
    pub gender: String,
    pub age: String,
    pub pronouns: Vec<ResolvedPronoun>,
    pub appeared_before: bool,
    pub appearance_count: usize,
    pub last_seen_chapter: Option<f64>,
    pub manual_authored: bool,
    pub is_generic: bool,
}

impl BibleCharacter {
    fn all_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.canonical_name.as_str())
            .chain(self.aliases.iter().map(String::as_str))
    }

    fn push_alias(&mut self, alias: &str) {
        let cleaned = alias.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            return;
        }
        let norm = normalize_name(&cleaned);
        if is_role_alias(&norm) || norm == normalize_name(&self.canonical_name) {
            return;
        }
        if self.aliases.iter().any(|a| normalize_name(a) == norm) {
            return;
        }
        self.aliases.push(cleaned);
    }

    pub fn to_dossier_json(&self, include_id: bool, active_names: Option<&HashSet<String>>) -> Value {
        let filtered_pronouns: Vec<&ResolvedPronoun> = match active_names {
            Some(names) if !names.is_empty() => {
                let mut matched: Vec<&ResolvedPronoun> = self
                    .pronouns
                    .iter()
                    .filter(|p| names.contains(&normalize_name(&p.to)))
                    .collect();
                if matched.is_empty() {
                    matched = self.pronouns.iter().take(6).collect();
                }
                matched
            }
            _ => self.pronouns.iter().take(8).collect(),
        };
        let mut obj = serde_json::Map::new();
        if include_id && let Some(id) = &self.id {
            obj.insert("id".into(), json!(id));
        }
        obj.insert("name".into(), json!(self.canonical_name));
        if !self.aliases.is_empty() {
            obj.insert("aliases".into(), json!(self.aliases.iter().take(16).collect::<Vec<_>>()));
        }
        if !self.appearance.is_empty() {
            obj.insert("appearance".into(), json!(self.appearance));
        }
        if !self.personality.is_empty() {
            obj.insert("personality".into(), json!(self.personality));
        }
        if !self.speech_style.is_empty() {
            obj.insert("speech_style".into(), json!(self.speech_style));
        }
        if !self.faction.is_empty() {
            obj.insert("faction".into(), json!(self.faction));
        }
        if !self.status.is_empty() {
            obj.insert("status".into(), json!(self.status));
        }
        if !self.gender.is_empty() {
            obj.insert("gender".into(), json!(self.gender));
        }
        if !self.age.is_empty() {
            obj.insert("age".into(), json!(self.age));
        }
        if !filtered_pronouns.is_empty() {
            obj.insert("pronouns".into(), json!(filtered_pronouns));
        }
        Value::Object(obj)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CharacterBible {
    pub characters: Vec<BibleCharacter>,
    pub redirects: HashMap<String, String>,
}

fn is_manual_character(c: &CharacterRecord) -> bool {
    !c.id.starts_with("ai-")
        || !c.aliases.is_empty()
        || (!c.description.trim().is_empty() && c.description.trim() != DEFAULT_AI_DESCRIPTION)
        || !c.profile.vietnamese_name.trim().is_empty()
        || !c.profile.gender.trim().is_empty()
        || !c.profile.age.trim().is_empty()
        || !c.profile.personality.trim().is_empty()
        || !c.profile.speech_style.trim().is_empty()
        || !c.profile.pronouns.is_empty()
}

const EN_SUFFIX_ROLE_WORDS: &[&str] = &[
    "young",
    "eldest",
    "master",
    "elder",
    "lord",
    "lady",
    "king",
    "queen",
    "prince",
    "princess",
    "general",
    "ancestor",
    "dean",
    "patriarch",
    "preceptor",
    "sect",
    "hall",
    "of",
    "disciple",
];

const VI_SUFFIX_ROLE_PHRASES: &[&str] = &[
    "trưởng lão",
    "tướng quân",
    "tiên vương",
    "giao vương",
    "huyền nữ",
    "bà bà",
    "xạ thủ",
    "đại sư",
    "đạo trưởng",
    "tông chủ",
    "chưởng môn",
    "viện trưởng",
    "đảo chủ",
    "gia chủ",
    "lão tổ",
    "tiền bối",
    "lão đại",
    "lão nhị",
    "lão tam",
    "lão tứ",
    "lão ngũ",
    "lão lục",
    "lão thất",
    "lão bát",
];

const EN_DISQUALIFYING_PREFIX_WORDS: &[&str] = &[
    "fake",
    "false",
    "impostor",
    "imposter",
    "phony",
    "pseudo",
    "clone",
    "copy",
    "shadow",
    "puppet",
    "reincarnation",
    "vessel",
    "descendant",
    "new",
    "former",
    "previous",
    "late",
    "of",
    "son",
    "daughter",
    "father",
    "mother",
    "brother",
    "sister",
    "cousin",
    "wife",
    "husband",
    "grandson",
    "granddaughter",
    "grandfather",
    "grandmother",
    "uncle",
    "aunt",
    "nephew",
    "niece",
    "disciple",
    "student",
    "apprentice",
    "teacher",
    "friend",
    "servant",
    "maid",
    "subordinate",
    "enemy",
    "killer",
    "slayer",
];

const VI_DISQUALIFYING_PREFIX_WORDS: &[&str] = &[
    "giả", "mạo", "ngụy", "tân", "cựu", "tiền", "của", "con", "cha", "mẹ", "anh", "chị", "em",
    "cháu", "chồng", "vợ", "bạn", "mặc",
];

const VI_DISQUALIFYING_PREFIX_PHRASES: &[&str] = &[
    " giả mạo ",
    " phân thân ",
    " khôi lỗi ",
    " tàn hồn ",
    " chuyển thế ",
    " hậu duệ ",
    " thiên kim ",
    " phụ thân ",
    " mẫu thân ",
    " bào đệ ",
    " bào huynh ",
    " đường đệ ",
    " đường huynh ",
    " biểu đệ ",
    " biểu huynh ",
    " phu nhân ",
    " thê tử ",
    " sư phụ ",
    " sư tôn ",
    " sư huynh ",
    " sư tỷ ",
    " sư đệ ",
    " sư muội ",
    " sư thúc ",
    " sư bá ",
    " sư tổ ",
    " đệ tử ",
    " đồ đệ ",
    " môn sinh ",
    " học trò ",
    " thuộc hạ ",
    " tỳ nữ ",
    " nô bộc ",
    " kẻ thù ",
];

const EN_TITLE_PREFIX_ENDINGS: &[&str] = &[
    "elder",
    "dean",
    "master",
    "patriarch",
    "ancestor",
    "emperor",
    "empress",
    "king",
    "queen",
    "prince",
    "princess",
    "duke",
    "marquis",
    "lord",
    "lady",
    "general",
    "commander",
    "captain",
    "marshal",
    "protector",
    "guardian",
    "envoy",
    "steward",
    "chancellor",
    "minister",
    "preceptor",
    "abbess",
    "abbot",
    "daoist",
    "monk",
    "scholar",
    "chief",
    "leader",
    "head",
    "president",
];

const VI_TITLE_PREFIX_ENDINGS: &[&str] = &[
    "trưởng lão",
    "viện trưởng",
    "đảo chủ",
    "tông chủ",
    "chưởng môn",
    "môn chủ",
    "các chủ",
    "cung chủ",
    "điện chủ",
    "đường chủ",
    "lâu chủ",
    "bang chủ",
    "gia chủ",
    "thành chủ",
    "trang chủ",
    "giáo chủ",
    "minh chủ",
    "thánh chủ",
    "chưởng giáo",
    "lão tổ",
    "tổ sư",
    "tiền bối",
    "đạo trưởng",
    "đạo nhân",
    "đại sư",
    "thiền sư",
    "quốc sư",
    "thừa tướng",
    "tể tướng",
    "thống lĩnh",
    "tướng quân",
    "hộ pháp",
    "cung phụng",
    "sứ giả",
    "quản gia",
    "tổng quản",
    "hoàng đế",
    "thái thượng hoàng",
    "hoàng hậu",
    "thái hậu",
    "quý phi",
    "vương gia",
    "thái tử",
    "hoàng tử",
    "công chúa",
    "quận chúa",
    "thánh nữ",
    "thánh tử",
    "thần nữ",
    "tiên tử",
    "công tử",
    "thiếu gia",
    "tiểu thư",
    "lão gia",
    "đại nhân",
    "tiên sinh",
    "cô nương",
];

fn has_disqualifying_prefix(prefix_words: &[&str]) -> bool {
    if prefix_words.iter().any(|w| {
        EN_DISQUALIFYING_PREFIX_WORDS.contains(w)
            || VI_DISQUALIFYING_PREFIX_WORDS.contains(w)
            || w.ends_with("'s")
            || w.ends_with("’s")
    }) {
        return true;
    }
    let padded = format!(" {} ", prefix_words.join(" "));
    VI_DISQUALIFYING_PREFIX_PHRASES
        .iter()
        .any(|phrase| padded.contains(phrase))
}

pub fn is_impostor_or_relational_alias(alias: &str) -> bool {
    let norm = normalize_name(alias);
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.len() < 2 {
        return false;
    }
    has_disqualifying_prefix(&words)
}

fn ends_with_institutional_title(prefix_words: &[&str]) -> bool {
    let Some(&last) = prefix_words.last() else {
        return false;
    };
    if EN_TITLE_PREFIX_ENDINGS.contains(&last) {
        return true;
    }
    let prefix_str = prefix_words.join(" ");
    let prefix_folded = strip_vietnamese_diacritics(&prefix_str);
    VI_TITLE_PREFIX_ENDINGS.iter().any(|title| {
        let title_folded = strip_vietnamese_diacritics(title);
        prefix_str == *title
            || prefix_str.ends_with(&format!(" {title}"))
            || prefix_folded == title_folded
            || prefix_folded.ends_with(&format!(" {title_folded}"))
    })
}

/// Returns true only when `full_name` is `<institutional honorific/rank title> <short_name>`,
/// blocking impostors ("Fake Ji Tiandao"), relational labels ("Daughter of Qin Jun",
/// "Đại đệ tử Hàn Tuyệt"), shared role titles ("Eldest Young Master Xie"), and surnames ("Cố Lâm Thiên").
pub fn is_valid_honorific_prefixed_alias(full_name: &str, short_name: &str) -> bool {
    let full_norm = normalize_name(full_name);
    let short_norm = normalize_name(short_name);
    if full_norm.is_empty()
        || short_norm.chars().count() < 5
        || is_generic_appearance_name(&short_norm)
        || is_generic_appearance_name(&full_norm)
    {
        return false;
    }
    let full_words: Vec<&str> = full_norm.split_whitespace().collect();
    let short_words: Vec<&str> = short_norm.split_whitespace().collect();
    if short_words.len() < 2 || full_words.len() < 3 || full_words.len() <= short_words.len() {
        return false;
    }
    if short_words
        .iter()
        .any(|w| EN_SUFFIX_ROLE_WORDS.contains(w))
    {
        return false;
    }
    if short_norm.contains(" của ")
        || VI_SUFFIX_ROLE_PHRASES
            .iter()
            .any(|role| short_norm == *role || short_norm.ends_with(&format!(" {role}")))
    {
        return false;
    }
    let split_idx = full_words.len() - short_words.len();
    let tail_norm = full_words[split_idx..].join(" ");
    let tail_matches = tail_norm == short_norm
        || strip_vietnamese_diacritics(&tail_norm) == strip_vietnamese_diacritics(&short_norm);
    if !tail_matches {
        return false;
    }
    let prefix_words = &full_words[..split_idx];
    if has_disqualifying_prefix(prefix_words) {
        return false;
    }
    ends_with_institutional_title(prefix_words)
}

fn two_word_suffix(name: &str) -> Option<String> {
    let norm = normalize_name(name);
    if is_generic_appearance_name(&norm) {
        return None;
    }
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.len() >= 3 {
        let tail = &words[words.len() - 2..];
        let suffix = tail.join(" ");
        if suffix.chars().count() >= 5
            && !tail.iter().any(|w| SHORT_NAME_DESCRIPTORS.contains(w))
            && is_valid_honorific_prefixed_alias(&norm, &suffix)
        {
            return Some(suffix);
        }
    }
    None
}

impl CharacterBible {
    pub async fn load(pool: &SqlitePool, series_id: &str, chapter_id: &str) -> Result<Self> {
        let chapter = db::get_chapter_by_id(pool, chapter_id)
            .await?
            .context("Không tìm thấy chương.")?;
        let current_num = crate::story_memory::chapter_number(&chapter.number);

        let db_chars = db::list_characters(pool, series_id).await?;
        let redirect_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT r.source_id, r.target_id FROM character_redirects r JOIN characters c ON c.id = r.target_id WHERE c.series_id = ?",
        )
        .bind(series_id)
        .fetch_all(pool)
        .await?;
        let redirects: HashMap<String, String> = redirect_rows.into_iter().collect();

        let appearances: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT tr.speaker_id, c.number FROM text_regions tr JOIN pages p ON p.id = tr.page_id JOIN chapters c ON c.id = p.chapter_id WHERE c.series_id = ? AND tr.speaker_id IS NOT NULL",
        )
        .bind(series_id)
        .fetch_all(pool)
        .await?;

        let all_memories = crate::story_memory::list_memories(pool, series_id).await?;
        let prior_memories: Vec<_> = match current_num {
            Some(num) => all_memories
                .into_iter()
                .filter(|m| {
                    // Keep stale prior memories so re-running an earlier chapter never erases
                    // confirmed cast established across dozens of later chapters.
                    crate::story_memory::chapter_number(&m.chapter_number)
                        .is_some_and(|mn| mn < num)
                })
                .collect(),
            None => Vec::new(),
        };

        let mut memory_name_set = HashSet::new();
        for m in &prior_memories {
            for mc in &m.document.characters {
                memory_name_set.insert(normalize_name(&mc.name));
                for a in &mc.aliases {
                    memory_name_set.insert(normalize_name(a));
                }
            }
        }

        let mut bible = Self {
            characters: Vec::new(),
            redirects,
        };

        // Sort DB characters so manual & non-generic characters seed first.
        let mut sorted_db = db_chars.clone();
        sorted_db.sort_by_key(|c| {
            (
                !is_manual_character(c),
                is_generic_appearance_name(&c.name),
                c.id.starts_with("ai-"),
            )
        });

        let mut id_to_display: HashMap<String, String> = HashMap::new();
        for c in &sorted_db {
            let display = if !c.profile.vietnamese_name.trim().is_empty() {
                c.profile.vietnamese_name.trim().to_string()
            } else {
                c.name.trim().to_string()
            };
            if !display.is_empty() {
                id_to_display.insert(c.id.clone(), display);
            }
        }

        for c in &sorted_db {
            let manual = is_manual_character(c);
            let appeared_in_prior_regions = appearances.iter().any(|(sid, chap_no)| {
                sid == &c.id
                    && current_num.is_some_and(|cur| {
                        crate::story_memory::chapter_number(chap_no).is_some_and(|n| n < cur)
                    })
            });
            let appeared_in_current_or_earlier = appearances.iter().any(|(sid, chap_no)| {
                sid == &c.id
                    && (chap_no == &chapter.number
                        || current_num.is_some_and(|cur| {
                            crate::story_memory::chapter_number(chap_no).is_some_and(|n| n <= cur)
                        }))
            });
            let in_prior_memory = memory_name_set.contains(&normalize_name(&c.name))
                || (!c.profile.vietnamese_name.trim().is_empty()
                    && memory_name_set.contains(&normalize_name(&c.profile.vietnamese_name)));

            if c.id.starts_with("ai-")
                && !manual
                && !in_prior_memory
                && !appeared_in_current_or_earlier
            {
                continue;
            }

            let canonical_name = if !c.profile.vietnamese_name.trim().is_empty() {
                c.profile.vietnamese_name.trim().to_string()
            } else {
                c.name.trim().to_string()
            };
            if canonical_name.is_empty() {
                continue;
            }

            let desc = if c.description.trim() == DEFAULT_AI_DESCRIPTION {
                String::new()
            } else {
                c.description.trim().to_string()
            };

            let mut entry = BibleCharacter {
                id: Some(c.id.clone()),
                canonical_name: canonical_name.clone(),
                aliases: Vec::new(),
                appearance: desc,
                personality: c.profile.personality.trim().to_string(),
                speech_style: c.profile.speech_style.trim().to_string(),
                faction: String::new(),
                status: String::new(),
                gender: c.profile.gender.trim().to_string(),
                age: c.profile.age.trim().to_string(),
                pronouns: Vec::new(),
                appeared_before: appeared_in_prior_regions || in_prior_memory,
                appearance_count: usize::from(appeared_in_prior_regions),
                last_seen_chapter: None,
                manual_authored: manual,
                is_generic: is_generic_appearance_name(&canonical_name),
            };
            entry.push_alias(&c.name);
            for a in &c.aliases {
                entry.push_alias(a);
            }
            for pair in &c.profile.pronouns {
                let target_id = bible
                    .redirects
                    .get(&pair.target_id)
                    .unwrap_or(&pair.target_id);
                if let Some(target_name) = id_to_display.get(target_id) {
                    entry.pronouns.push(ResolvedPronoun {
                        to: target_name.clone(),
                        relation: String::new(),
                        self_pronoun: pair.self_pronoun.trim().to_string(),
                        other_pronoun: pair.other_pronoun.trim().to_string(),
                    });
                }
            }
            // Merge if an identical non-generic character already exists (e.g. manual vs ai-* duplicate)
            if !entry.is_generic
                && let Some(idx) = bible.find_index_for_db_merge(&entry)
            {
                let existing = &mut bible.characters[idx];
                if existing.id.is_none() {
                    existing.id = entry.id.clone();
                } else if let (Some(keep_id), Some(merged_id)) = (&existing.id, &entry.id)
                    && keep_id != merged_id
                {
                    bible.redirects.insert(merged_id.clone(), keep_id.clone());
                }
                existing.push_alias(&entry.canonical_name);
                for a in &entry.aliases {
                    existing.push_alias(a);
                }
                existing.appearance = merge_trait_text(&existing.appearance, &entry.appearance, 500);
                existing.personality = merge_trait_text(&existing.personality, &entry.personality, 500);
                existing.speech_style = merge_trait_text(&existing.speech_style, &entry.speech_style, 500);
                existing.appeared_before |= entry.appeared_before;
                for p in entry.pronouns {
                    if !existing
                        .pronouns
                        .iter()
                        .any(|ep| normalize_name(&ep.to) == normalize_name(&p.to))
                    {
                        existing.pronouns.push(p);
                    }
                }
            } else {
                bible.characters.push(entry);
            }
        }

        // An explicit profile can link a past identity to a current one. A second
        // real ID always wins over alias matching. Never merge traits via an alias.
        let profile_names: HashSet<_> = bible.characters.iter()
            .map(|c| normalize_name(&c.canonical_name)).collect();
        let mut profile_aliases = HashMap::<String, HashSet<usize>>::new();
        for (i, c) in bible.characters.iter().enumerate() {
            for alias in &c.aliases {
                profile_aliases.entry(normalize_name(alias)).or_default().insert(i);
            }
        }
        // Fold prior non-stale memories in ascending chapter order.
        let mut folded_rels: BTreeMap<(String, String), MemoryRelationship> = BTreeMap::new();
        for m in &prior_memories {
            let m_num = crate::story_memory::chapter_number(&m.chapter_number);
            for mc in &m.document.characters {
                let name = normalize_name(&mc.name);
                if !profile_names.contains(&name)
                    && profile_aliases.get(&name).is_some_and(|owners| owners.len() == 1)
                {
                    continue;
                }
                bible.fold_memory_character(mc, m_num);
            }
            for rel in &m.document.relationships {
                let from_canon = bible
                    .resolve_name(&rel.from)
                    .map(|c| c.canonical_name.clone())
                    .unwrap_or_else(|| rel.from.trim().to_string());
                let to_canon = bible
                    .resolve_name(&rel.to)
                    .map(|c| c.canonical_name.clone())
                    .unwrap_or_else(|| rel.to.trim().to_string());
                if from_canon.is_empty()
                    || to_canon.is_empty()
                    || normalize_name(&from_canon) == normalize_name(&to_canon)
                {
                    continue;
                }
                let mut updated = rel.clone();
                updated.from = from_canon.clone();
                updated.to = to_canon.clone();
                folded_rels.insert((normalize_name(&from_canon), normalize_name(&to_canon)), updated);
            }
        }

        // Do not feed ambiguous titles or another person's name into dossiers.
        let mut owners = HashMap::<String, HashSet<usize>>::new();
        for (i, c) in bible.characters.iter().enumerate() {
            for n in c.all_names() {
                owners.entry(normalize_name(n)).or_default().insert(i);
            }
        }
        for c in &mut bible.characters {
            c.aliases.retain(|a| owners.get(&normalize_name(a)).is_some_and(|ids| ids.len() == 1));
        }

        // Attach memory relationships as pronouns when manual pronouns didn't already cover that target.
        for rel in folded_rels.into_values() {
            if let Some(idx) = bible.resolve_index(&rel.from) {
                let target_norm = normalize_name(&rel.to);
                let char_entry = &mut bible.characters[idx];
                if let Some(existing) = char_entry
                    .pronouns
                    .iter_mut()
                    .find(|p| normalize_name(&p.to) == target_norm)
                {
                    if existing.relation.is_empty() {
                        existing.relation = rel.relation.trim().to_string();
                    }
                } else {
                    char_entry.pronouns.push(ResolvedPronoun {
                        to: rel.to.clone(),
                        relation: rel.relation.trim().to_string(),
                        self_pronoun: rel.self_pronoun.trim().to_string(),
                        other_pronoun: rel.other_pronoun.trim().to_string(),
                    });
                }
            }
        }

        Ok(bible)
    }

    fn find_index_for_db_merge(&self, candidate: &BibleCharacter) -> Option<usize> {
        let id = candidate.id.as_ref()?;
        self.characters.iter().position(|c| c.id.as_ref() == Some(id))
    }

    fn fold_memory_character(&mut self, mc: &MemoryCharacter, chap_num: Option<f64>) {
        let name_trimmed = mc.name.trim();
        if name_trimmed.is_empty() {
            return;
        }
        let incoming_generic = is_generic_appearance_name(name_trimmed);
        let norm = normalize_name(name_trimmed);
        let mut matches = self.characters.iter().enumerate()
            .filter(|(_, c)| normalize_name(&c.canonical_name) == norm);
        let matched_idx = matches.next().map(|(i, _)| i);
        if matches.next().is_some() {
            return; // Same display name, distinct IDs. Never guess ownership.
        }
        if let Some(idx) = matched_idx {
            let entry = &mut self.characters[idx];
            if entry.is_generic && !incoming_generic {
                let old = entry.canonical_name.clone();
                entry.canonical_name = name_trimmed.to_string();
                entry.is_generic = false;
                entry.push_alias(&old);
            } else {
                entry.push_alias(name_trimmed);
            }
            for alias in &mc.aliases {
                entry.push_alias(alias);
            }
            entry.aliases.truncate(16);
            if !mc.appearance.trim().is_empty() {
                entry.appearance = merge_recent_first_trait_text(&entry.appearance, &mc.appearance, 500);
            }
            if !mc.personality.trim().is_empty() {
                entry.personality = merge_trait_text(&entry.personality, &mc.personality, 500);
            }
            if !mc.speech_style.trim().is_empty() {
                entry.speech_style = merge_trait_text(&entry.speech_style, &mc.speech_style, 500);
            }
            if !mc.faction.trim().is_empty() {
                entry.faction = mc.faction.trim().to_string();
            }
            if !mc.status.trim().is_empty() {
                entry.status = mc.status.trim().to_string();
            }
            entry.appeared_before = true;
            entry.appearance_count += 1;
            if let Some(n) = chap_num {
                entry.last_seen_chapter = Some(
                    entry
                        .last_seen_chapter
                        .map_or(n, |prev| prev.max(n)),
                );
            }
        } else {
            let mut entry = BibleCharacter {
                id: None,
                canonical_name: name_trimmed.to_string(),
                aliases: Vec::new(),
                appearance: mc.appearance.trim().to_string(),
                personality: mc.personality.trim().to_string(),
                speech_style: mc.speech_style.trim().to_string(),
                faction: mc.faction.trim().to_string(),
                status: mc.status.trim().to_string(),
                gender: String::new(),
                age: String::new(),
                pronouns: Vec::new(),
                appeared_before: true,
                appearance_count: 1,
                last_seen_chapter: chap_num,
                manual_authored: false,
                is_generic: incoming_generic,
            };
            for alias in &mc.aliases {
                entry.push_alias(alias);
            }
            entry.aliases.truncate(16);
            self.characters.push(entry);
        }
    }

    fn resolve_index_without_suffix(&self, raw: &str) -> Option<usize> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let redirected = self.redirects.get(trimmed).map(String::as_str).unwrap_or(trimmed);

        // 1. Exact ID match
        if let Some(idx) = self
            .characters
            .iter()
            .position(|c| c.id.as_deref() == Some(redirected))
        {
            return Some(idx);
        }

        let norm = normalize_name(redirected);
        if norm.is_empty() {
            return None;
        }

        let mut primary = self.characters.iter().enumerate()
            .filter(|(_, c)| normalize_name(&c.canonical_name) == norm);
        if let Some((i, _)) = primary.next() {
            return primary.next().is_none().then_some(i);
        }
        if is_role_alias(&norm) {
            return None;
        }
        // 2. Exact normalized name or alias match
        let exact: Vec<usize> = self
            .characters
            .iter()
            .enumerate()
            .filter(|(_, c)| c.all_names().any(|n| normalize_name(n) == norm))
            .map(|(i, _)| i)
            .collect();
        if exact.len() == 1 {
            return Some(exact[0]);
        }

        if exact.len() > 1 {
            return None;
        }
        // 3. Honorific-stripped exact match
        if let Some(stripped) = strip_honorific_prefix(&norm) {
            let hon_matches: Vec<usize> = self
                .characters
                .iter()
                .enumerate()
                .filter(|(_, c)| c.all_names().any(|n| normalize_name(n) == stripped))
                .map(|(i, _)| i)
                .collect();
            if hon_matches.len() == 1 {
                return Some(hon_matches[0]);
            }
        }

        // 4. Diacritic-stripped exact match (len >= 4, unique)
        let folded = strip_vietnamese_diacritics(&norm);
        if folded.chars().count() >= 4 {
            let folded_matches: Vec<usize> = self
                .characters
                .iter()
                .enumerate()
                .filter(|(_, c)| c.all_names().any(|n| strip_vietnamese_diacritics(n) == folded))
                .map(|(i, _)| i)
                .collect();
            if folded_matches.len() == 1 {
                return Some(folded_matches[0]);
            }
        }

        None
    }

    pub fn resolve_index(&self, raw: &str) -> Option<usize> {
        if let Some(idx) = self.resolve_index_without_suffix(raw) {
            return Some(idx);
        }

        let trimmed = raw.trim();
        let redirected = self.redirects.get(trimmed).map(String::as_str).unwrap_or(trimmed);
        let norm = normalize_name(redirected);

        if is_role_alias(&norm) || self.characters.iter()
            .filter(|c| c.all_names().any(|n| normalize_name(n) == norm)).take(2).count() > 1 {
            return None;
        }
        // 5. Unambiguous institutional honorific-prefixed 2-word suffix match
        if !is_generic_appearance_name(&norm)
            && norm.split_whitespace().count() >= 2
            && norm.chars().count() >= 5
        {
            let suffix_matches: Vec<usize> = self
                .characters
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    !c.is_generic
                        && c.all_names()
                            .any(|n| is_valid_honorific_prefixed_alias(n, &norm))
                })
                .map(|(i, _)| i)
                .collect();
            if suffix_matches.len() == 1 {
                return Some(suffix_matches[0]);
            }
        }

        None
    }

    pub fn resolve_name(&self, raw: &str) -> Option<&BibleCharacter> {
        self.resolve_index(raw).map(|idx| &self.characters[idx])
    }

    pub fn resolve_generic_by_appearance<'a>(
        &self,
        generic_label: &str,
        candidate_pool: &[&'a BibleCharacter],
    ) -> Option<&'a BibleCharacter> {
        if !is_generic_appearance_name(generic_label) {
            return None;
        }
        let mut seen = HashSet::new();
        let mut scored: Vec<(&BibleCharacter, usize)> = candidate_pool
            .iter()
            .filter(|c| !c.is_generic && !c.appearance.trim().is_empty())
            .filter(|c| seen.insert(normalize_name(&c.canonical_name)))
            .filter_map(|c| {
                let score = appearance_overlap_score(generic_label, &c.appearance);
                (score > 0).then_some((*c, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1));
        let (best, best_score) = *scored.first()?;
        if !reliable_match(generic_label, best) {
            return None;
        }
        let second_score = scored.get(1).map_or(0, |s| s.1);
        if second_score == 0 || best_score >= second_score + 2 {
            Some(best)
        } else {
            None
        }
    }

    pub fn canonical_display_name(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(resolved) = self.resolve_name(trimmed) {
            return Some(resolved.canonical_name.clone());
        }
        if is_raw_id_or_uuid(trimmed) {
            return None;
        }
        Some(trimmed.to_string())
    }

    pub fn matches_text(&self, c: &BibleCharacter, text_norm: &str, text_folded: &str) -> bool {
        if text_norm.is_empty() {
            return false;
        }
        for name in c.all_names() {
            let n = normalize_name(name);
            if n.is_empty() {
                continue;
            }
            if text_norm.contains(&n) {
                return true;
            }
            let nf = strip_vietnamese_diacritics(&n);
            if nf.chars().count() >= 4 && text_folded.contains(&nf) {
                return true;
            }
            if let Some(suffix) = two_word_suffix(&n) {
                if text_norm.contains(&suffix) {
                    return true;
                }
                let sf = strip_vietnamese_diacritics(&suffix);
                if sf.chars().count() >= 5 && text_folded.contains(&sf) {
                    return true;
                }
            }
        }
        false
    }

    pub fn active_cast_refs(&self, texts_and_names: &[String]) -> Vec<&BibleCharacter> {
        let combined = texts_and_names.join("\n");
        let norm = normalize_name(&combined);
        let folded = strip_vietnamese_diacritics(&norm);

        // Ordered, so that ties in the sort below do not shuffle the prompt between runs.
        let mut selected = BTreeSet::<usize>::new();
        for item in texts_and_names {
            if let Some(idx) = self.resolve_index(item) {
                selected.insert(idx);
            }
        }
        for (idx, c) in self.characters.iter().enumerate() {
            if !c.is_generic && self.matches_text(c, &norm, &folded) {
                selected.insert(idx);
            }
        }
        // Also pull in direct pronoun targets of active characters.
        let seed: Vec<usize> = selected.iter().copied().collect();
        for idx in seed {
            for p in &self.characters[idx].pronouns {
                if let Some(target_idx) = self.resolve_index(&p.to) {
                    selected.insert(target_idx);
                }
            }
        }
        let mut refs: Vec<&BibleCharacter> = selected
            .into_iter()
            .map(|idx| &self.characters[idx])
            .filter(|c| !c.is_generic || texts_and_names.iter().any(|t| normalize_name(t) == normalize_name(&c.canonical_name)))
            .collect();
        refs.sort_by_key(|c| (c.is_generic, !c.appeared_before, std::cmp::Reverse(c.appearance_count)));
        refs
    }

    pub fn active_cast_dossier(&self, texts_and_names: &[String], include_ids: bool) -> Vec<Value> {
        let refs = self.active_cast_refs(texts_and_names);
        let active_names: HashSet<String> = refs
            .iter()
            .map(|c| normalize_name(&c.canonical_name))
            .collect();
        refs.into_iter()
            .map(|c| c.to_dossier_json(include_ids, Some(&active_names)))
            .collect()
    }

    pub fn chapter_confirmed_refs(
        &self,
        scenes: &[ScenePanelSummary],
        regions: &[TextRegionRecord],
    ) -> Vec<&BibleCharacter> {
        let mut tokens = Vec::new();
        for s in scenes {
            for c in &s.characters {
                tokens.push(c.clone());
            }
            tokens.push(s.scene_summary.clone());
        }
        for r in regions {
            if let Some(sid) = &r.speaker_id {
                tokens.push(sid.clone());
            }
            if !r.translation.trim().is_empty() {
                tokens.push(r.translation.clone());
            }
        }
        self.active_cast_refs(&tokens)
            .into_iter()
            .filter(|c| !c.is_generic)
            .collect()
    }

    pub fn chapter_confirmed_cast(
        &self,
        scenes: &[ScenePanelSummary],
        regions: &[TextRegionRecord],
        include_ids: bool,
    ) -> Vec<Value> {
        let refs = self.chapter_confirmed_refs(scenes, regions);
        let active_names: HashSet<String> = refs
            .iter()
            .map(|c| normalize_name(&c.canonical_name))
            .collect();
        refs.into_iter()
            .map(|c| c.to_dossier_json(include_ids, Some(&active_names)))
            .collect()
    }

    pub fn visual_roster_json(&self, plot: &str) -> Vec<Value> {
        let plot = normalize_name(plot);
        let max_seen = self
            .characters
            .iter()
            .filter_map(|c| c.last_seen_chapter)
            .fold(0.0_f64, f64::max);

        let mut eligible: Vec<&BibleCharacter> = self
            .characters
            .iter()
            .filter(|c| !c.is_generic && (c.appeared_before || c.manual_authored))
            .collect();

        eligible.sort_by(|a, b| {
            let a_recent = a
                .last_seen_chapter
                .is_some_and(|n| max_seen > 0.0 && n >= max_seen - 45.0);
            let b_recent = b
                .last_seen_chapter
                .is_some_and(|n| max_seen > 0.0 && n >= max_seen - 45.0);
            let priority = |c: &BibleCharacter| plot.contains(&normalize_name(&c.canonical_name));
            priority(b).cmp(&priority(a))
                .then_with(|| b_recent.cmp(&a_recent))
                .then_with(|| {
                    b.last_seen_chapter
                        .unwrap_or(-1.0)
                        .total_cmp(&a.last_seen_chapter.unwrap_or(-1.0))
                })
                .then_with(|| b.appearance_count.cmp(&a.appearance_count))
                .then_with(|| b.manual_authored.cmp(&a.manual_authored))
                .then_with(|| a.canonical_name.cmp(&b.canonical_name))
        });

        eligible
            .into_iter()
            .take(60)
            .map(|c| {
                let mut obj = serde_json::Map::new();
                if let Some(id) = &c.id {
                    obj.insert("id".into(), json!(id));
                }
                obj.insert("name".into(), json!(c.canonical_name));
                if !c.gender.trim().is_empty() {
                    obj.insert("gender".into(), json!(c.gender));
                }
                if !c.age.trim().is_empty() {
                    obj.insert("age".into(), json!(c.age));
                }
                if !c.aliases.is_empty() {
                    obj.insert(
                        "aliases".into(),
                        json!(c.aliases.iter().take(8).collect::<Vec<_>>()),
                    );
                }
                if !c.appearance.is_empty() {
                    obj.insert("appearance".into(), json!(clip_chars(&c.appearance, 220)));
                }
                if !c.personality.is_empty() {
                    obj.insert("personality".into(), json!(clip_chars(&c.personality, 180)));
                }
                if !c.speech_style.is_empty() {
                    obj.insert(
                        "speech_style".into(),
                        json!(clip_chars(&c.speech_style, 120)),
                    );
                }
                if !c.faction.is_empty() {
                    obj.insert("faction".into(), json!(clip_chars(&c.faction, 100)));
                }
                if !c.status.is_empty() {
                    obj.insert("status".into(), json!(clip_chars(&c.status, 140)));
                }
                if let Some(last_seen) = c.last_seen_chapter {
                    obj.insert("last_seen_chapter".into(), json!(last_seen));
                }
                Value::Object(obj)
            })
            .collect()
    }
}

pub(crate) fn is_raw_id_or_uuid(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.starts_with("ai-") || uuid::Uuid::parse_str(trimmed).is_ok()
}

pub fn contains_raw_character_id(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:ai-[0-9a-f]{8,}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b")
            .unwrap()
    });
    re.is_match(text)
}

fn find_leaked_generic_phrases(text: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?iu)\b(",
            r"(?:thằng nhóc|cậu bé|thiếu niên|thiếu nữ|cô gái|người phụ nữ|nam nhân|nam tử|nữ nhân|lão giả|gã|tên|nhân vật)\s+",
            r"(?:tóc\s+\p{L}+(?:\s+\p{L}+)?|mặc\s+(?:áo|váy|y phục)\s+\p{L}+(?:\s+\p{L}+)?|áo\s+\p{L}+(?:\s+\p{L}+)?|uy hiếp)",
            r")\b"
        ))
        .unwrap()
    });
    re.find_iter(text).map(|m| m.as_str().to_string()).collect()
}

/// Remove unsupported visual gender labels, without guessing a name or
/// rewriting any dialogue. Mixed or unidentified casts remain untouched.
pub(crate) fn neutralize_conflicting_description(
    bible: &CharacterBible, names: &[String], summary: &mut String,
) {
    let mut gender = None;
    for name in names {
        let Some(current) = bible.resolve_name(name).and_then(|c| gender_hint(&c.gender)) else {
            return;
        };
        if gender.is_some_and(|prior| prior != current) {
            return;
        }
        gender = Some(current);
    }
    static FEMALE: OnceLock<Regex> = OnceLock::new();
    static MALE: OnceLock<Regex> = OnceLock::new();
    let labels = match gender {
        Some(false) => FEMALE.get_or_init(|| Regex::new(r"(?i)\b(?:người phụ nữ|phụ nữ|nữ tử|thiếu nữ|cô gái|nữ nhân)\b").unwrap()),
        Some(true) => MALE.get_or_init(|| Regex::new(r"(?i)\b(?:người đàn ông|đàn ông|nam tử|nam nhân|chàng trai)\b").unwrap()),
        None => return,
    };
    if labels.is_match(summary) {
        *summary = labels.replace_all(summary, |m: &regex::Captures<'_>| {
            if m.get(0).unwrap().start() == 0 { "Người" } else { "người" }
        }).into_owned();
    }
}

#[test]
fn gender_conflict_preserves_action_and_mixed_cast() {
    let mut bible = CharacterBible::default();
    for (name, gender) in [("Lý Vân Tiêu", "Nam"), ("Trần Đại Sinh", "Nam"), ("Lạc Vân Thường", "Nữ")] {
        bible.characters.push(BibleCharacter {
            canonical_name: name.into(), gender: gender.into(), ..Default::default()
        });
    }
    let mut names = vec!["Lý Vân Tiêu".into(), "Trần Đại Sinh".into()];
    let mut summary = "Đoàn quân di chuyển trên đường; Lý Vân Tiêu trò chuyện với những người trên xe, trong khi một phụ nữ áo trắng bước ra phía trước và mọi người kinh ngạc nhìn theo.".to_string();
    neutralize_conflicting_description(&bible, &names, &mut summary);
    assert_eq!(summary, "Đoàn quân di chuyển trên đường; Lý Vân Tiêu trò chuyện với những người trên xe, trong khi một người áo trắng bước ra phía trước và mọi người kinh ngạc nhìn theo.");
    names.push("Lạc Vân Thường".into());
    let mut mixed = "Nữ tử áo đỏ lên tiếng.".to_string();
    neutralize_conflicting_description(&bible, &names, &mut mixed);
    assert_eq!(mixed, "Nữ tử áo đỏ lên tiếng.");
}

pub fn validate_vision_characters(
    bible: &CharacterBible,
    panels: &[ScenePanelSummary],
) -> std::result::Result<(), String> {
    let prior_pool: Vec<&BibleCharacter> = bible
        .characters
        .iter()
        .filter(|c| !c.is_generic && (c.appeared_before || c.manual_authored))
        .collect();

    for panel in panels {
        if contains_raw_character_id(&panel.scene_summary) {
            return Err(
                "scene_summary không được chứa mã ID `ai-...` hay UUID. Hãy dùng tên hiển thị tiếng Việt của nhân vật."
                    .into(),
            );
        }
        for c in &panel.characters {
            if is_raw_id_or_uuid(c) || contains_raw_character_id(c) {
                return Err(format!(
                    "Trường `characters` của khung {} chứa mã ID `{c}`. Phải ghi tên hiển thị tiếng Việt của nhân vật.",
                    panel.panel_id
                ));
            }
            if is_generic_appearance_name(c)
                && let Some(matched) = bible.resolve_generic_by_appearance(c, &prior_pool)
            {
                return Err(format!(
                    "Khung {} đang ghi mô tả chung `{c}` nhưng ngoại hình khớp với nhân vật đã biết `{}` (ngoại hình: `{}`). Hãy dùng đúng tên `{}`.",
                    panel.panel_id, matched.canonical_name, matched.appearance, matched.canonical_name
                ));
            }
        }
        let dialogue_text = panel
            .dialogues
            .iter()
            .map(|d| format!("{} {}", d.text_original, d.text_vi))
            .collect::<Vec<_>>()
            .join(" ");
        let d_norm = normalize_name(&dialogue_text);
        let d_folded = strip_vietnamese_diacritics(&d_norm);

        for d in &panel.dialogues {
            if contains_raw_character_id(&d.text_vi) {
                return Err("Lời thoại `text_vi` không được chứa mã ID `ai-...` hay UUID.".into());
            }
            if let Some(speaker) = d.speaker.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && is_generic_appearance_name(speaker)
            {
                if let Some(matched) = bible.resolve_generic_by_appearance(speaker, &prior_pool) {
                    let target = matched.id.as_deref().unwrap_or(&matched.canonical_name);
                    return Err(format!(
                        "Người nói `{speaker}` ở khung {} khớp với nhân vật đã có `{}` (id: `{target}`, ngoại hình: `{}`). Hãy dùng đúng `{target}`.",
                        panel.panel_id, matched.canonical_name, matched.appearance
                    ));
                }
                // Note: a character's name appearing inside spoken dialogue usually means the speaker
                // is addressing or discussing that character, NOT being that character — only match if
                // strong multi-trait appearance overlap (>= 3 distinct traits) confirms identity.
                for cand in &prior_pool {
                    if bible.matches_text(cand, &d_norm, &d_folded)
                        && !cand.appearance.trim().is_empty()
                        && reliable_match(speaker, cand)
                        && !panel.characters.iter().any(|c| {
                            normalize_name(c) == normalize_name(&cand.canonical_name)
                        })
                    {
                        let target = cand.id.as_deref().unwrap_or(&cand.canonical_name);
                        return Err(format!(
                            "Người nói `{speaker}` ở khung {} khớp chặt ngoại hình với nhân vật `{}` (id: `{target}`). Hãy kiểm tra và dùng `{target}` nếu đúng là cùng một người.",
                            panel.panel_id, cand.canonical_name
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn validate_translate_characters(
    bible: &CharacterBible,
    items: &[TextRegionRecord],
    outputs: &[DialogueTranslation],
    chapter_confirmed: &[&BibleCharacter],
) -> std::result::Result<(), String> {
    let mut candidate_pool: Vec<&BibleCharacter> = chapter_confirmed.to_vec();
    for c in &bible.characters {
        if !c.is_generic
            && (c.appeared_before || c.manual_authored)
            && !candidate_pool
                .iter()
                .any(|existing| normalize_name(&existing.canonical_name) == normalize_name(&c.canonical_name))
        {
            candidate_pool.push(c);
        }
    }

    for out in outputs {
        if contains_raw_character_id(&out.translation) {
            return Err(format!(
                "Bản dịch của `{}` không được chứa mã ID `ai-...` hay UUID.",
                out.region_id
            ));
        }
        let delivery_edited = items
            .iter()
            .any(|r| r.id == out.region_id && r.delivery_edited);
        if delivery_edited {
            continue;
        }
        let Some(speaker) = out.speaker.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if speaker.starts_with("ai-") && bible.resolve_name(speaker).is_none() {
            return Err(format!(
                "Speaker `{speaker}` cho câu `{}` là ID không tồn tại trong hồ sơ. Hãy dùng đúng ID có sẵn hoặc tên nhân vật.",
                out.region_id
            ));
        }
        if is_generic_appearance_name(speaker)
            && let Some(matched) = bible.resolve_generic_by_appearance(speaker, &candidate_pool)
        {
            let target = matched.id.as_deref().unwrap_or(&matched.canonical_name);
            return Err(format!(
                "Speaker `{speaker}` cho câu `{}` khớp với nhân vật đã biết `{}` (id: `{target}`, ngoại hình: `{}`). Hãy chuẩn hóa speaker về `{target}`.",
                out.region_id, matched.canonical_name, matched.appearance
            ));
        }
    }
    Ok(())
}

pub fn validate_script_characters(
    bible: &CharacterBible,
    segments: &[(String, Vec<String>)],
    summary: &str,
    chunk_scenes: &[ScenePanelSummary],
    chunk_regions: &[TextRegionRecord],
    chapter_confirmed: &[&BibleCharacter],
) -> std::result::Result<(), String> {
    if contains_raw_character_id(summary) {
        return Err(
            "chapter_summary không được chứa mã ID `ai-...` hay UUID. Hãy dùng tên tiếng Việt của nhân vật."
                .into(),
        );
    }

    let mut combined_text = String::new();
    for (text, panel_ids) in segments {
        if contains_raw_character_id(text) {
            return Err(
                "Lời kể trong `segments[].text` không được chứa mã ID `ai-...` hay UUID. Hãy dùng tên nhân vật."
                    .into(),
            );
        }
        if !combined_text.is_empty() {
            combined_text.push(' ');
        }
        combined_text.push_str(text);

        let leaked = find_leaked_generic_phrases(text);
        if leaked.is_empty() {
            continue;
        }
        // Build candidate pool for this segment's panels + chapter confirmed + bible
        let mut pool: Vec<&BibleCharacter> = Vec::new();
        for s in chunk_scenes.iter().filter(|s| panel_ids.is_empty() || panel_ids.contains(&s.panel_id)) {
            for cname in &s.characters {
                if let Some(bc) = bible.resolve_name(cname)
                    && !bc.is_generic
                {
                    pool.push(bc);
                }
            }
        }
        for r in chunk_regions.iter().filter(|r| {
            panel_ids.is_empty()
                || r.panel_id.as_ref().is_some_and(|pid| panel_ids.contains(pid))
                || panel_ids.contains(&r.page_id)
        }) {
            if let Some(sid) = &r.speaker_id
                && let Some(bc) = bible.resolve_name(sid)
                && !bc.is_generic
            {
                pool.push(bc);
            }
        }
        for c in chapter_confirmed {
            pool.push(*c);
        }
        for c in &bible.characters {
            if !c.is_generic && (c.appeared_before || c.manual_authored) {
                pool.push(c);
            }
        }

        let seg_norm = normalize_name(text);
        let seg_folded = strip_vietnamese_diacritics(&seg_norm);
        for phrase in leaked {
            let synthetic_label = if is_generic_appearance_name(&phrase) {
                phrase.clone()
            } else {
                // Map phrases like "thằng nhóc tóc xanh" -> "thiếu niên tóc xanh" for token overlap
                let lower = normalize_name(&phrase);
                if lower.starts_with("thằng nhóc ") {
                    lower.replacen("thằng nhóc ", "thiếu niên ", 1)
                } else if lower.starts_with("gã ") {
                    lower.replacen("gã ", "nam nhân ", 1)
                } else if lower.starts_with("tên ") {
                    lower.replacen("tên ", "nam nhân ", 1)
                } else {
                    lower
                }
            };
            if let Some(matched) = bible.resolve_generic_by_appearance(&synthetic_label, &pool)
                && !bible.matches_text(matched, &seg_norm, &seg_folded)
            {
                return Err(format!(
                    "Lời kể đang gọi nhân vật đã biết `{}` bằng mô tả ngoại hình `{phrase}`. Hãy thay bằng đúng tên `{}` và thể hiện đúng tính cách của họ.",
                    matched.canonical_name, matched.canonical_name
                ));
            }
        }
    }

    let word_count = combined_text.split_whitespace().count();
    if word_count >= 40 {
        let text_norm = normalize_name(&combined_text);
        let text_folded = strip_vietnamese_diacritics(&text_norm);
        let mut counts: HashMap<usize, usize> = HashMap::new();
        for r in chunk_regions {
            if r.text_kind != "dialogue" {
                continue;
            }
            if let Some(sid) = &r.speaker_id
                && let Some(idx) = bible.resolve_index(sid)
                && !bible.characters[idx].is_generic
            {
                *counts.entry(idx).or_insert(0) += 1;
            }
        }
        for (idx, count) in counts {
            if count >= 2 {
                let c = &bible.characters[idx];
                if !bible.matches_text(c, &text_norm, &text_folded) {
                    return Err(format!(
                        "Nhân vật `{}` nói {count} câu thoại trong phần này nhưng chưa được gọi tên trong lời kể. Hãy nêu rõ tên `{}` và bộc lộ đúng tính cách/khẩu khí của họ.",
                        c.canonical_name, c.canonical_name
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Validate saved data too, including manual edits and resumed jobs.
pub async fn check_production_cast(pool: &SqlitePool, chapter_id: &str) -> Result<()> {
    let broken: Option<i64> = sqlx::query_scalar(
        "SELECT s.idx FROM script_segments s JOIN chapters c ON c.id=s.chapter_id
         LEFT JOIN text_regions t ON t.id=s.source_region_id
         LEFT JOIN pages p ON p.id=t.page_id
         LEFT JOIN characters ch ON ch.id=s.speaker_id AND ch.series_id=c.series_id
         WHERE s.chapter_id=? AND (
           (s.speaker_id IS NOT NULL AND ch.id IS NULL)
           OR (s.source_region_id IS NOT NULL AND
              (p.chapter_id IS NOT s.chapter_id OR t.speaker_id IS NOT s.speaker_id))
         ) LIMIT 1")
        .bind(chapter_id).fetch_optional(pool).await?;
    if let Some(idx) = broken {
        anyhow::bail!("Đoạn {} thiếu hồ sơ hoặc lệch người nói so với thoại gốc. Kiểm tra trước khi tạo giọng và video.", idx+1);
    }
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT document_json, stale FROM story_memories WHERE chapter_id=?")
        .bind(chapter_id).fetch_optional(pool).await?;
    if let Some((raw, stale)) = row {
        if stale != 0 {
            anyhow::bail!("Bộ nhớ chương này đã cũ. Kiểm tra và lưu lại hoặc tạo lại bộ nhớ trước khi sản xuất.");
        }
        let doc: MemoryDocument = serde_json::from_str(&raw)?;
        validate_alias_ownership(&CharacterBible::default(), &doc).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

pub(crate) fn is_role_alias(name: &str) -> bool {
    matches!(normalize_name(name).as_str(),
        "sư phụ" | "sư tôn" | "sư huynh" | "sư đệ" | "sư tỷ" | "sư muội" |
        "đại sư huynh" | "đại sư tỷ" | "tiểu sư muội" | "tiểu sư đệ" |
        "trưởng lão" | "đại trưởng lão" | "thiếu chủ" | "chưởng môn" |
        "tông chủ" | "môn chủ" | "các chủ" | "gia chủ" | "thành chủ" | "tiền bối")
}

/// Aliases inferred by AI are optional. Discard ambiguous ones from every
/// claimant, independent of order, without changing any canonical identity.
pub(crate) fn clean_generated_aliases(bible: &CharacterBible, doc: &mut MemoryDocument) {
    let mut owners = HashMap::<String, HashSet<String>>::new();
    for c in &bible.characters {
        for term in c.all_names() {
            owners.entry(normalize_name(term)).or_default().insert(normalize_name(&c.canonical_name));
        }
    }
    for c in &doc.characters {
        for term in std::iter::once(&c.name).chain(&c.aliases) {
            owners.entry(normalize_name(term)).or_default().insert(normalize_name(&c.name));
        }
    }
    for c in &mut doc.characters {
        let name = normalize_name(&c.name);
        let mut seen = HashSet::new();
        c.aliases.retain(|alias| {
            let key = normalize_name(alias);
            !key.is_empty() && key != name && !is_role_alias(&key)
                && !is_raw_id_or_uuid(alias) && !contains_raw_character_id(alias)
                && owners.get(&key).is_some_and(|set| set.len() == 1)
                && seen.insert(key)
        });
    }
}

pub(crate) fn validate_alias_ownership(
    bible: &CharacterBible, doc: &MemoryDocument,
) -> std::result::Result<(), String> {
    let mut owners: HashMap<String, HashSet<String>> = HashMap::new();
    for c in &bible.characters {
        for name in c.all_names() {
            owners.entry(normalize_name(name)).or_default().insert(normalize_name(&c.canonical_name));
        }
    }
    let mut seen = HashSet::new();
    for c in &doc.characters {
        let name = normalize_name(&c.name);
        if name.is_empty() || !seen.insert(name.clone()) {
            return Err(format!("Tên nhân vật trống hoặc trùng trong chương: {}", c.name));
        }
        owners.entry(name.clone()).or_default().insert(name);
    }
    for c in &doc.characters {
        let name = normalize_name(&c.name);
        for alias in &c.aliases {
            if is_raw_id_or_uuid(alias) || contains_raw_character_id(alias) {
                return Err(format!("Bí danh của {} chứa mã ID.", c.name));
            }
            if is_role_alias(alias) {
                continue;
            }
            let entries = owners.entry(normalize_name(alias)).or_default();
            if let Some(other) = entries.iter().find(|owner| **owner != name) {
                return Err(format!("Bí danh '{alias}' của {} trùng với hồ sơ '{other}'. Bỏ bí danh gây nhầm, không gộp hai người.", c.name));
            }
            entries.insert(name.clone());
        }
    }
    Ok(())
}

pub fn validate_memory_document_characters(
    bible: &CharacterBible,
    doc: &MemoryDocument,
    dialogue_speaker_counts: &HashMap<String, usize>,
) -> std::result::Result<(), String> {
    validate_alias_ownership(bible, doc)?;
    if contains_raw_character_id(&doc.summary) || contains_raw_character_id(&doc.rolling_summary) {
        return Err(
            "Tóm tắt và mạch truyện không được chứa mã ID `ai-...` hay UUID. Hãy dùng tên tiếng Việt."
                .into(),
        );
    }

    let prior_pool: Vec<&BibleCharacter> = bible
        .characters
        .iter()
        .filter(|c| !c.is_generic && (c.appeared_before || c.manual_authored))
        .collect();

    for c in &doc.characters {
        if is_raw_id_or_uuid(&c.name) || contains_raw_character_id(&c.name) {
            return Err(format!(
                "Tên nhân vật `{}` trong bộ nhớ là mã ID. Phải ghi tên tiếng Việt.",
                c.name
            ));
        }
        if is_generic_appearance_name(&c.name)
            && let Some(matched) = bible.resolve_generic_by_appearance(&c.name, &prior_pool)
        {
            return Err(format!(
                "Nhân vật `{}` trong bộ nhớ khớp với nhân vật đã biết `{}` (ngoại hình: `{}`). Hãy dùng tên `{}`.",
                c.name, matched.canonical_name, matched.appearance, matched.canonical_name
            ));
        }
        if let Some(existing) = bible.resolve_name(&c.name)
            && !existing.is_generic
            && normalize_name(&existing.canonical_name) != normalize_name(&c.name)
        {
            return Err(format!(
                "Tên `{}` là bí danh của `{}`. Hãy đặt `{}` ở trường `name` và giữ `{}` trong `aliases`.",
                c.name, existing.canonical_name, existing.canonical_name, c.name
            ));
        }
        let count = dialogue_speaker_counts
            .get(&normalize_name(&c.name))
            .copied()
            .unwrap_or(0);
        if count >= 2 && c.personality.trim().is_empty() && c.speech_style.trim().is_empty() {
            return Err(format!(
                "Nhân vật `{}` nói {count} câu thoại trong chương nhưng để trống cả `personality` và `speech_style`. Hãy ghi rõ tính cách và cách nói thể hiện qua chương.",
                c.name
            ));
        }
    }

    for r in &doc.relationships {
        if is_raw_id_or_uuid(&r.from)
            || is_raw_id_or_uuid(&r.to)
            || contains_raw_character_id(&r.from)
            || contains_raw_character_id(&r.to)
        {
            return Err("Quan hệ `from`/`to` không được chứa mã ID `ai-...` hay UUID.".into());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_char(id: &str, name: &str, aliases: &[&str]) -> BibleCharacter {
        BibleCharacter {
            id: Some(id.to_string()),
            canonical_name: name.to_string(),
            aliases: aliases.iter().map(|s| s.to_string()).collect(),
            appeared_before: true,
            manual_authored: true,
            ..Default::default()
        }
    }

    #[test]
    fn honorific_prefixed_alias_blocks_impostors_relations_and_surnames() {
        for (full, short) in [
            ("Fake Ji Tiandao", "Ji Tiandao"),
            ("Impostor Ci Yuan'er", "Ci Yuan'er"),
            ("Fake Wei Zhuoyan", "Wei Zhuoyan"),
            ("Daughter of Prince Qi Qin Jun", "Qin Jun"),
            ("Eldest Disciple of Yong Tianyun", "Yong Tianyun"),
            ("Disciple of Daoist Jueyan", "Daoist Jueyan"),
            ("Reincarnation of Human Ancestor", "Human Ancestor"),
            ("New Tianlu Xuannu", "Tianlu Xuannu"),
            ("Eldest Young Master Xie", "Young Master Xie"),
            ("Third Hall Master of Hell", "Hall Master of Hell"),
            ("Giả Cơ Thiên Đạo", "Cơ Thiên Đạo"),
            ("Giả Ngụy Trác Ngôn", "Ngụy Trác Ngôn"),
            ("Nữ tu giả mạo Từ Diên Nhi", "Từ Diên Nhi"),
            ("Đại đệ tử Hàn Tuyệt", "Hàn Tuyệt"),
            ("Sư phụ Vương Thần", "Vương Thần"),
            ("Sư phụ của Tần Nguyệt", "Tần Nguyệt"),
            ("Cháu nội Phan Ly Thiên", "Phan Ly Thiên"),
            ("Cha Tiểu Diên Nhi", "Tiểu Diên Nhi"),
            ("Thiên kim Kỳ Vương Tần Quân", "Tần Quân"),
            ("Cố Lâm Thiên", "Lâm Thiên"),
            ("Thượng Quan Trưởng Lão", "Quan Trưởng Lão"),
            ("Thanh Minh Tiên Vương", "Minh Tiên Vương"),
            ("Hắc Kỵ Lão Tam", "Lão Tam"),
        ] {
            assert!(
                !is_valid_honorific_prefixed_alias(full, short),
                "expected `{full}` NOT to suffix-match `{short}`"
            );
        }

        for (full, short) in [
            ("Second Elder Zhou Wenliang", "Zhou Wenliang"),
            ("Beidou Academy Dean Zhou Youcai", "Zhou Youcai"),
            ("Six Crowns King Jun Yao", "Jun Yao"),
            ("Third Prince Liu Chen", "Liu Chen"),
            ("Viện trưởng Chu Hữu Tài", "Chu Hữu Tài"),
            ("Nhị trưởng lão Chu Ôn Lương", "Chu Ôn Lương"),
            ("Đảo chủ Hoàng Thời Tiết", "Hoàng Thời Tiết"),
            ("Tông chủ Phong Nhất Chỉ", "Phong Nhất Chỉ"),
        ] {
            assert!(
                is_valid_honorific_prefixed_alias(full, short),
                "expected `{full}` to validly honorific-match `{short}`"
            );
        }
    }

    #[test]
    fn visual_identity_needs_independent_evidence() {
        let mut c = make_char("a", "Trần Đại Sinh", &[]);
        c.gender = "Nam".into();
        c.appearance = "Tóc vàng, áo xanh, đeo mặt nạ".into();
        assert!(!reliable_match("Nam nhân áo xanh", &c));
        assert!(!reliable_match("Nam nhân đeo mặt nạ", &c));
        assert!(!reliable_match("Nữ tử tóc vàng áo xanh", &c));
        assert!(reliable_match("Nam nhân tóc vàng áo xanh", &c));
        let mut bible = CharacterBible::default();
        bible.characters.push(c);
        assert_eq!(bible.visual_roster_json("Trần Đại Sinh")[0]["gender"], "Nam");
    }

    #[test]
    fn generated_titles_are_dropped_without_losing_identities() {
        let mut bible = CharacterBible::default();
        bible.characters.push(make_char("a", "Lão thành chủ", &[]));
        bible.characters.push(make_char("b", "Hải Loa", &["Thập đồ đệ"]));
        let mut doc = MemoryDocument::default();
        for (name, aliases) in [
            ("Lão thành chủ Vô Quy Thành", vec!["Lão thành chủ", "Lão gia", "Thành chủ già"]),
            ("Tiểu Diên Nhi", vec!["Hải Loa", "Thập đồ đệ", "Lão gia", "Diên Nhi", "diên nhi"]),
        ] {
            doc.characters.push(MemoryCharacter {
                name: name.into(), aliases: aliases.into_iter().map(String::from).collect(),
                ..Default::default()
            });
        }
        assert!(validate_alias_ownership(&bible, &doc).is_err());
        clean_generated_aliases(&bible, &mut doc);
        assert_eq!(doc.characters[0].aliases, ["Thành chủ già"]);
        assert_eq!(doc.characters[1].aliases, ["Diên Nhi"]);
        assert!(validate_memory_document_characters(&bible, &doc, &HashMap::new()).is_ok());
        doc.characters.push(doc.characters[0].clone());
        clean_generated_aliases(&bible, &mut doc);
        assert!(validate_alias_ownership(&bible, &doc).is_err());
    }

    #[test]
    fn shared_titles_do_not_merge_people_or_override_ids() {
        let mut bible = CharacterBible::default();
        for (a, b, role) in [
            ("Tiểu Diên Nhi", "Hải Loa", "Tiểu sư muội"),
            ("Vu Chính Hải", "Giang Ái Kiếm", "Đại sư huynh"),
        ] {
            for name in [a, b] {
                bible.fold_memory_character(&MemoryCharacter {
                    name: name.into(), aliases: vec![role.into()], ..Default::default()
                }, Some(507.0));
                assert_eq!(bible.resolve_name(name).unwrap().canonical_name, name);
            }
            assert!(bible.resolve_name(role).is_none());
            let doc = MemoryDocument {
                characters: vec![MemoryCharacter {
                    name: a.into(), aliases: vec![b.into()], ..Default::default()
                }], ..Default::default()
            };
            assert!(validate_alias_ownership(&bible, &doc).is_err());
        }
        bible.characters.push(make_char("id-a", "Trùng tên", &[]));
        bible.characters.push(make_char("id-b", "Trùng tên", &[]));
        assert!(bible.resolve_name("Trùng tên").is_none());
        assert_eq!(bible.resolve_name("id-b").unwrap().id.as_deref(), Some("id-b"));
    }

    #[test]
    fn ding_fanqiu_and_lu_zhou_never_merge_and_memory_validates() {
        let mut bible = CharacterBible::default();
        let ding = make_char(
            "ai-ding",
            "Đinh Phồn Thu",
            &["Lục trưởng lão Vân Tông", "Đinh trưởng lão", "Giả Cơ Thiên Đạo"],
        );
        let lu = make_char(
            "ai-lu",
            "Lục Châu",
            &["Cơ Thiên Đạo", "Tổ sư gia", "Cơ lão ma"],
        );
        bible.characters.push(ding);
        assert!(bible.find_index_for_db_merge(&lu).is_none());
        bible.characters.push(lu);

        assert_eq!(
            bible.resolve_name("Lục Châu").map(|c| c.canonical_name.as_str()),
            Some("Lục Châu")
        );
        assert_eq!(
            bible.resolve_name("ai-lu").map(|c| c.canonical_name.as_str()),
            Some("Lục Châu")
        );
        assert_eq!(
            bible.resolve_name("Cơ Thiên Đạo").map(|c| c.canonical_name.as_str()),
            Some("Lục Châu")
        );
        assert_eq!(
            bible.resolve_name("Giả Cơ Thiên Đạo").map(|c| c.canonical_name.as_str()),
            Some("Đinh Phồn Thu")
        );

        let doc = MemoryDocument {
            summary: "Lục Châu đứng trên đỉnh Song Thạch.".into(),
            rolling_summary: "Lục Châu trở về Kim Đình Sơn.".into(),
            characters: vec![MemoryCharacter {
                name: "Lục Châu".into(),
                aliases: vec!["Cơ Thiên Đạo".into()],
                faction: "Ma Thiên Các".into(),
                status: "Còn sống".into(),
                personality: "Bình tĩnh".into(),
                speech_style: "Uy nghiêm".into(),
                appearance: "Râu trắng".into(),
            }],
            ..Default::default()
        };
        assert!(validate_memory_document_characters(&bible, &doc, &HashMap::new()).is_ok());
    }
}
