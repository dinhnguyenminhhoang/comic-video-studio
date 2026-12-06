//! Centralized audience-facing output labels and EN edition defaults.
//! Keeping these strings in one module minimizes merge conflicts with upstream VN fixes.

pub const DEFAULT_AI_CHARACTER_DESCRIPTION: &str = "Character identified by AI from the story.";
pub const LEGACY_VN_AI_CHARACTER_DESCRIPTION: &str = "Nhân vật do AI nhận diện từ nội dung truyện.";

pub fn is_default_ai_description(desc: &str) -> bool {
    let trimmed = desc.trim();
    trimmed.is_empty()
        || trimmed == DEFAULT_AI_CHARACTER_DESCRIPTION
        || trimmed == LEGACY_VN_AI_CHARACTER_DESCRIPTION
}

pub const DEFAULT_VOICE_PREVIEW_SAMPLE: &str =
    "Everyone laughed and called him trash — until he drew his blade and shattered the entire arena in a single strike!";

pub const YOUTUBE_DEFAULT_LANGUAGE: &str = "en";
pub const YOUTUBE_DEFAULT_AUDIO_LANGUAGE: &str = "en";
pub const YOUTUBE_TIMESTAMPS_HEADING: &str = "Timestamps:";
pub const YOUTUBE_SHORT_DEFAULT_TAGS: &[&str] = &["shorts", "manhua", "manhwa", "recap"];

pub fn chapter_marker_label(num: &str) -> String {
    format!("Chapter {num}")
}

pub fn chapter_badge(num: &str) -> String {
    format!("CHAPTER {num}")
}

pub fn chapter_range_badge(from: &str, to: &str) -> String {
    if from == to {
        format!("CHAPTER {from}")
    } else {
        format!("CHAPTER {from}–{to}")
    }
}

pub fn chapter_range_label(from: &str, to: &str) -> String {
    if from == to {
        format!("Chapter {from}")
    } else {
        format!("Chapter {from}–{to}")
    }
}

pub fn chapter_range_lower(from: &str, to: &str) -> String {
    if from == to {
        format!("chapter {from}")
    } else {
        format!("chapter {from}–{to}")
    }
}

pub fn short_part_badge(index: usize, total: usize) -> String {
    format!("PART {index}/{total}")
}

pub fn short_fallback_caption(
    series_name: &str,
    chapter_number: &str,
    part: usize,
    total: usize,
    hook_title: &str,
    is_highlight: bool,
    extra_tag: &str,
) -> String {
    if is_highlight {
        format!(
            "{hook_title} — {series_name} Chapter {chapter_number} #manhua #manhwa #recap #shorts{extra_tag}"
        )
    } else {
        format!(
            "{hook_title} | {series_name} Chapter {chapter_number} (Part {part}/{total}) #manhua #manhwa #recap #shorts{extra_tag}"
        )
    }
}

pub fn drive_chapter_folder(sanitized_chapter: &str) -> String {
    format!("Chapter {sanitized_chapter}")
}

pub fn youtube_chapter_title(series_name: &str, chapter_number: &str) -> String {
    format!("{series_name} - Chapter {chapter_number}")
}

pub fn youtube_compilation_chapter_line(chapter_number: &str, summary: &str) -> String {
    format!("Chapter {chapter_number}: {summary}")
}

pub fn youtube_short_fallback_title(
    series_name: &str,
    chapter_number: &str,
    part: usize,
) -> String {
    format!("{series_name} - Chapter {chapter_number} Part {part}")
}

pub fn youtube_short_footer(
    series_name: &str,
    chapter_number: &str,
    part: usize,
    total: usize,
) -> String {
    format!("{series_name} — Chapter {chapter_number} (Part {part}/{total})")
}
