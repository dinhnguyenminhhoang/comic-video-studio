import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";

export type ReadingDirection = "rtl" | "ltr" | "vertical";
export type AudioMode = "narration" | "dubbing";

export interface Pronunciation { written: string; spoken: string }
export interface VideoCard {
  enabled: boolean;
  text: string;
  image_path: string | null;
  pause_ms: number;
}
export type ShortAspect = "vertical9x16" | "horizontal16x9";
export type ShortCutMode = "sequential" | "highlights";

export interface ShortsSettings {
  auto_generate: boolean;
  aspect: ShortAspect;
  mode: ShortCutMode;
  target_duration_sec: number;
  min_duration_sec: number;
  max_duration_sec: number;
  max_highlights: number;
  use_ai_cuts: boolean;
  show_hook_banner: boolean;
  show_part_badge: boolean;
  burn_subtitles: boolean;
  use_main_bgm: boolean;
  use_main_logo: boolean;
  intro: VideoCard;
  outro: VideoCard;
}

export interface ShortClipSpec {
  id: string;
  index: number;
  enabled: boolean;
  hook_title: string;
  caption: string;
  cut_reason: string;
  start_segment_idx: number;
  end_segment_idx: number;
  body_duration_ms: number;
  intro_override?: VideoCard | null;
  outro_override?: VideoCard | null;
  output_abs_path?: string | null;
  srt_abs_path?: string | null;
  rendered_duration_ms?: number | null;
  rendered_at?: string | null;
}

export interface ShortsPlanDocument {
  chapter_id: string;
  source_timeline_hash: string;
  planner_source: string;
  planner_note?: string | null;
  settings: ShortsSettings;
  clips: ShortClipSpec[];
}

export interface RenderShortsResult {
  chapter_id: string;
  shorts_dir: string;
  rendered_count: number;
  reused_count: number;
  encoder_used: string;
  clips: ShortClipSpec[];
}

export interface ProjectSettings {
  genre: string;
  setting: string;
  plot_summary: string;
  style_preset: string;
  emotion_level: number;
  word_choice: string;
  allow_slang: boolean;
  sample_lines: string;
  tts: TtsConfig;
  pronunciations: Pronunciation[];
  automation: AutomationSettings;
  language: LanguageStyle;
  intro?: VideoCard;
  outro?: VideoCard;
  shorts?: ShortsSettings;
}
export type Region = "standard" | "northern" | "central" | "southern" | "mekong";
export interface LanguageStyle {
  region: Region;
  trend_slang: boolean;
  teencode: boolean;
  cheeky: boolean;
  profanity: number;
  phrases: Array<{ phrase: string; meaning: string }>;
  avoid: string;
}
export type VideoResolution = "uhd4k" | "qhd2k" | "fhd1080p";
export type YoutubeScheduleMode = "immediate" | "interval_hours" | "daily_slots";

export interface AutoCropConfig {
  enabled: boolean;
  first_page_top_pct: number;
  last_page_bottom_pct: number;
  all_pages_top_pct: number;
  all_pages_bottom_pct: number;
}

export interface AutomationSettings {
  split_panels: boolean;
  clean_text: boolean;
  local_ocr: boolean;
  target_minutes: number;
  resolution?: VideoResolution;
  motion: MotionPreset;
  burn_subtitles: boolean;
  bgm_path: string | null;
  bgm_volume: number;
  logo_path: string | null;
  logo_position: LogoPosition;
  logo_opacity: number;
  upload_drive: boolean;
  overlap_chapters?: boolean;
  upload_youtube?: boolean;
  upload_youtube_shorts?: boolean;
  youtube_ai_metadata?: boolean;
  youtube_privacy?: YoutubePrivacy;
  youtube_category_id?: string;
  youtube_playlist_id?: string | null;
  youtube_made_for_kids?: boolean;
  youtube_notify_subscribers?: boolean;
  youtube_schedule_mode?: YoutubeScheduleMode;
  youtube_schedule_interval_hours?: number;
  youtube_daily_slots?: string;
  auto_crop?: AutoCropConfig;
}
export type TriggerMode = "list" | "template";
export interface TriggerSource {
  enabled: boolean;
  label: string;
  mode: TriggerMode;
  source_url: string;
  link_filter: string;
  image_filter: string;
}
export interface SeriesTriggerConfig {
  series_id: string;
  enabled: boolean;
  mode: TriggerMode;
  source_url: string;
  link_filter: string;
  image_filter: string;
  sources?: TriggerSource[];
  min_dimension: number;
  min_pages: number;
  interval_minutes: number;
  max_per_check: number;
  auto_produce: boolean;
  last_chapter: number | null;
}
/** How the new-chapter check groups chapters into videos. */
export interface SeriesGrouping {
  series_id: string;
  group_size: number;
  range_start: number | null;
  range_end: number | null;
  merge_partial: boolean;
}

export interface Compilation {
  id: string;
  series_id: string;
  series_name: string;
  source: "quick" | "trigger";
  chapter_ids: string[];
  from_number: string;
  to_number: string;
  status: "waiting" | "merging" | "succeeded" | "blocked" | "cancelled";
  ready_count: number;
  error: string | null;
  video_path: string | null;
  created_at: string;
  finished_at: string | null;
}

export interface SeriesTrigger extends SeriesTriggerConfig {
  last_checked_at: number | null;
  next_check_at: number | null;
  last_result: string;
  last_error: string | null;
}
export interface TriggerCheckResult {
  imported: string[];
  message: string;
  error: string | null;
}
export type RunnerOrigin = "app" | "agent";

export interface RuntimeLogSnapshot {
  runner: RunnerOrigin;
  log_path: string;
  size_bytes: number;
  lines: string[];
}

export function isHandoffPendingError(error: string | null | undefined): boolean {
  return Boolean(error && error.includes("Agent handoff pending:"));
}

