import { create } from "zustand";
import {
  readSavedChapterSortOrder,
  saveChapterSortOrder,
  sortChapters,
  type ChapterSortOrder,
} from "../lib/chapterOrder";
import type {
  AppSettings,
  AutoRun,
  BootstrapInfo,
  Chapter,
  JobProgressEvent,
  JobRecord,
  KeyStatus,
  PageItem,
  Series,
  TtsConfig,
} from "../lib/tauriApi";

export type JobUpdate = Extract<JobProgressEvent, { event: "updated" }>["data"];

export type WorkspaceTab =
  | "library"
  | "project"
  | "story"
  | "import"
  | "panels"
  | "clean"
  | "translate"
  | "script"
  | "timeline"
  | "shorts"
  | "publish"
  | "automation"
  | "jobs"
  | "settings";

interface AppState {
  activeTab: WorkspaceTab;
  bootstrap: BootstrapInfo | null;
  settings: AppSettings | null;
  keyStatuses: KeyStatus[];
  providerModels: Record<string, string[]>;
  seriesList: Series[];
  selectedSeriesId: string | null;
  chapters: Chapter[];
  chapterSortOrder: ChapterSortOrder;
  selectedChapterId: string | null;
  selectedCompilationId: string | null;
  publishMode: "chapter" | "compilation" | "shorts";
  pages: PageItem[];
  jobs: JobRecord[];
  autoRuns: AutoRun[];
  setAutoRuns: (runs: AutoRun[]) => void;
  lastJobUpdate: JobUpdate | null;
  ttsDrafts: Record<string, TtsConfig>;
  setTtsDraft: (seriesId: string, config: TtsConfig) => void;
  clearTtsDraft: (seriesId: string) => void;

  setLastJobUpdate: (update: JobUpdate) => void;
  setActiveTab: (tab: WorkspaceTab) => void;
  setBootstrap: (info: BootstrapInfo) => void;
  setSettings: (settings: AppSettings) => void;
  setKeyStatuses: (statuses: KeyStatus[]) => void;
  setProviderModels: (providerKey: string, models: string[]) => void;
  setSeriesList: (series: Series[]) => void;
  setSelectedSeriesId: (id: string | null) => void;
  setChapters: (chapters: Chapter[]) => void;
  setChapterSortOrder: (order: ChapterSortOrder) => void;
  toggleChapterSortOrder: () => void;
  setSelectedChapterId: (id: string | null) => void;
  setSelectedCompilationId: (id: string | null) => void;
  setPublishMode: (mode: "chapter" | "compilation" | "shorts") => void;
  setPages: (pages: PageItem[]) => void;
  setJobs: (jobs: JobRecord[]) => void;
}

export const useAppStore = create<AppState>((set) => ({
  activeTab: "library",
  bootstrap: null,
  settings: null,
  keyStatuses: [],
  providerModels: {
    "custom:custom": [],
    open_ai: [],
    anthropic: [],
    gemini: [],
  },
  seriesList: [],
  selectedSeriesId: null,
  chapters: [],
  chapterSortOrder: readSavedChapterSortOrder(),
  selectedChapterId: null,
  selectedCompilationId: null,
  publishMode: "chapter",
  pages: [],
  jobs: [],
  autoRuns: [],
  setAutoRuns: (autoRuns) => set({ autoRuns }),
  lastJobUpdate: null,
  ttsDrafts: {},
  setTtsDraft: (seriesId, config) => set(state => ({ ttsDrafts: { ...state.ttsDrafts, [seriesId]: config } })),
  clearTtsDraft: (seriesId) => set(state => { const next = { ...state.ttsDrafts }; delete next[seriesId]; return { ttsDrafts: next }; }),

  setLastJobUpdate: (lastJobUpdate) => set({ lastJobUpdate }),
  setActiveTab: (activeTab) => set({ activeTab }),
  setBootstrap: (bootstrap) => set({ bootstrap }),
  setSettings: (settings) => set({ settings }),
  setKeyStatuses: (keyStatuses) => set({ keyStatuses }),
  setProviderModels: (provider, models) =>
    set((state) => ({
      providerModels: { ...state.providerModels, [provider]: models },
    })),
  setSeriesList: (seriesList) => set({ seriesList }),
  setSelectedSeriesId: (selectedSeriesId) => set(state => state.selectedSeriesId === selectedSeriesId ? {} : { selectedSeriesId, selectedChapterId: null, selectedCompilationId: null, chapters: [], pages: [] }),
  setChapters: (chapters) => set((state) => ({ chapters: sortChapters(chapters, state.chapterSortOrder) })),
  setChapterSortOrder: (chapterSortOrder) =>
    set((state) => {
      saveChapterSortOrder(chapterSortOrder);
      return {
        chapterSortOrder,
        chapters: sortChapters(state.chapters, chapterSortOrder),
      };
    }),
  toggleChapterSortOrder: () =>
    set((state) => {
      const next: ChapterSortOrder = state.chapterSortOrder === "desc" ? "asc" : "desc";
      saveChapterSortOrder(next);
      return {
        chapterSortOrder: next,
        chapters: sortChapters(state.chapters, next),
      };
    }),
  setSelectedChapterId: (selectedChapterId) => set({ selectedChapterId }),
  setSelectedCompilationId: (selectedCompilationId) => set({ selectedCompilationId }),
  setPublishMode: (publishMode) => set({ publishMode }),
  setPages: (pages) => set({ pages }),
  setJobs: (jobs) => set({ jobs }),
}));
