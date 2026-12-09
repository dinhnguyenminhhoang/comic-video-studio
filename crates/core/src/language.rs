//! How the AI should talk in English: regional style, internet slang, chat abbreviations, and profanity.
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

/// English internet/recap abbreviations expanded for natural spoken TTS.
const SPOKEN_ABBREVIATIONS: &[(&str, &str)] = &[
    ("lol", "L O L"),
    ("lmao", "L M A O"),
    ("vs", "versus"),
    ("mc", "M C"),
    ("op", "O P"),
    ("npc", "N P C"),
    ("tbh", "to be honest"),
    ("ngl", "not gonna lie"),
    ("idk", "I don't know"),
    ("fr", "for real"),
    ("wtf", "what the heck"),
    ("af", "as heck"),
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
            "Casual US Recap style: conversational, punchy American YouTube storytelling with crisp phrasing and relatable reactions.",
        ),
        Region::Central => Some(
            "Dramatic UK Fantasy style: vivid, theatrical British English phrasing with epic gravitas suited for cultivation and fantasy worlds.",
        ),
        Region::Southern => Some(
            "High-Energy Street Slang style: fast-paced, bold American street and internet energy with hyped-up delivery.",
        ),
        Region::Mekong => Some(
            "Dry Deadpan US style: understated, razor-sharp, deadpan American sarcasm reacting to absurd twists.",
        ),
    }
}

fn profanity_rule(level: u8) -> &'static str {
    match level {
        0 => "Zero profanity and zero swear words.",
        1 => {
            "Mild PG-13 profanity: light exclamations like damn, hell, crap, or screwed when fitting. No strong slurs or heavy swearing."
        }
        2 => {
            "Moderate profanity: strong words like bastard, asshole, bitch, or pissed off are allowed in tense confrontations—only when earned, every few lines at most."
        }
        _ => {
            "R-rated profanity for mature audiences: raw street/action profanity (fuck, motherfucker, bullshit, bastard) is allowed during heated fights, betrayals, and climaxes. Do not force it into every sentence."
        }
    }
}

/// Extra instructions for the writing model, or `None` for the default style.
pub fn instructions(style: &LanguageStyle, task: WritingTask) -> Option<String> {
    if !is_active(style) {
        return None;
    }
    if !has_tone_modifiers(style) {
        return Some(format!(
            "## Mandatory Banned Words & Phrases\n- STRICTLY avoid using these words or phrases in narration and dialogue: {}.\n- Write full, natural English words without internet shorthand, profanity, or repetitive filler slang.",
            style.avoid.trim()
        ));
    }
    let mut rules = Vec::new();
    rules.push(match task {
        WritingTask::Translation => "Adjust ONLY the tone and phrasing of dialogue: preserve exact meaning without adding plot events or commentary. Match informality to the speaker's age, rank, and personality—dignified elders and children speak cleanly. Each character's `personality`, `speech_style`, and directed `pronouns` ALWAYS override slang, sarcasm, or profanity. Never apply to SFX.",
        WritingTask::Narration => "Apply to narration in `segments`. `chapter_summary` MUST remain neutral, full-word English with zero slang and zero profanity. Sarcastic commentary or slang belongs strictly to the narrator's remarks—NEVER distort a character's core personality, demeanor, forms of address, or canonical name.",
    }.to_string());
    if let Some(rule) = region_rule(style.region) {
        rules.push(rule.to_string());
    }
    if style.cheeky {
        rules.push("Witty, incisive recap voice: roast bad decisions, highlight irony, and deliver fresh, sharp commentary without recycling the same jokes.".into());
    }
    if style.trend_slang {
        rules.push("Use modern colloquial/slang touches very sparingly as an occasional punchline (at most 1–2 times across an entire script part, only when genuinely earned); NEVER repeat any slang word already used in preceding narration, and avoid overused filler crutches.".into());
    }
    rules.push(profanity_rule(style.profanity).to_string());
    rules.push(if style.teencode {
        let allowed = SPOKEN_ABBREVIATIONS
            .iter()
            .filter(|(short, _)| style.profanity >= 2 || !is_swear_abbreviation(short))
            .map(|(short, _)| *short)
            .collect::<Vec<_>>()
            .join(", ");
        format!("Use light internet shorthand sparingly for snappy subtitles. Only use these abbreviations so TTS pronounces them cleanly: {allowed}. Never abbreviate character names or glossary terms.")
    } else {
        "Write full English words so TTS pronounces everything naturally; avoid internet shorthand like lol, wtf, or ngl.".into()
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
            "Preferred user catchphrases/slang (use naturally when context fits, never force): {}.",
            phrases.join("; ")
        ));
    }
    if !style.avoid.trim().is_empty() {
        rules.push(format!(
            "STRICTLY avoid using these words or phrases: {}.",
            style.avoid.trim()
        ));
    }
    rules.push("Always enforce: no slurs or hate speech targeting race, ethnicity, gender, religion, or disability; no explicit sexual descriptions; no attacks on real people; no profanity directed at children. Keep proper names and Glossary exact.".into());
    Some(format!(
        "## Language & Tone Overrides (take priority over general style presets above)\n{}",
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
    matches!(short, "wtf" | "af")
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
    for (short, default_spoken) in SPOKEN_ABBREVIATIONS {
        let spoken = match *short {
            "wtf" if style.profanity >= 2 => "what the fuck",
            "af" if style.profanity >= 2 => "as fuck",
            _ => *default_spoken,
        };
        let mut variants = vec![((*short).to_string(), spoken.to_string())];
        if short.chars().count() > 1 {
            variants.push((capitalized(short), capitalized(spoken)));
            variants.push((short.to_uppercase(), spoken.to_string()));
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
    fn avoid_only_emits_banned_words_without_override_or_abbreviations() {
        let style = LanguageStyle {
            avoid: "deadass, no cap, cooked".into(),
            ..LanguageStyle::default()
        };
        assert!(is_active(&style));
        let text = instructions(&style, WritingTask::Narration).expect("avoid instructions");
        assert!(text.contains("## Mandatory Banned Words & Phrases"));
        assert!(text.contains("deadass, no cap, cooked"));
        assert!(!text.contains("take priority over general style presets"));
        assert!(spoken_rules(&style, &[], &[]).is_empty());
    }

    #[test]
    fn teencode_enables_spoken_abbreviations() {
        let style = LanguageStyle {
            teencode: true,
            ..LanguageStyle::default()
        };
        let rules = spoken_rules(&style, &[], &[]);
        assert!(rules.iter().any(|r| r.written == "ngl" && r.spoken == "not gonna lie"));
    }
}
