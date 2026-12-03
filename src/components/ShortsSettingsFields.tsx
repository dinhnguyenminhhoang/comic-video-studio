import { defaultVideoCard, inputClass } from "../lib/projectSettings";
import type { ShortAspect, ShortCutMode, ShortsSettings } from "../lib/tauriApi";
import { VideoCardFields } from "./VideoCardFields";

interface ShortsSettingsFieldsProps {
  value: ShortsSettings;
  onChange: (next: ShortsSettings) => void;
  showAutoGenerate?: boolean;
  compactCards?: boolean;
}

const DURATION_PRESETS = [
  { label: "30s nhanh", min: 20, target: 30, max: 40 },
  { label: "45s gọn", min: 25, target: 45, max: 55 },
  { label: "55s chuẩn Shorts", min: 30, target: 55, max: 60 },
  { label: "90s TikTok/Reels", min: 45, target: 85, max: 110 },
];

export function ShortsSettingsFields({
  value,
  onChange,
  showAutoGenerate = false,
  compactCards = false,
}: ShortsSettingsFieldsProps) {
  const update = (patch: Partial<ShortsSettings>) => onChange({ ...value, ...patch });

  return (
    <div className="space-y-4">
      {showAutoGenerate && (
        <label className="flex items-start gap-2.5 rounded-lg border border-indigo-500/30 bg-indigo-500/10 p-3 text-xs text-indigo-100">
          <input
            type="checkbox"
            checked={value.auto_generate}
            onChange={(e) => update({ auto_generate: e.target.checked })}
            className="mt-0.5 h-4 w-4 accent-indigo-500"
          />
          <span>
            <span className="block font-semibold text-white">
              Tự động cắt &amp; xuất Video Short khi Render video chính / chạy tự động
            </span>
            <span className="mt-0.5 block text-[11px] text-indigo-200/80">
              Tận dụng 100% ảnh đã xóa chữ, giọng đọc và khung hình đã render — không chạy lại AI dịch hay TTS phần thân.
            </span>
          </span>
        </label>
      )}

      <div className="grid gap-4 sm:grid-cols-2">
        <div className="space-y-1.5">
          <span className="block text-xs font-medium text-zinc-300">Khung hình xuất Video Short</span>
          <div className="grid grid-cols-2 gap-2">
            {([
              {
                id: "vertical9x16",
                title: "Dọc 9:16 (1080×1920)",
                desc: "Chuẩn Shorts / TikTok / Reels",
              },
              {
                id: "horizontal16x9",
                title: "Ngang 16:9",
                desc: "Stream-copy siêu tốc từ video chính",
              },
            ] as Array<{ id: ShortAspect; title: string; desc: string }>).map((opt) => (
              <button
                key={opt.id}
                type="button"
                onClick={() => update({ aspect: opt.id })}
                className={`rounded-lg border p-2.5 text-left transition-colors ${
                  value.aspect === opt.id
                    ? "border-indigo-500 bg-indigo-500/15 text-white"
                    : "border-zinc-800 bg-zinc-950/60 text-zinc-300 hover:border-zinc-700"
                }`}
              >
                <div className="text-xs font-semibold">{opt.title}</div>
                <div className="mt-0.5 text-[11px] text-zinc-400">{opt.desc}</div>
              </button>
            ))}
          </div>
        </div>

        <div className="space-y-1.5">
          <span className="block text-xs font-medium text-zinc-300">Chế độ cắt phân đoạn</span>
          <div className="grid grid-cols-2 gap-2">
            {([
              {
                id: "sequential",
                title: "Trọn bộ nối tiếp",
                desc: "Cắt đủ Phần 1, 2, 3… đúng điểm hồi hộp",
              },
              {
                id: "highlights",
                title: "Lọc Highlight",
                desc: "Chỉ chọn vài đoạn cao trào đắt giá nhất",
              },
            ] as Array<{ id: ShortCutMode; title: string; desc: string }>).map((opt) => (
              <button
                key={opt.id}
                type="button"
                onClick={() => update({ mode: opt.id })}
                className={`rounded-lg border p-2.5 text-left transition-colors ${
                  value.mode === opt.id
                    ? "border-indigo-500 bg-indigo-500/15 text-white"
                    : "border-zinc-800 bg-zinc-950/60 text-zinc-300 hover:border-zinc-700"
                }`}
              >
                <div className="text-xs font-semibold">{opt.title}</div>
                <div className="mt-0.5 text-[11px] text-zinc-400">{opt.desc}</div>
              </button>
            ))}
          </div>
        </div>
      </div>

      <div className="space-y-2 rounded-lg border border-zinc-800 bg-zinc-950/50 p-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium text-zinc-300">Thời lượng mỗi Video Short (giây)</span>
          <div className="flex flex-wrap gap-1.5">
            {DURATION_PRESETS.map((p) => {
              const active =
                value.min_duration_sec === p.min &&
                value.target_duration_sec === p.target &&
                value.max_duration_sec === p.max;
              return (
                <button
                  key={p.label}
                  type="button"
                  onClick={() =>
                    update({
                      min_duration_sec: p.min,
                      target_duration_sec: p.target,
                      max_duration_sec: p.max,
                    })
                  }
                  className={`rounded px-2 py-1 text-[11px] font-medium ${
                    active
                      ? "bg-indigo-600 text-white"
                      : "bg-zinc-800 text-zinc-300 hover:bg-zinc-700"
                  }`}
                >
                  {p.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className={`grid gap-3 ${value.mode === "highlights" ? "sm:grid-cols-4" : "sm:grid-cols-3"}`}>
          <label className="space-y-1 text-[11px] text-zinc-400">
            Tối thiểu (s)
            <input
              type="number"
              min={10}
              max={120}
              value={value.min_duration_sec}
              onChange={(e) => {
                const min = Math.max(10, Math.min(120, Number(e.target.value) || 10));
                const max = Math.max(min, value.max_duration_sec);
                const target = Math.max(min, Math.min(max, value.target_duration_sec));
                update({ min_duration_sec: min, max_duration_sec: max, target_duration_sec: target });
              }}
              className={inputClass}
            />
          </label>
          <label className="space-y-1 text-[11px] text-zinc-400">
            Mục tiêu (s)
            <input
              type="number"
              min={10}
              max={180}
              value={value.target_duration_sec}
              onChange={(e) => {
                const target = Math.max(
                  value.min_duration_sec,
                  Math.min(value.max_duration_sec, Number(e.target.value) || value.min_duration_sec)
                );
                update({ target_duration_sec: target });
              }}
              className={inputClass}
            />
          </label>
          <label className="space-y-1 text-[11px] text-zinc-400">
            Tối đa (s)
            <input
              type="number"
              min={15}
              max={180}
              value={value.max_duration_sec}
              onChange={(e) => {
                const max = Math.max(
                  Math.max(15, value.min_duration_sec),
                  Math.min(180, Number(e.target.value) || 60)
                );
                const target = Math.min(max, value.target_duration_sec);
                update({ max_duration_sec: max, target_duration_sec: target });
              }}
              className={inputClass}
            />
          </label>
          {value.mode === "highlights" && (
            <label className="space-y-1 text-[11px] text-zinc-400">
              Số highlight tối đa
              <input
                type="number"
                min={1}
                max={10}
                value={value.max_highlights}
                onChange={(e) =>
                  update({ max_highlights: Math.max(1, Math.min(10, Number(e.target.value) || 3)) })
                }
                className={inputClass}
              />
            </label>
          )}
        </div>
      </div>

      <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3 text-xs text-zinc-200">
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.use_ai_cuts}
            onChange={(e) => update({ use_ai_cuts: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Dùng AI tìm điểm cắt cliffhanger &amp; viết Hook
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.show_hook_banner}
            onChange={(e) => update({ show_hook_banner: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Hiện tiêu đề Hook trên đầu video
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.show_part_badge}
            onChange={(e) => update({ show_part_badge: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Hiện nhãn PHẦN X/N (chế độ nối tiếp)
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.burn_subtitles}
            onChange={(e) => update({ burn_subtitles: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Gắn cứng phụ đề tối ưu Shorts
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.use_main_bgm}
            onChange={(e) => update({ use_main_bgm: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Dùng chung nhạc nền của video chính
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={value.use_main_logo}
            onChange={(e) => update({ use_main_logo: e.target.checked })}
            className="h-4 w-4 accent-indigo-500"
          />
          Dùng chung logo kênh (nếu có)
        </label>
      </div>

      <div className="space-y-2.5 border-t border-zinc-800 pt-3">
        <div>
          <div className="text-xs font-semibold text-white">Mở đầu &amp; Kết thúc riêng cho Video Short</div>
          <p className="text-[11px] text-zinc-400">
            Tách biệt hoàn toàn với Mở đầu / Kết thúc của video chính (Bước 9). Lời thoại giống nhau giữa các phần chỉ tổng hợp giọng TTS 1 lần nhờ cache toàn cục.
          </p>
        </div>
        <div className="grid gap-3 md:grid-cols-2">
          <VideoCardFields
            compact={compactCards}
            title="Mở đầu Video Short (Intro riêng)"
            subtitle="Chạy trước từng phần Short (khuyên giữ ngắn 1–3 giây)"
            placeholder="Ví dụ: {hook} — Phần {part}/{total}!"
            value={value.intro ?? defaultVideoCard()}
            onChange={(intro) => update({ intro })}
            extraPlaceholders={["{part}", "{total}", "{hook}"]}
          />
          <VideoCardFields
            compact={compactCards}
            title="Kết thúc Video Short (Outro riêng)"
            subtitle="CTA kéo người xem sang phần sau hoặc video dài"
            placeholder="Ví dụ: Bấm follow để xem tiếp phần sau của {series} chương {chapter} nhé!"
            value={value.outro ?? defaultVideoCard()}
            onChange={(outro) => update({ outro })}
            extraPlaceholders={["{part}", "{total}", "{hook}"]}
          />
        </div>
      </div>
    </div>
  );
}
