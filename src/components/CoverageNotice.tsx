import { useEffect, useState } from "react";
import { tauriApi, isTauriRuntime, type ChapterCoverage } from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

/** 1,2,3,11 -> "1–3, 11" */
function pageRanges(pages: number[]): string {
  const ranges: Array<[number, number]> = [];
  for (const page of pages) {
    const last = ranges[ranges.length - 1];
    if (last && page === last[1] + 1) last[1] = page;
    else ranges.push([page, page]);
  }
  return ranges.map(([from, to]) => (from === to ? `${from}` : `${from}–${to}`)).join(", ");
}

/** Says which pages are missing from the video and why. `revision` changes trigger a reload. */
export function CoverageNotice({ chapterId, revision }: { chapterId: string; revision: unknown }) {
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const [loaded, setLoaded] = useState<{ chapterId: string; data: ChapterCoverage } | null>(null);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    tauriApi.getChapterCoverage(chapterId)
      .then((data) => { if (active) setLoaded({ chapterId, data }); })
      .catch(() => { if (active) setLoaded(null); });
    return () => { active = false; };
  }, [chapterId, revision]);

  if (loaded?.chapterId !== chapterId) return null;
  const { unnarrated_pages, skipped_pages, segments_without_audio, timeline_outdated, total_pages } = loaded.data;
  const toScript = <button type="button" className="rounded-md border border-amber-400/60 px-2.5 py-1 text-xs font-medium hover:bg-amber-500/20" onClick={() => setActiveTab("script")}>Đi tới Bước 7–8</button>;

  return <>
    {(unnarrated_pages.length > 0 || segments_without_audio > 0 || timeline_outdated) && (
      <div role="alert" className="space-y-2 rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm text-amber-200">
        {unnarrated_pages.length > 0 && <p><strong>Trang {pageRanges(unnarrated_pages)}</strong> chưa có đủ lời kể ({unnarrated_pages.length}/{total_pages} trang) nên video sẽ thiếu. Ở Bước 7 bấm <strong>Tạo kịch bản thiếu</strong>.</p>}
        {segments_without_audio > 0 && <p><strong>{segments_without_audio} đoạn</strong> chưa có giọng đọc và sẽ im lặng. Ở Bước 8 bấm <strong>Tạo TTS cả chương</strong>.</p>}
        {timeline_outdated && <p>Kịch bản hoặc giọng đọc đã thay đổi sau khi dựng timeline. Bấm <strong>Đồng bộ Timeline</strong> trước khi render.</p>}
        {(unnarrated_pages.length > 0 || segments_without_audio > 0) && <div className="flex flex-wrap items-center gap-3">{toScript}<span className="text-xs">Làm xong, quay lại đây bấm Đồng bộ Timeline.</span></div>}
      </div>
    )}
    {skipped_pages.length > 0 && (
      <details className="rounded-lg border border-zinc-800 bg-zinc-900/50 px-4 py-2.5 text-sm text-zinc-300">
        <summary>Trang {pageRanges(skipped_pages.map((p) => p.page))} được bỏ có chủ ý khỏi video (bình thường). Xem lý do</summary>
        <ul className="mt-2 space-y-1 text-xs text-zinc-400">
          {skipped_pages.map((p) => <li key={p.page}>Trang {p.page}: {p.reason}</li>)}
        </ul>
        <button type="button" className="mt-2 text-xs text-indigo-300" onClick={() => setActiveTab("panels")}>Muốn giữ lại: mở Bước 2 →</button>
      </details>
    )}
  </>;
}
