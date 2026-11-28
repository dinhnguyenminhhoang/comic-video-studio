import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";

export type ReadingDirection = "rtl" | "ltr" | "vertical";
export type ProviderId = "open_ai" | "anthropic" | "gemini";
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

export interface AppSettings {
  workspace_root: string | null;
  api_concurrency: number;
  budgets: BudgetConfig;
  task_profiles: Record<string, TaskProfile>;
}

export interface Series {
  id: string;
  slug: string;
  name: string;
  source_lang: string;
  reading_dir: ReadingDirection;
  style_prompt: string;
  glossary_json: string;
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
  page_count: number;
  created_at: string;
  updated_at: string;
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

export interface ImportChapterResult {
  chapter: Chapter;
  imported_count: number;
  skipped_duplicates: number;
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
  getBootstrapInfo: () => invoke<BootstrapInfo>("get_bootstrap_info"),
  getSettings: () => invoke<AppSettings>("get_settings"),
  updateSettings: (settings: AppSettings) =>
    invoke<AppSettings>("update_settings", { settings }),
  listApiKeyStatuses: () => invoke<KeyStatus[]>("list_api_key_statuses"),
  saveApiKey: (provider: ProviderId, apiKey: string) =>
    invoke<KeyStatus>("save_api_key", { provider, apiKey }),
  verifyProviderKey: (provider: ProviderId) =>
    invoke<ProviderCheckResult>("verify_provider_key", { provider }),
  listSeries: () => invoke<Series[]>("list_series"),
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
  listChapterPages: (chapterId: string) =>
    invoke<PageItem[]>("list_chapter_pages", { chapterId }),
  reorderChapterPages: (chapterId: string, orderedPageIds: string[]) =>
    invoke<PageItem[]>("reorder_chapter_pages", { chapterId, orderedPageIds }),
  deleteChapterPage: (chapterId: string, pageId: string) =>
    invoke<PageItem[]>("delete_chapter_page", { chapterId, pageId }),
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
