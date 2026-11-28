import { useEffect, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  DollarSign,
  Loader2,
  Mic,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
  Volume2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type ChapterCostSummary,
  type ScriptSegmentRecord,
  type TtsBackend,
  type TtsConfig,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

export function ScriptView() {
  const { selectedChapterId, chapters } = useAppStore();
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);
  const [segments, setSegments] = useState<ScriptSegmentRecord[]>([]);
  const [audioUrls, setAudioUrls] = useState<Record<string, string>>({});
  const [cost, setCost] = useState<ChapterCostSummary | null>(null);
  const [targetMinutes, setTargetMinutes] = useState(5);
  const [ttsCfg, setTtsCfg] = useState<TtsConfig>({
    backend: "local",
    model: "gemini-2.5-flash-preview-tts",
    voice: "vi-VN-NamMinhNeural",
    speed: 1.15,
  });
  const [rewriteInstructions, setRewriteInstructions] = useState<
    Record<string, string>
  >({});
  const [busy, setBusy] = useState(false);
  const [ttsBusyId, setTtsBusyId] = useState<string | null>(null);
  const [rewritingId, setRewritingId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const currentChapter = chapters.find((c) => c.id === selectedChapterId) ?? null;

  const hydrateAudioUrls = async (segs: ScriptSegmentRecord[]) => {
    if (!isTauriRuntime()) return;
    const map: Record<string, string> = {};
    for (const s of segs) {
      if (s.audio_file) {
        try {
          const abs = await tauriApi.resolveWorkspaceFile(s.audio_file);
          map[s.id] = `${toAssetUrl(abs)}?t=${Date.now()}`;
        } catch {
          // ignore
        }
      }
    }
    setAudioUrls(map);
  };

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
        hydrateAudioUrls(segs);
      })
      .catch(() => {});
  }, [selectedChapterId]);

  const reloadScript = async (chapterId: string) => {
    const [segs, c] = await Promise.all([
      tauriApi.listScriptSegments(chapterId),
      tauriApi.getChapterCost(chapterId),
    ]);
    setSegments(segs);
    setCost(c);
    await hydrateAudioUrls(segs);
  };

  // Show each page's narration as soon as its request finishes.
  const seenJobUpdate = useRef(lastJobUpdate);
  useEffect(() => {
    if (seenJobUpdate.current === lastJobUpdate) return;
    seenJobUpdate.current = lastJobUpdate;
    if (
      !lastJobUpdate ||
      lastJobUpdate.chapterId !== selectedChapterId ||
      lastJobUpdate.status !== "succeeded" ||
      lastJobUpdate.step !== "script" ||
      !lastJobUpdate.message
    ) {
      return;
    }
    // A late progress event must not replace the final result or error.
    if (busy) setNotice(`${lastJobUpdate.message}...`);
    reloadScript(lastJobUpdate.chapterId).catch(() => {});
  }, [lastJobUpdate]);

  const handleGenerateScript = async (redoAll: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const segs = await tauriApi.runGenerateScript(
        selectedChapterId,
        targetMinutes,
        redoAll
      );
      setNotice(
        `Kịch bản hiện có ${segs.length} đoạn thuyết minh (mục tiêu ~${targetMinutes} phút).`
      );
    } catch (err) {
      setNotice(`Lỗi tạo kịch bản: ${String(err)}`);
    } finally {
      await reloadScript(selectedChapterId).catch(() => {});
      setBusy(false);
    }
  };

  const handleSynthesizeAllTts = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const updated = await tauriApi.synthesizeChapterTts(
        selectedChapterId,
        ttsCfg
      );
      setSegments(updated);
      await hydrateAudioUrls(updated);
      setNotice(
        `Đã tạo xong audio TTS (${ttsCfg.backend}) cho ${updated.length} đoạn (có cache theo hash).`
      );
    } catch (err) {
      setNotice(`Lỗi tạo TTS cả chương: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSynthesizeSegmentTts = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setTtsBusyId(seg.id);
    setNotice(null);
    try {
      const updated = await tauriApi.synthesizeSegmentTts({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        config: ttsCfg,
      });
      const next = segments.map((s) => (s.id === updated.id ? updated : s));
      setSegments(next);
      if (updated.audio_file) {
        const abs = await tauriApi.resolveWorkspaceFile(updated.audio_file);
        setAudioUrls((prev) => ({
          ...prev,
          [updated.id]: `${toAssetUrl(abs)}?t=${Date.now()}`,
        }));
      }
      setNotice(
        `Đã tạo audio cho đoạn #${seg.idx + 1} (${updated.duration_ms ?? 0} ms).`
      );
    } catch (err) {
      setNotice(`Lỗi tạo TTS đoạn #${seg.idx + 1}: ${String(err)}`);
    } finally {
      setTtsBusyId(null);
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
        Hãy chọn một chương ở <strong>Bước 1 (Nhập chương)</strong> trước khi tạo kịch bản &amp; TTS.
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {notice && (
        <div className="whitespace-pre-line rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      {/* Script generation bar */}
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
          <span className="font-mono text-zinc-500">{segments.length} đoạn</span>
        </div>

        <div className="flex items-center gap-2">
          {cost && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-300">
              <DollarSign className="h-3 w-3" />
              {cost.total_cost_usd.toFixed(4)}
            </span>
          )}
          <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
            <span className="inline-flex items-center gap-1.5 px-2 text-xs text-zinc-300">
              {busy ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Sparkles className="h-3.5 w-3.5" />
              )}
              Kịch bản (AI)
            </span>
            <button
              type="button"
              onClick={() => handleGenerateScript(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Tạo phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleGenerateScript(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Tạo lại tất cả
            </button>
          </div>
        </div>
      </div>

      {/* TTS controls bar (Step 8) */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3 text-xs">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="inline-flex items-center gap-1 font-semibold text-zinc-200">
            <Volume2 className="h-4 w-4 text-indigo-400" />
            TTS (Bước 8):
          </span>
          <select
            value={ttsCfg.backend}
            onChange={(e) => {
              const backend = e.target.value as TtsBackend;
              setTtsCfg((prev) => ({
                ...prev,
                backend,
                voice:
                  backend === "local"
                    ? "vi-VN-NamMinhNeural"
                    : backend === "gemini"
                      ? "Kore"
                      : "alloy",
                model:
                  backend === "gemini"
                    ? "gemini-2.5-flash-preview-tts"
                    : "gpt-4o-mini-tts",
              }));
            }}
            className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
          >
            <option value="local">Miễn phí · Edge Neural / VieNeu-TTS</option>
            <option value="gemini">Gemini TTS (trực tiếp / Custom Proxy)</option>
            <option value="custom">Custom Proxy TTS (OpenAI-compatible)</option>
            <option value="open_ai">OpenAI TTS API</option>
          </select>

          {ttsCfg.backend === "local" ? (
            <select
              value={ttsCfg.voice}
              onChange={(e) =>
                setTtsCfg((prev) => ({ ...prev, voice: e.target.value }))
              }
              className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
            >
              <option value="vi-VN-NamMinhNeural">
                NamMinh Neural (Nam review YTB · miễn phí)
              </option>
              <option value="vi-VN-HoaiMyNeural">
                Hoài My Neural (Nữ truyền cảm · miễn phí)
              </option>
              <option value="vieneu">
                VieNeu-TTS Offline (cần cài `pip install vieneu`)
              </option>
            </select>
          ) : (
            <input
              value={ttsCfg.voice}
              onChange={(e) =>
                setTtsCfg((prev) => ({ ...prev, voice: e.target.value }))
              }
              placeholder="Giọng (vd: Kore, Puck, alloy, onyx)"
              className="w-36 rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
            />
          )}

          <label className="flex items-center gap-1.5 text-zinc-300">
            <span>Tốc độ {ttsCfg.speed.toFixed(1)}×</span>
            <input
              type="range"
              min={0.7}
              max={1.5}
              step={0.1}
              value={ttsCfg.speed}
              onChange={(e) =>
                setTtsCfg((prev) => ({ ...prev, speed: Number(e.target.value) }))
              }
              className="w-20 accent-indigo-500"
            />
          </label>
        </div>

        <button
          type="button"
          onClick={handleSynthesizeAllTts}
          disabled={busy || segments.length === 0}
          className="inline-flex items-center gap-1.5 rounded-md bg-emerald-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
        >
          <Mic className="h-3.5 w-3.5" />
          Tạo TTS cả chương
        </button>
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
            Chưa có đoạn kịch bản nào. Bấm <strong>Tạo phần thiếu</strong> ở trên để sinh từ kết quả Bước 5–6.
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
                    {seg.panel_ids.length} khung
                  </span>
                  {seg.duration_ms != null && (
                    <span className="rounded bg-zinc-800 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                      {(seg.duration_ms / 1000).toFixed(2)}s
                    </span>
                  )}
                  {seg.edited && (
                    <span className="rounded bg-emerald-500/15 px-2 py-0.5 text-[11px] text-emerald-300">
                      Đã sửa tay
                    </span>
                  )}
                </div>

                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => handleSynthesizeSegmentTts(seg)}
                    disabled={ttsBusyId === seg.id}
                    className="inline-flex items-center gap-1 rounded bg-emerald-600/20 px-2 py-1 text-[11px] text-emerald-300 ring-1 ring-emerald-500/30 hover:bg-emerald-600/30 disabled:opacity-40"
                  >
                    {ttsBusyId === seg.id ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <Mic className="h-3 w-3" />
                    )}
                    Tạo TTS
                  </button>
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

              {audioUrls[seg.id] && (
                <div className="mt-2.5">
                  <audio
                    controls
                    src={audioUrls[seg.id]}
                    className="h-8 w-full"
                  />
                </div>
              )}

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
