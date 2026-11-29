import { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, X } from "lucide-react";

export interface PreviewImage { id: string; src: string; title: string; width: number; height: number; bbox?: { x: number; y: number; w: number; h: number } }

export function ImagePreview({ images, initialIndex, onClose }: {
  images: PreviewImage[]; initialIndex: number; onClose: () => void;
}) {
  const [index, setIndex] = useState(initialIndex);
  const dialog = useRef<HTMLDivElement>(null);
  const scrollArea = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const count = useRef(images.length);
  count.current = images.length;
  const currentIndex = Math.min(index, images.length - 1);
  const current = images[currentIndex];
  useEffect(() => {
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    dialog.current?.querySelector<HTMLButtonElement>("button[data-close]")?.focus();
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); close.current(); }
      if (event.key === "ArrowLeft") { event.preventDefault(); setIndex(i => Math.max(0, i - 1)); }
      if (event.key === "ArrowRight") { event.preventDefault(); setIndex(i => Math.min(count.current - 1, i + 1)); }
      if (event.key === "Tab") {
        const controls = dialog.current?.querySelectorAll<HTMLElement>("button:not(:disabled), [tabindex='0']");
        if (!controls?.length) return;
        const first = controls[0], last = controls[controls.length - 1];
        if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
      }
    };
    document.addEventListener("keydown", handleKey);
    return () => {
      document.removeEventListener("keydown", handleKey);
      document.body.style.overflow = previousOverflow;
      if (previousFocus?.isConnected) previousFocus.focus();
    };
  }, []);
  useEffect(() => { scrollArea.current?.scrollTo({ top: 0 }); }, [current?.id]);
  if (!current) return null;
  return <div ref={dialog} role="dialog" aria-modal="true" aria-label="Xem ảnh lớn" className="fixed inset-0 z-50 flex flex-col bg-black/95 text-zinc-100">
    <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-zinc-700 bg-zinc-950 px-4 py-3">
      <div><h3 className="text-sm font-medium">{current.title}</h3><p className="text-xs text-zinc-400">{currentIndex + 1}/{images.length} · {current.bbox?.w ?? current.width}×{current.bbox?.h ?? current.height}px · Cuộn để xem ảnh dài</p></div>
      <div className="flex items-center gap-2">
        <button aria-label="Ảnh trước" title="Ảnh trước (←)" disabled={currentIndex <= 0} onClick={() => setIndex(i => Math.max(0, i - 1))} className="flex items-center gap-1 rounded border border-zinc-700 px-3 py-2 text-sm disabled:opacity-30"><ChevronLeft className="h-4 w-4" />Trước</button>
        <button aria-label="Ảnh sau" title="Ảnh sau (→)" disabled={currentIndex >= images.length - 1} onClick={() => setIndex(i => Math.min(images.length - 1, i + 1))} className="flex items-center gap-1 rounded border border-zinc-700 px-3 py-2 text-sm disabled:opacity-30">Sau<ChevronRight className="h-4 w-4" /></button>
        <button data-close aria-label="Đóng ảnh" title="Đóng (Esc)" onClick={onClose} className="rounded p-2 hover:bg-zinc-800"><X className="h-5 w-5" /></button>
      </div>
    </div>
    <div ref={scrollArea} className="min-h-0 flex-1 overflow-auto px-4 py-5" onClick={e => { if (e.target === e.currentTarget) onClose(); }}>
      {current.bbox ? <svg key={current.id} role="img" aria-label={current.title} viewBox={`${current.bbox.x} ${current.bbox.y} ${current.bbox.w} ${current.bbox.h}`} width={current.bbox.w} height={current.bbox.h} className="mx-auto block h-auto max-w-full">
        <image href={current.src} width={current.width} height={current.height} />
      </svg> : <img key={current.id} src={current.src} alt={current.title} width={current.width} height={current.height} className="mx-auto block h-auto max-w-full" />}
    </div>
  </div>;
}
