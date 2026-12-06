import { useEffect } from "react";
import { sortChapters } from "./chapterOrder";
import { isTauriRuntime, tauriApi, type Chapter } from "./tauriApi";
import { useAppStore } from "../store/useAppStore";

const CHAPTER_REFRESH_MS = 10_000;

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Applies a fresh chapter list, keeping the selection when that chapter still exists. */
function applyChapters(list: Chapter[]) {
  const store = useAppStore.getState();
  const sorted = sortChapters(list, store.chapterSortOrder);
  if (!same(sorted, store.chapters)) store.setChapters(sorted);
  if (!sorted.some((c) => c.id === store.selectedChapterId)) {
    store.setSelectedChapterId(sorted[0]?.id ?? null);
  }
}

export async function reloadSeries() {
  const list = await tauriApi.listSeries();
  const store = useAppStore.getState();
  store.setSeriesList(list);
  if (!list.some((s) => s.id === store.selectedSeriesId)) {
    store.setSelectedSeriesId(list[0]?.id ?? null);
  }
}

export async function reloadChapters() {
  const seriesId = useAppStore.getState().selectedSeriesId;
  if (!seriesId) return;
  const list = await tauriApi.listChapters(seriesId);
  // The user may have switched series while the request was running.
  if (useAppStore.getState().selectedSeriesId === seriesId) applyChapters(list);
}

/**
 * Keeps the series, chapter and page lists in step with the selection, for every screen.
 * Mount once, in the app shell.
 */
export function useWorkspaceSync(onError: (message: string) => void) {
  const seriesId = useAppStore((s) => s.selectedSeriesId);
  const chapterId = useAppStore((s) => s.selectedChapterId);
  const chapter = useAppStore((s) => s.chapters.find((c) => c.id === s.selectedChapterId));

  useEffect(() => {
    if (!isTauriRuntime()) return;
    reloadSeries().catch((err) => onError(`Lỗi tải danh sách bộ truyện: ${String(err)}`));
  }, [onError]);

  // Scheduled downloads add chapters without any user action, hence the timer.
  useEffect(() => {
    if (!isTauriRuntime() || !seriesId) return;
    reloadChapters().catch((err) => onError(`Lỗi tải danh sách chương: ${String(err)}`));
    const timer = window.setInterval(() => reloadChapters().catch(() => {}), CHAPTER_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [seriesId, onError]);

  // The number is a dependency because renaming a chapter moves its files.
  useEffect(() => {
    if (!isTauriRuntime() || !chapterId) {
      useAppStore.getState().setPages([]);
      return;
    }
    let active = true;
    tauriApi
      .listChapterPages(chapterId)
      .then((pages) => {
        // Replacing identical pages would reset unsaved brush strokes on the clean screen.
        if (active && !same(pages, useAppStore.getState().pages)) useAppStore.getState().setPages(pages);
      })
      .catch((err) => onError(`Lỗi tải danh sách trang: ${String(err)}`));
    return () => { active = false; };
  }, [chapterId, chapter?.number, chapter?.page_count, onError]);
}
