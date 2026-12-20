use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingDirection {
    /// Manga (right to left)
    Rtl,
    /// Western comic / manhua (left to right)
    Ltr,
    /// Vertical scrolling webtoon
    Vertical,
}

impl ReadingDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReadingDirection::Rtl => "rtl",
            ReadingDirection::Ltr => "ltr",
            ReadingDirection::Vertical => "vertical",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "ltr" => ReadingDirection::Ltr,
            "vertical" => ReadingDirection::Vertical,
            _ => ReadingDirection::Rtl,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStep {
    Import = 1,
    PanelSplit = 2,
    TextDetectOcr = 3,
    Inpaint = 4,
    VisionScene = 5,
    Translate = 6,
    Script = 7,
    Tts = 8,
    TimelineRender = 9,
    PublishYoutube = 10,
    StoryMemory = 11,
}

impl PipelineStep {
    pub fn as_str(&self) -> &'static str {
        match self {
            PipelineStep::Import => "import",
            PipelineStep::PanelSplit => "panel_split",
            PipelineStep::TextDetectOcr => "text_detect_ocr",
            PipelineStep::Inpaint => "inpaint",
            PipelineStep::VisionScene => "vision_scene",
            PipelineStep::Translate => "translate",
            PipelineStep::Script => "script",
            PipelineStep::Tts => "tts",
            PipelineStep::TimelineRender => "timeline_render",
            PipelineStep::PublishYoutube => "publish_youtube",
            PipelineStep::StoryMemory => "story_memory",
        }
    }

    pub fn downstream_steps(&self) -> &'static [PipelineStep] {
        use PipelineStep::*;
        match self {
            Import => &[
                PanelSplit,
                TextDetectOcr,
                Inpaint,
                VisionScene,
                Translate,
                StoryMemory,
                Script,
                Tts,
                TimelineRender,
                PublishYoutube,
            ],
            PanelSplit => &[
                TextDetectOcr,
                Inpaint,
                VisionScene,
                Translate,
                StoryMemory,
                Script,
                Tts,
                TimelineRender,
                PublishYoutube,
            ],
            TextDetectOcr => &[
                Inpaint,
                VisionScene,
                Translate,
                StoryMemory,
                Script,
                Tts,
                TimelineRender,
                PublishYoutube,
            ],
            Inpaint => &[TimelineRender, PublishYoutube],
            VisionScene => &[Translate, StoryMemory, Script, Tts, TimelineRender, PublishYoutube],
            Translate => &[StoryMemory, Script, Tts, TimelineRender, PublishYoutube],
            Script => &[Tts, TimelineRender, PublishYoutube],
            Tts => &[TimelineRender, PublishYoutube],
            TimelineRender => &[PublishYoutube],
            PublishYoutube => &[],
            StoryMemory => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Stale,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Succeeded => "succeeded",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Stale => "stale",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "running" => JobStatus::Running,
            "succeeded" => JobStatus::Succeeded,
            "failed" => JobStatus::Failed,
            "cancelled" => JobStatus::Cancelled,
            "stale" => JobStatus::Stale,
            _ => JobStatus::Queued,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    OpenAi,
    Anthropic,
    Gemini,
    Custom,
}

