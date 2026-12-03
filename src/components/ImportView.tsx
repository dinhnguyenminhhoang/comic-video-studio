import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowLeft,
  ArrowRight,
  FileArchive,
  FolderOpen,
  Globe,
  HardDrive,
  Loader2,
  Trash2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { ImagePreview } from "./ImagePreview";
import { QuickProduceButton } from "./QuickProduce";
import { confirmDialog } from "../lib/dialog";
import { reloadChapters } from "../lib/useWorkspaceSync";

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
  } = useAppStore();

  const [importMode, setImportMode] = useState<"local" | "url">("url");
  const [chapterNumber, setChapterNumber] = useState("1");
  const [chapterNumberEdited, setChapterNumberEdited] = useState(false);
  const [chapterTitle, setChapterTitle] = useState("");
  const [sourcePath, setSourcePath] = useState("");
  const [webUrl, setWebUrl] = useState("");
  const [urlFilter, setUrlFilter] = useState("");
  const [minDimension, setMinDimension] = useState(250);
  const [importing, setImporting] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  useEffect(() => { setPreviewIndex(null); }, [selectedChapterId]);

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
    const match = trimmed.match(/(?:chapter|chuong|chap|ep)[/_-]?(\d{1,5}(?:\.\d{1,2})?)(?:[/?#.]|$)/i);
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
        `Đã tải & nhập chương ${res.chapter.number} từ web: ${res.imported_count} trang mới, bỏ qua ${res.skipped_duplicates} trang trùng.${res.failed_downloads ? ` Còn ${res.failed_downloads} ảnh tải lỗi; nhập lại cùng link để tải tiếp phần thiếu.` : ""}`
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
      setPages(await tauriApi.reorderChapterPages(selectedChapterId, next.map((p) => p.id)));
    } catch (err) {
      setStatusMsg(`Lỗi đổi thứ tự trang: ${String(err)}`);
    }
  };

  const handleDeletePage = async (pageId: string, position: number) => {
    if (!selectedChapterId) return;
    const chapterId = selectedChapterId;
    if (!await confirmDialog({
      title: `Xóa trang ${position}`,
      message: "Ảnh trang này cùng khung, chữ và bản dịch của nó sẽ bị xóa vĩnh viễn.",
      confirmLabel: "Xóa trang", danger: true,
    })) return;
    try {
      setPages(await tauriApi.deleteChapterPage(chapterId, pageId));
      await reloadChapters();
    } catch (err) {
      setStatusMsg(`Lỗi xóa trang: ${String(err)}`);
    }
  };

  return (
    <div className="space-y-6">
      {previewIndex !== null && <ImagePreview initialIndex={previewIndex} onClose={() => setPreviewIndex(null)} images={pages.map((p, index) => ({ id: p.id, src: toAssetUrl(p.abs_path), title: `Trang ${index + 1}`, width: p.width, height: p.height }))} />}
      {statusMsg && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
          {statusMsg}
        </div>
      )}

      {!series ? (
        <div className="rounded-xl border border-dashed border-zinc-700 p-6 text-center text-sm text-zinc-400">
          Chưa có bộ truyện. <button type="button" className="text-indigo-300 underline" onClick={() => setActiveTab("library")}>Tạo ở Thư viện</button> rồi quay lại.
        </div>
      ) : null}
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold text-white">Thêm chương vào “{series?.name ?? "…"}”</h3>
            <div className="flex rounded-lg bg-zinc-950 p-0.5 text-xs">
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
                Từ link web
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
                Từ máy
              </button>
            </div>
          </div>

          <div className="mt-3 space-y-3">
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

            {importMode === "url" ? (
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
                  <span className="block text-[11px] text-zinc-500">
                    Hỗ trợ HTML, MangaReader/ts_reader, script tải ảnh động, hoặc danh sách link ảnh trực tiếp.
                  </span>
                </label>
                <div className="grid gap-2 sm:grid-cols-3">
                  <label className="block space-y-1 text-xs text-zinc-400 sm:col-span-2">
                    <span>Lọc URL ảnh (tùy chọn — để trống để tự lấy tất cả ảnh)</span>
                    <input
                      value={urlFilter}
                      onChange={(e) => setUrlFilter(e.target.value)}
                      placeholder="Chỉ nhập từ khóa lọc nếu cần (vd: cdn.) — để trống nếu muốn lấy hết"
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
                  disabled={importing || !selectedSeriesId || (!webUrl.trim() && !urlFilter.trim())}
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
            ) : (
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
          </div>
        </section>

      {/* Pages of the chapter chosen in the header */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h3 className="text-sm font-semibold text-white">
          {selectedChapter ? `Chương ${selectedChapter.number} · ` : ""}Danh sách trang ({pages.length})
        </h3>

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
                <button type="button" aria-label={`Xem lớn trang ${index + 1}`} onClick={() => setPreviewIndex(index)} className="block aspect-[3/4] w-full cursor-zoom-in overflow-hidden bg-zinc-900">
                  <img
                    src={toAssetUrl(page.abs_path)}
                    alt={`Trang ${index + 1}`}
                    loading="lazy"
                    className="h-full w-full object-contain"
                  />
                </button>
                <div className="flex items-center justify-between border-t border-zinc-800 px-2 py-1.5 text-[11px] text-zinc-300">
                  <span className="font-mono">
                    #{index + 1} · {page.width}×{page.height}
                  </span>
                  <div className="flex items-center gap-1">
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
