import type { TtsBackend, TtsConfig } from "../lib/tauriApi";
import { backendDefaults, inputClass } from "../lib/projectSettings";

export function TtsSettingsFields({ value, onChange, disabled = false }: {
  value: TtsConfig; onChange: (value: TtsConfig) => void; disabled?: boolean;
}) {
  const update = (patch: Partial<TtsConfig>) => onChange({ ...value, ...patch });
  return <fieldset disabled={disabled} className="grid gap-4 sm:grid-cols-2 disabled:opacity-50">
    <label className="space-y-1 text-xs text-zinc-400">Engine
      <select aria-label="Engine giọng đọc" className={inputClass} value={value.backend} onChange={e => update(backendDefaults(e.target.value as TtsBackend))}>
        <option value="local">Edge miễn phí / VieNeu offline</option><option value="gemini">Gemini TTS</option>
        <option value="open_ai">OpenAI TTS</option><option value="custom">Custom Proxy (OpenAI-compatible)</option>
      </select>
    </label>
    <label className="space-y-1 text-xs text-zinc-400">Giọng mặc định
      <input aria-label="Giọng mặc định" className={inputClass} value={value.voice} list={`voices-${value.backend}`} onChange={e => update({ voice: e.target.value })} />
      <datalist id={`voices-${value.backend}`}>
        {(value.backend === "local" ? ["vi-VN-NamMinhNeural", "vi-VN-HoaiMyNeural", "vieneu"] : value.backend === "gemini" ? ["Kore", "Puck", "Charon", "Aoede", "Fenrir"] : ["alloy", "coral", "onyx", "nova", "marin", "cedar"]).map(v => <option key={v} value={v} />)}
      </datalist>
    </label>
    {value.backend !== "local" && <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">Model TTS
      <input className={inputClass} value={value.model} onChange={e => update({ model: e.target.value })} />
    </label>}
    <label className="space-y-1 text-xs text-zinc-400">Tốc độ (×)
      <input aria-label="Tốc độ" className={inputClass} type="number" min={value.backend === "local" ? 0.5 : 0.25} max={value.backend === "local" ? 2 : 4} step={0.05} value={value.speed} onChange={e => update({ speed: Number(e.target.value) })} />
    </label>
    <label className="space-y-1 text-xs text-zinc-400">Cao độ (−12 đến +12)
      <input aria-label="Cao độ" className={inputClass} type="number" min={-12} max={12} step={0.5} value={value.pitch} onChange={e => update({ pitch: Number(e.target.value) })} />
    </label>
    <label className="space-y-1 text-xs text-zinc-400">Âm lượng (0–2)
      <input className={inputClass} type="number" min={0} max={2} step={0.05} value={value.volume} onChange={e => update({ volume: Number(e.target.value) })} />
    </label>
    <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">Chỉ dẫn cách đọc
      <textarea className={inputClass} rows={2} value={value.instructions} onChange={e => update({ instructions: e.target.value })} placeholder="Đọc rõ, ngắt nhịp tự nhiên; hạ giọng ở đoạn hồi hộp…" />
    </label>
    <p className="text-xs leading-relaxed text-zinc-500 sm:col-span-2">
      {value.backend === "local" ? "Edge điều chỉnh cảm xúc qua tốc độ, cao độ và âm lượng. VieNeu/SAPI có thể hỗ trợ ít tham số hơn."
        : value.backend === "custom" ? "App gửi chỉ dẫn và cảm xúc tới proxy. Khả năng biểu cảm còn phụ thuộc model và việc proxy chuyển tiếp chỉ dẫn."
        : value.backend === "open_ai" ? "gpt-4o-mini-tts nhận chỉ dẫn cảm xúc. tts-1/tts-1-hd chỉ hỗ trợ giọng và tốc độ."
        : "Gemini nhận chỉ dẫn cảm xúc theo từng đoạn. Tốc độ, cao độ và âm lượng được xử lý bằng FFmpeg."}
    </p>
  </fieldset>;
}
