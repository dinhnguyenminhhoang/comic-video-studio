import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { isTauriRuntime, tauriApi, type SeriesTrigger, type SeriesTriggerConfig, type TriggerMode } from "../lib/tauriApi";
import { defaultTrigger } from "../lib/automation";
import { buttonClass, inputClass } from "../lib/projectSettings";
import { confirmDialog } from "../lib/dialog";

const time = (seconds: number | null) => seconds ? new Date(seconds * 1000).toLocaleString("vi-VN") : "—";

/** Scheduled new-chapter check of one series. Saved separately from the project settings. */
export function TriggerSettings({ seriesId }: { seriesId: string }) {
  const [draft, setDraft] = useState<SeriesTriggerConfig>(() => defaultTrigger(seriesId));
  const [status, setStatus] = useState<SeriesTrigger | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState<"save" | "check" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const update = (patch: Partial<SeriesTriggerConfig>) => setDraft(d => ({ ...d, ...patch }));
  const apply = (saved: SeriesTrigger) => {
    const { last_checked_at, next_check_at, last_result, last_error, ...config } = saved;
    setDraft(config);
    setStatus(saved);
  };

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi.getSeriesTrigger(seriesId)
      .then(saved => { if (saved) apply(saved); setLoaded(true); })
      .catch(err => setNotice(`Lỗi tải cài đặt theo dõi: ${String(err)}`));
  }, [seriesId]);

  // Refresh only the status so that scheduled checks show up without discarding edits.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const timer = window.setInterval(() => {
      tauriApi.getSeriesTrigger(seriesId).then(saved => {
        if (!saved) return;
        setStatus(previous => {
          if (previous && saved.last_chapter !== previous.last_chapter) {
            setDraft(d => d.last_chapter === previous.last_chapter ? { ...d, last_chapter: saved.last_chapter } : d);
          }
          return saved;
        });
      }).catch(() => {});
    }, 5000);
    return () => window.clearInterval(timer);
  }, [seriesId]);

  const save = async (checkNow: boolean) => {
    if (!isTauriRuntime()) { setNotice("Mở ứng dụng desktop để lưu cài đặt theo dõi."); return; }
    setBusy(checkNow ? "check" : "save");
    setNotice(null);
    try {
      apply(await tauriApi.saveSeriesTrigger(draft));
      if (!checkNow) {
        setNotice(draft.enabled ? "Đã lưu. Ứng dụng sẽ kiểm tra trong ít giây, sau đó theo chu kỳ." : "Đã lưu. Đang tắt kiểm tra định kỳ.");
        return;
      }
      const result = await tauriApi.checkSeriesTrigger(seriesId);
      setNotice(result.error ? `${result.message} ${result.error}` : result.message);
      const saved = await tauriApi.getSeriesTrigger(seriesId);
      if (saved) apply(saved);
    } catch (err) {
      setNotice(`Lỗi: ${String(err)}`);
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    if (!await confirmDialog({ title: "Xóa theo dõi", message: "Ngừng tự động lấy chương và xóa cài đặt theo dõi của bộ truyện này. Các chương đã tải vẫn còn.", confirmLabel: "Xóa theo dõi", danger: true })) return;
    setBusy("save");
    try {
      await tauriApi.deleteSeriesTrigger(seriesId);
      setStatus(null);
      setDraft(defaultTrigger(seriesId));
      setNotice("Đã xóa cài đặt theo dõi.");
    } catch (err) {
      setNotice(`Lỗi: ${String(err)}`);
    } finally {
      setBusy(null);
    }
  };

  const numberField = (key: "interval_minutes" | "max_per_check" | "min_dimension" | "min_pages", label: string, min: number, max: number) =>
    <label className="space-y-1 text-xs text-zinc-400">{label}<input type="number" min={min} max={max} className={inputClass} value={draft[key]} onChange={e => update({ [key]: Math.trunc(Number(e.target.value)) })} /></label>;

  return <fieldset disabled={busy !== null || (isTauriRuntime() && !loaded)} className="space-y-4 disabled:opacity-60">
    <div>
      <h3 className="text-sm font-medium">Tự động lấy chương mới</h3>
      <p className="mt-1 text-xs text-zinc-500">Chỉ chạy khi ứng dụng đang mở. Trang chống bot/CAPTCHA hoặc tải nội dung bằng JavaScript thì không đọc được.</p>
    </div>
    <label className="flex items-center gap-2 text-sm text-zinc-300"><input type="checkbox" checked={draft.enabled} onChange={e => update({ enabled: e.target.checked })} />Bật kiểm tra định kỳ</label>
    <label className="flex items-center gap-2 text-sm text-zinc-300"><input type="checkbox" checked={draft.auto_produce} onChange={e => update({ auto_produce: e.target.checked })} />Tải xong thì tạo video luôn (bỏ qua các điểm duyệt, có gọi API tính phí)</label>
    <div className="grid gap-4 sm:grid-cols-3">
      <label className="space-y-1 text-xs text-zinc-400">Cách tìm chương<select className={inputClass} value={draft.mode} onChange={e => update({ mode: e.target.value as TriggerMode })}>
        <option value="list">Trang danh sách chương</option><option value="template">Mẫu link theo số</option>
      </select></label>
      <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">{draft.mode === "list" ? "Link trang bộ truyện" : "Link chương, thay số bằng {n}"}<input className={inputClass} placeholder={draft.mode === "list" ? "https://site.com/truyen/ten-truyen" : "https://site.com/truyen/ten-truyen/chuong-{n}"} value={draft.source_url} onChange={e => update({ source_url: e.target.value })} /></label>
    </div>
    <div className="grid gap-4 sm:grid-cols-3">
      <label className="space-y-1 text-xs text-zinc-400">Chỉ lấy chương sau số<input type="number" min={0} step="any" className={inputClass} placeholder={draft.mode === "list" ? "Trống: sau chương lớn nhất đã có" : "0 = từ chương 1"} value={draft.last_chapter ?? ""} onChange={e => update({ last_chapter: e.target.value === "" ? null : Number(e.target.value) })} /></label>
      {numberField("interval_minutes", "Kiểm tra mỗi (phút)", 5, 10080)}
      {numberField("max_per_check", "Tối đa chương mỗi lần", 1, 10)}
      {draft.mode === "list" && <label className="space-y-1 text-xs text-zinc-400">Lọc link chương (tùy chọn)<input className={inputClass} placeholder="Mặc định: theo tên trong link bộ truyện" value={draft.link_filter} onChange={e => update({ link_filter: e.target.value })} /></label>}
      <label className="space-y-1 text-xs text-zinc-400">Lọc URL ảnh (tùy chọn)<input className={inputClass} placeholder="vd: cdn." value={draft.image_filter} onChange={e => update({ image_filter: e.target.value })} /></label>
      {numberField("min_dimension", "Ảnh tối thiểu (px)", 64, 2000)}
      {numberField("min_pages", "Số trang tối thiểu của chương", 1, 50)}
    </div>
    {status && <div className="rounded-lg bg-zinc-950 p-3 text-xs text-zinc-400">
      <p>Lần kiểm tra gần nhất: {time(status.last_checked_at)} · Lần tới: {status.enabled ? time(status.next_check_at) : "đang tắt"}</p>
      {status.last_result && <p className="mt-1 text-zinc-300">{status.last_result}</p>}
      {status.last_error && <p className="mt-1 text-red-300">{status.last_error}</p>}
    </div>}
    {notice && <p role="status" className="rounded-lg bg-indigo-500/10 p-3 text-sm text-indigo-200">{notice}</p>}
    <div className="flex flex-wrap gap-3">
      <button type="button" className={buttonClass} disabled={!draft.source_url.trim()} onClick={() => save(false)}>{busy === "save" ? "Đang lưu…" : "Lưu theo dõi"}</button>
      <button type="button" className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 px-3 py-2 text-sm disabled:opacity-40" disabled={!draft.source_url.trim()} onClick={() => save(true)}>
        {busy === "check" && <Loader2 className="h-4 w-4 animate-spin" />}{busy === "check" ? "Đang kiểm tra…" : "Lưu & kiểm tra ngay"}
      </button>
      {status && <button type="button" className="ml-auto rounded-md border border-zinc-700 px-3 py-2 text-sm text-red-300 hover:bg-red-500/10" onClick={remove}>Xóa theo dõi</button>}
    </div>
  </fieldset>;
}
