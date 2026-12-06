import { useEffect, useState } from "react";
import { isTauriRuntime, tauriApi, type AudioMode, type Series } from "../lib/tauriApi";
import { defaultAutomationSettings } from "../lib/automation";
import { defaultProjectSettings, defaultShortsSettings, defaultVideoCard, inputClass, buttonClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";
import { CharactersEditor } from "./CharactersEditor";
import { TtsSettingsFields } from "./TtsSettingsFields";
import { AutomationSettingsFields } from "./AutomationSettingsFields";
import { LanguageStyleFields } from "./LanguageStyleFields";
import { ShortsSettingsFields } from "./ShortsSettingsFields";
import { TriggerSettings } from "./TriggerSettings";
import { VideoCardFields } from "./VideoCardFields";

const tabs = [{ id: "context", label: "Ngữ cảnh" }, { id: "characters", label: "Nhân vật" },
  { id: "style", label: "Phong cách AI" }, { id: "voice", label: "Giọng đọc" },
  { id: "intro_outro", label: "Mở đầu & Kết thúc" }, { id: "shorts", label: "Video Short" },
  { id: "automation", label: "Tự động" }] as const;

export function ProjectSettingsView() {
  const { seriesList, selectedSeriesId, setSeriesList, setActiveTab } = useAppStore();
  const current = seriesList.find(s => s.id === selectedSeriesId);
  const [draft, setDraft] = useState<Series | null>(null);
  const [tab, setTab] = useState<(typeof tabs)[number]["id"]>("context");
  const [saving, setSaving] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    setDraft(current ? {
      ...current,
      project_settings: {
        ...defaultProjectSettings(),
        ...current.project_settings,
        automation: {
          ...defaultAutomationSettings(),
          ...current.project_settings?.automation,
        },
        intro: { ...defaultVideoCard(), ...current.project_settings?.intro },
        outro: { ...defaultVideoCard(), ...current.project_settings?.outro },
        shorts: {
          ...defaultShortsSettings(),
          ...current.project_settings?.shorts,
          intro: { ...defaultVideoCard(), ...current.project_settings?.shorts?.intro },
          outro: { ...defaultVideoCard(), ...current.project_settings?.shorts?.outro },
        },
      },
    } : null);
  }, [current]);
  useEffect(() => { setNotice(null); }, [selectedSeriesId]);
  const update = (patch: Partial<Series>) => setDraft(d => d ? { ...d, ...patch } : d);
  const settings = draft?.project_settings;
  const updateSettings = (patch: Partial<NonNullable<typeof settings>>) => setDraft(d => d ? { ...d, project_settings: { ...d.project_settings, ...patch } } : d);
  const save = async (next = false) => {
    if (!draft) return;
    if (!isTauriRuntime()) { setNotice("Mở ứng dụng desktop để lưu cài đặt dự án."); return; }
    setSaving(true);
    try {
      const saved = await tauriApi.saveProjectSettings({ seriesId: draft.id, name: draft.name,
        sourceLang: draft.source_lang, readingDir: draft.reading_dir, stylePrompt: draft.style_prompt,
        audioMode: draft.audio_mode, settings: draft.project_settings });
      useAppStore.getState().clearTtsDraft(saved.id);
      setSeriesList(useAppStore.getState().seriesList.map(s => s.id === saved.id ? saved : s));
      setNotice("Đã lưu cài đặt. Khi đổi chế độ, tạo lại kịch bản ở Bước 7 để áp dụng; bản dịch được giữ lại.");
      if (next) setActiveTab("import");
    } catch (err) { setNotice(`Lỗi lưu cài đặt: ${String(err)}`); }
    finally { setSaving(false); }
  };
  return <div className="mx-auto max-w-5xl space-y-4">
    {!draft || !settings ? <p className="rounded-xl border border-zinc-800 p-6 text-sm text-zinc-400">Tạo hoặc chọn bộ truyện ở Thư viện để cài đặt.</p> : <>
      {notice && <p role="status" className="rounded-lg bg-indigo-500/10 p-3 text-sm text-indigo-200">{notice}</p>}
      <fieldset disabled={saving} className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5 disabled:opacity-50">
        <div className="grid gap-4 sm:grid-cols-3">
          <label className="space-y-1 text-xs text-zinc-400">Tên bộ truyện<input className={inputClass} value={draft.name} onChange={e => update({ name: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Ngôn ngữ gốc<select className={inputClass} value={draft.source_lang} onChange={e => update({ source_lang: e.target.value })}>
            <option value="auto">Tự nhận diện</option><option value="ja">Tiếng Nhật</option><option value="ko">Tiếng Hàn</option><option value="zh">Tiếng Trung</option><option value="en">Tiếng Anh</option><option value="vi">Tiếng Việt</option>
          </select></label>
          <label className="space-y-1 text-xs text-zinc-400">Chiều đọc<select className={inputClass} value={draft.reading_dir} onChange={e => update({ reading_dir: e.target.value as Series["reading_dir"] })}>
            <option value="rtl">Phải → Trái</option><option value="ltr">Trái → Phải</option><option value="vertical">Dọc (webtoon)</option>
          </select></label>
        </div>
        <div className="space-y-2">
          <h3 className="text-sm font-medium">Chế độ audio mặc định</h3>
          <div className="grid gap-3 sm:grid-cols-2">
            {([{ mode: "narration", title: "Kể chuyện (review)", text: "Một người kể, AI viết lời dẫn và thay đổi cảm xúc theo đoạn." },
              { mode: "dubbing", title: "Lồng tiếng", text: "Đọc đúng từng câu dịch; dùng giọng nhân vật khi đã gán." }] as const).map(item => <label key={item.mode} className={`flex cursor-pointer gap-3 rounded-lg border p-3 ${draft.audio_mode === item.mode ? "border-indigo-500 bg-indigo-500/10" : "border-zinc-700"}`}>
              <input type="radio" name="audio-mode" value={item.mode} checked={draft.audio_mode === item.mode} onChange={() => update({ audio_mode: item.mode as AudioMode })} />
              <span><span className="block text-sm">{item.title}</span><span className="mt-1 block text-xs text-zinc-400">{item.text}</span></span>
            </label>)}
          </div>
          <p className="text-xs text-zinc-500">Từng chương có thể chọn khác. Kịch bản hiện tại chỉ được thay thế sau khi bạn xác nhận tạo lại ở Bước 7.</p>
        </div>
      </fieldset>
      <div className="flex gap-1 rounded-lg bg-zinc-900 p-1" role="tablist" aria-label="Cài đặt dự án">
        {tabs.map(item => <button role="tab" aria-selected={tab === item.id} key={item.id} className={`rounded-md px-4 py-2 text-sm ${tab === item.id ? "bg-indigo-600 text-white" : "text-zinc-400 hover:text-white"}`} onClick={() => setTab(item.id)}>{item.label}</button>)}
      </div>
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        {tab === "characters" ? <CharactersEditor key={draft.id} seriesId={draft.id} tts={settings.tts} /> : <fieldset disabled={saving} className="space-y-4 disabled:opacity-50">
          {tab === "context" && <>
            <label className="block space-y-1 text-xs text-zinc-400">Tên tiếng Anh (tiêu đề trên thumbnail)<input className={inputClass} maxLength={120} placeholder="Ví dụ: Magic Emperor — để trống sẽ dùng tên bộ truyện" value={settings.english_title ?? ""} onChange={e => updateSettings({ english_title: e.target.value })} /></label>
            <label className="block space-y-1 text-xs text-zinc-400">Thể loại<input className={inputClass} placeholder="Tu tiên, học đường, kinh dị…" value={settings.genre} onChange={e => updateSettings({ genre: e.target.value })} /></label>
            <label className="block space-y-1 text-xs text-zinc-400">Bối cảnh<textarea className={inputClass} rows={3} placeholder="Thời đại, thế giới, quy tắc sức mạnh…" value={settings.setting} onChange={e => updateSettings({ setting: e.target.value })} /></label>
            <label className="block space-y-1 text-xs text-zinc-400">Tóm tắt cốt truyện<textarea className={inputClass} rows={5} value={settings.plot_summary} onChange={e => updateSettings({ plot_summary: e.target.value })} /></label>
          </>}
          {tab === "style" && <>
            <div className="grid gap-4 sm:grid-cols-2">
              <label className="space-y-1 text-xs text-zinc-400">Phong cách<select className={inputClass} value={settings.style_preset} onChange={e => updateSettings({ style_preset: e.target.value })}>
                <option value="dramatic">Kịch tính</option><option value="witty">Cà khịa</option><option value="historical">Cổ trang</option><option value="romantic">Tình cảm</option>
              </select></label>
              <label className="space-y-1 text-xs text-zinc-400">Cách dùng từ<select className={inputClass} value={settings.word_choice} onChange={e => updateSettings({ word_choice: e.target.value })}>
                <option value="balanced">Cân bằng</option><option value="sino_vietnamese">Ưu tiên Hán Việt</option><option value="plain_vietnamese">Ưu tiên thuần Việt</option>
              </select></label>
            </div>
            <label className="block text-sm text-zinc-300">Mức cảm xúc: {settings.emotion_level}/5<input aria-label="Mức cảm xúc" className="mt-2 block w-full accent-indigo-500" type="range" min={1} max={5} value={settings.emotion_level} onChange={e => updateSettings({ emotion_level: Number(e.target.value) })} /></label>
            <label className="flex items-center gap-2 text-sm text-zinc-300"><input type="checkbox" checked={settings.allow_slang} onChange={e => updateSettings({ allow_slang: e.target.checked })} />Cho phép từ lóng khi phù hợp</label>
            <label className="block space-y-1 text-xs text-zinc-400">Ghi chú phong cách (style_prompt)<textarea className={inputClass} rows={4} value={draft.style_prompt} onChange={e => update({ style_prompt: e.target.value })} placeholder="Quy tắc riêng về giọng văn, thái độ, nhịp kể…" /></label>
            <label className="block space-y-1 text-xs text-zinc-400">Vài câu mẫu bạn thích<textarea className={inputClass} rows={4} value={settings.sample_lines} onChange={e => updateSettings({ sample_lines: e.target.value })} /></label>
            <LanguageStyleFields value={settings.language} onChange={language => updateSettings({ language })} />
          </>}
          {tab === "intro_outro" && <>
            <p className="text-xs text-zinc-400">
              Cấu hình mặc định tự động áp dụng khi dựng timeline (Bước 9 hoặc Tiến trình tự động). Bạn vẫn có thể chỉnh riêng cho từng chương ở Bước 9.
            </p>
            <VideoCardFields
              title="Mở đầu video (Intro)"
              subtitle="Phát trước khi vào nội dung truyện: câu chào mừng kèm ảnh minh họa (hoặc dùng khung truyện đầu tiên nếu không chọn ảnh)."
              placeholder="Ví dụ: {series} — Chapter {chapter}"
              value={settings.intro ?? defaultVideoCard()}
              onChange={intro => updateSettings({ intro })}
            />
            <VideoCardFields
              title="Kết thúc video (Outro)"
              subtitle="Phát sau khi hết truyện: lời cảm ơn / kêu gọi đăng ký kênh kèm ảnh kết thúc."
              placeholder="Ví dụ: Thanks for watching! Like and subscribe for more!"
              value={settings.outro ?? defaultVideoCard()}
              onChange={outro => updateSettings({ outro })}
            />
          </>}
          {tab === "shorts" && (
            <ShortsSettingsFields
              showAutoGenerate
              value={settings.shorts ?? defaultShortsSettings()}
              onChange={(shorts) => updateSettings({ shorts })}
            />
          )}
          {tab === "automation" && <AutomationSettingsFields value={settings.automation} seriesName={draft.name} onChange={automation => updateSettings({ automation })} />}
          {tab === "voice" && <>
            <TtsSettingsFields value={settings.tts} onChange={tts => updateSettings({ tts })} />
            <div className="space-y-2 border-t border-zinc-800 pt-4">
              <h3 className="text-sm font-medium">Từ điển phát âm</h3><p className="text-xs text-zinc-500">Chỉ thay trong chữ gửi cho TTS; tên trong kịch bản và phụ đề vẫn giữ nguyên.</p>
              {settings.pronunciations.map((p, i) => <div key={i} className="grid grid-cols-[1fr_1fr_auto] gap-2">
                <input aria-label="Từ viết" placeholder="Sung Jin-Woo" className={inputClass} value={p.written} onChange={e => updateSettings({ pronunciations: settings.pronunciations.map((r, idx) => idx === i ? { ...r, written: e.target.value } : r) })} />
                <input aria-label="Cách đọc" placeholder="Xung Chin U" className={inputClass} value={p.spoken} onChange={e => updateSettings({ pronunciations: settings.pronunciations.map((r, idx) => idx === i ? { ...r, spoken: e.target.value } : r) })} />
                <button aria-label="Xóa cách đọc" onClick={() => updateSettings({ pronunciations: settings.pronunciations.filter((_, idx) => idx !== i) })}>×</button>
              </div>)}
              <button className="text-sm text-indigo-300" onClick={() => updateSettings({ pronunciations: [...settings.pronunciations, { written: "", spoken: "" }] })}>+ Thêm cách đọc</button>
            </div>
          </>}
        </fieldset>}
      </section>
      {tab === "automation" && <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <TriggerSettings key={draft.id} seriesId={draft.id} />
      </section>}
      <div className="flex justify-end gap-3">
        <button className={buttonClass} disabled={saving || !draft.name.trim()} onClick={() => save()}>{saving ? "Đang lưu…" : "Lưu cài đặt dự án"}</button>
        <button className="rounded-md border border-zinc-700 px-3 py-2 text-sm disabled:opacity-40" disabled={saving || !draft.name.trim()} onClick={() => save(true)}>Lưu & nhập chương →</button>
      </div>
    </>}
  </div>;
}
