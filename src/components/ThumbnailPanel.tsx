import { useEffect, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Check, FolderOpen, ImagePlus, Loader2, WandSparkles } from "lucide-react";
import { isTauriRuntime, tauriApi, toAssetUrl, type ThumbnailEditor, type ThumbnailSet } from "../lib/tauriApi";
import { ImagePreview } from "./ImagePreview";

export interface ThumbnailPanelProps {
  chapterId?: string;
  compilationId?: string;
  refreshToken?: number;
  onUpdated?: (set: ThumbnailSet) => void;
}

export function ThumbnailPanel({ chapterId, compilationId, refreshToken = 0, onUpdated }: ThumbnailPanelProps) {
  const isCompilation = !!compilationId;
  const targetId = compilationId ?? chapterId ?? "";
  const [editor, setEditor] = useState<ThumbnailEditor | null>(null);
  const [generated, setGenerated] = useState<ThumbnailSet | null>(null);
  const [title, setTitle] = useState("");
  const [badge, setBadge] = useState("");
  const [sourceIds, setSourceIds] = useState<string[]>([]);
  const [showSources, setShowSources] = useState(false);
  const [visibleCount, setVisibleCount] = useState(18);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);
  const [notice, setNotice] = useState<string | null>(null);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const initialized = useRef(false);

  useEffect(() => {
    let active = true;
    if (!isTauriRuntime() || !targetId) { setLoading(false); return; }
    setLoading(true);
    const req = isCompilation
      ? tauriApi.getCompilationThumbnails(targetId)
      : tauriApi.getChapterThumbnails(targetId);
    req.then((data) => {
      if (!active) return;
      setEditor(data);
      setGenerated(data.generated);
      if (!initialized.current) {
        setTitle(data.title);
        setBadge(data.badge);
        setSourceIds(data.generated?.source_ids ?? []);
        initialized.current = true;
      }
    }).catch((error) => { if (active) setNotice(`Không tải được thumbnail: ${String(error)}`); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [isCompilation, targetId, refreshToken]);

  const handleGenerate = async () => {
    if (!isTauriRuntime() || !targetId) return;
    setBusy(true);
    setNotice(null);
    try {
      const result = isCompilation
        ? await tauriApi.generateCompilationThumbnails(targetId, title, badge, sourceIds)
        : await tauriApi.generateChapterThumbnails(targetId, title, badge, sourceIds);
      setGenerated(result);
      setTitle(result.title);
      setBadge(result.badge);
      setSourceIds(result.source_ids);
      setNotice("Đã tạo 3 phương án. Chọn ảnh chính để dùng khi đăng video; các phương án còn lại có thể dùng thử A/B.");
      onUpdated?.(result);
    } catch (error) {
      setNotice(`Chưa tạo được thumbnail: ${String(error)}`);
    } finally { setBusy(false); }
  };

  const handleSelect = async (id: string) => {
    if (!targetId) return;
    setBusy(true);
    try {
      const result = isCompilation
        ? await tauriApi.selectCompilationThumbnail(targetId, id)
        : await tauriApi.selectChapterThumbnail(targetId, id);
      setGenerated(result);
      setNotice(
        isCompilation
          ? "Đã lưu ảnh chính thành thumbnail.jpg của tập gộp."
          : "Đã lưu ảnh chính thành render/thumbnail.jpg."
      );
      onUpdated?.(result);
    } catch (error) { setNotice(`Không chọn được ảnh: ${String(error)}`); }
    finally { setBusy(false); }
  };

  return <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
    <div className="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h3 className="flex items-center gap-2 text-sm font-semibold text-white">
          <ImagePlus className="h-4 w-4 text-indigo-400" />
          {isCompilation ? "Thumbnail / Banner tập gộp YouTube" : "Thumbnail YouTube"}
        </h3>
        <p className="mt-1 max-w-3xl text-xs text-zinc-400">
          {isCompilation
            ? "Ghép ảnh từ các chương trong tập gộp, chữ tiếng Việt viền đậm, 3 bố cục để chọn."
            : "Ghép ảnh từ truyện, chữ tiếng Việt viền đậm, 3 bố cục để chọn. App tự tạo khi xuất video 1080p và giữ ảnh bạn đã chọn."}
        </p>
      </div>
      <span className="rounded-md border border-emerald-500/20 bg-emerald-500/10 px-2.5 py-1 text-[11px] text-emerald-300">3840×2160 · 16:9 · JPG · &lt;2 MB</span>
    </div>
    {notice && <p role="status" className="mt-3 rounded-lg border border-indigo-500/20 bg-indigo-500/10 p-3 text-xs text-indigo-200">{notice}</p>}
    {loading ? <p className="mt-4 flex items-center gap-2 text-xs text-zinc-400"><Loader2 className="h-4 w-4 animate-spin" />{isCompilation ? "Đang tải ảnh của tập gộp…" : "Đang tải ảnh của chương…"}</p> : <>
      <fieldset disabled={busy || !editor} className="mt-4 grid gap-3 disabled:opacity-60 md:grid-cols-3">
        <label className="text-xs text-zinc-400 md:col-span-2">Tiêu đề trên ảnh
          <input aria-label="Tiêu đề thumbnail" maxLength={120} value={title} onChange={(event) => setTitle(event.target.value)} placeholder="Tên truyện hoặc câu tiêu đề ngắn, đúng nội dung video" className="mt-1.5 w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white focus:border-indigo-500 focus:outline-none" />
        </label>
        <label className="text-xs text-zinc-400">Dòng phụ / phạm vi chương
          <input aria-label="Dòng phụ thumbnail" maxLength={45} value={badge} onChange={(event) => setBadge(event.target.value)} placeholder="Ví dụ: CHƯƠNG 1–10" className="mt-1.5 w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white focus:border-indigo-500 focus:outline-none" />
        </label>
      </fieldset>
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button type="button" onClick={handleGenerate} disabled={busy || !editor?.sources.length || !title.trim()} className="inline-flex items-center gap-2 rounded-lg bg-indigo-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40">{busy ? <Loader2 className="h-4 w-4 animate-spin" /> : <WandSparkles className="h-4 w-4" />}Tạo 3 thumbnail</button>
        <button type="button" onClick={() => setShowSources(!showSources)} disabled={busy || !editor?.sources.length} className="rounded-lg border border-zinc-700 px-3 py-2 text-xs text-zinc-300 hover:bg-zinc-800 disabled:opacity-40">{showSources ? "Ẩn ảnh nguồn" : "Chọn ảnh truyện"}</button>
        <span className="text-xs text-zinc-500">{sourceIds.length ? `Đã chọn ${sourceIds.length}/3 khung · Khung 1 là ảnh chính` : "Tự chọn khung theo độ rõ, màu sắc và bố cục"}</span>
      </div>
      {editor && editor.sources.length === 0 && <p className="mt-3 text-xs text-amber-300">{isCompilation ? "Tập gộp chưa có ảnh phù hợp. Hãy đảm bảo các chương trong tập đã có ảnh truyện." : "Chương chưa có ảnh phù hợp. Nhập ảnh truyện và giữ lại ít nhất một trang hoặc khung trước khi tạo thumbnail."}</p>}
      {showSources && editor && <div className="mt-4 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs text-zinc-400"><span>Chọn tối đa 3 khung; ảnh được crop từ phần truyện đã giữ lại.</span><button type="button" disabled={busy} onClick={() => setSourceIds([])} className="text-indigo-300 hover:text-indigo-200 disabled:opacity-40">Để app tự chọn</button></div>
        <div className="grid grid-cols-3 gap-2 lg:grid-cols-6">{editor.sources.slice(0, visibleCount).map((source) => {
          const order = sourceIds.indexOf(source.id);
          return <button type="button" key={source.id} aria-label={`Chọn ${source.label}`} aria-pressed={order >= 0} disabled={busy || (sourceIds.length >= 3 && order < 0)} onClick={() => setSourceIds((ids) => ids.includes(source.id) ? ids.filter((id) => id !== source.id) : [...ids, source.id])} className={`relative overflow-hidden rounded-md border text-left disabled:opacity-35 ${order >= 0 ? "border-indigo-400 ring-1 ring-indigo-400" : "border-zinc-800 hover:border-zinc-500"}`}>
            <svg viewBox={source.bbox ? `${source.bbox.x} ${source.bbox.y} ${source.bbox.w} ${source.bbox.h}` : `0 0 ${source.width} ${source.height}`} role="img" aria-label={source.label} className="h-28 w-full bg-zinc-900" preserveAspectRatio="xMidYMid slice"><image href={toAssetUrl(source.image_abs_path)} width={source.width} height={source.height} /></svg>
            <span className="block truncate px-2 py-1.5 text-[11px] text-zinc-300">{source.label}</span>
            {order >= 0 && <span className="absolute left-1.5 top-1.5 rounded bg-indigo-600 px-1.5 py-0.5 text-[11px] font-bold text-white">{order + 1}</span>}
          </button>;
        })}</div>
        {visibleCount < editor.sources.length && <button type="button" onClick={() => setVisibleCount((count) => count + 18)} className="mt-3 text-xs text-indigo-300">Xem thêm khung ({editor.sources.length - visibleCount})</button>}
      </div>}
      {generated && <div className="mt-5">
        {(title.trim() !== generated.title || badge.trim() !== generated.badge || sourceIds.join("|") !== generated.source_ids.join("|")) && <p className="mb-3 text-xs text-amber-300">Nội dung hoặc ảnh nguồn đã thay đổi. Bấm Tạo 3 thumbnail để cập nhật ảnh.</p>}
        <div className="grid gap-4 lg:grid-cols-3">{generated.variants.map((variant, index) => <article key={variant.abs_path} className={`overflow-hidden rounded-lg border bg-zinc-950 ${generated.selected_variant === variant.id ? "border-indigo-500" : "border-zinc-800"}`}>
          <button type="button" aria-label={`Xem ${variant.label}`} onClick={() => setPreviewIndex(index)} className="block aspect-video w-full"><img src={toAssetUrl(variant.abs_path)} alt={`${variant.label}: ${generated.title}`} className="h-full w-full object-contain" /></button>
          <div className="p-3"><div className="flex items-center justify-between gap-2"><span className="text-xs font-medium text-white">{variant.label}</span><span className="text-[11px] text-zinc-500">{(variant.bytes / 1_000_000).toFixed(2)} MB</span></div>
            <button type="button" onClick={() => handleSelect(variant.id)} disabled={busy || generated.selected_variant === variant.id} className="mt-3 inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-zinc-700 px-2 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:border-indigo-500/30 disabled:text-indigo-300">{generated.selected_variant === variant.id && <Check className="h-3.5 w-3.5" />}{generated.selected_variant === variant.id ? "Đang dùng ảnh này" : "Chọn làm ảnh chính"}</button>
          </div>
        </article>)}</div>
        <button type="button" onClick={() => revealItemInDir(generated.primary_abs_path).catch((error) => setNotice(String(error)))} className="mt-3 inline-flex items-center gap-1.5 text-xs text-indigo-300 hover:text-indigo-200"><FolderOpen className="h-4 w-4" />Mở thư mục ảnh · thumbnail.jpg</button>
      </div>}
      <p className="mt-4 text-[11px] text-zinc-500">Mỗi video dùng một thumbnail chính; 3 phương án dùng để lựa chọn hoặc thử A/B trong YouTube Studio. Kiểm tra ảnh và chữ đúng nội dung trước khi đăng. <a href="https://support.google.com/youtube/answer/72431?hl=vi" target="_blank" rel="noreferrer" className="text-indigo-300">Hướng dẫn YouTube</a></p>
    </>}
    {previewIndex !== null && generated && <ImagePreview images={generated.variants.map((variant) => ({ id: variant.id, title: variant.label, src: toAssetUrl(variant.abs_path), width: variant.width, height: variant.height }))} initialIndex={previewIndex} onClose={() => setPreviewIndex(null)} />}
  </section>;
}
