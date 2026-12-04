import { useCallback, useEffect, useState, type ReactNode } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { ArrowRight, FolderOpen, Pencil, Play, Plus, Settings, Trash2 } from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type ChapterOverview,
  type ReadingDirection,
  type Series,
} from "../lib/tauriApi";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import { reloadChapters, reloadSeries } from "../lib/useWorkspaceSync";
import { useAppStore, type WorkspaceTab } from "../store/useAppStore";
import { Modal } from "./Modal";
import { QuickProduceButton } from "./QuickProduce";

const REFRESH_MS = 5_000;
const actionClass = "inline-flex items-center gap-1.5 rounded-md border border-zinc-700 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40";
const dangerClass = "inline-flex items-center gap-1.5 rounded-md border border-zinc-700 px-2.5 py-1.5 text-xs text-red-300 hover:border-red-500/60 hover:bg-red-500/10 disabled:opacity-40";

function Progress({ label, done, total }: { label: string; done: number; total: number }) {
  const state = total === 0 || done === 0 ? "border-zinc-700 text-zinc-500"
    : done < total ? "border-amber-500/40 bg-amber-500/10 text-amber-300"
    : "border-emerald-500/40 bg-emerald-500/10 text-emerald-300";
  return <span className={`rounded-full border px-2.5 py-0.5 text-xs ${state}`}>
    {label} {total === 0 ? "—" : done < total ? `${done}/${total}` : total}
  </span>;
}

/** The step where work on a chapter should continue. */
function nextStep(row: ChapterOverview): { tab: WorkspaceTab; label: string } {
  if (row.chapter.page_count === 0) return { tab: "import", label: "Nhập ảnh" };
  if (row.segments === 0) {
    if (row.lines_total === 0) return { tab: "panels", label: "Tách khung" };
    if (row.lines_translated < row.lines_total) return { tab: "translate", label: "Dịch tiếp" };
    return { tab: "script", label: "Tạo kịch bản" };
  }
  if (row.segments_with_audio < row.segments) return { tab: "script", label: "Tạo giọng đọc" };
  if (!row.video_1080p && !row.video_540p) return { tab: "timeline", label: "Xuất video" };
  return { tab: "timeline", label: "Mở chương" };
}

function showInExplorer(path: Promise<string> | string, onError: (message: string) => void) {
  Promise.resolve(path).then(revealItemInDir).catch((err) => onError(`Không mở được thư mục: ${String(err)}`));
}

