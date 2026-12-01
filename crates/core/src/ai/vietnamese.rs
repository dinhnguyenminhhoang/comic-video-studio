//! Validation helpers for Vietnamese AI output and OCR noise filtering.

const LOWER_TONE_VOWELS: &str = "áàảãạắằẳẵặấầẩẫậéèẻẽẹếềểễệíìỉĩịóòỏõọốồổỗộớờởỡợúùủũụứừửữựýỳỷỹỵ";
const UPPER_TONE_VOWELS: &str = "ÁÀẢÃẠẮẰẲẴẶẤẦẨẪẬÉÈẺẼẸẾỀỂỄỆÍÌỈĨỊÓÒỎÕỌỐỒỔỖỘỚỜỞỠỢÚÙỦŨỤỨỪỬỮỰÝỲỶỸỴ";
const EXTRA_DIACRITIC_CHARS: &str = "ăâđêôơưĂÂĐÊÔƠƯ";

/// Unaccented Vietnamese syllables that do not collide with standard English words.
const UNACCENTED_VI_SIGNATURES: &[&str] = &[
    "khong", "nguoi", "duoc", "nhung", "chuyen", "chua", "phai", "tieng", "quyen", "nhieu",
    "khien", "chieu", "thuc", "truoc", "nuoc", "duoi", "cuoi", "muon", "luon", "vay", "rang",
    "thieu", "hieu", "kieu", "dieu", "tieu", "viec", "biet", "giet", "thiet", "nhiet", "nghien",
    "suong", "duong", "thuong", "cuong", "luong", "vuong", "huong", "tuong", "xuong", "deo",
    "gao", "roi", "voi", "troi", "khoi", "thoi", "ngoi", "cua", "cuc", "suc", "luc", "buoc",
    "cuoc", "thuoc", "vuot", "ruot", "keu", "deu", "neu", "giua", "nua", "chong", "giong",
    "mieng", "rieng", "ngoai", "loai", "toan", "doan", "chuan", "thuan", "phat", "thang",
    "hoang", "ngam", "cham", "het", "len", "dau", "vao", "thay", "mot", "nay", "hon", "chay",
    "ngay", "doi", "bao",
];

/// Stems that indicate a Telex `s` (sắc) typo when an extra trailing `s` remains in ASCII.
const TELEX_TRAILING_S_STEMS: &[&str] = &[
    "suc", "cuc", "luc", "thuc", "duoc", "truoc", "nuoc", "tieng", "nhieu", "khong", "muon",
    "luon", "nghien", "hoang", "chieu", "quyen", "thang", "keu", "cham", "ngam", "chuyen",
    "nguoi", "buoc", "cuoc", "thuoc", "vuot", "ruot", "giua", "chong", "giong", "mieng",
    "rieng", "ngoai", "toan", "doan", "chuan", "thuan",
];

/// Impossible ASCII endings caused by untransformed Telex consonant + tone keys.
const IMPOSSIBLE_TELEX_CLUSTERS: &[&str] = &[
    "cf", "cj", "cx", "cr", "pf", "pj", "px", "pr", "tj", "tx", "mf", "mj", "mx", "nf", "nj",
    "nx", "gf", "gj", "gx", "hf", "hj", "hx",
];

/// Promo/scanlation phrases that frequently appear in OCR output but are not story dialogue.
const NOISE_SUBSTRINGS: &[&str] = &[
    "http://",
    "https://",
    "discord.gg",
    "read first at",
    "join our discord",
    "manhuaplus.com",
    "manhuaus.com",
    "asurascans",
    "reaperscans",
    "flamecomics",
    "nettruyen",
    "mangadex.org",
];

fn is_tone_vowel(ch: char) -> bool {
    LOWER_TONE_VOWELS.contains(ch) || UPPER_TONE_VOWELS.contains(ch)
}

fn has_vietnamese_diacritic(ch: char) -> bool {
    is_tone_vowel(ch) || EXTRA_DIACRITIC_CHARS.contains(ch)
}

fn is_valid_vietnamese_coda(ch: char) -> bool {
    let lower = ch.to_lowercase().next().unwrap_or(ch);
    matches!(
        lower,
        'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'c' | 'h' | 'm' | 'n' | 'g' | 'p' | 't'
    ) || (has_vietnamese_diacritic(lower) && lower != 'đ')
}

