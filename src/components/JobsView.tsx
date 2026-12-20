import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw, Search, Square, Terminal, Trash2 } from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import {
  isHandoffPendingError,
  isTauriRuntime,
  tauriApi,
  type JobStatus,
  type JobRecord,
  type RunnerOrigin,
  type RuntimeLogSnapshot,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const STATUS_BADGE: Record<JobStatus, string> = {
  queued: "bg-zinc-800 text-zinc-300",
  running: "bg-indigo-500/20 text-indigo-300",
  succeeded: "bg-emerald-500/15 text-emerald-300",
  failed: "bg-red-500/15 text-red-300",
  cancelled: "bg-zinc-800 text-zinc-400",
  stale: "bg-amber-500/15 text-amber-300",
};

const POLL_MS = 2500;

function jobContext(job: JobRecord): string {
  return `${job.series_name || "Không có thông tin truyện"} · Chapter ${job.chapter_number || job.chapter_id}`;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function logLineClass(line: string): string {
  if (line.includes(" ERROR ") || line.includes("[ERROR]")) return "text-red-300";
  if (line.includes(" WARN ") || line.includes("[WARN]")) return "text-amber-300";
  return "text-zinc-300";
}

export function JobsView() {
  const jobs = useAppStore((state) => state.jobs);
  const setJobs = useAppStore((state) => state.setJobs);
  const [activeRunner, setActiveRunner] = useState<RunnerOrigin>("app");
  const [loading, setLoading] = useState(false);
  const [agentActive, setAgentActive] = useState(false);
  const [logSnapshot, setLogSnapshot] = useState<RuntimeLogSnapshot | null>(null);
  const [logQuery, setLogQuery] = useState("");
  const [autoScroll, setAutoScroll] = useState(true);
  const [hideHandoffPauses, setHideHandoffPauses] = useState(true);
  const [notice, setNotice] = useState<string | null>(null);
  const consoleRef = useRef<HTMLDivElement | null>(null);

  const refresh = useCallback(
    async (silent = false) => {
      if (!isTauriRuntime()) return;
      if (!silent) setLoading(true);
      try {
        const [list, snapshot, active] = await Promise.all([
          tauriApi.listJobs(),
          tauriApi.readRuntimeLog(activeRunner, 400),
          tauriApi.getAgentActivity(),
        ]);
        setJobs(list);
        setLogSnapshot(snapshot);
        setAgentActive(active);
      } catch (err) {
        if (!silent) setNotice(String(err));
      } finally {
        if (!silent) setLoading(false);
      }
    },
    [activeRunner, setJobs],
  );

  useEffect(() => {
    refresh(false);
    if (!isTauriRuntime()) return;
    const timer = window.setInterval(() => {
      refresh(true);
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const appJobs = useMemo(
    () => jobs.filter((job) => (job.runner ?? "app") === "app"),
    [jobs],
  );
  const agentJobs = useMemo(
    () => jobs.filter((job) => job.runner === "agent"),
    [jobs],
  );
  const visibleJobs = useMemo(() => {
    if (activeRunner === "app") return appJobs;
    if (!hideHandoffPauses) return agentJobs;
    return agentJobs.filter((job) => !isHandoffPendingError(job.error));
  }, [activeRunner, appJobs, agentJobs, hideHandoffPauses]);

  const hiddenHandoffCount = useMemo(
    () =>
      activeRunner === "agent"
        ? agentJobs.filter((job) => isHandoffPendingError(job.error)).length
        : 0,
    [activeRunner, agentJobs],
  );

  const filteredLogLines = useMemo(() => {
    const lines = (logSnapshot?.lines ?? []).map((line) => {
      const id = line.match(/job_id[=:]\s*["']?([\w-]+)/)?.[1];
      const job = id ? jobs.find((item) => item.id === id) : undefined;
      return job ? `[${jobContext(job)}] ${line}` : line;
    });
    const q = logQuery.trim().toLowerCase();
    if (!q) return lines;
    return lines.filter((line) => line.toLowerCase().includes(q));
  }, [logSnapshot, logQuery, jobs]);

  const failedJobs = visibleJobs.filter((job) => job.status === "failed" && job.error);

  useEffect(() => {
    if (autoScroll && consoleRef.current) {
      consoleRef.current.scrollTop = consoleRef.current.scrollHeight;
    }
  }, [filteredLogLines, autoScroll, activeRunner]);

  const handleCancel = async (id: string) => {
    if (!isTauriRuntime()) return;
    try {
      await tauriApi.cancelJob(id);
      await refresh(false);
    } catch (err) {
      setNotice(`Lỗi hủy tác vụ: ${String(err)}`);
    }
  };

  const handleClearLog = async () => {
    if (!isTauriRuntime()) return;
    const label = activeRunner === "app" ? "Ứng dụng (App)" : "Chat / Agent (CLI)";
    const confirmed = await confirmDialog({
      title: `Xóa nhật ký ${label}`,
      message: `Xóa toàn bộ nội dung file log của ${label}? File log của tab còn lại và lịch sử SQLite không bị ảnh hưởng.`,
      confirmLabel: "Xóa log",
    });
    if (!confirmed) return;
    try {
      await tauriApi.clearRuntimeLog(activeRunner);
      setNotice(null);
      await refresh(false);
    } catch (err) {
      setNotice(`Không xóa được file log: ${String(err)}`);
    }
  };

  const tabClass = (tab: RunnerOrigin) =>
    `inline-flex items-center gap-2 rounded-lg px-3.5 py-2 text-xs font-medium transition-colors ${
      activeRunner === tab
        ? "bg-indigo-600 text-white"
        : "border border-zinc-800 bg-zinc-950 text-zinc-300 hover:bg-zinc-800 hover:text-white"
    }`;

  return (
    <div className="space-y-4">
      {notice && (
        <p role="alert" className="rounded-lg bg-red-500/10 p-3 text-xs text-red-200">
          {notice}
        </p>
      )}

      {/* 2 Separate Log Tabs: App vs Chat / Agent CLI */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex flex-wrap items-center gap-2" role="tablist" aria-label="Phân loại nhật ký">
          <button
            type="button"
            role="tab"
            aria-selected={activeRunner === "app"}
            onClick={() => setActiveRunner("app")}
            className={tabClass("app")}
          >
            <span>Log Ứng dụng (App)</span>
            <span className="rounded-full bg-black/25 px-1.5 py-0.5 text-[11px] font-mono">
              {appJobs.length}
            </span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={activeRunner === "agent"}
            onClick={() => setActiveRunner("agent")}
            className={tabClass("agent")}
          >
            <span>Log Chat / Agent (CLI)</span>
            <span className="rounded-full bg-black/25 px-1.5 py-0.5 text-[11px] font-mono">
              {agentJobs.length}
            </span>
            {agentActive && (
              <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/20 px-2 py-0.5 text-[10px] font-semibold text-emerald-300">
                <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-emerald-400" />
                CLI đang chạy
              </span>
            )}
          </button>
        </div>

        <button
          type="button"
          onClick={() => refresh(false)}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          Làm mới
        </button>
      </div>

      <section aria-label="Nhật ký lỗi" className="rounded-xl border border-zinc-800 bg-zinc-900 p-5">
        <h3 className="text-sm font-semibold text-red-200">Nhật ký lỗi · {activeRunner === "app" ? "Ứng dụng" : "Chat / Agent"}</h3>
        {failedJobs.length === 0 ? <p className="mt-2 text-xs text-zinc-400">Chưa có tác vụ lỗi trong danh sách hiện tại.</p>
          : <div className="mt-3 max-h-72 space-y-3 overflow-y-auto">
            {failedJobs.map((job) => <article key={job.id} className="rounded-md border border-red-500/20 p-3">
              <p className="text-xs font-medium text-zinc-100">{jobContext(job)}</p>
              <p className="mt-1 text-xs text-zinc-400">{job.step} · {job.item_key} · {job.finished_at ?? job.created_at}</p>
              <pre className="mt-2 whitespace-pre-wrap break-words text-xs text-red-200">{job.error}</pre>
            </article>)}
          </div>}
      </section>

      {/* Live Rolling Runtime Log File Panel */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h3 className="flex items-center gap-2 text-sm font-semibold text-white">
              <Terminal className="h-4 w-4 text-indigo-400" />
              {activeRunner === "app"
                ? "Nhật ký hệ thống App (logs/app.log)"
                : "Nhật ký hệ thống Chat / Agent (logs/agent.log)"}
            </h3>
            <p className="mt-0.5 font-mono text-[11px] text-zinc-500">
              {logSnapshot?.log_path ?? "Đang tải..."}{" "}
              {logSnapshot ? `· ${formatBytes(logSnapshot.size_bytes)} · Tự cập nhật mỗi 2.5s` : ""}
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <label className="relative flex items-center">
              <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-zinc-500" />
              <input
                type="text"
                value={logQuery}
                onChange={(e) => setLogQuery(e.target.value)}
                placeholder="Lọc dòng log..."
                className="w-44 rounded-md border border-zinc-700 bg-zinc-950 py-1.5 pl-8 pr-2.5 text-xs text-zinc-100 placeholder:text-zinc-500"
              />
            </label>

            <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-zinc-300">
              <input
                type="checkbox"
                checked={autoScroll}
                onChange={(e) => setAutoScroll(e.target.checked)}
                className="rounded border-zinc-700 bg-zinc-950"
              />
              Tự cuộn cuối
            </label>

            <button
              type="button"
              onClick={handleClearLog}
              className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-xs text-red-300 hover:bg-red-500/15"
            >
              <Trash2 className="h-3.5 w-3.5" />
              {activeRunner === "app" ? "Xóa log App" : "Xóa log Chat"}
            </button>
          </div>
        </div>

        <div
          ref={consoleRef}
          className="mt-3 max-h-64 overflow-y-auto rounded-lg border border-zinc-800 bg-zinc-950 p-3 font-mono text-[11px] leading-relaxed"
        >
          {filteredLogLines.length === 0 ? (
            <p className="text-zinc-500">
              {logQuery.trim()
                ? "Không có dòng log nào khớp bộ lọc."
                : activeRunner === "app"
                  ? "Chưa có dòng log nào trong logs/app.log."
                  : "Chưa có dòng log nào trong logs/agent.log."}
            </p>
          ) : (
            filteredLogLines.map((line, idx) => (
              <div key={idx} className={`whitespace-pre-wrap break-all ${logLineClass(line)}`}>
                {line}
              </div>
            ))
          )}
        </div>
      </section>

      {/* Isolated Job Engine Table for Active Tab */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <h3 className="text-sm font-semibold text-white">
              {activeRunner === "app"
                ? "Tác vụ chi tiết — Ứng dụng (App)"
                : "Tác vụ chi tiết — Chat / Agent (CLI)"}
            </h3>
            <p className="mt-0.5 text-xs text-zinc-400">
              {activeRunner === "app"
                ? "Các tác vụ chạy trực tiếp trong ứng dụng desktop, tách biệt hoàn toàn với phiên CLI."
                : "Các tác vụ chạy qua pipeline-cli / Chat Handoff. App tự nhận diện khóa CLI và không hủy nhầm."}
            </p>
          </div>

          {activeRunner === "agent" && hiddenHandoffCount > 0 && (
            <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-zinc-300">
              <input
                type="checkbox"
                checked={hideHandoffPauses}
                onChange={(e) => setHideHandoffPauses(e.target.checked)}
                className="rounded border-zinc-700 bg-zinc-950"
              />
              Ẩn bước tạm dừng Handoff ({hiddenHandoffCount})
            </label>
          )}
        </div>

        {visibleJobs.length === 0 ? (
          <p className="mt-4 text-xs text-zinc-500">
            {activeRunner === "app"
              ? "Chưa có tác vụ nào của App được ghi nhận."
              : "Chưa có tác vụ nào của Chat / Agent được ghi nhận."}
          </p>
        ) : (
          <div className="mt-4 overflow-x-auto">
            <table className="w-full text-left text-xs">
              <thead className="border-b border-zinc-800 text-[11px] uppercase text-zinc-400">
                <tr>
                  <th className="py-2 pr-3">Bước</th>
                  <th className="py-2 pr-3">Truyện / Chapter</th>
                  <th className="py-2 pr-3">Mục</th>
                  <th className="py-2 pr-3">Trạng thái</th>
                  <th className="py-2 pr-3">Thử lại</th>
                  <th className="py-2 pr-3">Kết quả / Lỗi</th>
                  {activeRunner === "app" && <th className="py-2 text-right">Thao tác</th>}
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-800/70">
                {visibleJobs.map((job) => {
                  const handoffPause =
                    activeRunner === "agent" && isHandoffPendingError(job.error);
                  return (
                    <tr key={job.id} className="text-zinc-200">
                      <td className="py-2.5 pr-3 font-mono">{job.step}</td>
                      <td className="max-w-56 py-2.5 pr-3 text-zinc-300" title={jobContext(job)}>{jobContext(job)}</td>
                      <td className="py-2.5 pr-3 font-mono text-zinc-400">{job.item_key}</td>
                      <td className="py-2.5 pr-3">
                        {handoffPause ? (
                          <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-300">
                            chờ handoff
                          </span>
                        ) : (
                          <span
                            className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS_BADGE[job.status]}`}
                          >
                            {job.status}
                          </span>
                        )}
                      </td>
                      <td className="py-2.5 pr-3 font-mono">{job.attempts}</td>
                      <td
                        className="max-w-xs truncate py-2.5 pr-3 text-zinc-400"
                        title={job.error ?? job.output_ref ?? undefined}
                      >
                        {handoffPause
                          ? "Đang chờ Agent trả lời Handoff"
                          : (job.error ?? job.output_ref ?? "—")}
                      </td>
                      {activeRunner === "app" && (
                        <td className="py-2.5 text-right">
                          {(job.status === "queued" || job.status === "running") && (
                            <button
                              type="button"
                              onClick={() => handleCancel(job.id)}
                              className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-red-500/20 hover:text-red-300"
                            >
                              <Square className="h-3 w-3" />
                              Hủy
                            </button>
                          )}
                        </td>
                      )}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