function NewSeriesModal({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [readingDir, setReadingDir] = useState<ReadingDirection>("rtl");
  const [sourceLang, setSourceLang] = useState("auto");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const create = async () => {
    setBusy(true);
    try {
      const created = await tauriApi.createSeries({ name: name.trim(), sourceLang, readingDir, stylePrompt: "" });
      const store = useAppStore.getState();
      store.setSeriesList(await tauriApi.listSeries());
      store.setSelectedSeriesId(created.id);
      onClose();
    } catch (err) { setError(String(err)); setBusy(false); }
  };
  return <Modal title="Bộ truyện mới" onClose={onClose}>
    <form className="space-y-3" onSubmit={e => { e.preventDefault(); if (name.trim() && !busy) create(); }}>
      <label className="block space-y-1 text-xs text-zinc-400">Tên bộ truyện<input autoFocus className={inputClass} value={name} onChange={e => setName(e.target.value)} /></label>
      <label className="block space-y-1 text-xs text-zinc-400">Loại truyện<select className={inputClass} value={readingDir} onChange={e => setReadingDir(e.target.value as ReadingDirection)}>
        <option value="rtl">Manga (phải → trái)</option><option value="ltr">Comic / Manhua (trái → phải)</option><option value="vertical">Webtoon (cuộn dọc)</option>
      </select></label>
      <label className="block space-y-1 text-xs text-zinc-400">Ngôn ngữ trên ảnh<select className={inputClass} value={sourceLang} onChange={e => setSourceLang(e.target.value)}>
        <option value="auto">Tự nhận diện</option><option value="ja">Tiếng Nhật</option><option value="zh">Tiếng Trung</option><option value="ko">Tiếng Hàn</option><option value="en">Tiếng Anh</option>
      </select></label>
      {error && <p role="alert" className="text-sm text-red-300">{error}</p>}
      <div className="flex justify-end gap-3 pt-2">
        <button type="button" className={secondaryButtonClass} onClick={onClose}>Hủy</button>
        <button type="submit" className={buttonClass} disabled={busy || !name.trim()}>Tạo bộ truyện</button>
      </div>
    </form>
  </Modal>;
}

function RenameSeriesModal({ series, onClose }: { series: Series; onClose: () => void }) {
  const [name, setName] = useState(series.name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    try {
      await tauriApi.saveProjectSettings({ seriesId: series.id, name: name.trim(), sourceLang: series.source_lang,
        readingDir: series.reading_dir, stylePrompt: series.style_prompt, audioMode: series.audio_mode,
        settings: series.project_settings });
      await reloadSeries();
      onClose();
    } catch (err) { setError(String(err)); setBusy(false); }
  };
  return <Modal title="Đổi tên bộ truyện" onClose={onClose}>
    <form className="space-y-3" onSubmit={e => { e.preventDefault(); if (name.trim() && !busy) save(); }}>
      <label className="block space-y-1 text-xs text-zinc-400">Tên mới<input autoFocus className={inputClass} value={name} onChange={e => setName(e.target.value)} /></label>
      {error && <p role="alert" className="text-sm text-red-300">{error}</p>}
      <div className="flex justify-end gap-3 pt-2">
        <button type="button" className={secondaryButtonClass} onClick={onClose}>Hủy</button>
        <button type="submit" className={buttonClass} disabled={busy || !name.trim()}>Lưu</button>
      </div>
    </form>
  </Modal>;
}

function EditChapterModal({ row, onClose, onSaved }: { row: ChapterOverview; onClose: () => void; onSaved: () => void }) {
  const [number, setNumber] = useState(row.chapter.number);
  const [title, setTitle] = useState(row.chapter.title);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    try {
      await tauriApi.updateChapter(row.chapter.id, number, title);
      onSaved();
      onClose();
    } catch (err) { setError(String(err)); setBusy(false); }
  };
  return <Modal title={`Sửa chương ${row.chapter.number}`} onClose={onClose}>
    <form className="space-y-3" onSubmit={e => { e.preventDefault(); if (number.trim() && !busy) save(); }}>
      <label className="block space-y-1 text-xs text-zinc-400">Số chương<input autoFocus className={inputClass} value={number} onChange={e => setNumber(e.target.value)} /></label>
      <label className="block space-y-1 text-xs text-zinc-400">Tiêu đề<input className={inputClass} placeholder="Để trống nếu không có" value={title} onChange={e => setTitle(e.target.value)} /></label>
      <p className="text-xs text-zinc-500">Bản dịch, giọng đọc và video được giữ nguyên.</p>
      {error && <p role="alert" className="text-sm text-red-300">{error}</p>}
      <div className="flex justify-end gap-3 pt-2">
        <button type="button" className={secondaryButtonClass} onClick={onClose}>Hủy</button>
        <button type="submit" className={buttonClass} disabled={busy || !number.trim()}>{busy ? "Đang lưu…" : "Lưu"}</button>
      </div>
    </form>
  </Modal>;
}

function VideoModal({ row, onClose, onChanged, onError }: {
  row: ChapterOverview; onClose: () => void; onChanged: () => void; onError: (message: string) => void;
}) {
  const [preview, setPreview] = useState(!row.video_1080p);
  const path = preview ? row.video_540p : row.video_1080p;
  const finalLabel = row.video_final_label ?? "1080p";
  const remove = async () => {
    // Closing first releases the file that the player holds open.
    onClose();
    const quality = preview ? "540p" : finalLabel;
    if (!await confirmDialog({ title: `Xóa video ${quality}`, message: `Xóa video ${quality} của chương ${row.chapter.number}? Kịch bản và giọng đọc được giữ, có thể xuất lại.`, confirmLabel: "Xóa video", danger: true })) return;
    try { await tauriApi.deleteChapterVideo(row.chapter.id, preview); onChanged(); }
    catch (err) { onError(String(err)); }
  };
  return <Modal wide title={`Video chương ${row.chapter.number}`} onClose={onClose}>
    {row.video_1080p && row.video_540p && <div className="mb-3 flex gap-2">
      {[false, true].map(value => <button key={String(value)} type="button" className={value === preview ? buttonClass : secondaryButtonClass} onClick={() => setPreview(value)}>{value ? "Bản 540p" : `Bản ${finalLabel}`}</button>)}
    </div>}
    {path ? <>
      <video key={path} controls autoPlay className="aspect-video w-full rounded-lg bg-black" src={toAssetUrl(path)} />
      <p className="mt-2 break-all font-mono text-xs text-zinc-500">{path}</p>
      <div className="mt-3 flex flex-wrap justify-between gap-3">
        <button type="button" className={actionClass} onClick={() => showInExplorer(path, onError)}><FolderOpen className="h-3.5 w-3.5" />Mở thư mục chứa video</button>
        <button type="button" className={dangerClass} onClick={remove}><Trash2 className="h-3.5 w-3.5" />Xóa video này</button>
      </div>
    </> : <p className="text-sm text-zinc-400">Chưa có video.</p>}
  </Modal>;
}

type Dialog =
  | { kind: "new-series" }
  | { kind: "rename-series" }
  | { kind: "edit"; row: ChapterOverview }
  | { kind: "video"; row: ChapterOverview }
  | null;

