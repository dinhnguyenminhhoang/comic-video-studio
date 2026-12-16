import type { AutomationSettings, SeriesGrouping, SeriesTriggerConfig, TriggerSource } from "./tauriApi";

const STEP_LABELS: Record<string, string> = {
  preflight: "Kiểm tra cấu hình",
  reset: "Xóa dữ liệu cũ",
  panel_split: "Tách khung",
  ocr: "Phát hiện chữ",
  inpaint: "Xóa chữ",
  vision: "AI hiểu ảnh",
  translate: "Dịch thoại",
  script: "Tạo kịch bản",
  tts: "Tạo giọng đọc",
  timeline: "Dựng timeline",
  render: "Render video",
  shorts: "Tạo Video Short",
  upload: "Đẩy Google Drive",
  youtube: "Đăng YouTube",
};

export function autoStepLabel(step: string): string {
  return STEP_LABELS[step] ?? step;
}

export function defaultAutoCropConfig() {
  return {
    enabled: false,
    first_page_top_pct: 0,
    last_page_bottom_pct: 0,
    all_pages_top_pct: 0,
    all_pages_bottom_pct: 0,
  };
}

export function defaultAutomationSettings(): AutomationSettings {
  return {
    split_panels: true, clean_text: true, local_ocr: true, target_minutes: 5, resolution: "uhd4k", motion: "static",
    burn_subtitles: true, bgm_path: null, bgm_volume: 0.12, logo_path: null,
    logo_position: "top_right", logo_opacity: 0.85, upload_drive: true, overlap_chapters: false,
    upload_youtube: false, upload_youtube_shorts: false, youtube_ai_metadata: true,
    youtube_privacy: "public", youtube_category_id: "24", youtube_playlist_id: null,
    youtube_made_for_kids: false, youtube_notify_subscribers: true,
    youtube_schedule_mode: "immediate", youtube_schedule_interval_hours: 4,
    youtube_daily_slots: "11:30, 19:30",
    auto_crop: defaultAutoCropConfig(),
  };
}

export const MAX_GROUP_SIZE = 100;

export function defaultGrouping(seriesId: string): SeriesGrouping {
  return { series_id: seriesId, group_size: 1, range_start: null, range_end: null, merge_partial: false };
}

export function defaultTriggerSource(partial?: Partial<TriggerSource>): TriggerSource {
  return {
    enabled: true,
    label: "",
    mode: "list",
    source_url: "",
    link_filter: "",
    image_filter: "",
    ...partial,
  };
}

export function defaultTrigger(seriesId: string): SeriesTriggerConfig {
  return {
    series_id: seriesId, enabled: true, mode: "list", source_url: "", link_filter: "",
    image_filter: "", sources: [defaultTriggerSource()], min_dimension: 250, min_pages: 3,
    interval_minutes: 60, max_per_check: 3, auto_produce: true, last_chapter: null,
  };
}
