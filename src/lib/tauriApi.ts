import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";

export type ReadingDirection = "rtl" | "ltr" | "vertical";
export type AudioMode = "narration" | "dubbing";

export interface Pronunciation { written: string; spoken: string }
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
export interface AutomationSettings {
  split_panels: boolean;
  clean_text: boolean;
  local_ocr: boolean;
  target_minutes: number;
  motion: MotionPreset;
  burn_subtitles: boolean;
  bgm_path: string | null;
  bgm_volume: number;
  logo_path: string | null;
  logo_position: LogoPosition;
  logo_opacity: number;
  upload_drive: boolean;
}
export type TriggerMode = "list" | "template";
export interface SeriesTriggerConfig {
  series_id: string;
  enabled: boolean;
  mode: TriggerMode;
  source_url: string;
  link_filter: string;
  image_filter: string;
  min_dimension: number;
  min_pages: number;
  interval_minutes: number;
  max_per_check: number;
  auto_produce: boolean;
  last_chapter: number | null;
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
export interface AutoRun {
  id: string;
  chapter_id: string;
  chapter_number: string;
  series_id: string;
  series_name: string;
  source: "quick" | "trigger";
  status: JobStatus;
  step: string;
  detail: string;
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
  model: string;
  temperature: number;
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
  upload_srt: boolean;
}

export interface GoogleDriveStatus {
  enabled: boolean;
  configured: boolean;
  source: string;
  folder_id: string;
  auto_upload_1080p: boolean;
  upload_srt: boolean;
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
}

export interface AppSettings {
  workspace_root: string | null;
  api_concurrency: number;
  budgets: BudgetConfig;
  provider_base_urls: Partial<Record<ProviderId, string>>;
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

export interface JobRecord {
  id: string;
  chapter_id: string;
  step: string;
  item_key: string;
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
  saveApiKey: (provider: ProviderId, apiKey: string) =>
    invoke<KeyStatus>("save_api_key", { provider, apiKey }),
  verifyProviderKey: (provider: ProviderId, customBaseUrl?: string | null) =>
    invoke<ProviderCheckResult>("verify_provider_key", {
      provider,
      customBaseUrl: customBaseUrl ?? null,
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
  getFfmpegCapabilities: () =>
    invoke<FfmpegCapabilities>("get_ffmpeg_capabilities"),
  resolveWorkspaceFile: (relPath: string) =>
    invoke<string>("resolve_workspace_file", { relPath }),
  synthesizeSegmentTts: (params: {
    chapterId: string;
    segmentId: string;
    config: TtsConfig;
  }) => invoke<ScriptSegmentRecord>("synthesize_segment_tts", params),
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
  getSeriesTrigger: (seriesId: string) =>
    invoke<SeriesTrigger | null>("get_series_trigger", { seriesId }),
  saveSeriesTrigger: (config: SeriesTriggerConfig) =>
    invoke<SeriesTrigger>("save_series_trigger", { config }),
  checkSeriesTrigger: (seriesId: string) =>
    invoke<TriggerCheckResult>("check_series_trigger", { seriesId }),
  startAutoRun: (chapterId: string, confirmOverwrite: boolean) =>
    invoke<AutoRun>("start_auto_run", { chapterId, confirmOverwrite }),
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
  deleteAutoRuns: (runId: string | null) => invoke<number>("delete_auto_runs", { runId }),
  deleteSeriesTrigger: (seriesId: string) =>
    invoke<void>("delete_series_trigger", { seriesId }),
  listJobs: (chapterId?: string) =>
    invoke<JobRecord[]>("list_jobs", { chapterId: chapterId ?? null }),
  cancelJob: (jobId: string) => invoke<boolean>("cancel_job", { jobId }),
  retryJob: (jobId: string) => invoke<boolean>("retry_job", { jobId }),
  subscribeJobs: async (onMessage: (evt: JobProgressEvent) => void) => {
    const channel = new Channel<JobProgressEvent>();
    channel.onmessage = onMessage;
    await invoke("subscribe_jobs", { onEvent: channel });
  },
};
