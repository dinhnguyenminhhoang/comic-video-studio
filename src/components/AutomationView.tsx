import { useMemo, useState } from "react";
import {
  isHandoffPendingError,
  tauriApi,
  toAssetUrl,
  type AutoRun,
  type JobStatus,
  type RunnerOrigin,
} from "../lib/tauriApi";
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

function isDeletableBulk(run: AutoRun): boolean {
  if (run.status === "queued" || run.status === "running") return false;
  if (run.runner === "agent" && run.status === "failed" && isHandoffPendingError(run.error)) {
    return false;
  }
  return true;
}

export function AutomationView() {
  const { setSelectedSeriesId, setSelectedChapterId, autoRuns, setAutoRuns, setActiveTab } = useAppStore();
  const [runnerTab, setRunnerTab] = useState<RunnerOrigin>("app");
  const [notice, setNotice] = useState<string | null>(null);
  const [memoryNotice, setMemoryNotice] = useState<string | null>(null);
  const [writingMemory, setWritingMemory] = useState<{ runId: string; chapterId: string } | null>(null);
  const [watching, setWatching] = useState<AutoRun | null>(null);

  const appRuns = useMemo(
    () => autoRuns.filter((r) => (r.runner ?? "app") === "app"),
    [autoRuns],
  );
  const agentRuns = useMemo(
    () => autoRuns.filter((r) => r.runner === "agent"),
    [autoRuns],
  );
  const visibleRuns = runnerTab === "app" ? appRuns : agentRuns;
  const finished = visibleRuns.filter(isDeletableBulk).length;

  const cancel = async (id: string) => {
    try { await tauriApi.cancelAutoRun(id); }
    catch (err) { setNotice(`Lỗi hủy: ${String(err)}`); }
  };
  const retry = async (run: AutoRun, freshRebuild = false) => {
    if (writingMemory?.chapterId === run.chapter_id) return;
    try {
      setMemoryNotice(null);
      const queued = await startReviewedAutoRun(run.chapter_id, run.series_id, { freshRebuild });
      if (queued) {
        setAutoRuns([queued, ...autoRuns.filter(item => item.id !== queued.id)]);
      }
    }
    catch (err) { setNotice(`Lỗi chạy lại: ${String(err)}`); }
  };
  const retryMemory = async (run: AutoRun) => {
    if (writingMemory || autoRuns.some(item => item.chapter_id === run.chapter_id && (item.status === "queued" || item.status === "running"))) return;
    setWritingMemory({ runId: run.id, chapterId: run.chapter_id });
    setNotice(null);
    setMemoryNotice(null);
    try {
      await tauriApi.generateStoryMemory(run.chapter_id);
      setMemoryNotice(`Đã ghi Bộ nhớ truyện cho ${run.series_name} · Chương ${run.chapter_number}. Bấm “Chạy tiếp” để tiếp tục tạo video.`);
    } catch (err) {
      setNotice(`Lỗi ghi Bộ nhớ truyện cho Chương ${run.chapter_number}: ${String(err)}`);
    } finally {
      setWritingMemory(null);
    }
  };
  const openChapter = (run: AutoRun) => {
    setSelectedSeriesId(run.series_id);
    setSelectedChapterId(run.chapter_id);
    setActiveTab("timeline");
  };
  const removeHistory = async (runId: string | null) => {
    if (writingMemory) return;
    const scopeLabel = runnerTab === "app" ? "Ứng dụng (App)" : "Chat / Agent";
    if (
      runId === null &&
      !(await confirmDialog({
        title: `Dọn lịch sử ${scopeLabel}`,
        message: `Xóa các lượt đã xong, lỗi hoặc đã hủy trong tab ${scopeLabel}. Lịch sử tab còn lại, phiên Handoff đang chờ, chương và video không bị xóa.`,
        confirmLabel: "Dọn lịch sử",
      }))
    ) {
      return;
    }
    try {
      await tauriApi.deleteAutoRuns(runId, runId === null ? runnerTab : undefined);
      setAutoRuns(await tauriApi.listAutoRuns());
      setNotice(null);
    } catch (err) { setNotice(String(err)); }
  };

  const tabClass = (tab: RunnerOrigin) =>
    `inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors ${
      runnerTab === tab
        ? "bg-indigo-600 text-white"
        : "border border-zinc-800 bg-zinc-950 text-zinc-300 hover:bg-zinc-800 hover:text-white"
    }`;

  return (
    <div className="space-y-4">
      {notice && <p role="alert" className="rounded-lg bg-red-500/10 p-3 text-sm text-red-200">{notice}</p>}
      {memoryNotice && <p role="status" className="rounded-lg bg-emerald-500/10 p-3 text-sm text-emerald-200">{memoryNotice}</p>}
      <CompilationPanel />
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="mr-2 text-sm font-semibold text-white">Tiến trình tạo video</h3>
            <div className="flex items-center gap-1.5" role="tablist" aria-label="Nguồn tiến trình">
              <button
                type="button"
                role="tab"
                aria-selected={runnerTab === "app"}
                onClick={() => setRunnerTab("app")}
                className={tabClass("app")}
              >
                <span>Tiến trình App</span>
                <span className="rounded-full bg-black/25 px-1.5 py-0.5 text-[11px] font-mono">
                  {appRuns.length}
                </span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={runnerTab === "agent"}
                onClick={() => setRunnerTab("agent")}
                className={tabClass("agent")}
              >
                <span>Tiến trình Chat / Agent</span>
                <span className="rounded-full bg-black/25 px-1.5 py-0.5 text-[11px] font-mono">
                  {agentRuns.length}
                </span>
              </button>
            </div>
          </div>
          {finished > 0 && (
            <button
              disabled={writingMemory !== null}
              className="rounded-md border border-zinc-700 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:cursor-not-allowed disabled:opacity-50"
              onClick={() => removeHistory(null)}
            >
              {runnerTab === "app" ? `Dọn lịch sử App (${finished})` : `Dọn lịch sử Chat (${finished})`}
            </button>
          )}
        </div>
        <p className="mt-2 text-xs text-zinc-500">
          {runnerTab === "app"
            ? "Các bộ truyện chạy song song trong ứng dụng; mỗi bộ xử lý lần lượt từng chương. “Chạy tiếp” chỉ làm phần còn thiếu; “Tạo mới từ đầu” xóa dữ liệu cũ của chương và dựng lại toàn bộ."
            : "Theo dõi trực tiếp các chương được tạo qua Chat / pipeline-cli. App tự động tách luồng, không hủy nhầm hay ghi đè các phiên Handoff đang chạy."}
        </p>
        {visibleRuns.length === 0 ? (
          <p className="mt-4 text-xs text-zinc-500">
            {runnerTab === "app" ? "Chưa có lượt chạy nào từ App." : "Chưa có lượt chạy nào từ Chat / Agent."}
          </p>
        ) : (
          <ul className="mt-3 divide-y divide-zinc-800">
            {visibleRuns.map((run) => {
              const isAgent = run.runner === "agent";
              const handoffPause =
                isAgent && run.status === "failed" && isHandoffPendingError(run.error);
              const memoryFailed = !isAgent && run.status === "failed" && /bộ nhớ truyện|story_memory/i.test(run.error ?? "");
              const chapterBusy = writingMemory?.chapterId === run.chapter_id || autoRuns.some(item => item.chapter_id === run.chapter_id && (item.status === "queued" || item.status === "running"));
              return (
                <li key={run.id} className="space-y-1 py-3 text-xs">
                  <div className="flex flex-wrap items-center gap-2">
                    {handoffPause ? (
                      <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-300">
                        Chờ Handoff
                      </span>
                    ) : (
                      <span className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS[run.status].className}`}>
                        {STATUS[run.status].label}
                      </span>
                    )}
                    <span className="text-sm text-zinc-100">{run.series_name} · Chương {run.chapter_number}</span>
                    <span className="text-zinc-500">
                      {isAgent ? "Chat / Agent CLI" : run.source === "trigger" ? "Tự động" : "Thao tác nhanh"}
                    </span>
                    {run.fresh_rebuild && <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-300">Từ đầu</span>}
                    {run.status !== "succeeded" && run.step && (
                      <span className="text-zinc-400">{autoStepLabel(run.step)} {run.detail}</span>
                    )}
                    <span className="ml-auto flex flex-wrap gap-2">
                      {!isAgent && (run.status === "queued" || run.status === "running") && (
                        <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-red-500/20" onClick={() => cancel(run.id)}>Hủy</button>
                      )}
                      {!isAgent && (run.status === "failed" || run.status === "cancelled") && (
                        <button disabled={chapterBusy} className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20 disabled:cursor-not-allowed disabled:opacity-50" onClick={() => retry(run, false)}>Chạy tiếp</button>
                      )}
                      {memoryFailed && (
                        <button
                          type="button"
                          disabled={writingMemory !== null || chapterBusy}
                          aria-busy={writingMemory?.runId === run.id}
                          className="rounded bg-zinc-800 px-2 py-1 text-indigo-200 hover:bg-indigo-500/20 disabled:cursor-not-allowed disabled:opacity-50"
                          onClick={() => retryMemory(run)}
                          title="Chỉ ghi Bộ nhớ truyện từ cảnh và bản dịch đã lưu của chương"
                        >
                          {writingMemory?.runId === run.id ? "Đang ghi Bộ nhớ truyện…" : "Thử lại Bộ nhớ truyện"}
                        </button>
                      )}
                      {!isAgent && run.status !== "queued" && run.status !== "running" && (
                        <button disabled={chapterBusy} className="rounded bg-zinc-800 px-2 py-1 text-amber-200 hover:bg-amber-500/20 disabled:cursor-not-allowed disabled:opacity-50" onClick={() => retry(run, true)}>Tạo mới từ đầu</button>
                      )}
                      {run.video_path && (
                        <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-indigo-500/20" onClick={() => setWatching(watching?.id === run.id ? null : run)}>
                          {watching?.id === run.id ? "Đóng video" : "Xem video"}
                        </button>
                      )}
                      <button className="rounded bg-zinc-800 px-2 py-1 hover:bg-zinc-700" onClick={() => openChapter(run)}>Mở chương</button>
                      {run.status !== "queued" && run.status !== "running" && !handoffPause && (
                        <button disabled={writingMemory !== null} className="rounded bg-zinc-800 px-2 py-1 text-red-300 hover:bg-red-500/20 disabled:cursor-not-allowed disabled:opacity-50" onClick={() => removeHistory(run.id)}>Xóa</button>
                      )}
                    </span>
                  </div>
                  {handoffPause ? (
                    <p className="text-amber-300/90">
                      Đang tạm dừng ở vòng Handoff chờ Chat / Agent trả lời để tiếp tục bước kế tiếp.
                    </p>
                  ) : (
                    run.error && <p className="whitespace-pre-line text-red-300">{run.error}</p>
                  )}
                  {run.warnings.map((warning, i) => <p key={i} className="text-amber-300">{warning}</p>)}
                  {run.video_path && <p className="truncate font-mono text-[11px] text-zinc-500" title={run.video_path}>{run.video_path}</p>}
                  {watching?.id === run.id && watching.video_path && <video controls className="aspect-video w-full max-w-3xl rounded-lg bg-black" src={toAssetUrl(watching.video_path)} />}
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}