export interface AutoRun {
  id: string;
  chapter_id: string;
  chapter_number: string;
  series_id: string;
  series_name: string;
  source: "quick" | "trigger";
  runner?: RunnerOrigin;
  status: JobStatus;
  step: string;
  detail: string;
  fresh_rebuild?: boolean;
  error: string | null;
  warnings: string[];
  video_path: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}
export interface CharacterProfile {
  vietnamese_name: string;
  pronunciation: string;
  gender: string;
  age: string;
  personality: string;
  speech_style: string;
  pronouns: Array<{ target_id: string; self_pronoun: string; other_pronoun: string }>;
  voice: { backend?: TtsBackend; voice: string; speed: number; pitch: number } | null;
}
export type ProviderId = "open_ai" | "anthropic" | "gemini" | "custom";
export type JobStatus =
  | "queued"
  | "running"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "stale";

export interface BootstrapInfo {
  app_version: string;
  workspace_root: string;
  models_dir: string;
  db_initialized: boolean;
  recovered_jobs: number;
  cleaned_tmp_files: number;
}

export interface KeyStatus {
  provider: ProviderId;
  custom_provider_id?: string | null;
  configured: boolean;
  last4: string | null;
}

export interface ProviderCheckResult {
  provider: ProviderId;
  ok: boolean;
  models: string[];
  latency_ms: number;
  error: string | null;
}

export interface TaskProfile {
  provider: ProviderId;
  custom_provider_id?: string | null;
  model: string;
  temperature: number;
  max_output_tokens?: number | null;
  timeout_secs?: number | null;
  fallback_retries?: number | null;
}

export interface BudgetConfig {
  daily_limit_usd: number;
  chapter_limit_usd: number;
  pause_on_exceed: boolean;
}

export interface GoogleDriveSettings {
  enabled: boolean;
  folder_id: string;
  auto_upload_1080p: boolean;
  auto_upload_shorts?: boolean;
  upload_srt: boolean;
  delete_local_after_upload?: boolean;
}

export interface GoogleDriveStatus {
  enabled: boolean;
  configured: boolean;
  source: string;
  folder_id: string;
  auto_upload_1080p: boolean;
  auto_upload_shorts?: boolean;
  upload_srt: boolean;
  delete_local_after_upload?: boolean;
  client_id_last4: string | null;
  refresh_token_last4: string | null;
}

export interface GoogleDriveCheckResult {
  ok: boolean;
  account_email: string | null;
  folder_name: string | null;
  folder_url: string | null;
  error: string | null;
}

export interface GoogleDriveUploadResult {
  file_id: string;
  file_name: string;
  size_bytes: number;
  web_view_link: string;
  srt_file_id: string | null;
  srt_web_view_link: string | null;
  folder_id?: string | null;
  folder_url?: string | null;
  local_deleted?: boolean;
}

export interface DriveUploadRecord {
  id: string;
  chapter_id: string;
  kind: string;
  clip_id: string;
  local_path: string;
  file_size: number;
  drive_file_id: string;
  drive_folder_id: string;
  web_view_link: string;
  srt_file_id: string | null;
  srt_web_view_link: string | null;
  remote_name: string;
  local_exists: boolean;
  local_matches_uploaded: boolean;
  local_deleted_at: string | null;
  created_at: string;
}

export interface ShortDriveUploadItemResult {
  clip_id: string;
  index: number;
  file_name: string;
  ok: boolean;
  result: GoogleDriveUploadResult | null;
  error: string | null;
}

export interface BatchShortsDriveUploadResult {
  chapter_id: string;
  folder_id: string;
  folder_url: string;
  succeeded: number;
  failed: number;
  deleted_local_count: number;
  freed_bytes: number;
  items: ShortDriveUploadItemResult[];
}

export interface LocalCleanupPreview {
  video_files: number;
  short_files: number;
  srt_files: number;
  video_bytes: number;
  short_bytes: number;
  cache_bytes: number;
  total_bytes: number;
  skipped_busy_or_changed: number;
}

export interface LocalCleanupResult {
  deleted_videos: number;
  deleted_shorts: number;
  deleted_srts: number;
  deleted_cache_dirs: number;
  freed_bytes: number;
  skipped: string[];
}

export interface CustomProviderConfig {
  id: string;
  name: string;
  base_url: string;
}

export function providerConfigKey(provider: ProviderId, customProviderId?: string | null): string {
  return provider === "custom" ? `custom:${customProviderId ?? "custom"}` : provider;
}

export interface AppSettings {
  workspace_root: string | null;
  api_concurrency: number;
  tts_concurrency?: number | null;
  fallback_retries?: number | null;
  budgets: BudgetConfig;
  provider_base_urls: Partial<Record<ProviderId, string>>;
  custom_providers: CustomProviderConfig[];
  task_profiles: Record<string, TaskProfile>;
  google_drive?: GoogleDriveSettings;
}

export interface Series {
  id: string;
  slug: string;
  name: string;
  source_lang: string;
  reading_dir: ReadingDirection;
  style_prompt: string;
  glossary_json: string;
  audio_mode: AudioMode;
  project_settings: ProjectSettings;
  created_at: string;
  updated_at: string;
}

export interface Chapter {
  id: string;
  series_id: string;
  number: string;
  title: string;
  status: string;
  summary: string;
  audio_mode: AudioMode | null;
  script_audio_mode: AudioMode;
  story_revision: number;
  script_story_revision: number;
  page_count: number;
  target_minutes: number | null;
  youtube_uploaded?: boolean;
  created_at: string;
  updated_at: string;
}

export interface ChapterCoverage {
  total_pages: number;
  unnarrated_pages: number[];
  skipped_pages: Array<{ page: number; reason: string }>;
  segments_without_audio: number;
  timeline_outdated: boolean;
}

export interface ChapterOverview {
  chapter: Chapter;
  lines_total: number;
  lines_translated: number;
  segments: number;
  segments_with_audio: number;
  video_1080p: string | null;
  video_540p: string | null;
  /** Final video resolution label ("4K", "2K", "1080p"); null when unknown. */
  video_final_label?: string | null;
  /** Latest completed YouTube video ID if uploaded. */
  youtube_video_id?: string | null;
}

