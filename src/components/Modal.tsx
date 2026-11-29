import { useEffect, useRef, useState, type ReactNode } from "react";
import { X } from "lucide-react";
import { useDialogStore } from "../lib/dialog";
import { inputClass, secondaryButtonClass } from "../lib/projectSettings";

export function Modal({ title, onClose, children, wide = false }: {
  title: string; onClose: () => void; children: ReactNode; wide?: boolean;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    if (!panel.current?.contains(document.activeElement)) panel.current?.focus();
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") close.current(); };
    window.addEventListener("keydown", onKey);
    return () => { window.removeEventListener("keydown", onKey); previous?.focus(); };
  }, []);
  return <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-6" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
    <div ref={panel} tabIndex={-1} role="dialog" aria-modal="true" aria-label={title} className={`flex max-h-full w-full flex-col overflow-hidden rounded-xl border border-zinc-700 bg-zinc-900 shadow-2xl outline-none ${wide ? "max-w-4xl" : "max-w-md"}`}>
      <div className="flex items-center justify-between gap-3 border-b border-zinc-800 px-5 py-3">
        <h3 className="text-base font-semibold text-white">{title}</h3>
        <button type="button" aria-label="Đóng" className="rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-white" onClick={onClose}><X className="h-4 w-4" /></button>
      </div>
      <div className="overflow-y-auto p-5">{children}</div>
    </div>
  </div>;
}

/** Renders the pending `confirmDialog` request. Mount once. */
export function ConfirmHost() {
  const { request, close } = useDialogStore();
  const [typed, setTyped] = useState("");
  useEffect(() => { setTyped(""); }, [request]);
  if (!request) return null;
  const blocked = !!request.requireText && typed.trim() !== request.requireText.trim();
  return <Modal title={request.title} onClose={() => close(false)}>
    <p className="whitespace-pre-line text-sm text-zinc-300">{request.message}</p>
    {request.requireText && <label className="mt-4 block space-y-1 text-sm text-zinc-300">
      <span>Gõ <strong className="text-white">{request.requireText}</strong> để xác nhận</span>
      <input autoFocus className={inputClass} value={typed} onChange={e => setTyped(e.target.value)} />
    </label>}
    <div className="mt-5 flex justify-end gap-3">
      {/* Cancel has the focus so that a stray Enter never destroys anything. */}
      <button type="button" autoFocus={!request.requireText} className={secondaryButtonClass} onClick={() => close(false)}>Hủy</button>
      <button type="button" disabled={blocked} className={`rounded-md px-3 py-2 text-sm text-white disabled:opacity-40 ${request.danger ? "bg-red-600 hover:bg-red-500" : "bg-indigo-600 hover:bg-indigo-500"}`} onClick={() => close(true)}>{request.confirmLabel ?? "Tiếp tục"}</button>
    </div>
  </Modal>;
}
