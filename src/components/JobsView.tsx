import { useCallback, useEffect, useState } from "react";
import { RefreshCw, RotateCcw, Square } from "lucide-react";
import { isTauriRuntime, tauriApi, type JobStatus } from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const STATUS_BADGE: Record<JobStatus, string> = {
  queued: "bg-zinc-800 text-zinc-300",
  running: "bg-indigo-500/20 text-indigo-300",
  succeeded: "bg-emerald-500/15 text-emerald-300",
  failed: "bg-red-500/15 text-red-300",
  cancelled: "bg-zinc-800 text-zinc-400",
  stale: "bg-amber-500/15 text-amber-300",
};

export function JobsView() {
  const { jobs, setJobs } = useAppStore();
  const [loading, setLoading] = useState(false);

  const refresh = useCallback(async () => {
    if (!isTauriRuntime()) return;
    setLoading(true);
    try {
      const list = await tauriApi.listJobs();
      setJobs(list);
    } finally {
      setLoading(false);
    }
  }, [setJobs]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const handleCancel = async (id: string) => {
    if (!isTauriRuntime()) return;
    await tauriApi.cancelJob(id);
    await refresh();
  };

  const handleRetry = async (id: string) => {
    if (!isTauriRuntime()) return;
    await tauriApi.retryJob(id);
    await refresh();
  };

  return (
    <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
      <div className="flex items-center justify-between">
        <div>
          <h3 className="text-sm font-semibold text-white">Hàng đợi tác vụ (Job Engine)</h3>
          <p className="mt-0.5 text-xs text-zinc-400">
            Lưu checkpoint trong SQLite, tự phục hồi sau khi tắt app đột ngột.
          </p>
        </div>
        <button
          type="button"
          onClick={refresh}
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          Làm mới
        </button>
      </div>

      {jobs.length === 0 ? (
        <p className="mt-4 text-xs text-zinc-500">Chưa có job nào được ghi nhận.</p>
      ) : (
        <div className="mt-4 overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead className="border-b border-zinc-800 text-[11px] uppercase text-zinc-400">
              <tr>
                <th className="py-2 pr-3">Bước</th>
                <th className="py-2 pr-3">Mục</th>
                <th className="py-2 pr-3">Trạng thái</th>
                <th className="py-2 pr-3">Thử lại</th>
                <th className="py-2 pr-3">Kết quả / Lỗi</th>
                <th className="py-2 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70">
              {jobs.map((job) => (
                <tr key={job.id} className="text-zinc-200">
                  <td className="py-2.5 pr-3 font-mono">{job.step}</td>
                  <td className="py-2.5 pr-3 font-mono text-zinc-400">{job.item_key}</td>
                  <td className="py-2.5 pr-3">
                    <span
                      className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS_BADGE[job.status]}`}
                    >
                      {job.status}
                    </span>
                  </td>
                  <td className="py-2.5 pr-3 font-mono">{job.attempts}</td>
                  <td className="max-w-xs truncate py-2.5 pr-3 text-zinc-400">
                    {job.error ?? job.output_ref ?? "—"}
                  </td>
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
                    {(job.status === "failed" ||
                      job.status === "cancelled" ||
                      job.status === "stale") && (
                      <button
                        type="button"
                        onClick={() => handleRetry(job.id)}
                        className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-indigo-500/20 hover:text-indigo-300"
                      >
                        <RotateCcw className="h-3 w-3" />
                        Chạy lại
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