impl ProviderId {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderId::OpenAi => "openai",
            ProviderId::Anthropic => "anthropic",
            ProviderId::Gemini => "gemini",
            ProviderId::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Series {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub source_lang: String,
    pub reading_dir: ReadingDirection,
    pub style_prompt: String,
    pub glossary_json: String,
    pub audio_mode: AudioMode,
    pub project_settings: ProjectSettings,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    pub id: String,
    pub series_id: String,
    pub number: String,
    pub title: String,
    pub status: String,
    pub summary: String,
    pub audio_mode: Option<AudioMode>,
    pub script_audio_mode: AudioMode,
    pub story_revision: i64,
    pub script_story_revision: i64,
    pub page_count: i64,
    /// Narration length last used for this chapter.
    pub target_minutes: Option<f32>,
    #[serde(default)]
    pub youtube_uploaded: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A page that was deliberately left out of the video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkippedPage {
    /// 1-based position in the chapter.
    pub page: usize,
    pub reason: String,
}

/// What would be missing from a chapter's video.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterCoverage {
    pub total_pages: usize,
    /// Kept pages with at least one frame that no script segment covers.
    pub unnarrated_pages: Vec<usize>,
    pub skipped_pages: Vec<SkippedPage>,
    pub segments_without_audio: usize,
    /// The saved timeline no longer matches the script and audio.
    pub timeline_outdated: bool,
}

/// A chapter with how far its production has got.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterOverview {
    pub chapter: Chapter,
    /// Spoken lines that have source text.
    pub lines_total: i64,
    pub lines_translated: i64,
    pub segments: i64,
    pub segments_with_audio: i64,
    /// Absolute paths of the rendered videos that exist.
    pub video_1080p: Option<String>,
    pub video_540p: Option<String>,
    /// Label of the final video's resolution ("4K", "2K", "1080p"), from the chapter timeline.
    #[serde(default)]
    pub video_final_label: Option<String>,
    /// Latest completed YouTube video ID for this chapter, if uploaded.
    #[serde(default)]
    pub youtube_video_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    pub chapter_id: String,
    pub idx: i64,
    /// Relative path inside workspace root (e.g. `series/slug/chapters/001/pages/0001.png`)
    pub file: String,
    /// Absolute path resolved against workspace root for Tauri asset protocol display
    pub abs_path: String,
    pub hash: String,
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelBbox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelRecord {
    pub id: String,
    pub page_id: String,
    pub idx: i64,
    pub bbox: PanelBbox,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextRegionRecord {
    pub id: String,
    pub page_id: String,
    pub panel_id: Option<String>,
    pub polygon: Vec<[i32; 2]>,
    pub src_text: String,
    pub confidence: f64,
    pub translation: String,
    pub speaker_id: Option<String>,
    pub emotion: String,
    pub text_kind: String,
    pub reading_order: Option<i64>,
    pub delivery_edited: bool,
    pub edited: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogueTranslation {
    pub region_id: String,
    pub translation: String,
    pub speaker: Option<String>,
    pub emotion: String,
    pub text_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageCleanInfo {
    pub page_id: String,
    pub original_abs_path: String,
    pub clean_abs_path: Option<String>,
    pub auto_mask_abs_path: Option<String>,
    pub user_mask_abs_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterRecord {
    pub id: String,
    pub series_id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub ref_panel_ids: Vec<String>,
    pub profile: CharacterProfile,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptSegmentRecord {
    pub id: String,
    pub chapter_id: String,
    pub idx: i64,
    pub text: String,
    pub panel_ids: Vec<String>,
    pub edited: bool,
    pub audio_file: Option<String>,
    pub duration_ms: Option<i64>,
    pub input_hash: String,
    pub speaker_id: Option<String>,
    pub emotion: String,
    pub source_region_id: Option<String>,
    pub audio_config: Option<TtsConfig>,
    pub audio_engine: Option<String>,
    pub audio_voice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterCostSummary {
    pub chapter_id: String,
    pub total_calls: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub total_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneDialogue {
    pub region_id: Option<String>,
    pub speaker: Option<String>,
    pub text_original: String,
    pub text_vi: String,
    #[serde(default)]
    pub emotion: String,
    #[serde(default = "default_text_kind")]
    pub text_kind: String,
}

fn default_text_kind() -> String {
    "dialogue".into()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioMode {
    #[default]
    Narration,
    Dubbing,
}

impl AudioMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Narration => "narration",
            Self::Dubbing => "dubbing",
        }
    }
    pub fn from_db(value: &str) -> Self {
        if value == "dubbing" {
            Self::Dubbing
        } else {
            Self::Narration
        }
    }
}

fn default_video_card_pause_ms() -> u64 {
    500
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VideoCard {
    pub enabled: bool,
    pub text: String,
    pub image_path: Option<String>,
    #[serde(default = "default_video_card_pause_ms")]
    pub pause_ms: u64,
}

impl Default for VideoCard {
    fn default() -> Self {
        Self {
            enabled: false,
            text: String::new(),
            image_path: None,
            pause_ms: default_video_card_pause_ms(),
        }
    }
}

impl VideoCard {
    pub fn is_active(&self) -> bool {
        self.enabled
            && (!self.text.trim().is_empty()
                || self.image_path.as_deref().is_some_and(|p| !p.trim().is_empty()))
    }

    pub fn expanded_text(&self, series_name: &str, chapter_number: &str) -> String {
        self.text
            .replace("{series}", series_name.trim())
            .replace("{chapter}", chapter_number.trim())
            .trim()
            .to_string()
    }

    pub fn expanded_short_text(
        &self,
        series_name: &str,
        chapter_number: &str,
        part: usize,
        total: usize,
        hook: &str,
    ) -> String {
        self.text
            .replace("{series}", series_name.trim())
            .replace("{chapter}", chapter_number.trim())
            .replace("{part}", &part.to_string())
            .replace("{total}", &total.to_string())
            .replace("{hook}", hook.trim())
            .trim()
            .to_string()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortAspect {
    #[default]
    Vertical9x16,
    Horizontal16x9,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortCutMode {
    #[default]
    Sequential,
    Highlights,
}

fn default_true() -> bool {
    true
}

fn default_short_target_sec() -> u32 {
    55
}

fn default_short_min_sec() -> u32 {
    30
}

fn default_short_max_sec() -> u32 {
    60
}

fn default_short_max_highlights() -> u32 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ShortsSettings {
    pub auto_generate: bool,
    pub aspect: ShortAspect,
    pub mode: ShortCutMode,
    #[serde(default = "default_short_target_sec")]
    pub target_duration_sec: u32,
    #[serde(default = "default_short_min_sec")]
    pub min_duration_sec: u32,
    #[serde(default = "default_short_max_sec")]
    pub max_duration_sec: u32,
    #[serde(default = "default_short_max_highlights")]
    pub max_highlights: u32,
    #[serde(default = "default_true")]
    pub use_ai_cuts: bool,
    #[serde(default = "default_true")]
    pub show_hook_banner: bool,
    #[serde(default = "default_true")]
    pub show_part_badge: bool,
    #[serde(default = "default_true")]
    pub burn_subtitles: bool,
    #[serde(default = "default_true")]
    pub use_main_bgm: bool,
    #[serde(default = "default_true")]
    pub use_main_logo: bool,
    pub intro: VideoCard,
    pub outro: VideoCard,
}

impl Default for ShortsSettings {
    fn default() -> Self {
        Self {
            auto_generate: false,
            aspect: ShortAspect::Vertical9x16,
            mode: ShortCutMode::Sequential,
            target_duration_sec: default_short_target_sec(),
            min_duration_sec: default_short_min_sec(),
            max_duration_sec: default_short_max_sec(),
            max_highlights: default_short_max_highlights(),
            use_ai_cuts: true,
            show_hook_banner: true,
            show_part_badge: true,
            burn_subtitles: true,
            use_main_bgm: true,
            use_main_logo: true,
            intro: VideoCard::default(),
            outro: VideoCard::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShortClipSpec {
    pub id: String,
    pub index: usize,
    pub enabled: bool,
    pub hook_title: String,
    pub caption: String,
    pub cut_reason: String,
    pub start_segment_idx: usize,
    pub end_segment_idx: usize,
    pub body_duration_ms: u64,
    #[serde(default)]
    pub intro_override: Option<VideoCard>,
    #[serde(default)]
    pub outro_override: Option<VideoCard>,
    #[serde(default)]
    pub output_abs_path: Option<String>,
    #[serde(default)]
    pub srt_abs_path: Option<String>,
    #[serde(default)]
    pub rendered_duration_ms: Option<u64>,
    #[serde(default)]
    pub rendered_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortsPlanDocument {
    pub chapter_id: String,
    pub source_timeline_hash: String,
    pub planner_source: String,
    #[serde(default)]
    pub planner_note: Option<String>,
    pub settings: ShortsSettings,
    pub clips: Vec<ShortClipSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderShortsResult {
    pub chapter_id: String,
    pub shorts_dir: String,
    pub rendered_count: usize,
    pub reused_count: usize,
    pub encoder_used: String,
    pub clips: Vec<ShortClipSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSettings {
    pub genre: String,
    pub setting: String,
    pub plot_summary: String,
    pub style_preset: String,
    pub emotion_level: u8,
    pub word_choice: String,
    pub allow_slang: bool,
    pub sample_lines: String,
    pub tts: TtsConfig,
    pub pronunciations: Vec<Pronunciation>,
    pub automation: AutomationSettings,
    pub language: LanguageStyle,
    pub intro: VideoCard,
    pub outro: VideoCard,
    #[serde(default)]
    pub shorts: ShortsSettings,
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            genre: String::new(),
            setting: String::new(),
            plot_summary: String::new(),
            style_preset: "dramatic".into(),
            emotion_level: 3,
            word_choice: "balanced".into(),
            allow_slang: false,
            sample_lines: String::new(),
            tts: TtsConfig::default(),
            pronunciations: Vec::new(),
            automation: AutomationSettings::default(),
            language: LanguageStyle::default(),
            intro: VideoCard::default(),
            outro: VideoCard::default(),
            shorts: ShortsSettings::default(),
        }
    }
}

/// How the AI talks in translations and narration. The default adds nothing to the prompts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageStyle {
    pub region: Region,
    /// Slang and catchphrases popular with young people.
    pub trend_slang: bool,
    /// Chat abbreviations in the text; speech still says the full words.
    pub teencode: bool,
    pub cheeky: bool,
    /// 0 (none) to 3 (strong, adult audience).
    pub profanity: u8,
    /// The user's own trend words.
    pub phrases: Vec<TrendPhrase>,
    /// Words the AI must not use.
    pub avoid: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrendPhrase {
    pub phrase: String,
    pub meaning: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Region {
    #[default]
    Standard,
    Northern,
    Central,
    Southern,
    Mekong,
}

/// Target output video resolution preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoResolution {
    #[default]
    Uhd4k,
    Qhd2k,
    Fhd1080p,
}

impl VideoResolution {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Uhd4k => (3840, 2160),
            Self::Qhd2k => (2560, 1440),
            Self::Fhd1080p => (1920, 1080),
        }
    }
}

fn default_yt_privacy() -> String {
    "public".into()
}

fn default_yt_category() -> String {
    "24".into()
}

fn default_schedule_interval_hours() -> f32 {
    4.0
}

fn default_daily_slots() -> String {
    "11:30, 19:30".into()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YoutubeScheduleMode {
    #[default]
    Immediate,
    IntervalHours,
    DailySlots,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoCropConfig {
    pub enabled: bool,
    /// Percentage (0..80) trimmed from top of page #1 on import.
    pub first_page_top_pct: f32,
    /// Percentage (0..80) trimmed from bottom of last page (#N) on import.
    pub last_page_bottom_pct: f32,
    /// Percentage (0..45) trimmed from top of every page on import.
    pub all_pages_top_pct: f32,
    /// Percentage (0..45) trimmed from bottom of every page on import.
    pub all_pages_bottom_pct: f32,
}

/// Saved choices that take a chapter from imported pages to a finished video in one go.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationSettings {
    pub split_panels: bool,
    /// Detect text and erase it from the pages before rendering.
    pub clean_text: bool,
    /// Read text with the local OCR; otherwise AI Vision reads it.
    pub local_ocr: bool,
    /// Narration length target.
    pub target_minutes: f32,
    pub resolution: VideoResolution,
    pub motion: MotionPreset,
    pub burn_subtitles: bool,
    pub bgm_path: Option<String>,
    pub bgm_volume: f32,
    pub logo_path: Option<String>,
    pub logo_position: LogoPosition,
    pub logo_opacity: f32,
    /// Upload the final video when Google Drive auto upload is also enabled in Settings.
    pub upload_drive: bool,
    /// Start the next queued chapter of the series once the previous one has its story memory
    /// and moved on to script/voice/render. AI steps stay one chapter at a time, in order.
    pub overlap_chapters: bool,
    /// Automatically publish the finished chapter (or merged compilation) video to YouTube.
    #[serde(default)]
    pub upload_youtube: bool,
    /// Automatically publish generated Short clips to YouTube when `shorts.auto_generate` is on.
    #[serde(default)]
    pub upload_youtube_shorts: bool,
    /// Generate YouTube title, description and tags with AI before auto-publishing.
    #[serde(default = "default_true")]
    pub youtube_ai_metadata: bool,
    #[serde(default = "default_yt_privacy")]
    pub youtube_privacy: String,
    #[serde(default = "default_yt_category")]
    pub youtube_category_id: String,
    #[serde(default)]
    pub youtube_playlist_id: Option<String>,
    #[serde(default)]
    pub youtube_made_for_kids: bool,
    #[serde(default = "default_true")]
    pub youtube_notify_subscribers: bool,
    #[serde(default)]
    pub youtube_schedule_mode: YoutubeScheduleMode,
    #[serde(default = "default_schedule_interval_hours")]
    pub youtube_schedule_interval_hours: f32,
    #[serde(default = "default_daily_slots")]
    pub youtube_daily_slots: String,
    #[serde(default)]
    pub auto_crop: AutoCropConfig,
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self {
            split_panels: true,
            clean_text: true,
            local_ocr: true,
            target_minutes: 5.0,
            resolution: VideoResolution::Uhd4k,
            motion: MotionPreset::Static,
            burn_subtitles: true,
            bgm_path: None,
            bgm_volume: 0.12,
            logo_path: None,
            logo_position: LogoPosition::TopRight,
            logo_opacity: 0.85,
            upload_drive: true,
            overlap_chapters: false,
            upload_youtube: false,
            upload_youtube_shorts: false,
            youtube_ai_metadata: true,
            youtube_privacy: default_yt_privacy(),
            youtube_category_id: default_yt_category(),
            youtube_playlist_id: None,
            youtube_made_for_kids: false,
            youtube_notify_subscribers: true,
            youtube_schedule_mode: YoutubeScheduleMode::Immediate,
            youtube_schedule_interval_hours: default_schedule_interval_hours(),
            youtube_daily_slots: default_daily_slots(),
            auto_crop: AutoCropConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerMode {
    /// Read the chapter links listed on the series page.
    #[default]
    List,
    /// Try the next chapter numbers in a URL such as `https://site/truyen/chapter-{n}`.
    Template,
}

impl TriggerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Template => "template",
        }
    }
    pub fn from_db(value: &str) -> Self {
        if value == "template" {
            Self::Template
        } else {
            Self::List
        }
    }
}

/// One configured web source (primary site or mirror/reup site) for discovering chapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TriggerSource {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub label: String,
    pub mode: TriggerMode,
    pub source_url: String,
    pub link_filter: String,
    pub image_filter: String,
}

impl Default for TriggerSource {
    fn default() -> Self {
        Self {
            enabled: true,
            label: String::new(),
            mode: TriggerMode::List,
            source_url: String::new(),
            link_filter: String::new(),
            image_filter: String::new(),
        }
    }
}

/// The user-editable part of a series' new-chapter trigger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesTriggerConfig {
    pub series_id: String,
    pub enabled: bool,
    pub mode: TriggerMode,
    pub source_url: String,
    /// List mode: a chapter link must contain this text. Empty means "same series slug".
    pub link_filter: String,
    /// Image URL filter passed to the chapter import.
    pub image_filter: String,
    /// Multi-source list (primary + mirror/reup sites). Falls back to `source_url` when empty.
    #[serde(default)]
    pub sources: Vec<TriggerSource>,
    pub min_dimension: u32,
    /// A chapter with fewer pages is treated as not fully published.
    pub min_pages: u32,
    pub interval_minutes: u32,
    pub max_per_check: u32,
    /// Queue the video production as soon as a chapter is imported.
    pub auto_produce: bool,
    /// Only chapters numbered above this are new. Empty: decided on the first check.
    pub last_chapter: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesTrigger {
    #[serde(flatten)]
    pub config: SeriesTriggerConfig,
    /// Unix seconds.
    pub last_checked_at: Option<i64>,
    pub next_check_at: Option<i64>,
    pub last_result: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerCheckResult {
    /// Chapter numbers downloaded by this check.
    pub imported: Vec<String>,
    pub message: String,
    pub error: Option<String>,
}

/// Identifies whether a job or run originated from the desktop GUI app or the CLI/Chat agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunnerOrigin {
    #[default]
    App,
    Agent,
}

impl RunnerOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Agent => "agent",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "agent" => Self::Agent,
            _ => Self::App,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeLogSnapshot {
    pub runner: RunnerOrigin,
    pub log_path: String,
    pub size_bytes: u64,
    pub lines: Vec<String>,
}

/// One end-to-end production of a chapter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoRun {
    pub id: String,
    pub chapter_id: String,
    pub chapter_number: String,
    pub series_id: String,
    pub series_name: String,
    /// `quick` (button) or `trigger`.
    pub source: String,
    #[serde(default)]
    pub runner: RunnerOrigin,
    pub status: JobStatus,
    pub step: String,
    pub detail: String,
    #[serde(default)]
    pub fresh_rebuild: bool,
    pub error: Option<String>,
    pub warnings: Vec<String>,
    pub video_path: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredWebChapter {
    pub number: f64,
    pub number_text: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchWebChapterInput {
    pub number: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredLocalChapter {
    pub number: String,
    pub name: String,
    pub path: String,
    pub image_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchLocalChapterInput {
    pub number: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchImportChapterOutcome {
    pub number: String,
    pub ok: bool,
    pub page_count: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchImportResult {
    pub succeeded: usize,
    pub failed: usize,
    pub items: Vec<BatchImportChapterOutcome>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Pronunciation {
    pub written: String,
    pub spoken: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterProfile {
    pub vietnamese_name: String,
    pub pronunciation: String,
    pub gender: String,
    pub age: String,
    pub personality: String,
    pub speech_style: String,
    pub pronouns: Vec<PronounPair>,
    pub voice: Option<CharacterVoice>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PronounPair {
    pub target_id: String,
    pub self_pronoun: String,
    pub other_pronoun: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterVoice {
    #[serde(default)]
    pub backend: Option<TtsBackend>,
    pub voice: String,
    pub speed: f32,
    pub pitch: f32,
}

/// A generated row shared by narration and dialogue-based scripts.
#[derive(Debug, Clone)]
pub struct NewScriptSegment {
    pub text: String,
    pub input_hash: String,
    pub panel_ids: Vec<String>,
    pub speaker_id: Option<String>,
    pub emotion: String,
    pub source_region_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenePanelSummary {
    pub panel_id: String,
    pub scene_summary: String,
    pub characters: Vec<String>,
    pub emotion: String,
    pub dialogues: Vec<SceneDialogue>,
    #[serde(default = "default_is_story")]
    pub is_story: bool,
    #[serde(default)]
    pub skip_reason: String,
}

fn default_is_story() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualDecision {
    pub visual_id: String,
    pub page_id: String,
    pub panel_id: Option<String>,
    pub excluded: bool,
    pub manual: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterMetadataSuggestion {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsBackend {
    OpenAi,
    Gemini,
    Custom,
    Local,
}

impl TtsBackend {
    pub fn as_str(&self) -> &'static str {
        match self {
            TtsBackend::OpenAi => "openai",
            TtsBackend::Gemini => "gemini",
            TtsBackend::Custom => "custom",
            TtsBackend::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TtsConfig {
    pub backend: TtsBackend,
    pub model: String,
    pub voice: String,
    pub speed: f32,
    /// Semitones; applied by Edge directly, or during audio postprocessing.
    pub pitch: f32,
    pub volume: f32,
    pub instructions: String,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            backend: TtsBackend::Local,
            model: "".into(),
            voice: "vi-VN-NamMinhNeural".into(),
            speed: 1.15,
            pitch: 0.0,
            volume: 1.0,
            instructions: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsVoiceOption {
    pub id: String,
    pub name: String,
    pub description: String,
    pub gender: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalVoiceCatalog {
    pub engine: String,
    pub installed: bool,
    pub version: Option<String>,
    pub default_voice: String,
    pub voices: Vec<TtsVoiceOption>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionPreset {
    ScrollDown,
    ZoomIn,
    ZoomOut,
    PanLeft,
    PanRight,
    PanDown,
    Static,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineClip {
    pub panel_id: String,
    pub image_abs_path: String,
    pub bbox: Option<PanelBbox>,
    pub duration_ms: u64,
    pub motion: MotionPreset,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineSegment {
    pub segment_id: String,
    pub idx: i64,
    pub text: String,
    pub audio_abs_path: Option<String>,
    pub duration_ms: u64,
    pub pause_ms: u64,
    pub motion: MotionPreset,
    pub clips: Vec<TimelineClip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogoPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Default for LogoPosition {
    fn default() -> Self {
        Self::TopRight
    }
}

fn default_logo_opacity() -> f32 {
    0.85
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineDocument {
    pub chapter_id: String,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub bgm_path: Option<String>,
    pub bgm_volume: f32,
    pub burn_subtitles: bool,
    #[serde(default)]
    pub logo_path: Option<String>,
    #[serde(default)]
    pub logo_position: LogoPosition,
    #[serde(default = "default_logo_opacity")]
    pub logo_opacity: f32,
    #[serde(default)]
    pub intro: VideoCard,
    #[serde(default)]
    pub outro: VideoCard,
    pub segments: Vec<TimelineSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilteredPanelReason {
    pub panel_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterPanelsResult {
    pub checked_count: usize,
    pub removed_count: usize,
    pub removed: Vec<FilteredPanelReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderResult {
    pub output_abs_path: String,
    pub srt_abs_path: String,
    pub encoder_used: String,
    pub segments_rendered: usize,
    pub segments_reused_from_cache: usize,
    pub total_duration_ms: u64,
    #[serde(default)]
    pub thumbnail_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FfmpegCapabilities {
    pub ffmpeg_path: Option<String>,
    pub ffprobe_path: Option<String>,
    pub has_nvenc: bool,
    pub recommended_encoder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportChapterResult {
    pub chapter: Chapter,
    pub imported_count: usize,
    pub skipped_duplicates: usize,
    /// Images that could not be downloaded because of a network or server error.
    #[serde(default)]
    pub failed_downloads: usize,
    pub pages: Vec<Page>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub chapter_id: String,
    #[serde(default)]
    pub series_name: Option<String>,
    #[serde(default)]
    pub chapter_number: Option<String>,
    pub step: String,
    pub item_key: String,
    #[serde(default)]
    pub runner: RunnerOrigin,
    pub status: JobStatus,
    pub attempts: i64,
    pub input_hash: String,
    pub output_ref: Option<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "event", content = "data")]
pub enum JobProgressEvent {
    #[serde(rename_all = "camelCase")]
    Updated {
        job_id: String,
        chapter_id: String,
        step: String,
        item_key: String,
        status: JobStatus,
        pct: u8,
        message: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    BudgetExceeded {
        scope: String,
        spent_usd: f64,
        limit_usd: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskProfile {
    pub provider: ProviderId,
    #[serde(default)]
    pub custom_provider_id: Option<String>,
    pub model: String,
    pub temperature: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Retries after the first matching provider failure; None inherits app settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_retries: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetConfig {
    pub daily_limit_usd: f64,
    pub chapter_limit_usd: f64,
    pub pause_on_exceed: bool,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            daily_limit_usd: 5.0,
            chapter_limit_usd: 1.5,
            pause_on_exceed: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GoogleDriveSettings {
    pub enabled: bool,
    pub folder_id: String,
    pub auto_upload_1080p: bool,
    pub upload_srt: bool,
    #[serde(default = "default_true")]
    pub auto_upload_shorts: bool,
    #[serde(default)]
    pub delete_local_after_upload: bool,
}

impl Default for GoogleDriveSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            folder_id: String::new(),
            auto_upload_1080p: true,
            upload_srt: true,
            auto_upload_shorts: true,
            delete_local_after_upload: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleDriveStatus {
    pub enabled: bool,
    pub configured: bool,
    pub source: String,
    pub folder_id: String,
    pub auto_upload_1080p: bool,
    pub upload_srt: bool,
    #[serde(default = "default_true")]
    pub auto_upload_shorts: bool,
    #[serde(default)]
    pub delete_local_after_upload: bool,
    pub client_id_last4: Option<String>,
    pub refresh_token_last4: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleDriveCheckResult {
    pub ok: bool,
    pub account_email: Option<String>,
    pub folder_name: Option<String>,
    pub folder_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleDriveUploadResult {
    pub file_id: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub web_view_link: String,
    pub srt_file_id: Option<String>,
    pub srt_web_view_link: Option<String>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub folder_url: Option<String>,
    #[serde(default)]
    pub local_deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveUploadRecord {
    pub id: String,
    pub chapter_id: String,
    pub kind: String,
    pub clip_id: String,
    pub local_path: String,
    pub file_size: u64,
    pub drive_file_id: String,
    pub drive_folder_id: String,
    pub web_view_link: String,
    pub srt_file_id: Option<String>,
    pub srt_web_view_link: Option<String>,
    pub remote_name: String,
    pub local_exists: bool,
    pub local_matches_uploaded: bool,
    pub local_deleted_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortDriveUploadItemResult {
    pub clip_id: String,
    pub index: usize,
    pub file_name: String,
    pub ok: bool,
    pub result: Option<GoogleDriveUploadResult>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchShortsDriveUploadResult {
    pub chapter_id: String,
    pub folder_id: String,
    pub folder_url: String,
    pub succeeded: usize,
    pub failed: usize,
    pub deleted_local_count: usize,
    pub freed_bytes: u64,
    pub items: Vec<ShortDriveUploadItemResult>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalCleanupPreview {
    pub video_files: usize,
    pub short_files: usize,
    pub srt_files: usize,
    pub video_bytes: u64,
    pub short_bytes: u64,
    pub cache_bytes: u64,
    pub total_bytes: u64,
    pub skipped_busy_or_changed: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalCleanupResult {
    pub deleted_videos: usize,
    pub deleted_shorts: usize,
    pub deleted_srts: usize,
    pub deleted_cache_dirs: usize,
    pub freed_bytes: u64,
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub workspace_root: Option<String>,
    #[serde(default = "default_concurrency", deserialize_with = "deserialize_concurrency")]
    pub api_concurrency: usize,
    #[serde(default = "default_concurrency", deserialize_with = "deserialize_concurrency")]
    pub tts_concurrency: usize,
    #[serde(default = "default_fallback_retries", deserialize_with = "deserialize_fallback_retries")]
    pub fallback_retries: u32,
    pub budgets: BudgetConfig,
    /// Optional custom base URLs per provider (e.g. `https://oxy.portfolio-platform.store/api-proxy`)
    #[serde(default = "default_provider_base_urls")]
    pub provider_base_urls: HashMap<ProviderId, String>,
    #[serde(default)]
    pub custom_providers: Vec<CustomProviderConfig>,
    /// Optional story_memory inherits translate. Fallback profiles (`vision_scene_fallback`,
    /// `script_fallback`, `story_memory_fallback`) are opt-in.
    pub task_profiles: HashMap<String, TaskProfile>,
    #[serde(default)]
    pub google_drive: GoogleDriveSettings,
}

pub const MAX_CONCURRENCY: usize = 64;
pub const MAX_FALLBACK_RETRIES: u32 = 10;
pub const fn default_concurrency() -> usize { 4 }
pub const fn default_fallback_retries() -> u32 { 1 }
fn deserialize_concurrency<'de, D: serde::Deserializer<'de>>(de: D) -> Result<usize, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(value.as_u64().filter(|n| *n > 0 && *n <= MAX_CONCURRENCY as u64)
        .map(|n| n as usize).unwrap_or_else(default_concurrency))
}
fn deserialize_fallback_retries<'de, D: serde::Deserializer<'de>>(de: D) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(value.as_u64().filter(|n| *n <= MAX_FALLBACK_RETRIES as u64)
        .map(|n| n as u32).unwrap_or_else(default_fallback_retries))
}

fn default_provider_base_urls() -> HashMap<ProviderId, String> {
    let mut map = HashMap::new();
    map.insert(
        ProviderId::Custom,
        "https://oxy.portfolio-platform.store/api-proxy".to_string(),
    );
    map
}

impl Default for AppSettings {
    fn default() -> Self {
        let mut profiles = HashMap::new();
        profiles.insert(
            "vision_scene".into(),
            TaskProfile {
                provider: ProviderId::Custom,
                custom_provider_id: Some("custom".into()),
                model: String::new(),
                temperature: 0.2,
                max_output_tokens: None,
                timeout_secs: None,
                fallback_retries: None,
            },
        );
        profiles.insert(
            "translate".into(),
            TaskProfile {
                provider: ProviderId::Custom,
                custom_provider_id: Some("custom".into()),
                model: String::new(),
                temperature: 0.4,
                max_output_tokens: None,
                timeout_secs: None,
                fallback_retries: None,
            },
        );
        profiles.insert(
            "script".into(),
            TaskProfile {
                provider: ProviderId::Custom,
                custom_provider_id: Some("custom".into()),
                model: String::new(),
                temperature: 0.6,
                max_output_tokens: None,
                timeout_secs: None,
                fallback_retries: None,
            },
        );
        profiles.insert(
            "metadata".into(),
            TaskProfile {
                provider: ProviderId::Custom,
                custom_provider_id: Some("custom".into()),
                model: String::new(),
                temperature: 0.4,
                max_output_tokens: None,
                timeout_secs: None,
                fallback_retries: None,
            },
        );
        profiles.insert(
            "tts".into(),
            TaskProfile {
                provider: ProviderId::Custom,
                custom_provider_id: Some("custom".into()),
                model: String::new(),
                temperature: 0.0,
                max_output_tokens: None,
                timeout_secs: None,
                fallback_retries: None,
            },
        );
        Self {
            workspace_root: None,
            api_concurrency: default_concurrency(),
            tts_concurrency: default_concurrency(),
            fallback_retries: default_fallback_retries(),
            budgets: BudgetConfig::default(),
            provider_base_urls: default_provider_base_urls(),
            custom_providers: vec![CustomProviderConfig {
                id: "custom".into(),
                name: "Custom 1".into(),
                base_url: "https://oxy.portfolio-platform.store/api-proxy".into(),
            }],
            task_profiles: profiles,
            google_drive: GoogleDriveSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCheckResult {
    pub provider: ProviderId,
    pub ok: bool,
    pub models: Vec<String>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRequest {
    pub id: String,
    pub method: String,
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WorkerEvent {
    Ready {
        device: String,
        vram_free_mb: Option<u64>,
        worker_version: String,
    },
    Progress {
        id: String,
        pct: u8,
        #[serde(default)]
        message: Option<String>,
    },
    Result {
        id: String,
        ok: bool,
        #[serde(default)]
        data: serde_json::Value,
        #[serde(default)]
        vram_peak_mb: Option<u64>,
    },
    Error {
        id: Option<String>,
        code: String,
        retryable: bool,
        msg: String,
    },
}
