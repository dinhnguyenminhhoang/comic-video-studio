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
  Plus,
  Trash2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type ReadingDirection,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { ImagePreview } from "./ImagePreview";
import { QuickProduceButton } from "./QuickProduce";

export function ImportView() {
  const {
    seriesList,
    setSeriesList,
    selectedSeriesId,
    setSelectedSeriesId,
    chapters,
    setChapters,
    selectedChapterId,
    setSelectedChapterId,
    pages,
    setPages,
    setActiveTab,
  } = useAppStore();

  const [newSeriesName, setNewSeriesName] = useState("");
  const [newReadingDir, setNewReadingDir] = useState<ReadingDirection>("rtl");
  const [newSourceLang, setNewSourceLang] = useState("auto");

  const [importMode, setImportMode] = useState<"local" | "url">("url");
  const [chapterNumber, setChapterNumber] = useState("1");
  const [chapterTitle, setChapterTitle] = useState("");
  const [sourcePath, setSourcePath] = useState("");
  const [webUrl, setWebUrl] = useState("");
  const [urlFilter, setUrlFilter] = useState("");
  const [minDimension, setMinDimension] = useState(250);
  const [importing, setImporting] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  useEffect(() => { setPreviewIndex(null); }, [selectedChapterId]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi
      .listSeries()
      .then((list) => {
        setSeriesList(list);
        if (!selectedSeriesId && list.length > 0) {
          setSelectedSeriesId(list[0].id);
        }
      })
      .catch((err) => setStatusMsg(`Lỗi tải danh sách bộ truyện: ${String(err)}`));
  }, [selectedSeriesId, setSelectedSeriesId, setSeriesList]);

  useEffect(() => {
    if (!isTauriRuntime() || !selectedSeriesId) {
      setChapters([]);
      return;
    }
    let active = true;
    tauriApi
      .listChapters(selectedSeriesId)
      .then((list) => {
        if (!active) return;
        setChapters(list);
        if (list.length > 0) {
          const currentId = useAppStore.getState().selectedChapterId;
          setSelectedChapterId(list.some(c => c.id === currentId) ? currentId : list[0].id);
        } else {
          setSelectedChapterId(null);
          setPages([]);
        }
      })
      .catch((err) => { if (active) setStatusMsg(`Lỗi tải danh sách chương: ${String(err)}`); });
    return () => { active = false; };
  }, [selectedSeriesId, setChapters, setPages, setSelectedChapterId]);

  useEffect(() => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setPages([]);
      return;
    }
    tauriApi
      .listChapterPages(selectedChapterId)
      .then(setPages)
      .catch((err) => setStatusMsg(`Lỗi tải danh sách trang: ${String(err)}`));
  }, [selectedChapterId, setPages]);

  const selectedChapter = chapters.find((c) => c.id === selectedChapterId);

  const handleCreateSeries = async () => {
    if (!newSeriesName.trim()) return;
    if (!isTauriRuntime()) {
      setStatusMsg("Chạy qua `pnpm tauri dev` để tạo bộ truyện trong SQLite.");
      return;
    }
    try {
      const created = await tauriApi.createSeries({
        name: newSeriesName.trim(),
        sourceLang: newSourceLang,
        readingDir: newReadingDir,
        stylePrompt: "",
      });
      const updated = await tauriApi.listSeries();
      setSeriesList(updated);
      setSelectedSeriesId(created.id);
      setNewSeriesName("");
      setActiveTab("project");
      setStatusMsg(`Đã tạo bộ truyện "${created.name}" (${created.slug}).`);
    } catch (err) {
      setStatusMsg(`Lỗi tạo bộ truyện: ${String(err)}`);
    }
  };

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

  const handleImportUrl = async () => {
    if (!selectedSeriesId || !chapterNumber.trim() || !webUrl.trim()) {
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
        chapterNumber: chapterNumber.trim(),
        chapterTitle: chapterTitle.trim(),
        url: webUrl.trim(),
        urlFilter: urlFilter.trim() || null,
        minDimension,
      });
      const updatedChapters = await tauriApi.listChapters(selectedSeriesId);
      setChapters(updatedChapters);
      setSelectedChapterId(res.chapter.id);
      setPages(res.pages);
      setStatusMsg(
        `Đã tải & nhập chương ${res.chapter.number} từ web: ${res.imported_count} trang mới, bỏ qua ${res.skipped_duplicates} trang trùng.`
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
    const updated = await tauriApi.reorderChapterPages(
      selectedChapterId,
      next.map((p) => p.id)
    );
    setPages(updated);
  };

  const handleDeletePage = async (pageId: string) => {
    if (!selectedChapterId) return;
    const updated = await tauriApi.deleteChapterPage(selectedChapterId, pageId);
    setPages(updated);
  };

  return (
    <div className="space-y-6">
      {previewIndex !== null && <ImagePreview initialIndex={previewIndex} onClose={() => setPreviewIndex(null)} images={pages.map((p, index) => ({ id: p.id, src: toAssetUrl(p.abs_path), title: `Trang ${index + 1}`, width: p.width, height: p.height }))} />}
      {statusMsg && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
          {statusMsg}
        </div>
      )}

      {/* Row 1: Series management + Chapter import */}
      <div className="grid gap-4 lg:grid-cols-2">
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <h3 className="text-sm font-semibold text-white">1. Bộ truyện (Series)</h3>

          <div className="mt-3 space-y-3">
            <select
              value={selectedSeriesId ?? ""}
              onChange={(e) => setSelectedSeriesId(e.target.value || null)}
              className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-3 py-2 text-xs text-zinc-100"
            >
              <option value="">-- Chọn bộ truyện --</option>
              {seriesList.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name} ({s.reading_dir.toUpperCase()} · {s.source_lang})
                </option>
              ))}
            </select>

            {selectedSeriesId && <button className="text-xs text-indigo-300 hover:text-indigo-200" onClick={() => setActiveTab("project")}>Sửa cài đặt dự án, nhân vật & giọng đọc →</button>}

            <div className="border-t border-zinc-800 pt-3">
              <div className="text-xs font-medium text-zinc-300">Tạo bộ truyện mới</div>
              <div className="mt-2 grid gap-2 sm:grid-cols-2">
                <input
                  value={newSeriesName}
                  onChange={(e) => setNewSeriesName(e.target.value)}
                  placeholder="Tên bộ truyện..."
                  className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 placeholder-zinc-500 sm:col-span-2"
                />
                <select
                  value={newReadingDir}
                  onChange={(e) => setNewReadingDir(e.target.value as ReadingDirection)}
                  className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  <option value="rtl">Manga (phải → trái)</option>
                  <option value="ltr">Comic / Manhua (trái → phải)</option>
                  <option value="vertical">Webtoon (cuộn dọc)</option>
                </select>
                <select
                  value={newSourceLang}
                  onChange={(e) => setNewSourceLang(e.target.value)}
                  className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  <option value="auto">Tự động (AI đa ngôn ngữ)</option>
                  <option value="ja">Tiếng Nhật</option>
                  <option value="zh">Tiếng Trung</option>
                  <option value="ko">Tiếng Hàn</option>
                  <option value="en">Tiếng Anh</option>
                </select>
              </div>
              <button
                type="button"
                onClick={handleCreateSeries}
                disabled={!newSeriesName.trim()}
                className="mt-2.5 inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
              >
                <Plus className="h-3.5 w-3.5" />
                Tạo bộ truyện
              </button>
            </div>
          </div>
        </section>

        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold text-white">2. Nhập chương</h3>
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
              <input
                value={chapterNumber}
                onChange={(e) => setChapterNumber(e.target.value)}
                placeholder="Số chương (vd: 1)"
                className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
              />
              <input
                value={chapterTitle}
                onChange={(e) => setChapterTitle(e.target.value)}
                placeholder="Tiêu đề chương (tùy chọn)"
                className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 sm:col-span-2"
              />
            </div>

            {importMode === "url" ? (
              <>
                <textarea
                  rows={2}
                  value={webUrl}
                  onChange={(e) => setWebUrl(e.target.value)}
                  placeholder="Dán link trang chương truyện, link .zip/.cbz, hoặc danh sách link ảnh (mỗi dòng 1 URL)..."
                  className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-100 placeholder-zinc-500"
                />
                <div className="grid gap-2 sm:grid-cols-3">
                  <input
                    value={urlFilter}
                    onChange={(e) => setUrlFilter(e.target.value)}
                    placeholder="Lọc URL ảnh (tùy chọn, vd: cdn.)"
                    className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 placeholder-zinc-500 sm:col-span-2"
                  />
                  <label className="flex items-center gap-1.5 text-xs text-zinc-400">
                    <span>Min px:</span>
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
                  disabled={importing || !selectedSeriesId || !webUrl.trim()}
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
      </div>

      {/* Row 2: Chapters + Pages grid */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h3 className="text-sm font-semibold text-white">
            Danh sách trang ({pages.length})
          </h3>
          {chapters.length > 0 && (
            <select
              value={selectedChapterId ?? ""}
              onChange={(e) => setSelectedChapterId(e.target.value || null)}
              className="rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
            >
              {chapters.map((ch) => (
                <option key={ch.id} value={ch.id}>
                  Chương {ch.number}
                  {ch.title ? ` — ${ch.title}` : ""} ({ch.page_count} trang)
                </option>
              ))}
            </select>
          )}
        </div>

        {selectedChapter && (
          <div className="mt-3 rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-3">
            <QuickProduceButton key={selectedChapter.id} chapter={selectedChapter} />
            <p className="mt-2 text-xs text-zinc-500">
              Chạy mọi bước còn thiếu đến video 1080p theo cài đặt đã lưu của bộ truyện, không dừng ở các điểm duyệt.
            </p>
          </div>
        )}

        {pages.length === 0 ? (
          <p className="mt-4 text-xs text-zinc-500">
            Chưa có trang nào. Hãy chọn bộ truyện rồi dán link web hoặc chọn thư mục / .zip / .cbz ở trên.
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
                      onClick={() => handleDeletePage(page.id)}
                      title="Xóa trang quảng cáo"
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
