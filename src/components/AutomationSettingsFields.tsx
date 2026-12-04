import { open } from "@tauri-apps/plugin-dialog";
import { isTauriRuntime, type AutomationSettings, type LogoPosition, type MotionPreset, type VideoResolution } from "../lib/tauriApi";
import { inputClass } from "../lib/projectSettings";

const RESOLUTIONS: Array<{ value: VideoResolution; label: string }> = [
  { value: "uhd4k", label: "4K UHD (3840×2160) — Mặc định" },
  { value: "qhd2k", label: "2K QHD (2560×1440)" },
  { value: "fhd1080p", label: "Full HD (1920×1080)" },
];

const MOTIONS: Array<{ value: MotionPreset; label: string }> = [
  { value: "static", label: "Giữ nguyên khung" },
  { value: "zoom_in", label: "Zoom In" },
  { value: "zoom_out", label: "Zoom Out" },
  { value: "pan_right", label: "Pan trái → phải" },
  { value: "pan_left", label: "Pan phải → trái" },
  { value: "pan_down", label: "Pan trên → dưới" },
  { value: "scroll_down", label: "Cuộn dọc" },
];

/** Choices used by "Tạo toàn bộ video" and by automatically downloaded chapters. */
export function AutomationSettingsFields({ value, onChange }: {
  value: AutomationSettings; onChange: (value: AutomationSettings) => void;
}) {
  const update = (patch: Partial<AutomationSettings>) => onChange({ ...value, ...patch });
  const toggle = (key: "split_panels" | "clean_text" | "local_ocr" | "burn_subtitles" | "upload_drive" | "overlap_chapters", label: string, disabled = false) =>
    <label className={`flex items-center gap-2 text-sm text-zinc-300 ${disabled ? "opacity-40" : ""}`}>
      <input type="checkbox" disabled={disabled} checked={Boolean(value[key])} onChange={e => update({ [key]: e.target.checked })} />{label}
    </label>;
  const pickFile = async (key: "bgm_path" | "logo_path", name: string, extensions: string[]) => {
    if (!isTauriRuntime()) return;
    const selected = await open({ directory: false, multiple: false, filters: [{ name, extensions }] });
    if (typeof selected === "string") update({ [key]: selected });
  };
  const filePicker = (key: "bgm_path" | "logo_path", label: string, name: string, extensions: string[]) =>
    <div className="space-y-1 text-xs text-zinc-400">{label}
      <div className="flex gap-2">
        <input aria-label={label} className={inputClass} placeholder="Không dùng" value={value[key] ?? ""} onChange={e => update({ [key]: e.target.value || null })} />
        <button type="button" className="shrink-0 rounded-md border border-zinc-700 px-3 text-sm text-zinc-200" onClick={() => pickFile(key, name, extensions)}>Chọn…</button>
      </div>
    </div>;

  return <div className="space-y-4">
    <p className="text-xs text-zinc-500">Dùng cho nút <strong>Tạo toàn bộ video</strong> và chương tải tự động. Giọng đọc, chế độ audio và phong cách lấy từ các mục khác của cài đặt dự án. Nhấn <strong>Lưu cài đặt dự án</strong> để áp dụng.</p>
    <div className="grid gap-2 sm:grid-cols-2">
      {toggle("split_panels", "Tách khung trang")}
      {toggle("clean_text", "Phát hiện và xóa chữ trên ảnh")}
      {toggle("local_ocr", "Đọc chữ bằng OCR local (tắt: AI Vision đọc)", !value.clean_text)}
      {toggle("burn_subtitles", "Gắn phụ đề vào video")}
      {toggle("upload_drive", "Đẩy Google Drive (khi tự động tải lên đã bật ở Cài đặt)")}
      {toggle("overlap_chapters", "Chạy gối đầu: chương sau bắt đầu khi chương trước đã có Cốt truyện và sang bước kịch bản/render")}
    </div>
    <div className="grid gap-4 sm:grid-cols-2">
      <label className="space-y-1 text-xs text-zinc-400">Thời lượng mục tiêu (phút, chế độ kể chuyện)<input type="number" min={1} max={30} step={0.5} className={inputClass} value={value.target_minutes} onChange={e => update({ target_minutes: Number(e.target.value) })} /><span className="block text-[11px] text-zinc-500">Áp dụng cho chương chưa có kịch bản. Chương đã tạo kịch bản giữ độ dài riêng; đổi ở Bước 7 rồi tạo lại kịch bản.</span></label>
      <label className="space-y-1 text-xs text-zinc-400">Độ phân giải xuất video<select className={inputClass} value={value.resolution ?? "uhd4k"} onChange={e => update({ resolution: e.target.value as VideoResolution })}>
        {RESOLUTIONS.map(r => <option key={r.value} value={r.value}>{r.label}</option>)}
      </select></label>
      <label className="space-y-1 text-xs text-zinc-400">Chuyển động khung<select className={inputClass} value={value.motion} onChange={e => update({ motion: e.target.value as MotionPreset })}>
        {MOTIONS.map(m => <option key={m.value} value={m.value}>{m.label}</option>)}
      </select></label>
      {filePicker("bgm_path", "Nhạc nền", "Audio", ["mp3", "wav", "m4a", "ogg"])}
      <label className="space-y-1 text-xs text-zinc-400">Âm lượng nhạc nền: {Math.round(value.bgm_volume * 100)}%<input type="range" min={0} max={1} step={0.01} className="block w-full accent-indigo-500" value={value.bgm_volume} onChange={e => update({ bgm_volume: Number(e.target.value) })} /></label>
      {filePicker("logo_path", "Logo", "Ảnh logo", ["png", "webp", "jpg", "jpeg"])}
      <div className="grid grid-cols-2 gap-2">
        <label className="space-y-1 text-xs text-zinc-400">Vị trí logo<select className={inputClass} value={value.logo_position} onChange={e => update({ logo_position: e.target.value as LogoPosition })}>
          <option value="top_left">Trên trái</option><option value="top_right">Trên phải</option><option value="bottom_left">Dưới trái</option><option value="bottom_right">Dưới phải</option>
        </select></label>
        <label className="space-y-1 text-xs text-zinc-400">Độ rõ logo: {Math.round(value.logo_opacity * 100)}%<input type="range" min={0.1} max={1} step={0.05} className="block w-full accent-indigo-500" value={value.logo_opacity} onChange={e => update({ logo_opacity: Number(e.target.value) })} /></label>
      </div>
    </div>
  </div>;
}