export interface PageItem {
  id: string;
  chapter_id: string;
  idx: number;
  file: string;
  abs_path: string;
  hash: string;
  width: number;
  height: number;
}

export interface PanelBbox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface PanelRecord {
  id: string;
  page_id: string;
  idx: number;
  bbox: PanelBbox;
  locked: boolean;
}

export interface VisualDecision {
  visual_id: string;
  page_id: string;
  panel_id: string | null;
  excluded: boolean;
  manual: boolean;
  reason: string;
}

export interface TextRegionRecord {
  id: string;
  page_id: string;
  panel_id: string | null;
  polygon: Array<[number, number]>;
  src_text: string;
  confidence: number;
  translation: string;
  speaker_id: string | null;
  emotion: string;
  text_kind: "dialogue" | "narration" | "sfx";
  reading_order: number | null;
  delivery_edited: boolean;
  edited: boolean;
}

export interface PageCleanInfo {
  page_id: string;
  original_abs_path: string;
  clean_abs_path: string | null;
  auto_mask_abs_path: string | null;
  user_mask_abs_path: string | null;
}

export interface CharacterRecord {
  id: string;
  series_id: string;
  name: string;
  aliases: string[];
  description: string;
  ref_panel_ids: string[];
  profile: CharacterProfile;
  created_at: string;
}

export interface MemoryCharacter { name: string; aliases: string[]; faction: string; status: string; personality: string; speech_style: string; appearance?: string }
export interface MemoryRelationship { from: string; to: string; relation: string; self_pronoun: string; other_pronoun: string }
export interface MemoryTerm { term: string; translation: string; kind: string }
export interface MemoryDocument {
  summary: string;
  rolling_summary: string;
  characters: MemoryCharacter[];
  relationships: MemoryRelationship[];
  glossary: MemoryTerm[];
  events: string[];
  open_threads: string[];
}
export interface ChapterMemory {
  chapter_id: string; chapter_number: string; document: MemoryDocument;
  edited: boolean; stale: boolean; updated_at: string; input_hash: string;
}
export interface StoryMemoryState { memories: ChapterMemory[]; revision: number }

export interface ScriptSegmentRecord {
  id: string;
  chapter_id: string;
  idx: number;
  text: string;
  panel_ids: string[];
  edited: boolean;
  audio_file: string | null;
  duration_ms: number | null;
  audio_engine: string | null;
  audio_voice: string | null;
  audio_config: TtsConfig | null;
  input_hash: string;
  speaker_id: string | null;
  emotion: string;
  source_region_id: string | null;
}

export interface ChapterCostSummary {
  chapter_id: string;
  total_calls: number;
  tokens_in: number;
  tokens_out: number;
  total_cost_usd: number;
}

export interface SceneDialogue {
  region_id: string | null;
  speaker: string | null;
  text_original: string;
  text_vi: string;
}

export interface ScenePanelSummary {
  panel_id: string;
  scene_summary: string;
  characters: string[];
  emotion: string;
  dialogues: SceneDialogue[];
  is_story: boolean;
  skip_reason: string;
}

export interface ChapterMetadataSuggestion {
  title: string;
  description: string;
  tags: string[];
}

export type TtsBackend = "open_ai" | "gemini" | "custom" | "local";
export interface LocalVoiceCatalog {
  engine: "edge" | "vieneu";
  installed: boolean;
  version: string | null;
  default_voice: string;
  voices: Array<{ id: string; name: string; description: string; gender: string }>;
  message: string | null;
}
export type MotionPreset =
  | "scroll_down"
  | "zoom_in"
  | "zoom_out"
  | "pan_left"
  | "pan_right"
  | "pan_down"
  | "static";

export interface TtsConfig {
  backend: TtsBackend;
  model: string;
  voice: string;
  speed: number;
  pitch: number;
  volume: number;
  instructions: string;
}

export interface TimelineClip {
  panel_id: string;
  image_abs_path: string;
  bbox: PanelBbox | null;
  duration_ms: number;
  motion: MotionPreset;
}

export interface TimelineSegment {
  segment_id: string;
  idx: number;
  text: string;
  audio_abs_path: string | null;
  duration_ms: number;
  pause_ms: number;
  motion: MotionPreset;
  clips: TimelineClip[];
}

export type LogoPosition =
  | "top_left"
  | "top_right"
  | "bottom_left"
  | "bottom_right";

export interface TimelineDocument {
  chapter_id: string;
  fps: number;
  width: number;
  height: number;
  bgm_path: string | null;
  bgm_volume: number;
  burn_subtitles: boolean;
  logo_path?: string | null;
  logo_position?: LogoPosition;
  logo_opacity?: number;
  intro?: VideoCard;
  outro?: VideoCard;
  segments: TimelineSegment[];
}

export interface FilteredPanelReason {
  panel_id: string;
  reason: string;
}

export interface FilterPanelsResult {
  checked_count: number;
  removed_count: number;
  removed: FilteredPanelReason[];
}

export interface RenderResult {
  output_abs_path: string;
  srt_abs_path: string;
  encoder_used: string;
  segments_rendered: number;
  segments_reused_from_cache: number;
  total_duration_ms: number;
  thumbnail_warning?: string | null;
}

export interface ThumbnailSource {
  id: string;
  label: string;
  image_abs_path: string;
  width: number;
  height: number;
  bbox: PanelBbox | null;
}

export interface ThumbnailVariant {
  id: string;
  label: string;
  abs_path: string;
  width: number;
  height: number;
  bytes: number;
}

export interface ThumbnailSet {
  title: string;
  badge: string;
  source_ids: string[];
  variants: ThumbnailVariant[];
  selected_variant: string;
  primary_abs_path: string;
}

