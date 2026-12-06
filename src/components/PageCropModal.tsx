import { useEffect, useRef, useState } from "react";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Crop,
  Loader2,
  Maximize2,
  Minimize2,
  RotateCcw,
  Save,
  Scissors,
  X,
  ZoomIn,
} from "lucide-react";
import { defaultAutoCropConfig, defaultAutomationSettings } from "../lib/automation";
import { isTauriRuntime, tauriApi, toAssetUrl, type PageItem } from "../lib/tauriApi";
import { reloadChapters } from "../lib/useWorkspaceSync";
import { useAppStore } from "../store/useAppStore";

type EditMode = "keep" | "cut_band";
type ViewScale = "strip" | "fit" | "actual";
type ApplyScope = "single" | "from_here" | "all";
type DragKind =
  | "new_box"
  | "n"
  | "s"
  | "e"
  | "w"
  | "nw"
  | "ne"
  | "sw"
  | "se"
  | "new_band"
  | "band_n"
  | "band_s";

interface CropBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface BandRange {
  yStart: number;
  yEnd: number;
}

interface ActiveDrag {
  kind: DragKind;
  startX: number;
  startY: number;
  initialBox: CropBox;
  initialBand: BandRange | null;
}

export function PageCropModal({
  chapterId,
  pages,
  initialIndex,
  onClose,
  onPagesUpdated,
}: {
  chapterId: string;
  pages: PageItem[];
  initialIndex: number;
  onClose: () => void;
  onPagesUpdated: (pages: PageItem[]) => void;
}) {
  const seriesList = useAppStore((s) => s.seriesList);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const setSeriesList = useAppStore((s) => s.setSeriesList);
  const [index, setIndex] = useState(() =>
    Math.max(0, Math.min(pages.length - 1, initialIndex))
  );
  const [mode, setMode] = useState<EditMode>("cut_band");
  const [viewScale, setViewScale] = useState<ViewScale>("strip");
  const [applyScope, setApplyScope] = useState<ApplyScope>("single");
  const [busy, setBusy] = useState(false);
  const [hasBackup, setHasBackup] = useState(false);
  const [feedback, setFeedback] = useState<{ tone: "ok" | "err"; text: string } | null>(
    null
  );

  const currentIndex = Math.max(0, Math.min(pages.length - 1, index));
  const page = pages[currentIndex];

  const [box, setBox] = useState<CropBox>(() => ({
    x: 0,
    y: 0,
    w: page?.width ?? 100,
    h: page?.height ?? 100,
  }));
  const [band, setBand] = useState<BandRange | null>(null);
  const [drag, setDrag] = useState<ActiveDrag | null>(null);

  const overlayRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  // Reset crop selection & check original backup when page or its dimensions change
  useEffect(() => {
    if (!page) return;
    setBox({ x: 0, y: 0, w: page.width, h: page.height });
    setBand(null);
    let cancelled = false;
    if (isTauriRuntime()) {
      tauriApi
        .hasChapterPageBackup(page.id)
        .then((exists) => {
          if (!cancelled) setHasBackup(exists);
        })
        .catch(() => {
          if (!cancelled) setHasBackup(false);
        });
    } else {
      setHasBackup(false);
    }
    return () => {
      cancelled = true;
    };
  }, [page?.id, page?.hash, page?.width, page?.height]);

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: 0 });
    setFeedback(null);
  }, [page?.id]);

  useEffect(() => {
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "Escape" && !busy) {
        e.preventDefault();
        closeRef.current();
      } else if (e.key === "ArrowLeft" && !busy) {
        e.preventDefault();
        setIndex((i) => Math.max(0, i - 1));
      } else if (e.key === "ArrowRight" && !busy) {
        e.preventDefault();
        setIndex((i) => Math.min(pages.length - 1, i + 1));
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.body.style.overflow = prevOverflow;
    };
  }, [busy, pages.length]);

  if (!page) return null;

  const clampX = (v: number) => Math.max(0, Math.min(page.width, Math.round(v)));
  const clampY = (v: number) => Math.max(0, Math.min(page.height, Math.round(v)));

  const pointerToImage = (e: React.PointerEvent<HTMLElement>) => {
    const el = overlayRef.current;
    if (!el) return { x: 0, y: 0 };
    const rect = el.getBoundingClientRect();
    const x = clampX(((e.clientX - rect.left) / Math.max(1, rect.width)) * page.width);
    const y = clampY(((e.clientY - rect.top) / Math.max(1, rect.height)) * page.height);
    return { x, y };
  };

  const beginDrag = (kind: DragKind, e: React.PointerEvent<HTMLElement>) => {
    if (busy || e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    overlayRef.current?.setPointerCapture(e.pointerId);
    const pt = pointerToImage(e);
    setDrag({
      kind,
      startX: pt.x,
      startY: pt.y,
      initialBox: { ...box },
      initialBand: band ? { ...band } : null,
    });
    if (kind === "new_band") {
      setBand({ yStart: pt.y, yEnd: pt.y });
    }
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!drag) return;
    // Auto-scroll when pointer approaches top/bottom edge of scroll viewport
    if (scrollRef.current) {
      const sRect = scrollRef.current.getBoundingClientRect();
      const edgeZone = 48;
      if (e.clientY < sRect.top + edgeZone) {
        scrollRef.current.scrollTop -= 18;
      } else if (e.clientY > sRect.bottom - edgeZone) {
        scrollRef.current.scrollTop += 18;
      }
    }

    const pt = pointerToImage(e);
    const minSize = 32;
    const b = drag.initialBox;
    const right = b.x + b.w;
    const bottom = b.y + b.h;

    switch (drag.kind) {
      case "new_box": {
        const w = Math.abs(pt.x - drag.startX);
        const h = Math.abs(pt.y - drag.startY);
        if (w >= 16 || h >= 16) {
          const nx = Math.min(drag.startX, pt.x);
          const ny = Math.min(drag.startY, pt.y);
          setBox({
            x: nx,
            y: ny,
            w: Math.max(minSize, Math.min(page.width - nx, w)),
            h: Math.max(minSize, Math.min(page.height - ny, h)),
          });
        }
        break;
      }
      case "n": {
        const ny = Math.min(bottom - minSize, pt.y);
        setBox({ ...b, y: ny, h: bottom - ny });
        break;
      }
      case "s": {
        const nb = Math.max(b.y + minSize, pt.y);
        setBox({ ...b, h: nb - b.y });
        break;
      }
      case "w": {
        const nx = Math.min(right - minSize, pt.x);
        setBox({ ...b, x: nx, w: right - nx });
        break;
      }
      case "e": {
        const nr = Math.max(b.x + minSize, pt.x);
        setBox({ ...b, w: nr - b.x });
        break;
      }
      case "nw": {
        const nx = Math.min(right - minSize, pt.x);
        const ny = Math.min(bottom - minSize, pt.y);
        setBox({ x: nx, y: ny, w: right - nx, h: bottom - ny });
        break;
      }
      case "ne": {
        const nr = Math.max(b.x + minSize, pt.x);
        const ny = Math.min(bottom - minSize, pt.y);
        setBox({ x: b.x, y: ny, w: nr - b.x, h: bottom - ny });
        break;
      }
      case "sw": {
        const nx = Math.min(right - minSize, pt.x);
        const nb = Math.max(b.y + minSize, pt.y);
        setBox({ x: nx, y: b.y, w: right - nx, h: nb - b.y });
        break;
      }
      case "se": {
        const nr = Math.max(b.x + minSize, pt.x);
        const nb = Math.max(b.y + minSize, pt.y);
        setBox({ x: b.x, y: b.y, w: nr - b.x, h: nb - b.y });
        break;
      }
      case "new_band": {
        setBand({
          yStart: Math.min(drag.startY, pt.y),
          yEnd: Math.max(drag.startY, pt.y),
        });
        break;
      }
      case "band_n": {
        if (!drag.initialBand) break;
        const ny = Math.min(drag.initialBand.yEnd - 4, pt.y);
        setBand({ yStart: ny, yEnd: drag.initialBand.yEnd });
        break;
      }
      case "band_s": {
        if (!drag.initialBand) break;
        const nb = Math.max(drag.initialBand.yStart + 4, pt.y);
        setBand({ yStart: drag.initialBand.yStart, yEnd: nb });
        break;
      }
    }
  };

  const endDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!drag) return;
    if (overlayRef.current?.hasPointerCapture(e.pointerId)) {
      overlayRef.current.releasePointerCapture(e.pointerId);
    }
    if (drag.kind === "new_band" && band && band.yEnd - band.yStart < 8) {
      setBand(null);
    }
    setDrag(null);
  };

  const targetPageIds = () => {
    if (applyScope === "all") return pages.map((p) => p.id);
    if (applyScope === "from_here") return pages.slice(currentIndex).map((p) => p.id);
    return [page.id];
  };

  const applyKeepCrop = async () => {
    if (!isTauriRuntime() || busy) return;
    if (box.x === 0 && box.y === 0 && box.w === page.width && box.h === page.height) {
      setFeedback({
        tone: "err",
        text: "Vùng giữ lại đang là toàn bộ trang — hãy kéo cạnh trên/dưới hoặc vẽ vùng cần giữ trước.",
      });
      return;
    }
    setBusy(true);
    setFeedback(null);
    try {
      const ids = targetPageIds();
      const updated =
        ids.length === 1
          ? await tauriApi.cropChapterPage({
              chapterId,
              pageId: page.id,
              x: box.x,
              y: box.y,
              width: box.w,
              height: box.h,
            })
          : await tauriApi.batchCropChapterPages({
              chapterId,
              pageIds: ids,
              xPct: box.x / page.width,
              yPct: box.y / page.height,
              wPct: box.w / page.width,
              hPct: box.h / page.height,
            });
      onPagesUpdated(updated);
      await reloadChapters();
      setHasBackup(true);
      const nextPage = updated.find((p) => p.id === page.id);
      setFeedback({
        tone: "ok",
        text:
          ids.length === 1
            ? `Đã cắt trang #${currentIndex + 1} → ${nextPage?.width ?? box.w}×${nextPage?.height ?? box.h}px.`
            : `Đã cắt đồng loạt ${ids.length} trang trong chương theo cùng tỷ lệ vùng chọn!`,
      });
    } catch (err) {
      setFeedback({ tone: "err", text: `Lỗi cắt ảnh: ${String(err)}` });
    } finally {
      setBusy(false);
    }
  };

  const applyCutBand = async () => {
    if (!isTauriRuntime() || busy || !band) return;
    const cutH = band.yEnd - band.yStart;
    if (cutH < 4) {
      setFeedback({ tone: "err", text: "Hãy kéo chọn dải ngang cần xóa trên trang ảnh." });
      return;
    }
    if (page.height - cutH < 32) {
      setFeedback({
        tone: "err",
        text: "Phần ảnh còn lại quá nhỏ (< 32px). Nếu muốn bỏ cả trang, hãy dùng nút xóa trang.",
      });
      return;
    }
    setBusy(true);
    setFeedback(null);
    try {
      const ids = targetPageIds();
      const updated =
        ids.length === 1
          ? await tauriApi.cutChapterPageBand({
              chapterId,
              pageId: page.id,
              yStart: band.yStart,
              yEnd: band.yEnd,
            })
          : await tauriApi.batchCutChapterPagesBand({
              chapterId,
              pageIds: ids,
              yStartPct: band.yStart / page.height,
              yEndPct: band.yEnd / page.height,
            });
      onPagesUpdated(updated);
      await reloadChapters();
      setHasBackup(true);
      setBand(null);
      const nextPage = updated.find((p) => p.id === page.id);
      setFeedback({
        tone: "ok",
        text:
          ids.length === 1
            ? `Đã xóa dải ${cutH}px & nối ảnh trang #${currentIndex + 1} → ${nextPage?.width ?? page.width}×${nextPage?.height ?? page.height - cutH}px.`
            : `Đã xóa dải ngang & nối ảnh hàng loạt cho ${ids.length} trang!`,
      });
    } catch (err) {
      setFeedback({ tone: "err", text: `Lỗi cắt nối dải ngang: ${String(err)}` });
    } finally {
      setBusy(false);
    }
  };

  const currentTrimPercents = () => {
    if (mode === "cut_band" && band && band.yEnd > band.yStart) {
      const topPct =
        band.yStart <= Math.max(12, page.height * 0.02)
          ? Number(((band.yEnd / page.height) * 100).toFixed(1))
          : 0;
      const botPct =
        band.yEnd >= page.height - Math.max(12, page.height * 0.02)
          ? Number((((page.height - band.yStart) / page.height) * 100).toFixed(1))
          : 0;
      return { topPct, botPct };
    }
    const topPct = Number(((box.y / page.height) * 100).toFixed(1));
    const botPct = Number(
      (((page.height - (box.y + box.h)) / page.height) * 100).toFixed(1)
    );
    return { topPct, botPct };
  };

  const saveSeriesAutoCropRule = async (target: "bookends" | "all_pages") => {
    const activeSeries = seriesList.find((s) => s.id === selectedSeriesId);
    if (!isTauriRuntime() || !activeSeries || busy) return;
    const { topPct, botPct } = currentTrimPercents();
    if (topPct < 0.5 && botPct < 0.5) {
      setFeedback({
        tone: "err",
        text: "Hãy đánh dấu phần cắt ở sát đầu trang hoặc sát cuối trang trước khi lưu làm quy tắc tự cắt.",
      });
      return;
    }
    setBusy(true);
    setFeedback(null);
    try {
      const prevAuto = {
        ...defaultAutomationSettings(),
        ...activeSeries.project_settings.automation,
      };
      const prevCrop = { ...defaultAutoCropConfig(), ...prevAuto.auto_crop };
      const nextCrop =
        target === "bookends"
          ? {
              ...prevCrop,
              enabled: true,
              ...(topPct >= 0.5 && currentIndex === 0
                ? { first_page_top_pct: Math.min(80, topPct) }
                : topPct >= 0.5
                  ? { first_page_top_pct: Math.min(80, topPct) }
                  : {}),
              ...(botPct >= 0.5
                ? { last_page_bottom_pct: Math.min(80, botPct) }
                : {}),
            }
          : {
              ...prevCrop,
              enabled: true,
              all_pages_top_pct: Math.min(45, topPct),
              all_pages_bottom_pct: Math.min(45, botPct),
            };
      const saved = await tauriApi.saveProjectSettings({
        seriesId: activeSeries.id,
        name: activeSeries.name,
        sourceLang: activeSeries.source_lang,
        readingDir: activeSeries.reading_dir,
        stylePrompt: activeSeries.style_prompt,
        audioMode: activeSeries.audio_mode,
        settings: {
          ...activeSeries.project_settings,
          automation: { ...prevAuto, auto_crop: nextCrop },
        },
      });
      setSeriesList(
        useAppStore
          .getState()
          .seriesList.map((s) => (s.id === saved.id ? saved : s))
      );
      setFeedback({
        tone: "ok",
        text:
          target === "bookends"
            ? `Đã lưu mẫu tự cắt cho “${activeSeries.name}” (Đầu trang #1: ${nextCrop.first_page_top_pct}%, Cuối trang #Cuối: ${nextCrop.last_page_bottom_pct}%). Mọi chương mới nhập về sẽ tự cắt!`
            : `Đã lưu mẫu tự cắt mọi trang cho “${activeSeries.name}” (Đầu: ${nextCrop.all_pages_top_pct}%, Chân: ${nextCrop.all_pages_bottom_pct}%).`,
      });
    } catch (err) {
      setFeedback({ tone: "err", text: `Lỗi lưu mẫu tự cắt: ${String(err)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleRestoreOriginal = async () => {
    if (!isTauriRuntime() || busy || !hasBackup) return;
    setBusy(true);
    setFeedback(null);
    try {
      const updated = await tauriApi.restoreChapterPageOriginal(chapterId, page.id);
      onPagesUpdated(updated);
      await reloadChapters();
      setHasBackup(false);
      const nextPage = updated.find((p) => p.id === page.id);
      setFeedback({
        tone: "ok",
        text: `Đã khôi phục ảnh gốc trang #${currentIndex + 1} (${nextPage?.width ?? page.width}×${nextPage?.height ?? page.height}px).`,
      });
    } catch (err) {
      setFeedback({ tone: "err", text: `Lỗi khôi phục ảnh gốc: ${String(err)}` });
    } finally {
      setBusy(false);
    }
  };

  const imgSrc = `${toAssetUrl(page.abs_path)}?v=${encodeURIComponent(page.hash)}`;
  const isBoxFull =
    box.x === 0 && box.y === 0 && box.w === page.width && box.h === page.height;

  const imgClassName =
    viewScale === "fit"
      ? "block max-h-[76vh] w-auto max-w-full select-none"
      : viewScale === "strip"
        ? "block h-auto w-[min(620px,100%)] select-none"
        : "block h-auto max-w-none select-none";

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`Cắt ảnh trang ${currentIndex + 1}`}
      className="fixed inset-0 z-50 flex flex-col bg-black/95 text-zinc-100"
    >
      {/* Header */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-zinc-800 bg-zinc-950 px-4 py-2.5">
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex items-center gap-2">
            <Scissors className="h-4 w-4 text-indigo-400" />
            <h3 className="text-sm font-semibold text-white">
              Cắt ảnh · Trang #{currentIndex + 1}/{pages.length}
            </h3>
          </div>
          <span className="rounded bg-zinc-900 px-2 py-0.5 font-mono text-xs text-zinc-300">
            {page.width}×{page.height}px
          </span>
          {hasBackup && (
            <span className="rounded border border-amber-500/40 bg-amber-500/10 px-2 py-0.5 text-[11px] text-amber-200">
              Đã cắt (có bản gốc)
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            disabled={busy || currentIndex === 0}
            onClick={() => setIndex(0)}
            className="rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
            title="Về trang đầu (#1)"
          >
            #1
          </button>
          <button
            type="button"
            disabled={busy || currentIndex <= 0}
            onClick={() => setIndex((i) => Math.max(0, i - 1))}
            className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-30"
            title="Trang trước (←)"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            Trước
          </button>
          <button
            type="button"
            disabled={busy || currentIndex >= pages.length - 1}
            onClick={() => setIndex((i) => Math.min(pages.length - 1, i + 1))}
            className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-30"
            title="Trang sau (→)"
          >
            Sau
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            disabled={busy || currentIndex === pages.length - 1}
            onClick={() => setIndex(pages.length - 1)}
            className="rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
            title={`Tới trang cuối (#${pages.length})`}
          >
            #{pages.length}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="ml-2 rounded p-1.5 text-zinc-400 hover:bg-zinc-800 hover:text-white disabled:opacity-40"
            title="Đóng (Esc)"
          >
            <X className="h-5 w-5" />
          </button>
        </div>
      </div>

      {/* Main workspace: Left canvas + Right control panel */}
      <div className="grid min-h-0 flex-1 lg:grid-cols-[1fr_340px]">
        {/* Interactive Canvas */}
        <div
          ref={scrollRef}
          className="min-h-0 overflow-auto bg-zinc-950/80 p-4 sm:p-6"
        >
          <div className="flex min-h-full items-start justify-center">
            <div
              ref={overlayRef}
              onPointerDown={(e) =>
                beginDrag(mode === "keep" ? "new_box" : "new_band", e)
              }
              onPointerMove={handlePointerMove}
              onPointerUp={endDrag}
              onPointerCancel={endDrag}
              className="relative inline-block cursor-crosshair touch-none select-none shadow-2xl ring-1 ring-zinc-800"
            >
              <img
                key={`${page.id}-${page.hash}`}
                src={imgSrc}
                alt={`Trang ${currentIndex + 1}`}
                draggable={false}
                className={imgClassName}
              />

              {mode === "keep" ? (
                <>
                  {/* Dimmed cut-away regions outside keep box */}
                  {box.y > 0 && (
                    <div
                      style={{
                        left: 0,
                        top: 0,
                        width: "100%",
                        height: `${(box.y / page.height) * 100}%`,
                      }}
                      className="pointer-events-none absolute bg-black/70"
                    />
                  )}
                  {box.y + box.h < page.height && (
                    <div
                      style={{
                        left: 0,
                        top: `${((box.y + box.h) / page.height) * 100}%`,
                        width: "100%",
                        height: `${((page.height - (box.y + box.h)) / page.height) * 100}%`,
                      }}
                      className="pointer-events-none absolute bg-black/70"
                    />
                  )}
                  {box.x > 0 && (
                    <div
                      style={{
                        left: 0,
                        top: `${(box.y / page.height) * 100}%`,
                        width: `${(box.x / page.width) * 100}%`,
                        height: `${(box.h / page.height) * 100}%`,
                      }}
                      className="pointer-events-none absolute bg-black/70"
                    />
                  )}
                  {box.x + box.w < page.width && (
                    <div
                      style={{
                        left: `${((box.x + box.w) / page.width) * 100}%`,
                        top: `${(box.y / page.height) * 100}%`,
                        width: `${((page.width - (box.x + box.w)) / page.width) * 100}%`,
                        height: `${(box.h / page.height) * 100}%`,
                      }}
                      className="pointer-events-none absolute bg-black/70"
                    />
                  )}

                  {/* Active keep box + edge/corner handles */}
                  <div
                    style={{
                      left: `${(box.x / page.width) * 100}%`,
                      top: `${(box.y / page.height) * 100}%`,
                      width: `${(box.w / page.width) * 100}%`,
                      height: `${(box.h / page.height) * 100}%`,
                    }}
                    className="pointer-events-none absolute border-2 border-emerald-400 shadow-[0_0_0_1px_rgba(0,0,0,0.6)]"
                  >
                    <span className="pointer-events-none absolute left-2 top-2 rounded bg-emerald-500 px-1.5 py-0.5 font-mono text-[11px] font-bold text-zinc-950 shadow">
                      Giữ lại: {box.w}×{box.h}px
                    </span>

                    {/* Top & bottom bar handles (wide & easy to grab on vertical strips) */}
                    <div
                      onPointerDown={(e) => beginDrag("n", e)}
                      className="pointer-events-auto absolute -top-2 left-0 right-0 flex h-4 cursor-ns-resize items-center justify-center"
                    >
                      <span className="h-1.5 w-14 rounded-full bg-emerald-400 shadow" />
                    </div>
                    <div
                      onPointerDown={(e) => beginDrag("s", e)}
                      className="pointer-events-auto absolute -bottom-2 left-0 right-0 flex h-4 cursor-ns-resize items-center justify-center"
                    >
                      <span className="h-1.5 w-14 rounded-full bg-emerald-400 shadow" />
                    </div>

                    {/* Left & right bar handles */}
                    <div
                      onPointerDown={(e) => beginDrag("w", e)}
                      className="pointer-events-auto absolute -left-2 bottom-0 top-0 flex w-4 cursor-ew-resize items-center justify-center"
                    >
                      <span className="h-14 w-1.5 rounded-full bg-emerald-400 shadow" />
                    </div>
                    <div
                      onPointerDown={(e) => beginDrag("e", e)}
                      className="pointer-events-auto absolute -right-2 bottom-0 top-0 flex w-4 cursor-ew-resize items-center justify-center"
                    >
                      <span className="h-14 w-1.5 rounded-full bg-emerald-400 shadow" />
                    </div>

                    {/* 4 Corner handles */}
                    <div
                      onPointerDown={(e) => beginDrag("nw", e)}
                      className="pointer-events-auto absolute -left-2 -top-2 h-4 w-4 cursor-nwse-resize rounded-sm border border-zinc-950 bg-emerald-400"
                    />
                    <div
                      onPointerDown={(e) => beginDrag("ne", e)}
                      className="pointer-events-auto absolute -right-2 -top-2 h-4 w-4 cursor-nesw-resize rounded-sm border border-zinc-950 bg-emerald-400"
                    />
                    <div
                      onPointerDown={(e) => beginDrag("sw", e)}
                      className="pointer-events-auto absolute -bottom-2 -left-2 h-4 w-4 cursor-nesw-resize rounded-sm border border-zinc-950 bg-emerald-400"
                    />
                    <div
                      onPointerDown={(e) => beginDrag("se", e)}
                      className="pointer-events-auto absolute -bottom-2 -right-2 h-4 w-4 cursor-nwse-resize rounded-sm border border-zinc-950 bg-emerald-400"
                    />
                  </div>
                </>
              ) : (
                band &&
                band.yEnd > band.yStart && (
                  <div
                    style={{
                      left: 0,
                      top: `${(band.yStart / page.height) * 100}%`,
                      width: "100%",
                      height: `${((band.yEnd - band.yStart) / page.height) * 100}%`,
                    }}
                    className="pointer-events-none absolute border-y-2 border-red-400 bg-red-500/35"
                  >
                    <span className="pointer-events-none absolute left-2 top-2 rounded bg-red-500 px-1.5 py-0.5 font-mono text-[11px] font-bold text-white shadow">
                      Xóa dải: Y {band.yStart} → {band.yEnd} ({band.yEnd - band.yStart}px)
                    </span>

                    <div
                      onPointerDown={(e) => beginDrag("band_n", e)}
                      className="pointer-events-auto absolute -top-2 left-0 right-0 flex h-4 cursor-ns-resize items-center justify-center"
                    >
                      <span className="h-1.5 w-16 rounded-full bg-red-400 shadow" />
                    </div>
                    <div
                      onPointerDown={(e) => beginDrag("band_s", e)}
                      className="pointer-events-auto absolute -bottom-2 left-0 right-0 flex h-4 cursor-ns-resize items-center justify-center"
                    >
                      <span className="h-1.5 w-16 rounded-full bg-red-400 shadow" />
                    </div>
                  </div>
                )
              )}
            </div>
          </div>
        </div>

        {/* Right Control Sidebar */}
        <aside className="flex flex-col justify-between gap-4 overflow-y-auto border-t border-zinc-800 bg-zinc-950 p-4 lg:border-l lg:border-t-0">
          <div className="space-y-4">
            {/* Mode Switcher */}
            <div className="space-y-1.5">
              <span className="block text-xs font-medium text-zinc-300">
                Kiểu cắt ảnh
              </span>
              <div className="grid grid-cols-2 gap-1.5 rounded-lg bg-zinc-900 p-1 text-xs">
                <button
                  type="button"
                  onClick={() => setMode("cut_band")}
                  className={`inline-flex items-center justify-center gap-1.5 rounded-md px-2 py-2 font-medium transition ${
                    mode === "cut_band"
                      ? "bg-red-500/20 text-red-200 ring-1 ring-red-500/50"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  <Scissors className="h-3.5 w-3.5" />
                  Xóa đoạn ngang
                </button>
                <button
                  type="button"
                  onClick={() => setMode("keep")}
                  className={`inline-flex items-center justify-center gap-1.5 rounded-md px-2 py-2 font-medium transition ${
                    mode === "keep"
                      ? "bg-emerald-500/20 text-emerald-200 ring-1 ring-emerald-500/50"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  <Crop className="h-3.5 w-3.5" />
                  Giữ vùng chọn
                </button>
              </div>
            </div>

            {/* Zoom / Display scale */}
            <div className="space-y-1.5">
              <span className="block text-xs font-medium text-zinc-300">
                Hiển thị ảnh dài
              </span>
              <div className="grid grid-cols-3 gap-1 rounded-lg bg-zinc-900 p-1 text-[11px]">
                <button
                  type="button"
                  onClick={() => setViewScale("strip")}
                  className={`inline-flex items-center justify-center gap-1 rounded px-2 py-1.5 ${
                    viewScale === "strip"
                      ? "bg-zinc-800 font-medium text-white"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  <ZoomIn className="h-3 w-3" />
                  Rõ chữ
                </button>
                <button
                  type="button"
                  onClick={() => setViewScale("fit")}
                  className={`inline-flex items-center justify-center gap-1 rounded px-2 py-1.5 ${
                    viewScale === "fit"
                      ? "bg-zinc-800 font-medium text-white"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  <Minimize2 className="h-3 w-3" />
                  Vừa khung
                </button>
                <button
                  type="button"
                  onClick={() => setViewScale("actual")}
                  className={`inline-flex items-center justify-center gap-1 rounded px-2 py-1.5 ${
                    viewScale === "actual"
                      ? "bg-zinc-800 font-medium text-white"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  <Maximize2 className="h-3 w-3" />
                  100% gốc
                </button>
              </div>
            </div>

            {mode === "cut_band" ? (
              <div className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5">
                <p className="text-xs leading-relaxed text-zinc-300">
                  Kéo chuột theo chiều dọc trên ảnh để tô đỏ{" "}
                  <strong className="text-red-300">đoạn banner / quảng cáo / credit</strong>{" "}
                  (ở đầu, giữa hoặc cuối trang). Phần trên và dưới sẽ tự nối khít lại.
                </p>

                <div className="space-y-1.5">
                  <span className="block text-[11px] text-zinc-400">
                    Chọn nhanh vùng cần xóa:
                  </span>
                  <div className="flex flex-wrap gap-1.5 text-[11px]">
                    <button
                      type="button"
                      onClick={() =>
                        setBand({ yStart: 0, yEnd: Math.round(page.height * 0.15) })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      15% đầu trang
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setBand({ yStart: 0, yEnd: Math.round(page.height * 0.25) })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      25% đầu trang
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setBand({
                          yStart: Math.round(page.height * 0.8),
                          yEnd: page.height,
                        })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      20% cuối trang
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setBand({
                          yStart: Math.round(page.height * 0.7),
                          yEnd: page.height,
                        })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      30% cuối trang
                    </button>
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-2 text-xs">
                  <label className="space-y-1 text-zinc-400">
                    <span>Từ Y (px)</span>
                    <input
                      type="number"
                      min={0}
                      max={page.height}
                      value={band?.yStart ?? 0}
                      onChange={(e) => {
                        const yStart = clampY(Number(e.target.value) || 0);
                        setBand((prev) => ({
                          yStart,
                          yEnd: Math.max(yStart + 4, prev?.yEnd ?? page.height),
                        }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                  <label className="space-y-1 text-zinc-400">
                    <span>Đến Y (px)</span>
                    <input
                      type="number"
                      min={0}
                      max={page.height}
                      value={band?.yEnd ?? 0}
                      onChange={(e) => {
                        const yEnd = clampY(Number(e.target.value) || 0);
                        setBand((prev) => ({
                          yStart: Math.min(prev?.yStart ?? 0, Math.max(0, yEnd - 4)),
                          yEnd,
                        }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                </div>

                <div className="flex gap-2 pt-1">
                  <button
                    type="button"
                    disabled={busy || !band || band.yEnd - band.yStart < 4}
                    onClick={applyCutBand}
                    className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg bg-red-600 px-3 py-2 text-xs font-semibold text-white hover:bg-red-500 disabled:opacity-40"
                  >
                    {busy ? (
                      <Loader2 className="h-4 w-4 animate-spin" />
                    ) : (
                      <Scissors className="h-4 w-4" />
                    )}
                    Xóa đoạn đỏ &amp; nối ảnh
                  </button>
                  {band && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => setBand(null)}
                      className="rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-300 hover:bg-zinc-800"
                    >
                      Bỏ chọn
                    </button>
                  )}
                </div>
              </div>
            ) : (
              <div className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3.5">
                <p className="text-xs leading-relaxed text-zinc-300">
                  Kéo thanh xanh ở{" "}
                  <strong className="text-emerald-300">cạnh trên / dưới / trái / phải</strong>{" "}
                  hoặc vẽ khung mới trên ảnh để giữ lại phần truyện chính.
                </p>

                <div className="space-y-1.5">
                  <span className="block text-[11px] text-zinc-400">
                    Cắt nhanh đầu / cuối trang:
                  </span>
                  <div className="flex flex-wrap gap-1.5 text-[11px]">
                    <button
                      type="button"
                      onClick={() => {
                        const cut = Math.round(page.height * 0.15);
                        setBox({ x: 0, y: cut, w: page.width, h: Math.max(32, page.height - cut) });
                      }}
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      Bỏ 15% đầu
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        const cut = Math.round(page.height * 0.25);
                        setBox({ x: 0, y: cut, w: page.width, h: Math.max(32, page.height - cut) });
                      }}
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      Bỏ 25% đầu
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setBox({
                          x: 0,
                          y: 0,
                          w: page.width,
                          h: Math.max(32, Math.round(page.height * 0.8)),
                        })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      Bỏ 20% cuối
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setBox({ x: 0, y: 0, w: page.width, h: page.height })
                      }
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-zinc-300 hover:bg-zinc-800"
                    >
                      Chọn toàn trang
                    </button>
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-2 text-xs">
                  <label className="space-y-1 text-zinc-400">
                    <span>X (px)</span>
                    <input
                      type="number"
                      min={0}
                      max={page.width - 32}
                      value={box.x}
                      onChange={(e) => {
                        const x = Math.min(page.width - 32, Math.max(0, Number(e.target.value) || 0));
                        setBox((prev) => ({ ...prev, x, w: Math.min(prev.w, page.width - x) }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                  <label className="space-y-1 text-zinc-400">
                    <span>Y (px)</span>
                    <input
                      type="number"
                      min={0}
                      max={page.height - 32}
                      value={box.y}
                      onChange={(e) => {
                        const y = Math.min(page.height - 32, Math.max(0, Number(e.target.value) || 0));
                        setBox((prev) => ({ ...prev, y, h: Math.min(prev.h, page.height - y) }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                  <label className="space-y-1 text-zinc-400">
                    <span>Rộng (px)</span>
                    <input
                      type="number"
                      min={32}
                      max={page.width - box.x}
                      value={box.w}
                      onChange={(e) => {
                        const w = Math.min(page.width - box.x, Math.max(32, Number(e.target.value) || 32));
                        setBox((prev) => ({ ...prev, w }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                  <label className="space-y-1 text-zinc-400">
                    <span>Cao (px)</span>
                    <input
                      type="number"
                      min={32}
                      max={page.height - box.y}
                      value={box.h}
                      onChange={(e) => {
                        const h = Math.min(page.height - box.y, Math.max(32, Number(e.target.value) || 32));
                        setBox((prev) => ({ ...prev, h }));
                      }}
                      className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
                    />
                  </label>
                </div>

                <button
                  type="button"
                  disabled={busy || isBoxFull}
                  onClick={applyKeepCrop}
                  className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg bg-emerald-600 px-3 py-2 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
                >
                  {busy ? (
                    <Loader2 className="h-4 w-4 animate-spin" />
                  ) : (
                    <Check className="h-4 w-4" />
                  )}
                  Áp dụng cắt giữ vùng xanh
                </button>
              </div>
            )}

            {feedback && (
              <div
                className={`rounded-lg border px-3 py-2 text-xs ${
                  feedback.tone === "ok"
                    ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-200"
                    : "border-red-500/30 bg-red-500/10 text-red-200"
                }`}
              >
                {feedback.text}
              </div>
            )}

            {/* Batch Scope + Save Auto-Crop Rule for Series */}
            <div className="space-y-2.5 rounded-xl border border-indigo-500/25 bg-indigo-500/5 p-3 text-xs">
              <label className="block space-y-1 text-zinc-300">
                <span className="font-medium text-indigo-200">Phạm vi áp dụng khi bấm Cắt:</span>
                <select
                  value={applyScope}
                  disabled={busy}
                  onChange={(e) => setApplyScope(e.target.value as ApplyScope)}
                  className="w-full rounded border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-100"
                >
                  <option value="single">Chỉ trang #{currentIndex + 1} hiện tại</option>
                  <option value="from_here">
                    Từ trang #{currentIndex + 1} đến cuối chương ({pages.length - currentIndex} trang)
                  </option>
                  <option value="all">Tất cả {pages.length} trang trong chương</option>
                </select>
              </label>

              <div className="space-y-1.5 border-t border-indigo-500/20 pt-2">
                <span className="block text-[11px] text-zinc-400">
                  Lưu mức cắt đầu/cuối hiện tại làm quy tắc tự cắt khi nhập chương mới:
                </span>
                <div className="grid grid-cols-1 gap-1.5">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => saveSeriesAutoCropRule("bookends")}
                    className="inline-flex items-center justify-center gap-1.5 rounded border border-indigo-500/40 bg-zinc-900 px-2.5 py-1.5 text-[11px] font-medium text-indigo-200 hover:bg-zinc-800 disabled:opacity-40"
                  >
                    <Save className="h-3 w-3" />
                    Lưu tự cắt Trang #1 / Trang cuối bộ truyện
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => saveSeriesAutoCropRule("all_pages")}
                    className="inline-flex items-center justify-center gap-1.5 rounded border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-[11px] text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
                  >
                    <Save className="h-3 w-3" />
                    Lưu tự cắt mép đầu/chân cho MỌI trang
                  </button>
                </div>
              </div>
            </div>
          </div>

          {/* Footer: Restore original & close */}
          <div className="space-y-2 border-t border-zinc-800 pt-3">
            <button
              type="button"
              disabled={busy || !hasBackup}
              onClick={handleRestoreOriginal}
              className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs font-medium text-amber-200 hover:bg-amber-500/20 disabled:opacity-35"
              title={
                hasBackup
                  ? "Khôi phục lại nguyên trạng ảnh gốc trước khi cắt"
                  : "Trang này chưa bị cắt nên đang là ảnh gốc"
              }
            >
              <RotateCcw className="h-3.5 w-3.5" />
              Khôi phục ảnh gốc ban đầu
            </button>
            <p className="text-[11px] text-zinc-500">
              Ảnh gốc luôn được sao lưu tự động trước lần cắt đầu tiên. Các khung/OCR cũ của riêng trang bị cắt sẽ được làm mới khi chạy lại.
            </p>
          </div>
        </aside>
      </div>
    </div>
  );
}
