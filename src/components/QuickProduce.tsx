import { useState } from "react";
import { Loader2, RotateCcw, Zap } from "lucide-react";
import { isTauriRuntime, type Chapter } from "../lib/tauriApi";
import { autoStepLabel } from "../lib/automation";
import { startReviewedAutoRun } from "../lib/startAutoRun";
import { buttonClass, secondaryButtonClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";

/** One click: produce the chapter's video from the series' saved settings. */
export function QuickProduceButton({ chapter, secondary = false }: { chapter: Chapter; secondary?: boolean }) {
  const run = useAppStore((s) => s.autoRuns.find((item) => item.chapter_id === chapter.id));
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const active = run?.status === "queued" || run?.status === "running";

  const start = async (freshRebuild = false) => {
    if (!isTauriRuntime()) return;
    setStarting(true);
    setError(null);
    try {
      const queued = await startReviewedAutoRun(chapter.id, chapter.series_id, { freshRebuild });
      if (!queued) return;
      const store = useAppStore.getState();
      store.setAutoRuns([queued, ...store.autoRuns.filter((item) => item.id !== queued.id)]);
    } catch (err) {
      setError(String(err));
    } finally {
      setStarting(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-2">
      <button
        type="button"
        className={`inline-flex items-center gap-1.5 ${secondary ? secondaryButtonClass : buttonClass}`}
        disabled={starting || active || chapter.page_count === 0}
        onClick={() => start(false)}
        title="Chạy mọi bước còn thiếu đến video 1080p theo cài đặt đã lưu của bộ truyện"
      >
        {starting || run?.status === "running" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Zap className="h-4 w-4" />}
        {run?.status === "queued" ? "Đang chờ" : run?.status === "running" ? "Đang tạo" : "Tạo toàn bộ video"}
      </button>
      <button
        type="button"
        className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`}
        disabled={starting || active || chapter.page_count === 0}
        onClick={() => start(true)}
        title="Xóa toàn bộ dữ liệu cũ của chương này và chạy lại tất cả các bước từ đầu"
      >
        <RotateCcw className="h-3.5 w-3.5" />
        Tạo mới từ đầu
      </button>
      {run && (
        <button
          type="button"
          className={`text-xs ${run.status === "failed" ? "text-red-300" : "text-zinc-400"} hover:text-white`}
          onClick={() => useAppStore.getState().setActiveTab("automation")}
        >
          {run.status === "running" ? `${autoStepLabel(run.step)} ${run.detail}`
            : run.status === "failed" ? "Lần chạy gần nhất bị lỗi, xem chi tiết →"
            : run.status === "succeeded" ? "Đã có video, xem →" : "Xem hàng đợi →"}
        </button>
      )}
      {error && <span role="alert" className="text-xs text-red-300">{error}</span>}
    </div>
  );
}