export interface YoutubeStatus {
  client_configured: boolean;
  connected: boolean;
  client_id_last4: string | null;
  channel: { id: string; title: string } | null;
}

export type YoutubePrivacy = "private" | "unlisted" | "public";

export interface YoutubePlaylist {
  id: string;
  title: string;
  privacy: string;
  item_count: number;
}

export interface PublishDocument {
  title: string;
  description: string;
  tags: string[];
  category_id: string;
  privacy: YoutubePrivacy;
  publish_at: string | null;
  made_for_kids: boolean | null;
  contains_synthetic_media: boolean;
  notify_subscribers: boolean;
  upload_thumbnail: boolean;
  playlist_id?: string | null;
}

export interface YoutubeUploadRecord {
  video_id: string | null;
  status: "uploading" | "finalizing" | "completed" | "expired" | "abandoned" | "unknown";
  title: string;
  privacy: string;
  bytes_sent: number;
  total_bytes: number;
  thumbnail_set: boolean;
  updated_at: string;
}

export interface PublishState {
  document: PublishDocument;
  video: { abs_path: string; size_bytes: number } | null;
  thumbnail_abs_path: string | null;
  uploads: YoutubeUploadRecord[];
  uploading: boolean;
}

export interface YoutubeUploadResult {
  video_id: string;
  watch_url: string;
  studio_url: string;
  privacy: string;
  thumbnail_set: boolean;
  playlist_added?: boolean;
  warnings: string[];
  resumed: boolean;
}

export interface ShortPublishItem {
  clip_id: string;
  index: number;
  hook_title: string;
  start_segment_idx: number;
  end_segment_idx: number;
  duration_ms: number;
  document: PublishDocument;
  video: { abs_path: string; size_bytes: number } | null;
  uploads: YoutubeUploadRecord[];
  uploading: boolean;
}

export interface ChapterShortsPublishState {
  chapter_id: string;
  items: ShortPublishItem[];
}

export interface ShortPublishDraftInput {
  clip_id: string;
  document: PublishDocument;
}

export interface BatchShortPublishItemResult {
  clip_id: string;
  index: number;
  title: string;
  ok: boolean;
  result: YoutubeUploadResult | null;
  error: string | null;
}

export interface BatchShortPublishResult {
  succeeded: number;
  failed: number;
  items: BatchShortPublishItemResult[];
}

export interface ThumbnailEditor {
  title: string;
  badge: string;
  sources: ThumbnailSource[];
  generated: ThumbnailSet | null;
}

export interface FfmpegCapabilities {
  ffmpeg_path: string | null;
  ffprobe_path: string | null;
  has_nvenc: boolean;
  recommended_encoder: string;
}

export interface ImportChapterResult {
  chapter: Chapter;
  imported_count: number;
  skipped_duplicates: number;
  failed_downloads: number;
  pages: PageItem[];
}

export interface DiscoveredWebChapter {
  number: number;
  number_text: string;
  url: string;
}

export interface BatchWebChapterInput {
  number: string;
  url: string;
}

export interface DiscoveredLocalChapter {
  number: string;
  name: string;
  path: string;
  image_count: number;
}

export interface BatchLocalChapterInput {
  number: string;
  path: string;
}

export interface BatchImportChapterOutcome {
  number: string;
  ok: boolean;
  page_count: number;
  error: string | null;
}

export interface BatchImportResult {
  succeeded: number;
  failed: number;
  items: BatchImportChapterOutcome[];
}

export interface JobRecord {
  id: string;
  chapter_id: string;
  series_name?: string | null;
  chapter_number?: string | null;
  step: string;
  item_key: string;
  runner?: RunnerOrigin;
  status: JobStatus;
  attempts: number;
  input_hash: string;
  output_ref: string | null;
  error: string | null;
  started_at: string | null;
  finished_at: string | null;
  created_at: string;
}

export type JobProgressEvent =
  | {
      event: "updated";
      data: {
        jobId: string;
        chapterId: string;
        step: string;
        itemKey: string;
        status: JobStatus;
        pct: number;
        message: string | null;
      };
    }
  | {
      event: "budgetExceeded";
      data: {
        scope: string;
        spentUsd: number;
        limitUsd: number;
      };
    };

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function toAssetUrl(absPath: string): string {
  return isTauriRuntime() ? convertFileSrc(absPath) : absPath;
}

