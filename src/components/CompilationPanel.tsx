import { useCallback, useEffect, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Loader2 } from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass } from "../lib/projectSettings";
import { isTauriRuntime, tauriApi, toAssetUrl, type Compilation } from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const STATUS: Record<Compilation["status"], { label: string; className: string }> = {
  waiting: { label: "Chờ đủ video chương", className: "bg-zinc-800 text-zinc-300" },
  merging: { label: "Đang ghép", className: "bg-indigo-500/20 text-indigo-300" },
  succeeded: { label: "Xong", className: "bg-emerald-500/15 text-emerald-300" },
  blocked: { label: "Đang dừng", className: "bg-red-500/15 text-red-300" },
  cancelled: { label: "Đã hủy", className: "bg-zinc-800 text-zinc-400" },
};

const smallButton = "rounded bg-zinc-800 px-2 py-1 hover:bg-zinc-700";

/** Videos made of several chapters: create them by hand and follow every group. */
export function CompilationPanel() {
  const seriesList = useAppStore((s) => s.seriesList);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const setSelectedSeriesId = useAppStore((s) => s.setSelectedSeriesId);
  const setSelectedCompilationId = useAppStore((s) => s.setSelectedCompilationId);
  const setPublishMode = useAppStore((s) => s.setPublishMode);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const [seriesId, setSeriesId] = useState(selectedSeriesId ?? "");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [step, setStep] = useState("");
  const [items, setItems] = useState<Compilation[]>([]);
  const [watching, setWatching] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const series = seriesList.some((s) => s.id === seriesId) ? seriesId : seriesList[0]?.id ?? "";

  const refresh = useCallback(async () => {
    const next = await tauriApi.listCompilations();
    // Unchanged lists keep their identity, so a playing video is not disturbed.
    setItems((current) => (JSON.stringify(current) === JSON.stringify(next) ? current : next));
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    refresh().catch((error) => setNotice(`Không tải được danh sách tập gộp: ${String(error)}`));
    const timer = window.setInterval(() => refresh().catch(() => {}), 3000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const act = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setNotice(null);
    try {
      const result = await action();
      if (typeof result === "string") setNotice(result);
      await refresh();
    } catch (error) {
      setNotice(String(error));
    } finally {
      setBusy(false);
    }
  };

  const fromNumber = Number(from);
  const toNumber = Number(to);
  const stepNumber = step === "" ? null : Number(step);
  const valid = !!series && from !== "" && to !== "" && fromNumber >= 0 && fromNumber <= toNumber
    && (stepNumber === null || (Number.isInteger(stepNumber) && stepNumber >= 1 && stepNumber <= 50));

  const create = async () => {
    const split = stepNumber ? `, mỗi video ${stepNumber} chương` : " thành một video";
    const ok = await confirmDialog({
      title: "Gộp chương",
      message: `Gộp các chương đã tải từ ${fromNumber} đến ${toNumber}${split}.\n\nChương chưa có video 1080p sẽ được tạo tự động (bỏ qua các điểm duyệt, có gọi API tính phí). Chương đã có video được dùng lại.`,
      confirmLabel: "Gộp",
    });
    if (!ok) return;
    await act(async () => {
      const created = await tauriApi.createCompilations(series, fromNumber, toNumber, stepNumber);
      return `Đã xếp hàng ${created.length} tập gộp.`;
    });
  };

  const cancel = async (item: Compilation) => {
    const ok = await confirmDialog({
      title: "Hủy tập gộp",
      message: item.source === "trigger"
        ? "Dừng tập này và các chương đang chờ của nó. Theo dõi tự động sẽ chuyển sang nhóm sau; muốn dừng hẳn, tắt “Bật kiểm tra định kỳ” của bộ truyện."
        : "Dừng tập này và các chương đang chờ của nó.",
      confirmLabel: "Hủy tập",
      danger: true,
    });
    if (ok) await act(() => tauriApi.cancelCompilation(item.id));
  };

  const remove = async (item: Compilation) => {
    const ok = await confirmDialog({
      title: "Xóa tập gộp",
      message: "Xóa tập khỏi danh sách cùng video đã ghép. Các chương và video từng chương vẫn còn.",
      confirmLabel: "Xóa",
      danger: true,
    });
    if (ok) await act(() => tauriApi.deleteCompilation(item.id));
  };

  return (
    <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
      <h3 className="text-sm font-semibold text-white">Gộp chương thành một video</h3>
      <p className="mt-1 text-xs text-zinc-500">
        Gộp chương đã tải theo khoảng. Muốn tự tải từ link và gộp lần lượt tới chương mới nhất: <strong>Cài đặt bộ truyện → Tự động</strong>.
      </p>

      <div className="mt-3 grid items-end gap-3 sm:grid-cols-5">
        <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">Bộ truyện
          <select className={inputClass} value={series} onChange={(e) => setSeriesId(e.target.value)}>
            {seriesList.length === 0 && <option value="">Chưa có bộ truyện</option>}
            {seriesList.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
        </label>
        <label className="space-y-1 text-xs text-zinc-400">Từ chương
          <input type="number" min={0} step="any" className={inputClass} value={from} onChange={(e) => setFrom(e.target.value)} />
        </label>
        <label className="space-y-1 text-xs text-zinc-400">Đến chương
          <input type="number" min={0} step="any" className={inputClass} value={to} onChange={(e) => setTo(e.target.value)} />
        </label>
        <label className="space-y-1 text-xs text-zinc-400">Bước nhảy (tùy chọn)
          <input type="number" min={1} max={50} className={inputClass} placeholder="Gộp hết" value={step} onChange={(e) => setStep(e.target.value)} />
        </label>
      </div>
      <button type="button" className={`mt-3 ${buttonClass}`} disabled={busy || !valid} onClick={create}>Gộp chương</button>

      {notice && <p role="status" className="mt-3 rounded-lg bg-indigo-500/10 p-3 text-xs text-indigo-200">{notice}</p>}

      {items.length > 0 && <ul className="mt-4 divide-y divide-zinc-800">
        {items.map((item) => {
          const active = item.status === "waiting" || item.status === "merging";
          return <li key={item.id} className="space-y-1 py-3 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <span className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS[item.status].className}`}>
                {item.status === "merging" && <Loader2 className="h-3 w-3 animate-spin" />}{STATUS[item.status].label}
              </span>
              <span className="text-sm text-zinc-100">{item.series_name} · Chapter {item.from_number === item.to_number ? item.from_number : `${item.from_number}–${item.to_number}`}</span>
              <span className="text-zinc-500">{item.source === "trigger" ? "Tự động" : "Thủ công"}</span>
              <span className="text-zinc-400">{item.ready_count}/{item.chapter_ids.length} chương có video</span>
              <span className="ml-auto flex gap-2">
                {active && <button type="button" disabled={busy} className={smallButton} onClick={() => cancel(item)}>Hủy</button>}
                {(item.status === "blocked" || item.status === "cancelled") && <button type="button" disabled={busy} className={smallButton} onClick={() => act(() => tauriApi.retryCompilation(item.id))}>Chạy tiếp</button>}
                {item.status === "succeeded" && <button type="button" disabled={busy} className={smallButton} title="Dùng sau khi sửa và render lại một chương" onClick={() => act(() => tauriApi.retryCompilation(item.id))}>Ghép lại</button>}
                {item.video_path && !active && <>
                  <button type="button" className={smallButton} onClick={() => setWatching(watching === item.id ? null : item.id)}>{watching === item.id ? "Đóng video" : "Xem video"}</button>
                  <button type="button" className={smallButton} onClick={() => revealItemInDir(item.video_path!).catch((error) => setNotice(String(error)))}>Mở thư mục</button>
                </>}
                {!active && item.status !== "cancelled" && (
                  <button
                    type="button"
                    className={
                      item.video_path
                        ? "rounded bg-indigo-600 px-2 py-1 font-medium text-white hover:bg-indigo-500"
                        : smallButton
                    }
                    onClick={() => {
                      setSelectedSeriesId(item.series_id);
                      setSelectedCompilationId(item.id);
                      setPublishMode("compilation");
                      setActiveTab("publish");
                    }}
                  >
                    Banner &amp; Đăng YT
                  </button>
                )}
                {!active && <button type="button" disabled={busy} className={`${smallButton} text-red-300`} onClick={() => remove(item)}>Xóa</button>}
              </span>
            </div>
            {item.error && <p className="whitespace-pre-line text-red-300">{item.error}</p>}
            {item.video_path && <p className="truncate font-mono text-[11px] text-zinc-500" title={item.video_path}>{item.video_path}</p>}
            {watching === item.id && item.video_path && !active && <video controls className="aspect-video w-full max-w-3xl rounded-lg bg-black" src={`${toAssetUrl(item.video_path)}?v=${encodeURIComponent(item.finished_at ?? "")}`} />}
          </li>;
        })}
      </ul>}
    </section>
  );
}
