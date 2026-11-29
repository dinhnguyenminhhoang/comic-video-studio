import { useEffect, useState } from "react";
import { isTauriRuntime, tauriApi, toAssetUrl, type AutoRun, type JobStatus } from "../lib/tauriApi";
import { autoStepLabel } from "../lib/automation";
import { inputClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";
import { QuickProduceButton } from "./QuickProduce";

const STATUS: Record<JobStatus, { label: string; className: string }> = {
  queued: { label: "Đang chờ", className: "bg-zinc-800 text-zinc-300" },
  running: { label: "Đang chạy", className: "bg-indigo-500/20 text-indigo-300" },
  succeeded: { label: "Xong", className: "bg-emerald-500/15 text-emerald-300" },
  failed: { label: "Lỗi", className: "bg-red-500/15 text-red-300" },
  cancelled: { label: "Đã hủy", className: "bg-zinc-800 text-zinc-400" },
  stale: { label: "Cũ", className: "bg-amber-500/15 text-amber-300" },
};

export function AutomationView() {
  const { seriesList, setSeriesList, selectedSeriesId, setSelectedSeriesId, chapters, setChapters, autoRuns, setActiveTab } = useAppStore();
  const [notice, setNotice] = useState<string | null>(null);
  const [watching, setWatching] = useState<AutoRun | null>(null);
  // Reload the chapter list when a run changes, and regularly for downloads without a run.
  const runSignature = autoRuns.map(r => `${r.id}:${r.status}`).join("|");

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi.listSeries().then(list => {
      setSeriesList(list);
      if (!useAppStore.getState().selectedSeriesId && list.length > 0) setSelectedSeriesId(list[0].id);
    }).catch(err => setNotice(String(err)));
  }, [setSeriesList, setSelectedSeriesId]);

  useEffect(() => {
    if (!isTauriRuntime() || !selectedSeriesId) return;
    let active = true;
    const load = () => tauriApi.listChapters(selectedSeriesId)
      .then(list => { if (active) setChapters(list); })
      .catch(err => { if (active) setNotice(String(err)); });
    load();
    const timer = window.setInterval(load, 10000);
    return () => { active = false; window.clearInterval(timer); };
  }, [selectedSeriesId, runSignature, setChapters]);

  const cancel = async (id: string) => {
    try { await tauriApi.cancelAutoRun(id); }
    catch (err) { setNotice(`Lỗi hủy: ${String(err)}`); }
  };
  const retry = async (run: AutoRun) => {
    try { await tauriApi.startAutoRun(run.chapter_id, false); }
    catch (err) { setNotice(`Lỗi chạy lại: ${String(err)}`); }
  };
  const openChapter = async (run: AutoRun) => {
    try {
      setSelectedSeriesId(run.series_id);
      setChapters(await tauriApi.listChapters(run.series_id));
      useAppStore.getState().setSelectedChapterId(run.chapter_id);
      useAppStore.getState().setPages(await tauriApi.listChapterPages(run.chapter_id));
      setActiveTab("timeline");
    } catch (err) { setNotice(String(err)); }
  };

  return (
    <div className="space-y-4">
      {notice && <p role="alert" className="rounded-lg bg-red-500/10 p-3 text-sm text-red-200">{notice}</p>}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h3 className="text-sm font-semibold text-white">Tiến trình tạo video</h3>
        <p className="mt-1 text-xs text-zinc-500">Chạy lần lượt từng chương khi ứng dụng đang mở. Chạy lại chỉ làm các phần còn thiếu.</p>
        {autoRuns.length === 0 ? <p className="mt-4 text-xs text-zinc-500">Chưa có lượt chạy nào.</p> : <ul className="mt-3 divide-y divide-zinc-800">
          {autoRuns.map(run => <li key={run.id} className="space-y-1 py-3 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS[run.status].className}`}>{STATUS[run.status].label}</span>
              <span className="text-sm text-zinc-100">{run.series_name} · Chương {run.chapter_number}</span>
              <span className="text-zinc-500">{run.source === "trigger" ? "Tự động" : "Thao tác nhanh"}</span>
              {run.status !== "succeeded" && run.step && <span className="text-zinc-400">{autoStepLabel(run.step)} {run.detail}</span>}
              <span className="ml-auto flex gap-2">
                {(run.status === "queued" || run.status === "running") && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-red-500/20" onClick={() => cancel(run.id)}>Hủy</button>}
                {(run.status === "failed" || run.status === "cancelled") && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20" onClick={() => retry(run)}>Chạy tiếp</button>}
                {run.video_path && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20" onClick={() => setWatching(watching?.id === run.id ? null : run)}>{watching?.id === run.id ? "Đóng video" : "Xem video"}</button>}
                <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-zinc-700" onClick={() => openChapter(run)}>Mở chương</button>
              </span>
            </div>
            {run.error && <p className="whitespace-pre-line text-red-300">{run.error}</p>}
            {run.warnings.map((warning, i) => <p key={i} className="text-amber-300">{warning}</p>)}
            {run.video_path && <p className="truncate font-mono text-[11px] text-zinc-500" title={run.video_path}>{run.video_path}</p>}
            {watching?.id === run.id && watching.video_path && <video controls className="aspect-video w-full max-w-3xl rounded-lg bg-black" src={toAssetUrl(watching.video_path)} />}
          </li>)}
        </ul>}
      </section>
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="text-sm font-semibold text-white">Tạo nhanh theo chương</h3>
          <div className="flex items-center gap-3">
            <select aria-label="Bộ truyện" className={inputClass} value={selectedSeriesId ?? ""} onChange={e => setSelectedSeriesId(e.target.value || null)}>
              <option value="">Chọn bộ truyện…</option>{seriesList.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}
            </select>
            {selectedSeriesId && <button className="shrink-0 text-xs text-indigo-300" onClick={() => setActiveTab("project")}>Cài đặt tự động →</button>}
          </div>
        </div>
        {chapters.length === 0 ? <p className="mt-4 text-xs text-zinc-500">Chưa có chương nào.</p> : <ul className="mt-3 divide-y divide-zinc-800">
          {chapters.map(chapter => <li key={chapter.id} className="flex flex-wrap items-center justify-between gap-2 py-2">
            <span className="text-sm text-zinc-200">Chương {chapter.number}{chapter.title ? ` — ${chapter.title}` : ""} <span className="text-xs text-zinc-500">({chapter.page_count} trang)</span></span>
            <QuickProduceButton chapter={chapter} />
          </li>)}
        </ul>}
      </section>
    </div>
  );
}
