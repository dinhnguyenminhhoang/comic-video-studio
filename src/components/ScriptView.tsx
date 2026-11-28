import { useEffect, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  DollarSign,
  Loader2,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  type ChapterCostSummary,
  type ScriptSegmentRecord,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

export function ScriptView() {
  const { selectedChapterId, chapters } = useAppStore();
  const [segments, setSegments] = useState<ScriptSegmentRecord[]>([]);
  const [cost, setCost] = useState<ChapterCostSummary | null>(null);
  const [targetMinutes, setTargetMinutes] = useState(5);
  const [rewriteInstructions, setRewriteInstructions] = useState<
    Record<string, string>
  >({});
  const [busy, setBusy] = useState(false);
  const [rewritingId, setRewritingId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const currentChapter = chapters.find((c) => c.id === selectedChapterId) ?? null;

  useEffect(() => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setSegments([]);
      setCost(null);
      return;
    }
    Promise.all([
      tauriApi.listScriptSegments(selectedChapterId),
      tauriApi.getChapterCost(selectedChapterId),
    ])
      .then(([segs, c]) => {
        setSegments(segs);
        setCost(c);
      })
      .catch(() => {});
  }, [selectedChapterId]);

  const handleGenerateScript = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const segs = await tauriApi.runGenerateScript(
        selectedChapterId,
        targetMinutes
      );
      const c = await tauriApi.getChapterCost(selectedChapterId);
      setSegments(segs);
      setCost(c);
      setNotice(
        `Đã sinh ${segs.length} đoạn kịch bản thuyết minh (~${targetMinutes} phút).`
      );
    } catch (err) {
      setNotice(`Lỗi tạo kịch bản: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSaveSegment = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    try {
      const updated = await tauriApi.updateScriptSegment({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        text: seg.text,
        panelIds: seg.panel_ids,
      });
      setSegments((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
      setNotice(`Đã lưu đoạn #${seg.idx + 1} (khóa không bị ghi đè khi chạy lại).`);
    } catch (err) {
      setNotice(`Lỗi lưu đoạn: ${String(err)}`);
    }
  };

  const handleRewriteSegment = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const instruction =
      rewriteInstructions[seg.id]?.trim() ||
      "Viết tự nhiên, lôi cuốn và mượt mà hơn cho giọng đọc YouTube";
    setRewritingId(seg.id);
    setNotice(null);
    try {
      const updated = await tauriApi.rewriteScriptSegment({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        instruction,
      });
      const c = await tauriApi.getChapterCost(selectedChapterId);
      setSegments((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
      setCost(c);
      setNotice(`Đã viết lại đoạn #${seg.idx + 1}.`);
    } catch (err) {
      setNotice(`Lỗi viết lại đoạn: ${String(err)}`);
    } finally {
      setRewritingId(null);
    }
  };

  const handleMove = async (index: number, delta: -1 | 1) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const target = index + delta;
    if (target < 0 || target >= segments.length) return;
    const next = [...segments];
    [next[index], next[target]] = [next[target], next[index]];
    const saved = await tauriApi.reorderScriptSegments(
      selectedChapterId,
      next.map((s) => s.id)
    );
    setSegments(saved);
  };

  const handleDelete = async (segId: string) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const saved = await tauriApi.deleteScriptSegment(selectedChapterId, segId);
    setSegments(saved);
  };

  if (!selectedChapterId) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một chương ở <strong>Bước 1 (Nhập chương)</strong> trước khi tạo kịch bản.
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      {/* Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex items-center gap-3 text-xs">
          <label className="flex items-center gap-2 text-zinc-300">
            <span>Độ dài mục tiêu:</span>
            <select
              value={targetMinutes}
              onChange={(e) => setTargetMinutes(Number(e.target.value))}
              className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
            >
              <option value={3}>3 phút (nhanh)</option>
              <option value={5}>5 phút (tiêu chuẩn)</option>
              <option value={8}>8 phút (chi tiết)</option>
              <option value={12}>12 phút (phân tích sâu)</option>
            </select>
          </label>
          <span className="font-mono text-zinc-500">
            {segments.length} đoạn
          </span>
        </div>

        <div className="flex items-center gap-2">
          {cost && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-300">
              <DollarSign className="h-3 w-3" />
              {cost.total_cost_usd.toFixed(4)}
            </span>
          )}
          <button
            type="button"
            onClick={handleGenerateScript}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            {busy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Sparkles className="h-3.5 w-3.5" />
            )}
            Tạo kịch bản thuyết minh (AI)
          </button>
        </div>
      </div>

      {currentChapter?.summary && (
        <div className="rounded-xl border border-zinc-800 bg-zinc-900/40 p-4 text-xs">
          <div className="font-semibold text-zinc-300">
            Tóm tắt chương (ngữ cảnh cho chương sau)
          </div>
          <p className="mt-1 text-zinc-400">{currentChapter.summary}</p>
        </div>
      )}

      {/* Script segments */}
      <div className="space-y-3">
        {segments.length === 0 ? (
          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-500">
            Chưa có đoạn kịch bản nào. Bấm <strong>Tạo kịch bản thuyết minh (AI)</strong> ở trên để sinh từ kết quả Bước 5–6.
          </div>
        ) : (
          segments.map((seg, idx) => (
            <div
              key={seg.id}
              className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 text-xs">
                  <span className="rounded bg-indigo-500/20 px-2 py-0.5 font-mono font-semibold text-indigo-300">
                    Đoạn #{idx + 1}
                  </span>
                  <span className="font-mono text-[11px] text-zinc-400">
                    {seg.panel_ids.length} khung gắn kèm
                  </span>
                  {seg.edited && (
                    <span className="rounded bg-emerald-500/15 px-2 py-0.5 text-[11px] text-emerald-300">
                      Đã sửa tay (khóa)
                    </span>
                  )}
                </div>

                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => handleMove(idx, -1)}
                    disabled={idx === 0}
                    className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                  >
                    <ArrowUp className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleMove(idx, 1)}
                    disabled={idx === segments.length - 1}
                    className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                  >
                    <ArrowDown className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleSaveSegment(seg)}
                    className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700"
                  >
                    <Save className="h-3 w-3" />
                    Lưu
                  </button>
                  <button
                    type="button"
                    onClick={() => handleDelete(seg.id)}
                    className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>

              <textarea
                rows={3}
                value={seg.text}
                onChange={(e) =>
                  setSegments((prev) =>
                    prev.map((s) =>
                      s.id === seg.id ? { ...s, text: e.target.value } : s
                    )
                  )
                }
                className="mt-3 w-full rounded-lg border border-zinc-800 bg-zinc-950 p-3 text-sm leading-relaxed text-zinc-100 focus:border-indigo-500 focus:outline-none"
              />

              <div className="mt-2.5 flex gap-2">
                <input
                  value={rewriteInstructions[seg.id] ?? ""}
                  onChange={(e) =>
                    setRewriteInstructions((prev) => ({
                      ...prev,
                      [seg.id]: e.target.value,
                    }))
                  }
                  placeholder="Yêu cầu viết lại đoạn này (vd: kịch tính hơn, rút ngắn 1/2)..."
                  className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 placeholder-zinc-500"
                />
                <button
                  type="button"
                  onClick={() => handleRewriteSegment(seg)}
                  disabled={rewritingId === seg.id}
                  className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
                >
                  {rewritingId === seg.id ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <RefreshCw className="h-3.5 w-3.5" />
                  )}
                  Viết lại đoạn
                </button>
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