export function LibraryView() {
  const { seriesList, selectedSeriesId, setSelectedSeriesId, setSelectedChapterId, setActiveTab } = useAppStore();
  const runSignature = useAppStore(s => s.autoRuns.map(r => `${r.id}:${r.status}`).join("|"));
  const series = seriesList.find(s => s.id === selectedSeriesId) ?? null;
  const [loaded, setLoaded] = useState<{ seriesId: string; rows: ChapterOverview[] } | null>(null);
  const [search, setSearch] = useState("");
  const [dialog, setDialog] = useState<Dialog>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const rows = loaded && loaded.seriesId === selectedSeriesId ? loaded.rows : null;

  const refresh = useCallback(async () => {
    const seriesId = useAppStore.getState().selectedSeriesId;
    if (!isTauriRuntime() || !seriesId) return;
    const list = await tauriApi.getSeriesOverview(seriesId);
    list.sort((a, b) => b.chapter.number.localeCompare(a.chapter.number, "vi", { numeric: true }));
    setLoaded({ seriesId, rows: list });
  }, []);

  useEffect(() => { setSearch(""); setNotice(null); setDialog(null); }, [selectedSeriesId]);
  useEffect(() => {
    refresh().catch(err => setNotice(String(err)));
    const timer = window.setInterval(() => refresh().catch(() => {}), REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [selectedSeriesId, runSignature, refresh]);

  const changed = () => { Promise.all([refresh(), reloadChapters()]).catch(err => setNotice(String(err))); };
  const open = (row: ChapterOverview, tab: WorkspaceTab) => { setSelectedChapterId(row.chapter.id); setActiveTab(tab); };

  const removeChapter = async (row: ChapterOverview) => {
    const { number, page_count } = row.chapter;
    if (!await confirmDialog({
      title: `Xóa chương ${number}`,
      message: `Xóa vĩnh viễn chương ${number}: ${page_count} trang ảnh, bản dịch, kịch bản, giọng đọc và video. Không khôi phục được.`,
      confirmLabel: "Xóa chương", danger: true,
    })) return;
    setBusy(true);
    try {
      const warnings = await tauriApi.deleteChapter(row.chapter.id);
      setNotice([`Đã xóa chương ${number}.`, ...warnings].join("\n"));
      changed();
    } catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };

  const removeSeries = async (target: Series) => {
    const count = rows?.length ?? 0;
    if (!await confirmDialog({
      title: `Xóa bộ truyện “${target.name}”`,
      message: `Xóa vĩnh viễn bộ truyện, ${count} chương, nhân vật, cài đặt, lịch theo dõi và mọi file ảnh, giọng đọc, video. Không khôi phục được.`,
      confirmLabel: "Xóa bộ truyện", danger: true, requireText: target.name,
    })) return;
    setBusy(true);
    try {
      const warnings = await tauriApi.deleteSeries(target.id);
      useAppStore.getState().clearTtsDraft(target.id);
      await reloadSeries();
      setNotice([`Đã xóa bộ truyện “${target.name}”.`, ...warnings].join("\n"));
    } catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };

  const query = search.trim().toLowerCase();
  const visible = rows?.filter(r => !query || `${r.chapter.number} ${r.chapter.title}`.toLowerCase().includes(query));
  const empty = (text: string, action?: ReactNode) =>
    <div className="rounded-xl border border-dashed border-zinc-700 p-8 text-center text-sm text-zinc-400"><p>{text}</p>{action && <div className="mt-4">{action}</div>}</div>;

  return <div className="grid gap-5 lg:grid-cols-[250px_1fr]">
    <aside className="space-y-2">
      <button type="button" className={`inline-flex w-full items-center justify-center gap-1.5 ${buttonClass}`} onClick={() => setDialog({ kind: "new-series" })}><Plus className="h-4 w-4" />Bộ truyện mới</button>
      {seriesList.map(item => <button key={item.id} type="button" aria-current={item.id === selectedSeriesId}
        onClick={() => setSelectedSeriesId(item.id)}
        className={`block w-full rounded-lg border px-3 py-2.5 text-left ${item.id === selectedSeriesId ? "border-indigo-500 bg-indigo-500/15" : "border-zinc-800 hover:bg-zinc-900"}`}>
        <span className="block truncate text-sm font-medium text-zinc-100">{item.name}</span>
        <span className="text-xs text-zinc-500">{item.audio_mode === "dubbing" ? "Lồng tiếng" : "Kể chuyện"}</span>
      </button>)}
    </aside>

    <div className="min-w-0 space-y-4">
      {notice && <div role="status" className="flex items-start justify-between gap-3 rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
        <span className="whitespace-pre-line">{notice}</span>
        <button type="button" className="text-xs text-zinc-400 hover:text-white" onClick={() => setNotice(null)}>Đóng</button>
      </div>}
      {!series ? empty("Chưa có bộ truyện nào. Tạo bộ truyện đầu tiên để bắt đầu.",
        <button type="button" className={buttonClass} onClick={() => setDialog({ kind: "new-series" })}>Tạo bộ truyện</button>) : <>
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
          <div className="min-w-0">
            <h3 className="truncate text-lg font-semibold text-white">{series.name}</h3>
            <p className="text-xs text-zinc-400">{rows ? `${rows.length} chương` : "Đang tải…"} · {series.audio_mode === "dubbing" ? "Lồng tiếng" : "Kể chuyện"}</p>
          </div>
          <div className="flex flex-wrap gap-2">
            <button type="button" className={`inline-flex items-center gap-1.5 ${buttonClass}`} onClick={() => setActiveTab("import")}><Plus className="h-4 w-4" />Thêm chương</button>
            <button type="button" className={actionClass} onClick={() => setActiveTab("project")}><Settings className="h-3.5 w-3.5" />Cài đặt & tự động lấy chương</button>
            <button type="button" className={actionClass} onClick={() => setDialog({ kind: "rename-series" })}><Pencil className="h-3.5 w-3.5" />Đổi tên</button>
            <button type="button" disabled={busy || !rows} className={dangerClass} onClick={() => removeSeries(series)}><Trash2 className="h-3.5 w-3.5" />Xóa bộ truyện</button>
          </div>
        </div>
        {rows && rows.length > 8 && <input aria-label="Tìm chương" className={inputClass} placeholder="Tìm theo số hoặc tiêu đề chương…" value={search} onChange={e => setSearch(e.target.value)} />}
        {rows?.length === 0 && empty("Bộ truyện này chưa có chương.",
          <button type="button" className={buttonClass} onClick={() => setActiveTab("import")}>Thêm chương đầu tiên</button>)}
        {!!rows?.length && visible?.length === 0 && empty("Không có chương nào khớp.")}
        <ul className="space-y-3">
          {visible?.map(row => {
            const step = nextStep(row);
            const hasVideo = !!(row.video_1080p || row.video_540p);
            return <li key={row.chapter.id} className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h4 className="text-sm font-semibold text-white">Chương {row.chapter.number}{row.chapter.title ? <span className="font-normal text-zinc-400"> — {row.chapter.title}</span> : null}</h4>
                <div className="flex flex-wrap gap-1.5">
                  <Progress label="Ảnh" done={row.chapter.page_count} total={row.chapter.page_count} />
                  <Progress label="Dịch" done={row.lines_translated} total={row.lines_total} />
                  <Progress label="Kịch bản" done={row.segments} total={row.segments} />
                  <Progress label="Giọng đọc" done={row.segments_with_audio} total={row.segments} />
                  <span className={`rounded-full border px-2.5 py-0.5 text-xs ${hasVideo ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-300" : "border-zinc-700 text-zinc-500"}`}>
                    Video {hasVideo ? [row.video_1080p && (row.video_final_label ?? "1080p"), row.video_540p && "540p"].filter(Boolean).join(" + ") : "—"}
                  </span>
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                {hasVideo && <button type="button" className={`inline-flex items-center gap-1.5 ${buttonClass}`} onClick={() => setDialog({ kind: "video", row })}><Play className="h-4 w-4" />Xem video</button>}
                <button type="button" className={actionClass} onClick={() => open(row, step.tab)}>{step.label}<ArrowRight className="h-3.5 w-3.5" /></button>
                <QuickProduceButton chapter={row.chapter} secondary={hasVideo} />
                <span className="ml-auto flex flex-wrap gap-2">
                  <button type="button" className={actionClass} onClick={() => showInExplorer(tauriApi.getChapterFolder(row.chapter.id), setNotice)}><FolderOpen className="h-3.5 w-3.5" />Thư mục</button>
                  <button type="button" className={actionClass} onClick={() => setDialog({ kind: "edit", row })}><Pencil className="h-3.5 w-3.5" />Sửa</button>
                  <button type="button" disabled={busy} className={dangerClass} onClick={() => removeChapter(row)}><Trash2 className="h-3.5 w-3.5" />Xóa</button>
                </span>
              </div>
            </li>;
          })}
        </ul>
      </>}
    </div>

    {dialog?.kind === "new-series" && <NewSeriesModal onClose={() => setDialog(null)} />}
    {dialog?.kind === "rename-series" && series && <RenameSeriesModal series={series} onClose={() => setDialog(null)} />}
    {dialog?.kind === "edit" && <EditChapterModal row={dialog.row} onClose={() => setDialog(null)} onSaved={changed} />}
    {dialog?.kind === "video" && <VideoModal row={dialog.row} onClose={() => setDialog(null)} onChanged={changed} onError={setNotice} />}
  </div>;
}
