import { useEffect, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  Filter,
  Loader2,
  Lock,
  Save,
  Scan,
  Trash2,
  Unlock,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type PanelRecord,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

export function PanelsView() {
  const { seriesList, selectedSeriesId, selectedChapterId, pages } =
    useAppStore();

  const [selectedPageIdx, setSelectedPageIdx] = useState(0);
  const [panels, setPanels] = useState<PanelRecord[]>([]);
  const [selectedPanelId, setSelectedPanelId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  // Drag-to-draw state (in natural image coordinates)
  const overlayRef = useRef<HTMLDivElement | null>(null);
  const [dragStart, setDragStart] = useState<{ x: number; y: number } | null>(
    null
  );
  const [dragCurrent, setDragCurrent] = useState<{ x: number; y: number } | null>(
    null
  );

  const currentSeries = seriesList.find((s) => s.id === selectedSeriesId);
  const currentPage = pages[selectedPageIdx] ?? pages[0] ?? null;

  useEffect(() => {
    if (selectedPageIdx >= pages.length && pages.length > 0) {
      setSelectedPageIdx(0);
    }
  }, [pages.length, selectedPageIdx]);

  useEffect(() => {
    if (!isTauriRuntime() || !currentPage) {
      setPanels([]);
      return;
    }
    setDirty(false);
    tauriApi
      .listPagePanels(currentPage.id)
      .then(setPanels)
      .catch((err) => setNotice(`Lỗi tải khung: ${String(err)}`));
  }, [currentPage]);

  const readingDir = currentSeries?.reading_dir ?? "rtl";

  const handleDetectCurrent = async () => {
    if (!isTauriRuntime() || !currentPage) return;
    setBusy(true);
    setNotice(null);
    try {
      const detected = await tauriApi.detectPagePanels(currentPage.id, readingDir);
      setPanels(detected);
      setDirty(false);
      setNotice(`Đã tách ${detected.length} khung cho trang #${currentPage.idx + 1}.`);
    } catch (err) {
      setNotice(`Lỗi tách khung: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleDetectAllChapter = async () => {
    if (!isTauriRuntime() || pages.length === 0) return;
    setBusy(true);
    setNotice(null);
    try {
      let total = 0;
      for (const page of pages) {
        const res = await tauriApi.detectPagePanels(page.id, readingDir);
        total += res.length;
        if (currentPage && page.id === currentPage.id) {
          setPanels(res);
        }
      }
      setDirty(false);
      setNotice(`Đã tách xong ${total} khung trên toàn bộ ${pages.length} trang.`);
    } catch (err) {
      setNotice(`Lỗi tách khung cả chương: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleFilterNonStory = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice("AI Vision đang kiểm tra các khung đầu & cuối để lọc banner/quảng cáo...");
    try {
      const res = await tauriApi.filterNonStoryPanels(selectedChapterId);
      if (currentPage) {
        const refreshed = await tauriApi.listPagePanels(currentPage.id);
        setPanels(refreshed);
      }
      if (res.removed_count > 0) {
        const reasons = res.removed.map((r) => r.reason).join("; ");
        setNotice(
          `AI đã kiểm tra ${res.checked_count} khung và tự động cắt bỏ ${res.removed_count} khung quảng cáo/credit (${reasons}).`
        );
      } else {
        setNotice(`AI đã kiểm tra ${res.checked_count} khung — không phát hiện banner quảng cáo nào.`);
      }
    } catch (err) {
      setNotice(`Lỗi AI lọc khung: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSavePanels = async () => {
    if (!isTauriRuntime() || !currentPage || !selectedChapterId) return;
    setBusy(true);
    try {
      const saved = await tauriApi.savePagePanels(
        selectedChapterId,
        currentPage.id,
        panels
      );
      setPanels(saved);
      setDirty(false);
      setNotice("Đã lưu thay đổi khung vào SQLite.");
    } catch (err) {
      setNotice(`Lỗi lưu khung: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const movePanel = (index: number, delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= panels.length) return;
    const next = [...panels];
    [next[index], next[target]] = [next[target], next[index]];
    setPanels(next.map((p, idx) => ({ ...p, idx, locked: true })));
    setDirty(true);
  };

  const toggleLock = (id: string) => {
    setPanels((prev) =>
      prev.map((p) => (p.id === id ? { ...p, locked: !p.locked } : p))
    );
    setDirty(true);
  };

  const deletePanel = (id: string) => {
    setPanels((prev) =>
      prev.filter((p) => p.id !== id).map((p, idx) => ({ ...p, idx }))
    );
    if (selectedPanelId === id) setSelectedPanelId(null);
    setDirty(true);
  };

  const clientToImageCoords = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!overlayRef.current || !currentPage) return null;
    const rect = overlayRef.current.getBoundingClientRect();
    const x = Math.round(
      ((e.clientX - rect.left) / Math.max(1, rect.width)) * currentPage.width
    );
    const y = Math.round(
      ((e.clientY - rect.top) / Math.max(1, rect.height)) * currentPage.height
    );
    return {
      x: Math.max(0, Math.min(currentPage.width, x)),
      y: Math.max(0, Math.min(currentPage.height, y)),
    };
  };

  const onMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    const pt = clientToImageCoords(e);
    if (!pt) return;
    setDragStart(pt);
    setDragCurrent(pt);
  };

  const onMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!dragStart) return;
    const pt = clientToImageCoords(e);
    if (pt) setDragCurrent(pt);
  };

  const onMouseUp = () => {
    if (!dragStart || !dragCurrent || !currentPage) {
      setDragStart(null);
      setDragCurrent(null);
      return;
    }
    const x = Math.min(dragStart.x, dragCurrent.x);
    const y = Math.min(dragStart.y, dragCurrent.y);
    const w = Math.abs(dragCurrent.x - dragStart.x);
    const h = Math.abs(dragCurrent.y - dragStart.y);
    setDragStart(null);
    setDragCurrent(null);

    if (w >= 24 && h >= 24) {
      const newPanel: PanelRecord = {
        id: `temp-${Date.now()}`,
        page_id: currentPage.id,
        idx: panels.length,
        bbox: { x, y, w, h },
        locked: true,
      };
      setPanels((prev) => [...prev, newPanel]);
      setSelectedPanelId(newPanel.id);
      setDirty(true);
    }
  };

  if (!currentPage) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy nhập một chương ở màn <strong>Nhập chương (Bước 1)</strong> trước khi tách khung.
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
        <div className="flex items-center gap-2 overflow-x-auto">
          {pages.map((p, i) => (
            <button
              key={p.id}
              type="button"
              onClick={() => setSelectedPageIdx(i)}
              className={`rounded-md px-2.5 py-1 text-xs font-mono ${
                i === selectedPageIdx
                  ? "bg-indigo-600 text-white"
                  : "bg-zinc-950 text-zinc-300 hover:bg-zinc-800"
              }`}
            >
              Trang {i + 1}
            </button>
          ))}
        </div>

        <div className="flex items-center gap-2">
          <span className="rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-300">
            Hướng đọc: {readingDir.toUpperCase()}
          </span>
          <button
            type="button"
            onClick={handleDetectCurrent}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
          >
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Scan className="h-3.5 w-3.5" />}
            Tách trang này
          </button>
          <button
            type="button"
            onClick={handleDetectAllChapter}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
          >
            Tách cả chương
          </button>
          <button
            type="button"
            onClick={handleFilterNonStory}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/15 px-3 py-1.5 text-xs font-medium text-amber-200 hover:bg-amber-500/25 disabled:opacity-40"
          >
            <Filter className="h-3.5 w-3.5" />
            AI lọc quảng cáo/credit
          </button>
          <button
            type="button"
            onClick={handleSavePanels}
            disabled={busy || !dirty}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            <Save className="h-3.5 w-3.5" />
            Lưu khung
          </button>
        </div>
      </div>

      {/* Main split: Interactive Canvas + Panel Order List */}
      <div className="grid gap-4 lg:grid-cols-12">
        <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-8">
          <div className="mb-2 flex items-center justify-between text-[11px] text-zinc-400">
            <span>Kéo chuột trên ảnh để vẽ thêm khung mới (tự động khóa)</span>
            <span className="font-mono">
              {currentPage.width}×{currentPage.height}px
            </span>
          </div>

          <div className="flex justify-center overflow-auto rounded-lg bg-zinc-950 p-2">
            <div
              ref={overlayRef}
              onMouseDown={onMouseDown}
              onMouseMove={onMouseMove}
              onMouseUp={onMouseUp}
              className="relative inline-block cursor-crosshair select-none"
            >
              <img
                src={toAssetUrl(currentPage.abs_path)}
                alt={`Trang ${currentPage.idx + 1}`}
                draggable={false}
                className="max-h-[68vh] w-auto object-contain"
              />

              {panels.map((panel, index) => {
                const leftPct = (panel.bbox.x / currentPage.width) * 100;
                const topPct = (panel.bbox.y / currentPage.height) * 100;
                const widthPct = (panel.bbox.w / currentPage.width) * 100;
                const heightPct = (panel.bbox.h / currentPage.height) * 100;
                const selected = panel.id === selectedPanelId;

                return (
                  <div
                    key={panel.id}
                    onClick={(ev) => {
                      ev.stopPropagation();
                      setSelectedPanelId(panel.id);
                    }}
                    style={{
                      left: `${leftPct}%`,
                      top: `${topPct}%`,
                      width: `${widthPct}%`,
                      height: `${heightPct}%`,
                    }}
                    className={`absolute border-2 transition-colors ${
                      selected
                        ? "border-emerald-400 bg-emerald-400/15"
                        : panel.locked
                          ? "border-amber-400 bg-amber-400/10"
                          : "border-indigo-400 bg-indigo-500/10"
                    }`}
                  >
                    <span
                      className={`inline-flex items-center gap-1 px-1.5 py-0.5 font-mono text-[11px] font-bold text-zinc-950 ${
                        selected
                          ? "bg-emerald-400"
                          : panel.locked
                            ? "bg-amber-400"
                            : "bg-indigo-400"
                      }`}
                    >
                      #{index + 1}
                    </span>
                  </div>
                );
              })}

              {dragStart && dragCurrent && (
                <div
                  style={{
                    left: `${(Math.min(dragStart.x, dragCurrent.x) / currentPage.width) * 100}%`,
                    top: `${(Math.min(dragStart.y, dragCurrent.y) / currentPage.height) * 100}%`,
                    width: `${(Math.abs(dragCurrent.x - dragStart.x) / currentPage.width) * 100}%`,
                    height: `${(Math.abs(dragCurrent.y - dragStart.y) / currentPage.height) * 100}%`,
                  }}
                  className="pointer-events-none absolute border-2 border-dashed border-emerald-400 bg-emerald-400/15"
                />
              )}
            </div>
          </div>
        </div>

        <aside className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-4">
          <h3 className="text-sm font-semibold text-white">
            Thứ tự đọc ({panels.length} khung)
          </h3>
          <p className="mt-1 text-[11px] text-zinc-400">
            Khung đã khóa (màu vàng) sẽ không bị ghi đè khi bấm tách khung lại.
          </p>

          <div className="mt-3 space-y-2">
            {panels.length === 0 ? (
              <p className="text-xs text-zinc-500">
                Chưa có khung nào. Bấm &quot;Tách trang này&quot; hoặc kéo chuột vẽ khung trực tiếp trên ảnh.
              </p>
            ) : (
              panels.map((panel, idx) => (
                <div
                  key={panel.id}
                  onClick={() => setSelectedPanelId(panel.id)}
                  className={`flex items-center justify-between rounded-lg border px-3 py-2 text-xs ${
                    selectedPanelId === panel.id
                      ? "border-emerald-500/50 bg-emerald-500/10"
                      : "border-zinc-800 bg-zinc-950/60"
                  }`}
                >
                  <div>
                    <div className="font-mono font-semibold text-zinc-100">
                      Khung #{idx + 1}
                    </div>
                    <div className="font-mono text-[11px] text-zinc-500">
                      ({panel.bbox.x}, {panel.bbox.y}) · {panel.bbox.w}×{panel.bbox.h}
                    </div>
                  </div>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        movePanel(idx, -1);
                      }}
                      disabled={idx === 0}
                      className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                    >
                      <ArrowUp className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        movePanel(idx, 1);
                      }}
                      disabled={idx === panels.length - 1}
                      className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                    >
                      <ArrowDown className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleLock(panel.id);
                      }}
                      title={panel.locked ? "Mở khóa khung" : "Khóa khung"}
                      className={`rounded p-1 ${
                        panel.locked
                          ? "text-amber-300 hover:bg-amber-500/20"
                          : "text-zinc-400 hover:bg-zinc-800"
                      }`}
                    >
                      {panel.locked ? (
                        <Lock className="h-3.5 w-3.5" />
                      ) : (
                        <Unlock className="h-3.5 w-3.5" />
                      )}
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        deletePanel(panel.id);
                      }}
                      className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </aside>
      </div>
    </div>
  );
}
