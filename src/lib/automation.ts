import type { AutomationSettings, SeriesGrouping, SeriesTriggerConfig } from "./tauriApi";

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
};

export function autoStepLabel(step: string): string {
  return STEP_LABELS[step] ?? step;
}

export function defaultAutomationSettings(): AutomationSettings {
  return {
    split_panels: true, clean_text: true, local_ocr: true, target_minutes: 5, resolution: "uhd4k", motion: "static",
    burn_subtitles: true, bgm_path: null, bgm_volume: 0.12, logo_path: null,
    logo_position: "top_right", logo_opacity: 0.85, upload_drive: true, overlap_chapters: false,
  };
}

export function defaultGrouping(seriesId: string): SeriesGrouping {
  return { series_id: seriesId, group_size: 1, range_start: null, range_end: null, merge_partial: false };
}

export function defaultTrigger(seriesId: string): SeriesTriggerConfig {
  return {
    series_id: seriesId, enabled: true, mode: "list", source_url: "", link_filter: "",
    image_filter: "", min_dimension: 250, min_pages: 3, interval_minutes: 60, max_per_check: 3,
    auto_produce: true, last_chapter: null,
  };
}
