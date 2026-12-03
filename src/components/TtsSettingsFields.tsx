import { useEffect, useRef, useState } from "react";
import { Loader2, Volume2 } from "lucide-react";
import { isTauriRuntime, tauriApi, toAssetUrl, type LocalVoiceCatalog, type TtsBackend, type TtsConfig } from "../lib/tauriApi";
import { backendDefaults, DEFAULT_VOICE_PREVIEW_SAMPLE, inputClass, isVieNeuVoice, secondaryButtonClass, voiceLabel } from "../lib/projectSettings";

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
  const [sampleText, setSampleText] = useState(DEFAULT_VOICE_PREVIEW_SAMPLE);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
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
    { id: "en-US-AndrewMultilingualNeural", name: "Andrew Multilingual", description: "Nam US · Trầm ấm, kể chuyện hay" },
    { id: "en-US-ChristopherNeural", name: "Christopher", description: "Nam US · Sâu lắng, kịch tính" },
    { id: "en-US-GuyNeural", name: "Guy", description: "Nam US · Tự nhiên, review hay" },
    { id: "en-US-BrianMultilingualNeural", name: "Brian Multilingual", description: "Nam US · Rõ ràng, điềm tĩnh" },
    { id: "en-US-EricNeural", name: "Eric", description: "Nam US · Năng động, gãy gọn" },
    { id: "en-US-SteffanNeural", name: "Steffan", description: "Nam US · Trưởng thành, sắc nét" },
    { id: "en-US-JennyNeural", name: "Jenny", description: "Nữ US · Thân thiện, rõ chữ" },
    { id: "en-US-AriaNeural", name: "Aria", description: "Nữ US · Biểu cảm cao" },
    { id: "en-US-EmmaMultilingualNeural", name: "Emma Multilingual", description: "Nữ US · Tự nhiên, mượt mà" },
    { id: "en-US-AvaMultilingualNeural", name: "Ava Multilingual", description: "Nữ US · Ấm áp, cuốn hút" },
    { id: "en-GB-RyanNeural", name: "Ryan", description: "Nam UK · Giọng Anh lịch lãm" },
    { id: "en-GB-SoniaNeural", name: "Sonia", description: "Nữ UK · Giọng Anh sang trọng" },
    { id: "en-AU-WilliamNeural", name: "William", description: "Nam AU · Giọng Úc khỏe khoắn" },
  ];
  useEffect(() => {
    onAvailabilityChange?.(engine !== "vieneu" || (!!catalog?.installed && catalog.voices.length > 0 && !loading));
  }, [engine, catalog, loading, onAvailabilityChange]);
  const previewUnavailable = !isTauriRuntime() || (engine === "vieneu" && (!catalog?.installed || localVoices.length === 0 || loading));
  const handlePreviewVoice = async () => {
    if (!isTauriRuntime()) {
      setPreviewError("Mở app desktop để nghe thử giọng đọc.");
      return;
    }
    setPreviewBusy(true);
    setPreviewError(null);
    try {
      const wavPath = await tauriApi.previewTtsVoice(value, sampleText);
      setPreviewUrl(`${toAssetUrl(wavPath)}?v=${Date.now()}`);
    } catch (err) {
      setPreviewError(`Lỗi nghe thử giọng: ${String(err)}`);
    } finally {
      setPreviewBusy(false);
    }
  };
  return <fieldset disabled={disabled} className="grid gap-4 sm:grid-cols-2 disabled:opacity-50">
    <label className="space-y-1 text-xs text-zinc-400">Engine
      <select aria-label="Engine giọng đọc" className={inputClass} value={engine} onChange={e => {
        const choice = e.target.value;
        update(choice === "vieneu" ? { ...backendDefaults("local"), voice: "vieneu" } : backendDefaults(choice === "edge" ? "local" : choice as TtsBackend));
      }}>
        <option value="edge">Edge TTS · Miễn phí (US / UK / AU)</option>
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
        {(value.backend === "gemini" ? ["Kore", "Puck", "Charon", "Aoede", "Fenrir", "Orus", "Zephyr"] : ["alloy", "ash", "coral", "echo", "onyx", "nova", "sage", "shimmer", "marin", "cedar"]).map(v => <option key={v} value={v} />)}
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
      <textarea className={inputClass} rows={2} value={value.instructions} onChange={e => update({ instructions: e.target.value })} placeholder="Read clearly with punchy recap pacing; drop your tone on suspenseful twists…" />
    </label>
    <div className="space-y-2 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 sm:col-span-2">
      <label className="block space-y-1 text-xs text-zinc-400">
        <span>Câu mẫu nghe thử (có thể nhập tên nhân vật để kiểm tra phát âm)</span>
        <input className={inputClass} value={sampleText} onChange={e => setSampleText(e.target.value)} placeholder={DEFAULT_VOICE_PREVIEW_SAMPLE} />
      </label>
      <div className="flex flex-wrap items-center gap-3">
        <button type="button" disabled={disabled || previewBusy || previewUnavailable} onClick={handlePreviewVoice} className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`}>
          {previewBusy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Volume2 className="h-3.5 w-3.5" />}
          {previewBusy ? "Đang tổng hợp…" : "Nghe thử giọng"}
        </button>
        {previewError && <span role="status" className="text-xs text-red-300">{previewError}</span>}
      </div>
      {previewUrl && <audio key={previewUrl} controls autoPlay src={previewUrl} className="h-9 w-full" />}
    </div>
    <p className="text-xs leading-relaxed text-zinc-500 sm:col-span-2">
      {value.backend === "local" ? (engine === "vieneu" ? "VieNeu-TTS giữ nguyên 1 chất giọng ổn định theo tốc độ, cao độ và âm lượng đã chọn (không bẻ giọng theo cảm xúc để tránh rè/méo tiếng). Model được tải ở lần tạo audio đầu tiên."
        : "Các giọng Edge TTS (US/UK/AU) miễn phí, cần Internet và không cần API key. Nếu Edge lỗi, app sẽ báo lỗi và giữ đúng lựa chọn giọng của bạn.")
        : value.backend === "custom" ? "App gửi chỉ dẫn và cảm xúc tới proxy. Khả năng biểu cảm còn phụ thuộc model và việc proxy chuyển tiếp chỉ dẫn."
        : value.backend === "open_ai" ? "gpt-4o-mini-tts nhận chỉ dẫn cảm xúc. tts-1/tts-1-hd chỉ hỗ trợ giọng và tốc độ."
        : "Gemini nhận chỉ dẫn cảm xúc theo từng đoạn. Tốc độ, cao độ và âm lượng được xử lý bằng FFmpeg."}
    </p>
  </fieldset>;
}
