import { useState } from "react";
import { tauriApi, toAssetUrl, type AutoRun, type JobStatus } from "../lib/tauriApi";
import { autoStepLabel } from "../lib/automation";
import { confirmDialog } from "../lib/dialog";
import { useAppStore } from "../store/useAppStore";
import { CompilationPanel } from "./CompilationPanel";
import { startReviewedAutoRun } from "../lib/startAutoRun";

const STATUS: Record<JobStatus, { label: string; className: string }> = {
  queued: { label: "Đang chờ", className: "bg-zinc-800 text-zinc-300" },
  running: { label: "Đang chạy", className: "bg-indigo-500/20 text-indigo-300" },
  succeeded: { label: "Xong", className: "bg-emerald-500/15 text-emerald-300" },
  failed: { label: "Lỗi", className: "bg-red-500/15 text-red-300" },
  cancelled: { label: "Đã hủy", className: "bg-zinc-800 text-zinc-400" },
  stale: { label: "Cũ", className: "bg-amber-500/15 text-amber-300" },
};

export function AutomationView() {
  const { setSelectedSeriesId, setSelectedChapterId, autoRuns, setAutoRuns, setActiveTab } = useAppStore();
  const [notice, setNotice] = useState<string | null>(null);
  const [watching, setWatching] = useState<AutoRun | null>(null);
  const finished = autoRuns.filter(r => r.status !== "queued" && r.status !== "running").length;

  const cancel = async (id: string) => {
    try { await tauriApi.cancelAutoRun(id); }
    catch (err) { setNotice(`Lỗi hủy: ${String(err)}`); }
  };
  const retry = async (run: AutoRun, freshRebuild = false) => {
    try {
      const queued = await startReviewedAutoRun(run.chapter_id, run.series_id, { freshRebuild });
      if (queued) {
        setAutoRuns([queued, ...autoRuns.filter(item => item.id !== queued.id)]);
      }
    }
    catch (err) { setNotice(`Lỗi chạy lại: ${String(err)}`); }
  };
  const openChapter = (run: AutoRun) => {
    setSelectedSeriesId(run.series_id);
    setSelectedChapterId(run.chapter_id);
    setActiveTab("timeline");
  };
  const removeHistory = async (runId: string | null) => {
    if (runId === null && !await confirmDialog({ title: "Dọn lịch sử", message: "Xóa mọi lượt đã xong, lỗi hoặc đã hủy khỏi danh sách. Chương và video không bị xóa.", confirmLabel: "Dọn lịch sử" })) return;
    try {
      await tauriApi.deleteAutoRuns(runId);
      setAutoRuns(await tauriApi.listAutoRuns());
      setNotice(null);
    } catch (err) { setNotice(String(err)); }
  };

  return (
    <div className="space-y-4">
      {notice && <p role="alert" className="rounded-lg bg-red-500/10 p-3 text-sm text-red-200">{notice}</p>}
      <CompilationPanel />
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="text-sm font-semibold text-white">Tiến trình tạo video</h3>
          {finished > 0 && <button className="rounded-md border border-zinc-700 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800" onClick={() => removeHistory(null)}>Dọn lịch sử ({finished})</button>}
        </div>
        <p className="mt-1 text-xs text-zinc-500">Các bộ truyện chạy song song; mỗi bộ xử lý lần lượt từng chương khi ứng dụng đang mở. “Chạy tiếp” chỉ làm phần còn thiếu; “Tạo mới từ đầu” xóa dữ liệu cũ của chương và dựng lại toàn bộ.</p>
        {autoRuns.length === 0 ? <p className="mt-4 text-xs text-zinc-500">Chưa có lượt chạy nào.</p> : <ul className="mt-3 divide-y divide-zinc-800">
          {autoRuns.map(run => <li key={run.id} className="space-y-1 py-3 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS[run.status].className}`}>{STATUS[run.status].label}</span>
              <span className="text-sm text-zinc-100">{run.series_name} · Chương {run.chapter_number}</span>
              <span className="text-zinc-500">{run.source === "trigger" ? "Tự động" : "Thao tác nhanh"}</span>
              {run.fresh_rebuild && <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-300">Từ đầu</span>}
              {run.status !== "succeeded" && run.step && <span className="text-zinc-400">{autoStepLabel(run.step)} {run.detail}</span>}
              <span className="ml-auto flex gap-2">
                {(run.status === "queued" || run.status === "running") && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-red-500/20" onClick={() => cancel(run.id)}>Hủy</button>}
                {(run.status === "failed" || run.status === "cancelled") && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20" onClick={() => retry(run, false)}>Chạy tiếp</button>}
                {run.status !== "queued" && run.status !== "running" && <button className="rounded bg-zinc-800 px-2 py-1 text-amber-200 hover:bg-amber-500/20" onClick={() => retry(run, true)}>Tạo mới từ đầu</button>}
                {run.video_path && <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20" onClick={() => setWatching(watching?.id === run.id ? null : run)}>{watching?.id === run.id ? "Đóng video" : "Xem video"}</button>}
                <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-zinc-700" onClick={() => openChapter(run)}>Mở chương</button>
                {run.status !== "queued" && run.status !== "running" && <button className="rounded bg-zinc-800 px-2 py-1 text-red-300 hover:bg-red-500/20" onClick={() => removeHistory(run.id)}>Xóa</button>}
              </span>
            </div>
            {run.error && <p className="whitespace-pre-line text-red-300">{run.error}</p>}
            {run.warnings.map((warning, i) => <p key={i} className="text-amber-300">{warning}</p>)}
            {run.video_path && <p className="truncate font-mono text-[11px] text-zinc-500" title={run.video_path}>{run.video_path}</p>}
            {watching?.id === run.id && watching.video_path && <video controls className="aspect-video w-full max-w-3xl rounded-lg bg-black" src={toAssetUrl(watching.video_path)} />}
          </li>)}
        </ul>}
      </section>
    </div>
  );
}