export const tauriApi = {
  listLocalTtsVoices: (engine: "edge" | "vieneu") => invoke<LocalVoiceCatalog>("list_local_tts_voices", { engine }),
  getBootstrapInfo: () => invoke<BootstrapInfo>("get_bootstrap_info"),
  getSettings: () => invoke<AppSettings>("get_settings"),
  updateSettings: (settings: AppSettings) =>
    invoke<AppSettings>("update_settings", { settings }),
  listApiKeyStatuses: () => invoke<KeyStatus[]>("list_api_key_statuses"),
  saveApiKey: (provider: ProviderId, apiKey: string, customProviderId?: string | null) =>
    invoke<KeyStatus>("save_api_key", { provider, apiKey, customProviderId: customProviderId ?? null }),
  verifyProviderKey: (provider: ProviderId, customBaseUrl?: string | null, customProviderId?: string | null) =>
    invoke<ProviderCheckResult>("verify_provider_key", {
      provider,
      customBaseUrl: customBaseUrl ?? null,
      customProviderId: customProviderId ?? null,
    }),
  listSeries: () => invoke<Series[]>("list_series"),
  saveProjectSettings: (params: {
    seriesId: string; name: string; sourceLang: string; readingDir: ReadingDirection;
    stylePrompt: string; audioMode: AudioMode; settings: ProjectSettings;
  }) => invoke<Series>("save_project_settings", params),
  setChapterAudioMode: (chapterId: string, audioMode: AudioMode | null) =>
    invoke<Chapter>("set_chapter_audio_mode", { chapterId, audioMode }),
  updateDialogueDelivery: (params: {
    chapterId: string; regionId: string; speakerId: string | null; emotion: string;
    textKind: TextRegionRecord["text_kind"];
  }) => invoke<TextRegionRecord[]>("update_dialogue_delivery", params),
  updateSegmentDelivery: (params: {
    chapterId: string; segmentId: string; speakerId: string | null; emotion: string;
  }) => invoke<ScriptSegmentRecord[]>("update_segment_delivery", params),
  createSeries: (params: {
    name: string;
    sourceLang: string;
    readingDir: ReadingDirection;
    stylePrompt: string;
  }) => invoke<Series>("create_series", params),
  updateSeriesConfig: (params: {
    seriesId: string;
    sourceLang: string;
    readingDir: ReadingDirection;
    stylePrompt: string;
  }) => invoke<Series>("update_series_config", params),
  listChapters: (seriesId: string) =>
    invoke<Chapter[]>("list_chapters", { seriesId }),
  importChapterFromPath: (params: {
    seriesId: string;
    chapterNumber: string;
    chapterTitle: string;
    sourcePath: string;
  }) => invoke<ImportChapterResult>("import_chapter_from_path", params),
  importChapterFromUrl: (params: {
    seriesId: string;
    chapterNumber: string;
    chapterTitle: string;
    url: string;
    urlFilter?: string | null;
    minDimension?: number;
  }) => invoke<ImportChapterResult>("import_chapter_from_url", params),
  listChapterPages: (chapterId: string) =>
    invoke<PageItem[]>("list_chapter_pages", { chapterId }),
  reorderChapterPages: (chapterId: string, orderedPageIds: string[]) =>
    invoke<PageItem[]>("reorder_chapter_pages", { chapterId, orderedPageIds }),
  deleteChapterPage: (chapterId: string, pageId: string) =>
    invoke<PageItem[]>("delete_chapter_page", { chapterId, pageId }),
  cropChapterPage: (params: {
    chapterId: string;
    pageId: string;
    x: number;
    y: number;
    width: number;
    height: number;
  }) => invoke<PageItem[]>("crop_chapter_page", params),
  cutChapterPageBand: (params: {
    chapterId: string;
    pageId: string;
    yStart: number;
    yEnd: number;
  }) => invoke<PageItem[]>("cut_chapter_page_band", params),
  restoreChapterPageOriginal: (chapterId: string, pageId: string) =>
    invoke<PageItem[]>("restore_chapter_page_original", { chapterId, pageId }),
  hasChapterPageBackup: (pageId: string) =>
    invoke<boolean>("has_chapter_page_backup", { pageId }),
  batchCropChapterPages: (params: {
    chapterId: string;
    pageIds: string[];
    xPct: number;
    yPct: number;
    wPct: number;
    hPct: number;
  }) => invoke<PageItem[]>("batch_crop_chapter_pages", params),
  batchCutChapterPagesBand: (params: {
    chapterId: string;
    pageIds: string[];
    yStartPct: number;
    yEndPct: number;
  }) => invoke<PageItem[]>("batch_cut_chapter_pages_band", params),
  discoverWebChapters: (url: string, linkFilter?: string | null) =>
    invoke<DiscoveredWebChapter[]>("discover_web_chapters", {
      url,
      linkFilter: linkFilter ?? null,
    }),
  batchImportChaptersFromUrl: (params: {
    seriesId: string;
    items: BatchWebChapterInput[];
    urlFilter?: string | null;
    minDimension?: number;
  }) => invoke<BatchImportResult>("batch_import_chapters_from_url", params),
  discoverLocalBatchChapters: (parentPath: string) =>
    invoke<DiscoveredLocalChapter[]>("discover_local_batch_chapters", { parentPath }),
  batchImportChaptersFromPath: (params: {
    seriesId: string;
    items: BatchLocalChapterInput[];
  }) => invoke<BatchImportResult>("batch_import_chapters_from_path", params),
  listPagePanels: (pageId: string) =>
    invoke<PanelRecord[]>("list_page_panels", { pageId }),
  detectPagePanels: (pageId: string, readingDir: ReadingDirection) =>
    invoke<PanelRecord[]>("detect_page_panels", { pageId, readingDir }),
  savePagePanels: (chapterId: string, pageId: string, panels: PanelRecord[]) =>
    invoke<PanelRecord[]>("save_page_panels", { chapterId, pageId, panels }),
  filterNonStoryPanels: (chapterId: string) =>
    invoke<FilterPanelsResult>("filter_non_story_panels", { chapterId }),
  listVisualDecisions: (chapterId: string) =>
    invoke<VisualDecision[]>("list_visual_decisions", { chapterId }),
  restoreVisual: (chapterId: string, visualId: string) =>
    invoke<VisualDecision[]>("restore_visual", { chapterId, visualId }),
  excludeVisual: (chapterId: string, pageId: string, panelId?: string | null, reason?: string) =>
    invoke<VisualDecision[]>("exclude_visual", { chapterId, pageId, panelId: panelId ?? null, reason: reason ?? "" }),
  listPageTextRegions: (pageId: string) =>
    invoke<TextRegionRecord[]>("list_page_text_regions", { pageId }),
  detectPageText: (pageId: string, lang: string) =>
    invoke<TextRegionRecord[]>("detect_page_text", { pageId, lang }),
  updateTextRegion: (params: {
    chapterId: string;
    regionId: string;
    srcText: string;
    translation?: string | null;
  }) => invoke<TextRegionRecord>("update_text_region", params),
  deleteTextRegion: (pageId: string, regionId: string) =>
    invoke<TextRegionRecord[]>("delete_text_region", { pageId, regionId }),
  mergeTextRegions: (pageId: string, regionIds: string[]) =>
    invoke<TextRegionRecord[]>("merge_text_regions", { pageId, regionIds }),
  getPageClean: (pageId: string) =>
    invoke<PageCleanInfo>("get_page_clean", { pageId }),
  savePageMask: (pageId: string, base64Png: string) =>
    invoke<PageCleanInfo>("save_page_mask", { pageId, base64Png }),
  runInpaintPage: (params: {
    pageId: string;
    useUserMaskOnly: boolean;
    maxTileSize?: number;
  }) => invoke<PageCleanInfo>("run_inpaint_page", params),
  listCharacters: (seriesId: string) =>
    invoke<CharacterRecord[]>("list_characters", { seriesId }),
  getNovelPlot: (chapterId: string) => invoke<string>("get_novel_plot", { chapterId }),
  saveNovelPlot: (chapterId: string, plot: string, expectedRevision: number) => invoke<void>("save_novel_plot", { chapterId, plot, expectedRevision }),
  getStoryMemory: (seriesId: string) => invoke<StoryMemoryState>("get_story_memory", { seriesId }),
  generateStoryMemory: (chapterId: string, force = false) => invoke<ChapterMemory>("generate_story_memory", { chapterId, force }),
  saveStoryMemory: (chapterId: string, document: MemoryDocument, expectedRevision: number) => invoke<ChapterMemory>("save_story_memory", { chapterId, document, expectedRevision }),
  deleteStoryMemory: (chapterId: string, expectedRevision: number) => invoke<void>("delete_story_memory", { chapterId, expectedRevision }),
  mergeStoryCharacters: (seriesId: string, sourceId: string, targetId: string, expectedRevision: number) => invoke<CharacterRecord>("merge_story_characters", { seriesId, sourceId, targetId, expectedRevision }),
  approveStaleStoryMemories: (seriesId: string, expectedRevision: number) => invoke<number>("approve_stale_story_memories", { seriesId, expectedRevision }),
  upsertCharacter: (params: {
    id?: string | null;
    seriesId: string;
    name: string;
    aliases: string[];
    description: string;
    refPanelIds: string[];
    profile?: CharacterProfile;
  }) => invoke<CharacterRecord>("upsert_character", params),
  deleteCharacter: (characterId: string) =>
    invoke<void>("delete_character", { characterId }),
  updateSeriesGlossary: (seriesId: string, glossaryJson: string) =>
    invoke<Series>("update_series_glossary", { seriesId, glossaryJson }),
  listChapterTextRegions: (chapterId: string) =>
    invoke<TextRegionRecord[]>("list_chapter_text_regions", { chapterId }),
  listChapterPanels: (chapterId: string) =>
    invoke<PanelRecord[]>("list_chapter_panels", { chapterId }),
  runVisionScene: (chapterId: string, redoAll: boolean) =>
    invoke<ScenePanelSummary[]>("run_vision_scene", { chapterId, redoAll }),
  runTranslate: (chapterId: string, redoAll: boolean) =>
    invoke<TextRegionRecord[]>("run_translate", { chapterId, redoAll }),
  runVisionTranslate: (chapterId: string, redoAll: boolean) =>
    invoke<TextRegionRecord[]>("run_vision_translate", { chapterId, redoAll }),
  listScriptSegments: (chapterId: string) =>
    invoke<ScriptSegmentRecord[]>("list_script_segments", { chapterId }),
  runGenerateScript: (
    chapterId: string,
    targetMinutes: number,
    redoAll: boolean,
    confirmModeChange = false
  ) =>
    invoke<ScriptSegmentRecord[]>("run_generate_script", {
      chapterId,
      targetMinutes,
      redoAll,
      confirmModeChange,
    }),
  runScriptWithSpeech: (
    chapterId: string,
    targetMinutes: number,
    redoAll: boolean,
    confirmModeChange: boolean,
    tts: TtsConfig
  ) =>
    invoke<ScriptSegmentRecord[]>("run_script_with_speech", {
      chapterId,
      targetMinutes,
      redoAll,
      confirmModeChange,
      tts,
    }),
  updateScriptSegment: (params: {
    chapterId: string;
    segmentId: string;
    text: string;
    panelIds?: string[] | null;
  }) => invoke<ScriptSegmentRecord>("update_script_segment", params),
  rewriteScriptSegment: (params: {
    chapterId: string;
    segmentId: string;
    instruction: string;
  }) => invoke<ScriptSegmentRecord>("rewrite_script_segment", params),
  deleteScriptSegment: (chapterId: string, segmentId: string) =>
    invoke<ScriptSegmentRecord[]>("delete_script_segment", {
      chapterId,
      segmentId,
    }),
  reorderScriptSegments: (chapterId: string, orderedIds: string[]) =>
    invoke<ScriptSegmentRecord[]>("reorder_script_segments", {
      chapterId,
      orderedIds,
    }),
  getChapterCost: (chapterId: string) =>
    invoke<ChapterCostSummary>("get_chapter_cost", { chapterId }),
  generateChapterMetadata: (chapterId: string) =>
    invoke<ChapterMetadataSuggestion>("generate_chapter_metadata", { chapterId }),
  generateCompilationMetadata: (compilationId: string) =>
    invoke<ChapterMetadataSuggestion>("generate_compilation_metadata", { compilationId }),
  getChapterThumbnails: (chapterId: string) => invoke<ThumbnailEditor>("get_chapter_thumbnails", { chapterId }),
  generateChapterThumbnails: (chapterId: string, title: string, badge: string, sourceIds: string[]) =>
    invoke<ThumbnailSet>("generate_chapter_thumbnails", { chapterId, title, badge, sourceIds }),
  selectChapterThumbnail: (chapterId: string, variantId: string) =>
    invoke<ThumbnailSet>("select_chapter_thumbnail", { chapterId, variantId }),
  getCompilationThumbnails: (compilationId: string) =>
    invoke<ThumbnailEditor>("get_compilation_thumbnails", { compilationId }),
  generateCompilationThumbnails: (compilationId: string, title: string, badge: string, sourceIds: string[]) =>
    invoke<ThumbnailSet>("generate_compilation_thumbnails", { compilationId, title, badge, sourceIds }),
  selectCompilationThumbnail: (compilationId: string, variantId: string) =>
    invoke<ThumbnailSet>("select_compilation_thumbnail", { compilationId, variantId }),
  getFfmpegCapabilities: () =>
    invoke<FfmpegCapabilities>("get_ffmpeg_capabilities"),
  resolveWorkspaceFile: (relPath: string) =>
    invoke<string>("resolve_workspace_file", { relPath }),
  synthesizeSegmentTts: (params: {
    chapterId: string;
    segmentId: string;
    config: TtsConfig;
  }) => invoke<ScriptSegmentRecord>("synthesize_segment_tts", params),
  previewTtsVoice: (config: TtsConfig, sampleText?: string | null) =>
    invoke<string>("preview_tts_voice", { config, sampleText: sampleText ?? null }),
  synthesizeChapterTts: (chapterId: string, config: TtsConfig) =>
    invoke<ScriptSegmentRecord[]>("synthesize_chapter_tts", {
      chapterId,
      config,
    }),
  buildChapterTimeline: (chapterId: string) =>
    invoke<TimelineDocument>("build_chapter_timeline", { chapterId }),
  getChapterTimeline: (chapterId: string) =>
    invoke<TimelineDocument | null>("get_chapter_timeline", { chapterId }),
  getChapterCoverage: (chapterId: string) =>
    invoke<ChapterCoverage>("get_chapter_coverage", { chapterId }),
  saveChapterTimeline: (timeline: TimelineDocument) =>
    invoke<TimelineDocument>("save_chapter_timeline", { timeline }),
  generateChapterSrt: (chapterId: string) =>
    invoke<string>("generate_chapter_srt", { chapterId }),
  renderChapterVideo: (chapterId: string, preview540p: boolean) =>
    invoke<RenderResult>("render_chapter_video", { chapterId, preview540p }),
  getChapterShortsPlan: (chapterId: string) =>
    invoke<ShortsPlanDocument | null>("get_chapter_shorts_plan", { chapterId }),
  planChapterShorts: (
    chapterId: string,
    settings: ShortsSettings | null = null,
    forceAi = false
  ) =>
    invoke<ShortsPlanDocument>("plan_chapter_shorts", {
      chapterId,
      settings,
      forceAi,
    }),
  saveChapterShortsPlan: (plan: ShortsPlanDocument) =>
    invoke<ShortsPlanDocument>("save_chapter_shorts_plan", { plan }),
  renderChapterShorts: (chapterId: string, clipIds: string[] | null = null) =>
    invoke<RenderShortsResult>("render_chapter_shorts", { chapterId, clipIds }),
  deleteShortClipVideo: (chapterId: string, clipId: string) =>
    invoke<ShortsPlanDocument>("delete_short_clip_video", { chapterId, clipId }),
  getGoogleDriveStatus: () =>
    invoke<GoogleDriveStatus>("get_google_drive_status"),
  saveGoogleDriveCredentials: (params: {
    clientId?: string | null;
    clientSecret?: string | null;
    refreshToken?: string | null;
  }) => invoke<GoogleDriveStatus>("save_google_drive_credentials", params),
  clearGoogleDriveCredentials: () =>
    invoke<GoogleDriveStatus>("clear_google_drive_credentials"),
  testGoogleDriveConnection: () =>
    invoke<GoogleDriveCheckResult>("test_google_drive_connection"),
  uploadChapterToGoogleDrive: (params: {
    chapterId: string;
    preview540p: boolean;
    filePath?: string | null;
  }) => invoke<GoogleDriveUploadResult>("upload_chapter_to_google_drive", params),
  uploadCompilationToGoogleDrive: (compilationId: string) =>
    invoke<GoogleDriveUploadResult>("upload_compilation_to_google_drive", { compilationId }),
  uploadChapterShortsToDrive: (params: {
    chapterId: string;
    clipIds?: string[] | null;
    deleteLocalOverride?: boolean | null;
  }) => invoke<BatchShortsDriveUploadResult>("upload_chapter_shorts_to_drive", params),
  listChapterDriveUploads: (chapterId: string) =>
    invoke<DriveUploadRecord[]>("list_chapter_drive_uploads", { chapterId }),
  previewUploadedLocalCleanup: (params?: {
    chapterId?: string | null;
    includeRenderCache?: boolean;
    includeUnuploaded?: boolean;
  }) => invoke<LocalCleanupPreview>("preview_uploaded_local_cleanup", params ?? {}),
  cleanupUploadedLocalFiles: (params?: {
    chapterId?: string | null;
    includeRenderCache?: boolean;
    kindFilter?: string | null;
    includeUnuploaded?: boolean;
  }) => invoke<LocalCleanupResult>("cleanup_uploaded_local_files", params ?? {}),
  getSeriesTrigger: (seriesId: string) =>
    invoke<SeriesTrigger | null>("get_series_trigger", { seriesId }),
  saveSeriesTrigger: (config: SeriesTriggerConfig, grouping: SeriesGrouping) =>
    invoke<SeriesTrigger>("save_series_trigger", { config, grouping }),
  checkSeriesTrigger: (seriesId: string) =>
    invoke<TriggerCheckResult>("check_series_trigger", { seriesId }),
  startAutoRun: (chapterId: string, confirmOverwrite: boolean, freshRebuild = false) =>
    invoke<AutoRun>("start_auto_run", { chapterId, confirmOverwrite, freshRebuild }),
  listAutoRuns: () => invoke<AutoRun[]>("list_auto_runs"),
  cancelAutoRun: (runId: string) => invoke<boolean>("cancel_auto_run", { runId }),
  getSeriesOverview: (seriesId: string) =>
    invoke<ChapterOverview[]>("get_series_overview", { seriesId }),
  getChapterFolder: (chapterId: string) =>
    invoke<string>("get_chapter_folder", { chapterId }),
  updateChapter: (chapterId: string, number: string, title: string) =>
    invoke<Chapter>("update_chapter", { chapterId, number, title }),
  deleteChapter: (chapterId: string) => invoke<string[]>("delete_chapter", { chapterId }),
  deleteSeries: (seriesId: string) => invoke<string[]>("delete_series", { seriesId }),
  deleteChapterVideo: (chapterId: string, preview540p: boolean) =>
    invoke<void>("delete_chapter_video", { chapterId, preview540p }),
  deleteAutoRuns: (runId: string | null, runner?: RunnerOrigin) =>
    invoke<number>("delete_auto_runs", { runId, runner: runner ?? null }),
  getSeriesGrouping: (seriesId: string) =>
    invoke<SeriesGrouping>("get_series_grouping", { seriesId }),
  listCompilations: () => invoke<Compilation[]>("list_compilations"),
  createCompilations: (seriesId: string, from: number, to: number, step: number | null) =>
    invoke<Compilation[]>("create_compilations", { seriesId, from, to, step }),
  retryCompilation: (id: string) => invoke<void>("retry_compilation", { id }),
  cancelCompilation: (id: string) => invoke<boolean>("cancel_compilation", { id }),
  deleteCompilation: (id: string) => invoke<string | null>("delete_compilation", { id }),
  deleteSeriesTrigger: (seriesId: string) =>
    invoke<void>("delete_series_trigger", { seriesId }),
  listJobs: (chapterId?: string, runner?: RunnerOrigin) =>
    invoke<JobRecord[]>("list_jobs", { chapterId: chapterId ?? null, runner: runner ?? null }),
  readRuntimeLog: (runner: RunnerOrigin, maxLines = 400) =>
    invoke<RuntimeLogSnapshot>("read_runtime_log", { runner, maxLines }),
  clearRuntimeLog: (runner: RunnerOrigin) =>
    invoke<void>("clear_runtime_log", { runner }),
  getAgentActivity: () => invoke<boolean>("get_agent_activity"),
  getYoutubeStatus: () => invoke<YoutubeStatus>("get_youtube_status"),
  saveYoutubeClient: (clientId: string, clientSecret: string) =>
    invoke<YoutubeStatus>("save_youtube_client", { clientId, clientSecret }),
  connectYoutube: () => invoke<YoutubeStatus>("connect_youtube"),
  cancelYoutubeConnect: () => invoke<void>("cancel_youtube_connect"),
  disconnectYoutube: () => invoke<YoutubeStatus>("disconnect_youtube"),
  getYoutubePublishState: (chapterId: string) =>
    invoke<PublishState>("get_youtube_publish_state", { chapterId }),
  saveYoutubePublishDocument: (chapterId: string, document: PublishDocument) =>
    invoke<void>("save_youtube_publish_document", { chapterId, document }),
  publishChapterToYoutube: (chapterId: string, allowDuplicate: boolean) =>
    invoke<YoutubeUploadResult>("publish_chapter_to_youtube", { chapterId, allowDuplicate }),
  setYoutubeThumbnail: (chapterId: string, videoId: string) =>
    invoke<void>("set_youtube_thumbnail", { chapterId, videoId }),
  getCompilationYoutubePublishState: (compilationId: string) =>
    invoke<PublishState>("get_compilation_youtube_publish_state", { compilationId }),
  saveCompilationYoutubePublishDocument: (compilationId: string, document: PublishDocument) =>
    invoke<void>("save_compilation_youtube_publish_document", { compilationId, document }),
  publishCompilationToYoutube: (compilationId: string, allowDuplicate: boolean) =>
    invoke<YoutubeUploadResult>("publish_compilation_to_youtube", { compilationId, allowDuplicate }),
  setCompilationYoutubeThumbnail: (compilationId: string, videoId: string) =>
    invoke<void>("set_compilation_youtube_thumbnail", { compilationId, videoId }),
  getChapterShortsYoutubePublishState: (chapterId: string) =>
    invoke<ChapterShortsPublishState>("get_chapter_shorts_youtube_publish_state", { chapterId }),
  saveShortYoutubePublishDocument: (
    chapterId: string,
    clipId: string,
    document: PublishDocument
  ) =>
    invoke<void>("save_short_youtube_publish_document", { chapterId, clipId, document }),
  saveChapterShortsYoutubePublishDocuments: (
    chapterId: string,
    drafts: ShortPublishDraftInput[]
  ) =>
    invoke<void>("save_chapter_shorts_youtube_publish_documents", { chapterId, drafts }),
  publishShortToYoutube: (chapterId: string, clipId: string, allowDuplicate: boolean) =>
    invoke<YoutubeUploadResult>("publish_short_to_youtube", {
      chapterId,
      clipId,
      allowDuplicate,
    }),
  publishChapterShortsToYoutube: (
    chapterId: string,
    clipIds: string[],
    allowDuplicate: boolean
  ) =>
    invoke<BatchShortPublishResult>("publish_chapter_shorts_to_youtube", {
      chapterId,
      clipIds,
      allowDuplicate,
    }),
  listYoutubePlaylists: () => invoke<YoutubePlaylist[]>("list_youtube_playlists"),
  createYoutubePlaylist: (params: {
    title: string;
    description?: string | null;
    privacy?: YoutubePrivacy | null;
  }) =>
    invoke<YoutubePlaylist>("create_youtube_playlist", {
      title: params.title,
      description: params.description ?? null,
      privacy: params.privacy ?? null,
    }),
  addYoutubeVideoToPlaylist: (playlistId: string, videoId: string) =>
    invoke<void>("add_youtube_video_to_playlist", { playlistId, videoId }),
  cancelJob: (jobId: string) => invoke<boolean>("cancel_job", { jobId }),
  retryJob: (jobId: string) => invoke<boolean>("retry_job", { jobId }),
  subscribeJobs: async (onMessage: (evt: JobProgressEvent) => void) => {
    const channel = new Channel<JobProgressEvent>();
    channel.onmessage = onMessage;
    await invoke("subscribe_jobs", { onEvent: channel });
  },
};
