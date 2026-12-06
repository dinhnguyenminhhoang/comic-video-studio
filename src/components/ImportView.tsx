import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowLeft,
  ArrowRight,
  CheckSquare,
  FileArchive,
  FolderOpen,
  FolderTree,
  Globe,
  HardDrive,
  Layers,
  Loader2,
  Scissors,
  Search,
  Square,
  Trash2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type DiscoveredLocalChapter,
  type DiscoveredWebChapter,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { ImagePreview } from "./ImagePreview";
import { PageCropModal } from "./PageCropModal";
import { QuickProduceButton } from "./QuickProduce";
import { confirmDialog } from "../lib/dialog";
import { reloadChapters } from "../lib/useWorkspaceSync";

type ImportTabMode = "url" | "batch_url" | "local" | "batch_local";

export function ImportView() {
  const {
    seriesList,
    selectedSeriesId,
    chapters,
    setChapters,
    selectedChapterId,
    setSelectedChapterId,
    pages,
    setPages,
    setActiveTab,
    setAutoRuns,
  } = useAppStore();

  const [importMode, setImportMode] = useState<ImportTabMode>("url");
  const [chapterNumber, setChapterNumber] = useState("1");
  const [chapterNumberEdited, setChapterNumberEdited] = useState(false);
  const [chapterTitle, setChapterTitle] = useState("");
  const [sourcePath, setSourcePath] = useState("");
  const [webUrl, setWebUrl] = useState("");
  const [urlFilter, setUrlFilter] = useState("");
  const [minDimension, setMinDimension] = useState(250);

  // Batch Web TOC state
  const [tocUrl, setTocUrl] = useState("");
  const [tocLinkFilter, setTocLinkFilter] = useState("");
  const [scanningToc, setScanningToc] = useState(false);
  const [webChapters, setWebChapters] = useState<DiscoveredWebChapter[]>([]);
  const [batchFromNum, setBatchFromNum] = useState("");
  const [batchToNum, setBatchToNum] = useState("");
  const [autoProduceAfterBatch, setAutoProduceAfterBatch] = useState(false);

  // Batch Local Folder state
  const [batchParentDir, setBatchParentDir] = useState("");
  const [scanningLocal, setScanningLocal] = useState(false);
  const [localItems, setLocalItems] = useState<
    Array<DiscoveredLocalChapter & { selected: boolean }>
  >([]);

  const [importing, setImporting] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const [cropIndex, setCropIndex] = useState<number | null>(null);
  useEffect(() => {
    setPreviewIndex(null);
    setCropIndex(null);
  }, [selectedChapterId]);

  const selectedChapter = chapters.find((c) => c.id === selectedChapterId);
  const series = seriesList.find((s) => s.id === selectedSeriesId);

  const handlePickSource = async (directory: boolean) => {
    if (!isTauriRuntime()) {
      setStatusMsg("Hộp thoại chọn file/thư mục yêu cầu Tauri desktop runtime.");
      return;
    }
    const selected = await open({
      directory,
      multiple: false,
      filters: directory
        ? undefined
        : [{ name: "Comic Archive", extensions: ["zip", "cbz"] }],
    });
    if (typeof selected === "string") {
      setSourcePath(selected);
    }
  };

  const handlePickBatchParentDir = async () => {
    if (!isTauriRuntime()) return;
    const selected = await open({ directory: true, multiple: false });
    if (typeof selected === "string") {
      setBatchParentDir(selected);
      await scanLocalParent(selected);
    }
  };

  const scanLocalParent = async (dirPath: string) => {
    if (!isTauriRuntime() || !dirPath.trim()) return;
    setScanningLocal(true);
    setStatusMsg(null);
    try {
      const found = await tauriApi.discoverLocalBatchChapters(dirPath.trim());
      setLocalItems(found.map((item) => ({ ...item, selected: true })));
      setStatusMsg(
        `Tìm thấy ${found.length} thư mục / file nén chương trong thư mục mẹ. Kiểm tra số chương rồi bấm Nhập hàng loạt.`
      );
    } catch (err) {
      setLocalItems([]);
      setStatusMsg(`Lỗi quét thư mục mẹ: ${String(err)}`);
    } finally {
      setScanningLocal(false);
    }
  };

  const handleScanWebToc = async () => {
    if (!isTauriRuntime() || !tocUrl.trim()) return;
    setScanningToc(true);
    setStatusMsg("Đang đọc trang mục lục và trích xuất danh sách chương...");
    try {
      const found = await tauriApi.discoverWebChapters(
        tocUrl.trim(),
        tocLinkFilter.trim() || null
      );
      setWebChapters(found);
      if (found.length > 0) {
        const existingMax = chapters
          .filter((c) => c.page_count > 0)
          .map((c) => Number(c.number.match(/\d+(?:\.\d+)?/)?.[0] ?? NaN))
          .filter((n) => Number.isFinite(n))
          .reduce((a, b) => Math.max(a, b), -1);
        const firstNew = found.find((c) => c.number > existingMax) ?? found[0];
        const last = found[found.length - 1];
        setBatchFromNum(firstNew.number_text);
        setBatchToNum(last.number_text);
      }
      setStatusMsg(
        `Quét thấy ${found.length} chương (từ Chương ${found[0]?.number_text} đến Chương ${found[found.length - 1]?.number_text}). Chọn khoảng chương để tải hàng loạt.`
      );
    } catch (err) {
      setWebChapters([]);
      setStatusMsg(`Lỗi quét mục lục web: ${String(err)}`);
    } finally {
      setScanningToc(false);
    }
  };

  const selectedWebRange = useMemo(() => {
    const f = Number(batchFromNum);
    const t = Number(batchToNum);
    if (!Number.isFinite(f) || !Number.isFinite(t) || f > t) return [];
    return webChapters.filter((c) => c.number >= f - 0.0001 && c.number <= t + 0.0001);
  }, [webChapters, batchFromNum, batchToNum]);

  const queueImportedForAutoProduce = async (seriesId: string, numbers: string[]) => {
    const allChapters = await tauriApi.listChapters(seriesId);
    const wantedSet = new Set(numbers);
    let queuedCount = 0;
    for (const ch of allChapters) {
      if (wantedSet.has(ch.number) && ch.page_count > 0) {
        await tauriApi.startAutoRun(ch.id, true, false).catch(() => {});
        queuedCount += 1;
      }
    }
    if (queuedCount > 0) {
      setAutoRuns(await tauriApi.listAutoRuns());
    }
    return queuedCount;
  };

  const handleBatchImportWeb = async () => {
    if (!selectedSeriesId || selectedWebRange.length === 0 || !isTauriRuntime()) return;
    setImporting(true);
    setStatusMsg(`Đang tải hàng loạt ${selectedWebRange.length} chương từ web...`);
    try {
      const res = await tauriApi.batchImportChaptersFromUrl({
        seriesId: selectedSeriesId,
        items: selectedWebRange.map((c) => ({ number: c.number_text, url: c.url })),
        urlFilter: urlFilter.trim() || null,
        minDimension,
      });
      const updatedChapters = await tauriApi.listChapters(selectedSeriesId);
      setChapters(updatedChapters);
      const lastOk = [...res.items].reverse().find((i) => i.ok);
      if (lastOk) {
        const targetChap = updatedChapters.find((c) => c.number === lastOk.number);
        if (targetChap) {
          setSelectedChapterId(targetChap.id);
          setPages(await tauriApi.listChapterPages(targetChap.id));
        }
      }
      let extra = "";
      if (autoProduceAfterBatch && res.succeeded > 0) {
        const okNums = res.items.filter((i) => i.ok).map((i) => i.number);
        const q = await queueImportedForAutoProduce(selectedSeriesId, okNums);
        extra = ` Đã xếp hàng tự tạo video cho ${q} chương.`;
      }
      const errPreview = res.items
        .filter((i) => !i.ok && i.error)
        .slice(0, 3)
        .map((i) => `C.${i.number}: ${i.error}`)
        .join("; ");
      setStatusMsg(
        `Hoàn tất tải hàng loạt: ${res.succeeded}/${selectedWebRange.length} chương thành công${
          res.failed > 0 ? `, ${res.failed} lỗi (${errPreview})` : ""
        }.${extra}`
      );
    } catch (err) {
      setStatusMsg(`Lỗi tải hàng loạt: ${String(err)}`);
    } finally {
      setImporting(false);
    }
  };

  const handleBatchImportLocal = async () => {
    const chosen = localItems.filter((i) => i.selected && i.number.trim() !== "");
    if (!selectedSeriesId || chosen.length === 0 || !isTauriRuntime()) return;
    setImporting(true);
    setStatusMsg(`Đang nhập hàng loạt ${chosen.length} chương từ ổ đĩa...`);
    try {
      const res = await tauriApi.batchImportChaptersFromPath({
        seriesId: selectedSeriesId,
        items: chosen.map((i) => ({ number: i.number.trim(), path: i.path })),
      });
      const updatedChapters = await tauriApi.listChapters(selectedSeriesId);
      setChapters(updatedChapters);
      const lastOk = [...res.items].reverse().find((i) => i.ok);
      if (lastOk) {
        const targetChap = updatedChapters.find((c) => c.number === lastOk.number);
        if (targetChap) {
          setSelectedChapterId(targetChap.id);
          setPages(await tauriApi.listChapterPages(targetChap.id));
        }
      }
      let extra = "";
      if (autoProduceAfterBatch && res.succeeded > 0) {
        const okNums = res.items.filter((i) => i.ok).map((i) => i.number);
        const q = await queueImportedForAutoProduce(selectedSeriesId, okNums);
        extra = ` Đã xếp hàng tự tạo video cho ${q} chương.`;
      }
      setStatusMsg(
        `Đã nhập hàng loạt ${res.succeeded}/${chosen.length} chương thành công${
          res.failed > 0 ? `, ${res.failed} lỗi` : ""
        }.${extra}`
      );
    } catch (err) {
      setStatusMsg(`Lỗi nhập hàng loạt: ${String(err)}`);
    } finally {
      setImporting(false);
    }
  };

  const handleImportLocal = async () => {
    if (!selectedSeriesId || !chapterNumber.trim() || !sourcePath.trim()) {
      setStatusMsg("Vui lòng chọn bộ truyện, số chương và đường dẫn thư mục / .zip / .cbz.");
      return;
    }
    if (!isTauriRuntime()) return;

    setImporting(true);
    setStatusMsg(null);
    try {
      const res = await tauriApi.importChapterFromPath({
        seriesId: selectedSeriesId,
        chapterNumber: chapterNumber.trim(),
        chapterTitle: chapterTitle.trim(),
        sourcePath: sourcePath.trim(),
      });
      const updatedChapters = await tauriApi.listChapters(selectedSeriesId);
      setChapters(updatedChapters);
      setSelectedChapterId(res.chapter.id);
      setPages(res.pages);
      setStatusMsg(
        `Đã nhập chương ${res.chapter.number}: ${res.imported_count} trang mới, bỏ qua ${res.skipped_duplicates} trang trùng hash.`
      );
    } catch (err) {
      setStatusMsg(`Lỗi nhập chương: ${String(err)}`);
    } finally {
      setImporting(false);
    }
  };

  const inferChapterFromUrl = (raw: string): string | null => {
    const trimmed = raw.trim();
    if (!/^https?:\/\//i.test(trimmed) || trimmed.includes("\n")) return null;
    const match = trimmed.match(
      /(?:chapter|chuong|chap|ep)[/_-]?(\d{1,5}(?:\.\d{1,2})?)(?:[/?#.]|$)/i
    );
    return match ? match[1] : null;
  };

  const handleWebUrlChange = (next: string) => {
    setWebUrl(next);
    if (!chapterNumberEdited) {
      const inferred = inferChapterFromUrl(next);
      if (inferred) setChapterNumber(inferred);
    }
  };

  const handleImportUrl = async () => {
    let effectiveUrl = webUrl.trim();
    let effectiveFilter = urlFilter.trim();
    let effectiveChapter = chapterNumber.trim();

    if (!/^https?:\/\//i.test(effectiveUrl) && /^https?:\/\//i.test(effectiveFilter)) {
      if (/^\d+(?:\.\d+)?$/.test(effectiveUrl) && effectiveChapter === "1") {
        effectiveChapter = effectiveUrl;
        setChapterNumber(effectiveChapter);
      }
      effectiveUrl = effectiveFilter;
      effectiveFilter = "";
      setWebUrl(effectiveUrl);
      setUrlFilter("");
    }

    if (!selectedSeriesId || !effectiveChapter || !effectiveUrl) {
      setStatusMsg("Vui lòng chọn bộ truyện, số chương và dán đường dẫn web truyện.");
      return;
    }
    if (!isTauriRuntime()) {
      setStatusMsg("Tính năng tải từ link web chạy qua Rust backend trong `pnpm tauri dev`.");
      return;
    }

    setImporting(true);
    setStatusMsg("Đang tải trang và trích xuất ảnh truyện...");
    try {
      const res = await tauriApi.importChapterFromUrl({
        seriesId: selectedSeriesId,
        chapterNumber: effectiveChapter,
        chapterTitle: chapterTitle.trim(),
        url: effectiveUrl,
        urlFilter: effectiveFilter || null,
        minDimension,
      });
      const updatedChapters = await tauriApi.listChapters(selectedSeriesId);
      setChapters(updatedChapters);
      setSelectedChapterId(res.chapter.id);
      setPages(res.pages);
      setStatusMsg(
        `Đã tải & nhập chương ${res.chapter.number} từ web: ${res.imported_count} trang mới, bỏ qua ${res.skipped_duplicates} trang trùng.${
          res.failed_downloads
            ? ` Còn ${res.failed_downloads} ảnh tải lỗi; nhập lại cùng link để tải tiếp phần thiếu.`
            : ""
        }`
      );
    } catch (err) {
      setStatusMsg(`Lỗi tải từ link web: ${String(err)}`);
    } finally {
      setImporting(false);
    }
  };

  const handleMovePage = async (index: number, delta: -1 | 1) => {
    if (!selectedChapterId) return;
    const target = index + delta;
    if (target < 0 || target >= pages.length) return;
    const next = [...pages];
    [next[index], next[target]] = [next[target], next[index]];
    try {
      setPages(
        await tauriApi.reorderChapterPages(
          selectedChapterId,
          next.map((p) => p.id)
        )
      );
    } catch (err) {
      setStatusMsg(`Lỗi đổi thứ tự trang: ${String(err)}`);
    }
  };

  const handleDeletePage = async (pageId: string, position: number) => {
    if (!selectedChapterId) return;
    const chapterId = selectedChapterId;
    if (
      !(await confirmDialog({
        title: `Xóa trang ${position}`,
        message: "Ảnh trang này cùng khung, chữ và bản dịch của nó sẽ bị xóa vĩnh viễn.",
        confirmLabel: "Xóa trang",
        danger: true,
      }))
    )
      return;
    try {
      setPages(await tauriApi.deleteChapterPage(chapterId, pageId));
      await reloadChapters();
    } catch (err) {
      setStatusMsg(`Lỗi xóa trang: ${String(err)}`);
    }
  };

  return (
    <div className="space-y-6">
      {previewIndex !== null && (
        <ImagePreview
          initialIndex={previewIndex}
          onClose={() => setPreviewIndex(null)}
          images={pages.map((p, index) => ({
            id: p.id,
            src: `${toAssetUrl(p.abs_path)}?v=${encodeURIComponent(p.hash)}`,
            title: `Trang ${index + 1}`,
            width: p.width,
            height: p.height,
          }))}
        />
      )}
      {cropIndex !== null && selectedChapterId && (
        <PageCropModal
          chapterId={selectedChapterId}
          pages={pages}
          initialIndex={cropIndex}
          onClose={() => setCropIndex(null)}
          onPagesUpdated={(updated) => setPages(updated)}
        />
      )}
      {statusMsg && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
          {statusMsg}
        </div>
      )}

      {!series ? (
        <div className="rounded-xl border border-dashed border-zinc-700 p-6 text-center text-sm text-zinc-400">
          Chưa có bộ truyện.{" "}
          <button
            type="button"
            className="text-indigo-300 underline"
            onClick={() => setActiveTab("library")}
          >
            Tạo ở Thư viện
          </button>{" "}
          rồi quay lại.
        </div>
      ) : null}

      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-white">
            Thêm chương vào “{series?.name ?? "…"}”
          </h3>
          <div className="flex flex-wrap rounded-lg bg-zinc-950 p-0.5 text-xs">
            <button
              type="button"
              onClick={() => setImportMode("url")}
              className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 ${
                importMode === "url"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-white"
              }`}
            >
              <Globe className="h-3.5 w-3.5" />
              1 chương Web
            </button>
            <button
              type="button"
              onClick={() => setImportMode("batch_url")}
              className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 ${
                importMode === "batch_url"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-white"
              }`}
            >
              <Layers className="h-3.5 w-3.5" />
              Hàng loạt từ Mục lục Web
            </button>
            <button
              type="button"
              onClick={() => setImportMode("local")}
              className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 ${
                importMode === "local"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-white"
              }`}
            >
              <HardDrive className="h-3.5 w-3.5" />
              1 chương từ Máy
            </button>
            <button
              type="button"
              onClick={() => setImportMode("batch_local")}
              className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 ${
                importMode === "batch_local"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-white"
              }`}
            >
              <FolderTree className="h-3.5 w-3.5" />
              Hàng loạt từ Thư mục mẹ
            </button>
          </div>
        </div>

        <div className="mt-3 space-y-3">
          {(importMode === "url" || importMode === "local") && (
            <div className="grid gap-2 sm:grid-cols-3">
              <label className="block space-y-1 text-xs text-zinc-400">
                <span>Số chương</span>
                <input
                  value={chapterNumber}
                  onChange={(e) => {
                    setChapterNumberEdited(true);
                    setChapterNumber(e.target.value);
                  }}
                  placeholder="vd: 559"
                  className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                />
              </label>
              <label className="block space-y-1 text-xs text-zinc-400 sm:col-span-2">
                <span>Tiêu đề chương (tùy chọn)</span>
                <input
                  value={chapterTitle}
                  onChange={(e) => setChapterTitle(e.target.value)}
                  placeholder="Tiêu đề chương (có thể để trống)"
                  className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                />
              </label>
            </div>
          )}

          {importMode === "url" && (
            <>
              <label className="block space-y-1 text-xs text-zinc-400">
                <span>Link trang chương truyện / .zip / danh sách link ảnh</span>
                <textarea
                  rows={2}
                  value={webUrl}
                  onChange={(e) => handleWebUrlChange(e.target.value)}
                  placeholder="https://... (dán link chương truyện hoặc mỗi dòng 1 link ảnh)"
                  className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-100 placeholder-zinc-500"
                />
              </label>
              <div className="grid gap-2 sm:grid-cols-3">
                <label className="block space-y-1 text-xs text-zinc-400 sm:col-span-2">
                  <span>Lọc URL ảnh (tùy chọn — để trống để tự lấy tất cả ảnh)</span>
                  <input
                    value={urlFilter}
                    onChange={(e) => setUrlFilter(e.target.value)}
                    placeholder="Chỉ nhập từ khóa lọc nếu cần (vd: cdn.)"
                    className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 placeholder-zinc-500"
                  />
                </label>
                <label className="block space-y-1 text-xs text-zinc-400">
                  <span>Kích thước tối thiểu (px)</span>
                  <input
                    type="number"
                    min={64}
                    max={1000}
                    step={50}
                    value={minDimension}
                    onChange={(e) => setMinDimension(Number(e.target.value))}
                    className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2 py-1.5 font-mono text-xs text-zinc-100"
                  />
                </label>
              </div>
              <button
                type="button"
                onClick={handleImportUrl}
                disabled={
                  importing || !selectedSeriesId || (!webUrl.trim() && !urlFilter.trim())
                }
                className="inline-flex w-full items-center justify-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
              >
                {importing ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <Globe className="h-4 w-4" />
                )}
                Tải ảnh từ web &amp; chuẩn hóa PNG
              </button>
            </>
          )}

          {importMode === "batch_url" && (
            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3.5">
              <div className="grid gap-2 sm:grid-cols-12">
                <label className="space-y-1 text-xs text-zinc-400 sm:col-span-7">
                  <span>Link trang mục lục bộ truyện (chứa danh sách chương)</span>
                  <input
                    value={tocUrl}
                    onChange={(e) => setTocUrl(e.target.value)}
                    placeholder="https://site.com/truyen/van-co-chi-ton"
                    className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-100"
                  />
                </label>
                <label className="space-y-1 text-xs text-zinc-400 sm:col-span-3">
                  <span>Lọc link chương (tùy chọn)</span>
                  <input
                    value={tocLinkFilter}
                    onChange={(e) => setTocLinkFilter(e.target.value)}
                    placeholder="vd: chuong-"
                    className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200"
                  />
                </label>
                <div className="flex items-end sm:col-span-2">
                  <button
                    type="button"
                    disabled={scanningToc || importing || !tocUrl.trim()}
                    onClick={handleScanWebToc}
                    className="inline-flex w-full items-center justify-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-white hover:bg-zinc-700 disabled:opacity-40"
                  >
                    {scanningToc ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <Search className="h-3.5 w-3.5" />
                    )}
                    Quét chương
                  </button>
                </div>
              </div>

              {webChapters.length > 0 && (
                <div className="space-y-3 border-t border-zinc-800 pt-3">
                  <div className="grid gap-2 sm:grid-cols-4">
                    <label className="space-y-1 text-xs text-zinc-400">
                      <span>Từ chương</span>
                      <select
                        value={batchFromNum}
                        onChange={(e) => {
                          const v = e.target.value;
                          setBatchFromNum(v);
                          if (Number(batchToNum) < Number(v)) setBatchToNum(v);
                        }}
                        className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                      >
                        {webChapters.map((c) => (
                          <option key={c.number_text} value={c.number_text}>
                            Chương {c.number_text}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="space-y-1 text-xs text-zinc-400">
                      <span>Đến chương</span>
                      <select
                        value={batchToNum}
                        onChange={(e) => setBatchToNum(e.target.value)}
                        className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                      >
                        {webChapters
                          .filter((c) => c.number >= Number(batchFromNum) - 0.0001)
                          .map((c) => (
                            <option key={c.number_text} value={c.number_text}>
                              Chương {c.number_text}
                            </option>
                          ))}
                      </select>
                    </label>
                    <label className="space-y-1 text-xs text-zinc-400">
                      <span>Lọc URL ảnh (tùy chọn)</span>
                      <input
                        value={urlFilter}
                        onChange={(e) => setUrlFilter(e.target.value)}
                        placeholder="vd: cdn."
                        className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200"
                      />
                    </label>
                    <label className="space-y-1 text-xs text-zinc-400">
                      <span>Ảnh tối thiểu (px)</span>
                      <input
                        type="number"
                        min={64}
                        max={1000}
                        step={50}
                        value={minDimension}
                        onChange={(e) => setMinDimension(Number(e.target.value))}
                        className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-100"
                      />
                    </label>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <label className="flex items-center gap-2 text-xs text-zinc-300">
                      <input
                        type="checkbox"
                        checked={autoProduceAfterBatch}
                        onChange={(e) => setAutoProduceAfterBatch(e.target.checked)}
                        className="accent-indigo-500"
                      />
                      Tải xong tự xếp hàng tạo video luôn cho các chương vừa tải
                    </label>
                    <button
                      type="button"
                      disabled={importing || !selectedSeriesId || selectedWebRange.length === 0}
                      onClick={handleBatchImportWeb}
                      className="inline-flex items-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
                    >
                      {importing ? (
                        <Loader2 className="h-4 w-4 animate-spin" />
                      ) : (
                        <Layers className="h-4 w-4" />
                      )}
                      Tải hàng loạt {selectedWebRange.length} chương
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {importMode === "local" && (
            <>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => handlePickSource(true)}
                  className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-200 hover:bg-zinc-800"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  Chọn thư mục ảnh
                </button>
                <button
                  type="button"
                  onClick={() => handlePickSource(false)}
                  className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-200 hover:bg-zinc-800"
                >
                  <FileArchive className="h-3.5 w-3.5" />
                  Chọn file .zip / .cbz
                </button>
              </div>

              <input
                value={sourcePath}
                onChange={(e) => setSourcePath(e.target.value)}
                placeholder="Hoặc dán đường dẫn thư mục / .zip / .cbz..."
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-200 placeholder-zinc-500"
              />

              <button
                type="button"
                onClick={handleImportLocal}
                disabled={importing || !selectedSeriesId || !sourcePath.trim()}
                className="inline-flex w-full items-center justify-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
              >
                {importing ? <Loader2 className="h-4 w-4 animate-spin" /> : null}
                Nhập chương &amp; chuẩn hóa PNG
              </button>
            </>
          )}

          {importMode === "batch_local" && (
            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3.5">
              <div className="flex flex-wrap gap-2">
                <input
                  value={batchParentDir}
                  onChange={(e) => setBatchParentDir(e.target.value)}
                  placeholder="Đường dẫn thư mục mẹ chứa nhiều thư mục con Chap 1, Chap 2… hoặc file .zip/.cbz"
                  className="min-w-60 flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-200"
                />
                <button
                  type="button"
                  onClick={handlePickBatchParentDir}
                  className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  Chọn thư mục mẹ…
                </button>
                <button
                  type="button"
                  disabled={scanningLocal || !batchParentDir.trim()}
                  onClick={() => scanLocalParent(batchParentDir)}
                  className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs text-white hover:bg-zinc-700 disabled:opacity-40"
                >
                  {scanningLocal ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Search className="h-3.5 w-3.5" />
                  )}
                  Quét lại
                </button>
              </div>

              {localItems.length > 0 && (
                <div className="space-y-2.5 border-t border-zinc-800 pt-3">
                  <div className="flex items-center justify-between text-xs text-zinc-400">
                    <span>
                      Đã chọn{" "}
                      <strong className="text-white">
                        {localItems.filter((i) => i.selected).length}/{localItems.length}
                      </strong>{" "}
                      chương tìm thấy
                    </span>
                    <div className="flex gap-2">
                      <button
                        type="button"
                        onClick={() =>
                          setLocalItems((prev) => prev.map((x) => ({ ...x, selected: true })))
                        }
                        className="text-indigo-300 hover:underline"
                      >
                        Chọn hết
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          setLocalItems((prev) => prev.map((x) => ({ ...x, selected: false })))
                        }
                        className="text-zinc-400 hover:underline"
                      >
                        Bỏ chọn
                      </button>
                    </div>
                  </div>

                  <div className="max-h-56 space-y-1.5 overflow-y-auto pr-1">
                    {localItems.map((item, idx) => (
                      <div
                        key={item.path}
                        className="flex items-center gap-2 rounded border border-zinc-800 bg-zinc-900/70 px-2.5 py-1.5 text-xs"
                      >
                        <button
                          type="button"
                          onClick={() =>
                            setLocalItems((prev) =>
                              prev.map((x, i) =>
                                i === idx ? { ...x, selected: !x.selected } : x
                              )
                            )
                          }
                          className="text-zinc-300"
                        >
                          {item.selected ? (
                            <CheckSquare className="h-4 w-4 text-indigo-400" />
                          ) : (
                            <Square className="h-4 w-4 text-zinc-500" />
                          )}
                        </button>
                        <span className="text-zinc-400">Chương</span>
                        <input
                          value={item.number}
                          onChange={(e) => {
                            const v = e.target.value;
                            setLocalItems((prev) =>
                              prev.map((x, i) => (i === idx ? { ...x, number: v } : x))
                            );
                          }}
                          className="w-20 rounded border border-zinc-700 bg-zinc-950 px-2 py-0.5 font-mono text-xs text-white"
                        />
                        <span className="flex-1 truncate font-mono text-zinc-300" title={item.path}>
                          {item.name}
                        </span>
                        <span className="shrink-0 rounded bg-zinc-800 px-2 py-0.5 font-mono text-[11px] text-zinc-400">
                          {item.image_count} ảnh
                        </span>
                      </div>
                    ))}
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
                    <label className="flex items-center gap-2 text-xs text-zinc-300">
                      <input
                        type="checkbox"
                        checked={autoProduceAfterBatch}
                        onChange={(e) => setAutoProduceAfterBatch(e.target.checked)}
                        className="accent-indigo-500"
                      />
                      Nhập xong tự xếp hàng tạo video luôn
                    </label>
                    <button
                      type="button"
                      disabled={
                        importing ||
                        !selectedSeriesId ||
                        localItems.filter((i) => i.selected).length === 0
                      }
                      onClick={handleBatchImportLocal}
                      className="inline-flex items-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
                    >
                      {importing ? (
                        <Loader2 className="h-4 w-4 animate-spin" />
                      ) : (
                        <FolderTree className="h-4 w-4" />
                      )}
                      Nhập hàng loạt {localItems.filter((i) => i.selected).length} chương
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </section>

      {/* Pages of the chapter chosen in the header */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-sm font-semibold text-white">
            {selectedChapter ? `Chương ${selectedChapter.number} · ` : ""}Danh sách trang (
            {pages.length})
          </h3>
          {pages.length > 0 && selectedChapterId && (
            <button
              type="button"
              onClick={() => setCropIndex(0)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-indigo-500/40 bg-indigo-500/10 px-2.5 py-1 text-xs font-medium text-indigo-200 hover:bg-indigo-500/20"
            >
              <Scissors className="h-3.5 w-3.5" />
              Công cụ cắt ảnh
            </button>
          )}
        </div>

        {selectedChapter && (
          <div className="mt-3 rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-3">
            <QuickProduceButton key={selectedChapter.id} chapter={selectedChapter} />
            <p className="mt-2 text-xs text-zinc-500">
              “Tạo toàn bộ video” chỉ chạy các bước còn thiếu (giữ dữ liệu cũ để tiết kiệm thời gian). “Tạo mới từ đầu” xóa dữ liệu đã xử lý của chương và dựng lại mới hoàn toàn.
            </p>
          </div>
        )}

        {pages.length === 0 ? (
          <p className="mt-4 text-xs text-zinc-500">
            Chưa có trang nào. Dán link web hoặc chọn thư mục / .zip / .cbz ở trên.
          </p>
        ) : (
          <div className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-6">
            {pages.map((page, index) => (
              <div
                key={page.id}
                className="overflow-hidden rounded-lg border border-zinc-800 bg-zinc-950"
              >
                <button
                  type="button"
                  aria-label={`Xem lớn trang ${index + 1}`}
                  onClick={() => setPreviewIndex(index)}
                  className="block aspect-[3/4] w-full cursor-zoom-in overflow-hidden bg-zinc-900"
                >
                  <img
                    src={`${toAssetUrl(page.abs_path)}?v=${encodeURIComponent(page.hash)}`}
                    alt={`Trang ${index + 1}`}
                    loading="lazy"
                    className="h-full w-full object-contain"
                  />
                </button>
                <div className="flex items-center justify-between gap-1 border-t border-zinc-800 px-2 py-1.5 text-[11px] text-zinc-300">
                  <span className="truncate font-mono">
                    #{index + 1} · {page.width}×{page.height}
                  </span>
                  <div className="flex shrink-0 items-center gap-0.5">
                    <button
                      type="button"
                      onClick={() => setCropIndex(index)}
                      title="Cắt ảnh / xóa đoạn quảng cáo"
                      className="rounded p-1 text-indigo-300 hover:bg-indigo-500/20 hover:text-indigo-200"
                    >
                      <Scissors className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleMovePage(index, -1)}
                      disabled={index === 0}
                      title="Đưa lên trước"
                      className="rounded p-1 hover:bg-zinc-800 disabled:opacity-30"
                    >
                      <ArrowLeft className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleMovePage(index, 1)}
                      disabled={index === pages.length - 1}
                      title="Đưa ra sau"
                      className="rounded p-1 hover:bg-zinc-800 disabled:opacity-30"
                    >
                      <ArrowRight className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleDeletePage(page.id, index + 1)}
                      title="Xóa trang"
                      className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                    >
                      <Trash2 className="h-3 w-3" />
                    </button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
