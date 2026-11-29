import { useState } from "react";
import { Loader2, Zap } from "lucide-react";
import { isTauriRuntime, tauriApi, type Chapter } from "../lib/tauriApi";
import { autoStepLabel } from "../lib/automation";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, secondaryButtonClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";

/** One click: produce the chapter's video from the series' saved settings. */
export function QuickProduceButton({ chapter, secondary = false }: { chapter: Chapter; secondary?: boolean }) {
  const series = useAppStore((s) => s.seriesList.find((item) => item.id === chapter.series_id));
  const run = useAppStore((s) => s.autoRuns.find((item) => item.chapter_id === chapter.id));
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const active = run?.status === "queued" || run?.status === "running";

  const start = async () => {
    if (!isTauriRuntime()) return;
    setStarting(true);
    setError(null);
    try {
      // Read the current state: the vision step may have changed it since the list was loaded.
      const [chapters, segments] = await Promise.all([
        tauriApi.listChapters(chapter.series_id),
        tauriApi.listScriptSegments(chapter.id),
      ]);
      const latest = chapters.find((item) => item.id === chapter.id) ?? chapter;
      const mode = latest.audio_mode ?? series?.audio_mode ?? "narration";
      const outdated = segments.length > 0
        && (latest.script_audio_mode !== mode || latest.story_revision !== latest.script_story_revision);
      if (outdated && !await confirmDialog({ title: "Thay kịch bản cũ", message: "Chế độ audio hoặc phần nội dung giữ/bỏ đã thay đổi. Chạy tiếp sẽ thay kịch bản và audio cũ, kể cả đoạn đã sửa tay. Tiếp tục?", danger: true })) return;
      const queued = await tauriApi.startAutoRun(chapter.id, outdated);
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
        onClick={start}
        title="Chạy mọi bước còn thiếu đến video 1080p theo cài đặt đã lưu của bộ truyện"
      >
        {starting || run?.status === "running" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Zap className="h-4 w-4" />}
        {run?.status === "queued" ? "Đang chờ" : run?.status === "running" ? "Đang tạo" : "Tạo toàn bộ video"}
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