fn is_url_like(raw_word: &str) -> bool {
    let lower = raw_word.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("www.")
        || lower.contains(".com")
        || lower.contains(".vn")
        || lower.contains(".gg/")
}

fn alpha_tokens(span: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    for raw in span.split_whitespace() {
        if is_url_like(raw) {
            continue;
        }
        let mut start = None;
        for (idx, ch) in raw.char_indices() {
            if ch.is_alphabetic() {
                if start.is_none() {
                    start = Some(idx);
                }
            } else if let Some(s) = start.take() {
                tokens.push(&raw[s..idx]);
            }
        }
        if let Some(s) = start {
            tokens.push(&raw[s..]);
        }
    }
    tokens
}

fn check_span(span: &str) -> Result<(), String> {
    let tokens = alpha_tokens(span);
    if tokens.is_empty() {
        return Ok(());
    }

    let mut diacritic_words = 0usize;
    let mut unaccented_hits = 0usize;
    let mut telex_s_candidates: Vec<&str> = Vec::new();

    for token in &tokens {
        let tone_count = token.chars().filter(|&c| is_tone_vowel(c)).count();
        if tone_count >= 2 {
            return Err(format!(
                "Từ tiếng Việt bị dính chữ hoặc có nhiều dấu thanh: \"{token}\". Hãy tách từ đúng chính tả."
            ));
        }

        let has_diacritic = token.chars().any(has_vietnamese_diacritic);
        if has_diacritic {
            diacritic_words += 1;
            if token.chars().count() > 7 {
                return Err(format!(
                    "Từ tiếng Việt bị viết dính liền quá dài: \"{token}\". Hãy kiểm tra dấu cách và chính tả."
                ));
            }
            if token
                .chars()
                .any(|c| matches!(c.to_ascii_lowercase(), 'f' | 'j' | 'w' | 'z'))
            {
                return Err(format!(
                    "Từ tiếng Việt chứa ký tự Telex lỗi (f/j/w/z): \"{token}\". Hãy viết đúng chính tả tiếng Việt."
                ));
            }
            if let Some(last) = token.chars().last()
                && !is_valid_vietnamese_coda(last)
            {
                return Err(format!(
                    "Từ tiếng Việt bị lỗi gõ Telex hoặc sai chính tả ở cuối từ: \"{token}\"."
                ));
            }
            let lower = token.to_lowercase();
            let has_internal_telex_typo = lower.as_bytes().windows(2).any(|w| {
                matches!(w[0], b'c' | b'g' | b'h' | b'm' | b'n' | b'p' | b't')
                    && matches!(w[1], b'f' | b'j' | b'w' | b'z' | b's' | b'r' | b'x')
                    // Keep valid Vietnamese digraphs/clusters like "ch", "gh", "ng", "nh", "ph", "th", "tr", "cs/ts" isn't valid anyway.
                    // Wait: "tr" has 't'+'r'! Exclude 'r' after 't', 'c' (no, 'cr' isn't valid), 'p' (no), 'g' (no).
                    && !(w[0] == b't' && w[1] == b'r')
            });
            if has_internal_telex_typo {
                return Err(format!(
                    "Từ tiếng Việt bị lỗi gõ Telex: \"{token}\"."
                ));
            }
            continue;
        }

        if token.is_ascii() {
            let lower = token.to_ascii_lowercase();
            let len = lower.len();
            if (3..=8).contains(&len)
                && (IMPOSSIBLE_TELEX_CLUSTERS
                    .iter()
                    .any(|pat| lower.ends_with(pat))
                    || (len >= 4 && lower.ends_with("tf")))
            {
                return Err(format!(
                    "Từ bị lỗi gõ Telex chưa bỏ dấu: \"{token}\". Hãy viết tiếng Việt có dấu đầy đủ."
                ));
            }
            if UNACCENTED_VI_SIGNATURES.contains(&lower.as_str()) {
                unaccented_hits += 1;
            }
            if (4..=8).contains(&len)
                && let Some(stem) = lower.strip_suffix('s')
                && TELEX_TRAILING_S_STEMS.contains(&stem)
            {
                telex_s_candidates.push(token);
            }
        }
    }

    let alpha_words = tokens.len();
    if (diacritic_words >= 2 || unaccented_hits >= 1)
        && let Some(bad) = telex_s_candidates.first()
    {
        return Err(format!(
            "Từ bị lỗi gõ Telex dư chữ s ở cuối: \"{bad}\". Hãy viết tiếng Việt có dấu đầy đủ."
        ));
    }

    if alpha_words >= 6 && diacritic_words * 100 < alpha_words * 35 && unaccented_hits >= 3 {
        let preview: String = span.trim().chars().take(80).collect();
        return Err(format!(
            "Văn bản tiếng Việt bị mất dấu/sai chính tả (\"{preview}\"). Bắt buộc viết tiếng Việt có dấu đầy đủ, chuẩn chính tả."
        ));
    }

    Ok(())
}

