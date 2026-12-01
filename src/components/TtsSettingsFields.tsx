import { useEffect, useRef, useState } from "react";
import { isTauriRuntime, tauriApi, type LocalVoiceCatalog, type TtsBackend, type TtsConfig } from "../lib/tauriApi";
import { backendDefaults, inputClass, isVieNeuVoice, voiceLabel } from "../lib/projectSettings";

export function TtsSettingsFields({ value, onChange, disabled = false, onAvailabilityChange }: {
  value: TtsConfig; onChange: (value: TtsConfig) => void; disabled?: boolean;
  onAvailabilityChange?: (available: boolean) => void;
}) {
  const update = (patch: Partial<TtsConfig>) => onChange({ ...value, ...patch });
  const engine = value.backend === "local" ? (isVieNeuVoice(value.voice) ? "vieneu" : "edge") : value.backend;
  const [catalog, setCatalog] = useState<LocalVoiceCatalog | null>(null);
  const [loading, setLoading] = useState(false);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const latest = useRef({ value, onChange });
  latest.current = { value, onChange };
  useEffect(() => {
    let active = true;
    setCatalog(null); setCatalogError(null); setLoading(false);
    if (engine !== "vieneu") return;
    if (!isTauriRuntime()) { setCatalogError("Mở app desktop để đọc kho giọng VieNeu đã cài."); return; }
    setLoading(true);
    tauriApi.listLocalTtsVoices("vieneu").then(result => {
      if (!active) return;
      setCatalog(result);
      if (result.installed && result.voices.length > 0 && latest.current.value.voice === "vieneu") {
        latest.current.onChange({ ...latest.current.value, voice: result.default_voice });
      }
    }).catch(err => { if (active) setCatalogError(String(err)); }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [engine, reload]);
  const localVoices = engine === "vieneu" ? catalog?.voices ?? [] : [
    { id: "vi-VN-NamMinhNeural", name: "Nam Minh", description: "Nam · Edge miễn phí" },
    { id: "vi-VN-HoaiMyNeural", name: "Hoài My", description: "Nữ · Edge miễn phí" },
  ];
  useEffect(() => {
    onAvailabilityChange?.(engine !== "vieneu" || (!!catalog?.installed && catalog.voices.length > 0 && !loading));
  }, [engine, catalog, loading, onAvailabilityChange]);
  return <fieldset disabled={disabled} className="grid gap-4 sm:grid-cols-2 disabled:opacity-50">
    <label className="space-y-1 text-xs text-zinc-400">Engine
      <select aria-label="Engine giọng đọc" className={inputClass} value={engine} onChange={e => {
        const choice = e.target.value;
        update(choice === "vieneu" ? { ...backendDefaults("local"), voice: "vieneu" } : backendDefaults(choice === "edge" ? "local" : choice as TtsBackend));
      }}>
        <option value="edge">Edge TTS · Miễn phí (Nam Minh / Hoài My)</option>
        <option value="vieneu">VieNeu-TTS · Kho giọng local</option>
        <option value="gemini">Gemini TTS</option>
        <option value="open_ai">OpenAI TTS</option><option value="custom">Custom Proxy (OpenAI-compatible)</option>
      </select>
    </label>
    <label className="space-y-1 text-xs text-zinc-400">Giọng mặc định
      {value.backend === "local" ? <select aria-label="Giọng mặc định" className={inputClass} value={value.voice} disabled={engine === "vieneu" && (loading || !catalog?.installed || localVoices.length === 0)} onChange={e => update({ voice: e.target.value })}>
        {!localVoices.some(v => v.id === value.voice) && <option value={value.voice}>{loading ? "Đang đọc kho giọng…" : value.voice === "vieneu" ? "Chưa có giọng VieNeu khả dụng" : `${voiceLabel(value.voice)} (đã lưu)`}</option>}
        {localVoices.map(v => <option key={v.id} value={v.id}>{v.name}{v.description ? ` — ${v.description}` : ""}</option>)}
      </select> : <input aria-label="Giọng mặc định" className={inputClass} value={value.voice} list={`voices-${value.backend}`} onChange={e => update({ voice: e.target.value })} />}
      {value.backend !== "local" && <datalist id={`voices-${value.backend}`}>
        {(value.backend === "gemini" ? ["Kore", "Puck", "Charon", "Aoede", "Fenrir"] : ["alloy", "coral", "onyx", "nova", "marin", "cedar"]).map(v => <option key={v} value={v} />)}
      </datalist>}
    </label>
    {engine === "vieneu" && <div className="space-y-2 text-xs sm:col-span-2">
      {catalog?.installed && catalog.voices.length > 0 && <p role="status" className="text-emerald-300">VieNeu {catalog.version ?? ""} · {catalog.voices.length} giọng từ bản SDK đang cài.</p>}
      {(catalogError || catalog?.message) && <p role="status" className="text-amber-300">{catalogError || catalog?.message}</p>}
      <button type="button" disabled={loading} onClick={() => setReload(n => n + 1)} className="rounded border border-zinc-700 px-2 py-1 text-indigo-300 disabled:opacity-40">{loading ? "Đang đọc kho giọng…" : "Tải lại danh sách giọng"}</button>
    </div>}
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
      {value.backend === "local" ? (engine === "vieneu" ? "VieNeu-TTS giữ nguyên 1 chất giọng ổn định theo tốc độ, cao độ và âm lượng đã chọn (không bẻ giọng theo cảm xúc để tránh rè/méo tiếng). Model được tải ở lần tạo audio đầu tiên."
        : "Nam Minh và Hoài My dùng Edge TTS miễn phí, cần Internet và không cần API key. Nếu Edge lỗi, app sẽ báo lỗi và giữ đúng lựa chọn giọng của bạn.")
        : value.backend === "custom" ? "App gửi chỉ dẫn và cảm xúc tới proxy. Khả năng biểu cảm còn phụ thuộc model và việc proxy chuyển tiếp chỉ dẫn."
        : value.backend === "open_ai" ? "gpt-4o-mini-tts nhận chỉ dẫn cảm xúc. tts-1/tts-1-hd chỉ hỗ trợ giọng và tốc độ."
        : "Gemini nhận chỉ dẫn cảm xúc theo từng đoạn. Tốc độ, cao độ và âm lượng được xử lý bằng FFmpeg."}
    </p>
  </fieldset>;
}
