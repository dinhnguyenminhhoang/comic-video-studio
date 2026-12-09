import type { LanguageStyle, Region } from "../lib/tauriApi";
import { defaultLanguageStyle, inputClass } from "../lib/projectSettings";

const PROFANITY = ["Không", "Nhẹ", "Vừa", "Nặng đô (18+)"];

const PRESETS: Array<{ label: string; apply: Partial<LanguageStyle> }> = [
  { label: "Văn thơ / Điện ảnh (mặc định)", apply: { region: "standard", trend_slang: false, teencode: false, cheeky: false, profanity: 0 } },
  { label: "Trend Gen Z", apply: { trend_slang: true, teencode: false, cheeky: true, profanity: 1 } },
  { label: "Láo cá, nặng đô", apply: { trend_slang: true, teencode: false, cheeky: true, profanity: 3 } },
];

/** How the AI talks in translations and narration. */
export function LanguageStyleFields({ value, onChange }: {
  value: LanguageStyle; onChange: (value: LanguageStyle) => void;
}) {
  const update = (patch: Partial<LanguageStyle>) => onChange({ ...value, ...patch });
  const updatePhrase = (index: number, patch: Partial<LanguageStyle["phrases"][number]>) =>
    update({ phrases: value.phrases.map((row, i) => i === index ? { ...row, ...patch } : row) });
  const toggle = (key: "trend_slang" | "teencode" | "cheeky", label: string, hint: string) =>
    <label className="flex cursor-pointer gap-2 rounded-lg border border-zinc-700 p-3">
      <input type="checkbox" checked={value[key]} onChange={e => update({ [key]: e.target.checked })} />
      <span><span className="block text-sm text-zinc-200">{label}</span><span className="mt-1 block text-xs text-zinc-500">{hint}</span></span>
    </label>;

  return <div className="space-y-4 border-t border-zinc-800 pt-4">
    <div>
      <h3 className="text-sm font-medium">Ngôn ngữ & giọng điệu</h3>
      <p className="mt-1 text-xs text-zinc-500">Áp dụng cho bản dịch, kịch bản kể chuyện và AI viết lại đoạn; tiêu đề/mô tả YouTube không bị ảnh hưởng. Khi bật, phần này được ưu tiên hơn ô từ lóng và cách dùng từ ở trên.</p>
    </div>
    <div className="flex flex-wrap gap-2">
      {PRESETS.map(preset => <button key={preset.label} type="button" className="rounded-full border border-zinc-700 px-3 py-1.5 text-xs text-zinc-200 hover:border-indigo-500" onClick={() => update(preset.apply)}>{preset.label}</button>)}
      <button type="button" className="px-2 text-xs text-zinc-500 hover:text-white" onClick={() => onChange(defaultLanguageStyle())}>Xóa hết tùy chỉnh</button>
    </div>
    <div className="grid gap-3 sm:grid-cols-3">
      {toggle("trend_slang", "Từ lóng & trend", "Điểm xuyết rất tiết chế khi hợp cảnh; tắt để giữ văn chương điện ảnh.")}
      {toggle("cheeky", "Châm biếm, cà khịa", "Trêu chọc, mỉa mai sắc sảo, biến hóa cách ví von.")}
      {toggle("teencode", "Viết tắt mạng", "lol, wtf, vs, mc… trên phụ đề; giọng đọc tự đọc thành lời.")}
    </div>
    <div className="grid gap-4 sm:grid-cols-2">
      <label className="space-y-1 text-xs text-zinc-400">Sắc thái vùng / văn phong<select className={inputClass} value={value.region} onChange={e => update({ region: e.target.value as Region })}>
        <option value="standard">Tiếng Anh Mỹ chuẩn (Standard US)</option><option value="northern">Recap US tự nhiên (Casual US)</option><option value="central">Giả tưởng Anh (Dramatic UK)</option><option value="southern">Slang đường phố (High-Energy US)</option><option value="mekong">Mỉa mai lạnh lùng (Deadpan US)</option>
      </select><span className="block text-zinc-500">Chỉ đổi cách hành văn; chất giọng chọn ở tab Giọng đọc.</span></label>
      <label className="space-y-1 text-xs text-zinc-400">Chửi thề: <strong className="text-zinc-200">{PROFANITY[value.profanity]}</strong>
        <input aria-label="Mức chửi thề" type="range" min={0} max={3} step={1} className="mt-2 block w-full accent-indigo-500" value={value.profanity} onChange={e => update({ profanity: Number(e.target.value) })} />
        {value.profanity >= 2 && <span className="block text-amber-300">YouTube có thể giới hạn kiếm tiền hoặc độ tuổi; một số model AI sẽ tự nói giảm.</span>}
      </label>
    </div>
    <div className="space-y-2">
      <h4 className="text-xs font-medium text-zinc-300">Từ trend của bạn</h4>
      <p className="text-xs text-zinc-500">Trend đổi nhanh hơn kiến thức của model, hãy thêm từ mới và giải nghĩa để AI dùng đúng chỗ.</p>
      {value.phrases.map((row, i) => <div key={i} className="grid grid-cols-[1fr_2fr_auto] gap-2">
        <input aria-label="Từ hoặc câu trend" placeholder="Từ / câu" className={inputClass} value={row.phrase} onChange={e => updatePhrase(i, { phrase: e.target.value })} />
        <input aria-label="Nghĩa và lúc dùng" placeholder="Nghĩa, dùng khi nào" className={inputClass} value={row.meaning} onChange={e => updatePhrase(i, { meaning: e.target.value })} />
        <button type="button" aria-label="Xóa từ trend" onClick={() => update({ phrases: value.phrases.filter((_, idx) => idx !== i) })}>×</button>
      </div>)}
      <button type="button" className="text-sm text-indigo-300" onClick={() => update({ phrases: [...value.phrases, { phrase: "", meaning: "" }] })}>+ Thêm từ trend</button>
    </div>
    <label className="block space-y-1 text-xs text-zinc-400">Từ/câu cấm dùng<textarea className={inputClass} rows={2} placeholder="Cách nhau bằng dấu phẩy" value={value.avoid} onChange={e => update({ avoid: e.target.value })} /></label>
    <p className="rounded-lg bg-zinc-950 p-3 text-xs text-zinc-400">Sau khi đổi: nhấn <strong>Lưu cài đặt dự án</strong>. Chương đã làm cần chạy lại <strong>Dịch</strong> (Bước 6) và <strong>Tạo kịch bản</strong> (Bước 7), rồi tạo lại giọng đọc. Câu bạn sửa tay được giữ nguyên.</p>
  </div>;
}