/// Validates that generated Vietnamese text uses proper diacritics, spacing, and Telex spelling.
/// Plain English sentences without Vietnamese unaccented signatures pass untouched.
pub fn validate_vietnamese_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    check_span(text)?;
    for sentence in text.split(['.', '!', '?', '\n', ';']) {
        if !sentence.trim().is_empty() {
            check_span(sentence)?;
        }
    }
    Ok(())
}

/// Returns `true` when an OCR `src_text` is purely numeric/punctuation noise or scanlation promo text.
pub fn is_ocr_noise(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if !trimmed.chars().any(char::is_alphabetic) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    NOISE_SUBSTRINGS.iter().any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unaccented_chapter_942_sentences() {
        let seg10 = "Thang ranh con gao len rang tao deo so may dau roi lao thang vao tam ngam. Thượng Quan Khinh Yên thay vay thi hoang sua het nuoc cham keu len Tieu Tam Tu oi.";
        assert!(validate_vietnamese_text(seg10).is_err());

        let seg11 = "No nghien rang het sucs gét go va tung ra chieu thuc Thien Sung Ba Quyen cuc ky uy luc. Mot tieng am vang troi no ra, nang lượng va cham vcl khien ai nay deu het hon.";
        assert!(validate_vietnamese_text(seg11).is_err());

        let summary = "Co Tam Thong doi mat voi don tan cong cua Thượng Quan Phi Vân, tung chieu Thien Sung Ba Quyen de chong lai va bao ve Thượng Quan Khinh Yên.";
        assert!(validate_vietnamese_text(summary).is_err());
    }

    #[test]
    fn rejects_glued_and_telex_corrupted_vietnamese_words() {
        assert!(
            validate_vietnamese_text(
                "U là trời, vừa mớiịnh chuồn thì đòn kiếm khí đã giáng xuống."
            )
            .is_err()
        );
        assert!(validate_vietnamese_text("Nó nghiến răng hết sứcs lực để phản đòn.").is_err());
        assert!(validate_vietnamese_text("Hắn đangchạy rất nhanh về phía trước.").is_err());
        assert!(validate_vietnamese_text("Nó gào lên rằnfg không sợ đâu.").is_err());
    }

    #[test]
    fn allows_valid_vietnamese_teencode_and_english_fixtures() {
        assert!(
            validate_vietnamese_text(
                "Thằng ranh con gào lên rằng tao đéo sợ mày đâu rồi lao thẳng vào tầm ngắm."
            )
            .is_ok()
        );
        assert!(
            validate_vietnamese_text(
                "U là trời, chiêu này ác liệt vl, đánh văng cả đối thủ ko kịp trở tay."
            )
            .is_ok()
        );
        assert!(validate_vietnamese_text("Narration with every word intact.").is_ok());
        assert!(validate_vietnamese_text("Summary must survive.").is_ok());
        assert!(validate_vietnamese_text("Existing translation").is_ok());
        assert!(validate_vietnamese_text("Line one").is_ok());
        assert!(validate_vietnamese_text("").is_ok());
    }

    #[test]
    fn detects_ocr_noise_without_dropping_real_dialogue() {
        for noise in [
            "",
            "   ",
            "0",
            "83",
            "111",
            "6",
            "...",
            "\"",
            "READ FIRST AT MANHUAPLUS.COM",
            "WANT TO READ A NEW CHAPTER? JOIN OUR DISCORD TO GET UPDATES IN REAL TIME https://discord.gg/324gBMj",
        ] {
            assert!(is_ocr_noise(noise), "expected noise: {noise:?}");
        }
        for real in ["A", "Á", "轰", "日", "WHAT?", "Original r1", "Tiểu Tam Tử!"] {
            assert!(!is_ocr_noise(real), "unexpected noise: {real:?}");
        }
    }
}
