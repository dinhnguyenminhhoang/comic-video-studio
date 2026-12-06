import { useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  Brush,
  Columns2,
  Eraser,
  GitMerge,
  Loader2,
  RotateCcw,
  ScanText,
  Sparkles,
  Trash2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type PageCleanInfo,
  type TextRegionRecord,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { confirmDialog } from "../lib/dialog";

export function CleanView() {
  const { seriesList, selectedSeriesId, selectedChapterId, pages } =
    useAppStore();

  const [selectedPageIdx, setSelectedPageIdx] = useState(0);
  const [regions, setRegions] = useState<TextRegionRecord[]>([]);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [cleanInfo, setCleanInfo] = useState<PageCleanInfo | null>(null);
  const [cleanCacheBust, setCleanCacheBust] = useState(0);

  const [mode, setMode] = useState<"brush" | "compare">("brush");
  const [brushTool, setBrushTool] = useState<"paint" | "erase">("paint");
  const [brushSize, setBrushSize] = useState(28);
  const [comparePct, setComparePct] = useState(50);
  const [ocrMode, setOcrMode] = useState<"auto" | "skip">("auto");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  // Offscreen full-resolution binary mask canvas + visible overlay canvas
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const paintingRef = useRef(false);
  const [hasMaskStrokes, setHasMaskStrokes] = useState(false);

  const currentSeries = seriesList.find((s) => s.id === selectedSeriesId);
  const currentPage = pages[selectedPageIdx] ?? pages[0] ?? null;

  useEffect(() => {
    if (!isTauriRuntime() || !currentPage) {
      setRegions([]);
      setCleanInfo(null);
      return;
    }
    setSelectedIds([]);
    setHasMaskStrokes(false);
    Promise.all([
      tauriApi.listPageTextRegions(currentPage.id),
      tauriApi.getPageClean(currentPage.id),
    ])
      .then(([regs, info]) => {
        setRegions(regs);
        setCleanInfo(info);
      })
      .catch((err) => setNotice(`Lỗi tải dữ liệu trang: ${String(err)}`));
  }, [currentPage]);

  // Reset brush canvas dimensions when switching pages
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !currentPage) return;
    canvas.width = currentPage.width;
    canvas.height = currentPage.height;
    const ctx = canvas.getContext("2d");
    if (ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
  }, [currentPage, mode]);

  const paintAt = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const x = ((e.clientX - rect.left) / Math.max(1, rect.width)) * canvas.width;
    const y = ((e.clientY - rect.top) / Math.max(1, rect.height)) * canvas.height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.globalCompositeOperation =
      brushTool === "paint" ? "source-over" : "destination-out";
    ctx.fillStyle = "rgba(244, 63, 94, 0.72)";
    ctx.beginPath();
    ctx.arc(x, y, brushSize, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
    setHasMaskStrokes(true);
  };

  const clearBrushCanvas = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (ctx) ctx.clearRect(0, 0, canvas.width, canvas.height);
    setHasMaskStrokes(false);
  };

  const exportBinaryMaskBase64 = (): string | null => {
    const src = canvasRef.current;
    if (!src) return null;
    const out = document.createElement("canvas");
    out.width = src.width;
    out.height = src.height;
    const outCtx = out.getContext("2d");
    const srcCtx = src.getContext("2d");
    if (!outCtx || !srcCtx) return null;

    const srcData = srcCtx.getImageData(0, 0, src.width, src.height);
    const binData = outCtx.createImageData(src.width, src.height);
    for (let i = 0; i < srcData.data.length; i += 4) {
      const val = srcData.data[i + 3] > 20 ? 255 : 0;
      binData.data[i] = val;
      binData.data[i + 1] = val;
      binData.data[i + 2] = val;
      binData.data[i + 3] = 255;
    }
    outCtx.putImageData(binData, 0, 0);
    return out.toDataURL("image/png");
  };

  const handleDetectText = async () => {
    if (!isTauriRuntime() || !currentPage) return;
    setBusy(true);
    setNotice(null);
    try {
      const lang =
        ocrMode === "skip" ? "skip" : currentSeries?.source_lang ?? "auto";
      const detected = await tauriApi.detectPageText(currentPage.id, lang);
      const info = await tauriApi.getPageClean(currentPage.id);
      setRegions(detected);
      setCleanInfo(info);
      setNotice(`Đã phát hiện ${detected.length} vùng chữ & sinh mask tự động.`);
    } catch (err) {
      setNotice(`Lỗi phát hiện chữ: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleInpaint = async (useUserMaskOnly = false) => {
    if (!isTauriRuntime() || !currentPage) return;
    setBusy(true);
    setNotice(null);
    try {
      if (hasMaskStrokes) {
        const b64 = exportBinaryMaskBase64();
        if (b64) {
          await tauriApi.savePageMask(currentPage.id, b64);
        }
      }
      const info = await tauriApi.runInpaintPage({
        pageId: currentPage.id,
        useUserMaskOnly,
        maxTileSize: 1024,
      });
      setCleanInfo(info);
      setCleanCacheBust((n) => n + 1);
      setMode("compare");
      setNotice("Đã xóa chữ xong (giữ nguyên ảnh gốc). Kéo thanh trượt để so sánh trước/sau.");
    } catch (err) {
      setNotice(`Lỗi xóa chữ: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRegionTextChange = async (region: TextRegionRecord, newText: string) => {
    setRegions((prev) =>
      prev.map((r) => (r.id === region.id ? { ...r, src_text: newText, edited: true } : r))
    );
    if (!isTauriRuntime() || !selectedChapterId) return;
    try {
      await tauriApi.updateTextRegion({
        chapterId: selectedChapterId,
        regionId: region.id,
        srcText: newText,
      });
    } catch (err) {
      setNotice(`Lỗi lưu chữ OCR: ${String(err)}`);
    }
  };

  const handleMergeSelected = async () => {
    if (!isTauriRuntime() || !currentPage || selectedIds.length < 2) return;
    const updated = await tauriApi.mergeTextRegions(currentPage.id, selectedIds);
    setRegions(updated);
    setSelectedIds([]);
  };

  const handleDeleteRegion = async (id: string) => {
    if (!isTauriRuntime() || !currentPage) return;
    const pageId = currentPage.id;
    if (!await confirmDialog({ title: "Xóa vùng chữ", message: "Vùng chữ này và bản dịch của nó sẽ bị xóa.", confirmLabel: "Xóa vùng chữ", danger: true })) return;
    try {
      setRegions(await tauriApi.deleteTextRegion(pageId, id));
      setSelectedIds((prev) => prev.filter((x) => x !== id));
    } catch (err) {
      setNotice(`Lỗi xóa vùng chữ: ${String(err)}`);
    }
  };

  if (!currentPage) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy nhập chương ở <strong>Bước 1</strong> trước khi phát hiện chữ và xóa chữ.
      </div>
    );
  }

  const origUrl = `${toAssetUrl(currentPage.abs_path)}?v=${encodeURIComponent(currentPage.hash)}`;
  const cleanUrl = cleanInfo?.clean_abs_path
    ? `${toAssetUrl(cleanInfo.clean_abs_path)}?v=${cleanCacheBust}`
    : null;

  return (
    <div className="space-y-4">
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      {/* Top toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex items-center gap-1.5 overflow-x-auto">
          {pages.map((p, i) => (
            <button
              key={p.id}
              type="button"
              onClick={() => setSelectedPageIdx(i)}
              className={`rounded-md px-2.5 py-1 font-mono text-xs ${
                i === selectedPageIdx
                  ? "bg-indigo-600 text-white"
                  : "bg-zinc-950 text-zinc-300 hover:bg-zinc-800"
              }`}
            >
              Trang {i + 1}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <select
            value={ocrMode}
            onChange={(e) => setOcrMode(e.target.value as "auto" | "skip")}
            className="rounded-md border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-200"
          >
            <option value="auto">Tạo mask + OCR local</option>
            <option value="skip">Chỉ tạo mask (AI Vision đọc sau)</option>
          </select>

          <button
            type="button"
            onClick={handleDetectText}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
          >
            {busy ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <ScanText className="h-3.5 w-3.5" />
            )}
            Phát hiện chữ
          </button>

          <button
            type="button"
            onClick={() => handleInpaint(false)}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            <Sparkles className="h-3.5 w-3.5" />
            Xóa chữ (Inpaint)
          </button>
        </div>
      </div>

      {/* Main split: Canvas (Brush / Before-After) + OCR Regions */}
      <div className="grid gap-4 lg:grid-cols-12">
        <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-8">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
              <button
                type="button"
                onClick={() => setMode("brush")}
                className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs ${
                  mode === "brush"
                    ? "bg-indigo-600 text-white"
                    : "text-zinc-400 hover:text-white"
                }`}
              >
                <Brush className="h-3.5 w-3.5" />
                Cọ sửa mask
              </button>
              <button
                type="button"
                onClick={() => setMode("compare")}
                disabled={!cleanUrl}
                className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs disabled:opacity-35 ${
                  mode === "compare"
                    ? "bg-indigo-600 text-white"
                    : "text-zinc-400 hover:text-white"
                }`}
              >
                <Columns2 className="h-3.5 w-3.5" />
                So sánh trước/sau
              </button>
            </div>

            {mode === "brush" ? (
              <div className="flex items-center gap-2 text-xs">
                <button
                  type="button"
                  onClick={() => setBrushTool("paint")}
                  className={`rounded px-2 py-1 ${
                    brushTool === "paint"
                      ? "bg-rose-500/20 text-rose-300 ring-1 ring-rose-500/40"
                      : "bg-zinc-950 text-zinc-400"
                  }`}
                >
                  Tô thêm
                </button>
                <button
                  type="button"
                  onClick={() => setBrushTool("erase")}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 ${
                    brushTool === "erase"
                      ? "bg-zinc-700 text-white"
                      : "bg-zinc-950 text-zinc-400"
                  }`}
                >
                  <Eraser className="h-3 w-3" />
                  Tẩy
                </button>
                <label className="flex items-center gap-1.5 text-zinc-400">
                  Cỡ:
                  <input
                    type="range"
                    min={8}
                    max={90}
                    value={brushSize}
                    onChange={(e) => setBrushSize(Number(e.target.value))}
                    className="w-20 accent-indigo-500"
                  />
                </label>
                <button
                  type="button"
                  onClick={clearBrushCanvas}
                  title="Xóa nét cọ"
                  className="rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-white"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                </button>
              </div>
            ) : (
              <label className="flex items-center gap-2 text-xs text-zinc-300">
                <span>Trước / Sau ({comparePct}%)</span>
                <input
                  type="range"
                  min={0}
                  max={100}
                  value={comparePct}
                  onChange={(e) => setComparePct(Number(e.target.value))}
                  className="w-36 accent-indigo-500"
                />
              </label>
            )}
          </div>

          <div className="flex justify-center overflow-auto rounded-lg bg-zinc-950 p-2">
            {mode === "brush" || !cleanUrl ? (
              <div className="relative inline-block select-none">
                <img
                  src={cleanUrl ?? origUrl}
                  alt={`Trang ${currentPage.idx + 1}`}
                  draggable={false}
                  className="max-h-[66vh] w-auto object-contain"
                />
                <canvas
                  ref={canvasRef}
                  onPointerDown={(e) => {
                    e.currentTarget.setPointerCapture(e.pointerId);
                    paintingRef.current = true;
                    paintAt(e);
                  }}
                  onPointerMove={(e) => {
                    if (paintingRef.current) paintAt(e);
                  }}
                  onPointerUp={() => {
                    paintingRef.current = false;
                  }}
                  className="absolute inset-0 h-full w-full cursor-crosshair"
                />
              </div>
            ) : (
              <div className="relative inline-block select-none overflow-hidden">
                <img
                  src={cleanUrl}
                  alt="Trang sạch"
                  draggable={false}
                  className="max-h-[66vh] w-auto object-contain"
                />
                <div
                  style={{ clipPath: `inset(0 ${100 - comparePct}% 0 0)` }}
                  className="absolute inset-0"
                >
                  <img
                    src={origUrl}
                    alt="Trang gốc"
                    draggable={false}
                    className="h-full w-full object-contain"
                  />
                </div>
                <div
                  style={{ left: `${comparePct}%` }}
                  className="pointer-events-none absolute inset-y-0 w-0.5 bg-indigo-400 shadow"
                />
              </div>
            )}
          </div>
        </div>

        {/* OCR regions sidebar */}
        <aside className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-4">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-semibold text-white">
              Vùng chữ ({regions.length})
            </h3>
            {selectedIds.length >= 2 && (
              <button
                type="button"
                onClick={handleMergeSelected}
                className="inline-flex items-center gap-1 rounded bg-indigo-600 px-2 py-1 text-[11px] font-medium text-white hover:bg-indigo-500"
              >
                <GitMerge className="h-3 w-3" />
                Gộp ({selectedIds.length})
              </button>
            )}
          </div>
          <p className="mt-1 text-[11px] text-zinc-400">
            Vùng có độ tin cậy &lt; 75% được tô vàng để kiểm tra lại.
          </p>

          <div className="mt-3 max-h-[62vh] space-y-2 overflow-y-auto pr-1">
            {regions.length === 0 ? (
              <p className="text-xs text-zinc-500">
                Chưa có vùng chữ. Bấm &quot;Phát hiện chữ&quot; ở thanh công cụ trên.
              </p>
            ) : (
              regions.map((region, idx) => {
                const lowConf = region.confidence > 0 && region.confidence < 0.75;
                const checked = selectedIds.includes(region.id);
                return (
                  <div
                    key={region.id}
                    className={`rounded-lg border p-2.5 text-xs ${
                      lowConf
                        ? "border-amber-500/40 bg-amber-500/10"
                        : "border-zinc-800 bg-zinc-950/60"
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <label className="flex items-center gap-1.5 font-mono text-[11px] text-zinc-300">
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={(e) =>
                            setSelectedIds((prev) =>
                              e.target.checked
                                ? [...prev, region.id]
                                : prev.filter((id) => id !== region.id)
                            )
                          }
                          className="accent-indigo-500"
                        />
                        <span>#{idx + 1}</span>
                        {lowConf && (
                          <span className="inline-flex items-center gap-0.5 text-amber-300">
                            <AlertTriangle className="h-3 w-3" />
                            {Math.round(region.confidence * 100)}%
                          </span>
                        )}
                      </label>
                      <button
                        type="button"
                        onClick={() => handleDeleteRegion(region.id)}
                        className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                      >
                        <Trash2 className="h-3 w-3" />
                      </button>
                    </div>
                    <textarea
                      rows={2}
                      value={region.src_text}
                      onChange={(e) => handleRegionTextChange(region, e.target.value)}
                      placeholder="Để trống nếu dùng AI Vision đọc ở Bước 5..."
                      className="mt-2 w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-100 placeholder-zinc-500 focus:border-indigo-500 focus:outline-none"
                    />
                  </div>
                );
              })
            )}
          </div>
        </aside>
      </div>
    </div>
  );
}
