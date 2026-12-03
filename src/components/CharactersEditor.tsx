import { useEffect, useState } from "react";
import { Loader2, Volume2 } from "lucide-react";
import { isTauriRuntime, tauriApi, toAssetUrl, type CharacterProfile, type CharacterRecord, type TtsConfig } from "../lib/tauriApi";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, defaultCharacterProfile, defaultTtsConfig, DEFAULT_VOICE_PREVIEW_SAMPLE, inputClass, secondaryButtonClass } from "../lib/projectSettings";

export function CharactersEditor({ seriesId, tts = defaultTtsConfig, onChanged }: { seriesId: string; tts?: TtsConfig; onChanged?: () => void }) {
  const [characters, setCharacters] = useState<CharacterRecord[]>([]);
  const [editing, setEditing] = useState<CharacterRecord | null>(null);
  const [name, setName] = useState("");
  const [aliases, setAliases] = useState("");
  const [description, setDescription] = useState("");
  const [profile, setProfile] = useState<CharacterProfile>(defaultCharacterProfile);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const reset = () => { setEditing(null); setName(""); setAliases(""); setDescription(""); setProfile(defaultCharacterProfile()); setPreviewUrl(null); setPreviewError(null); };
  useEffect(() => {
    let active = true;
    reset(); setCharacters([]); setNotice(null);
    if (isTauriRuntime()) tauriApi.listCharacters(seriesId).then(list => { if (active) setCharacters(list); }).catch(err => { if (active) setNotice(String(err)); });
    return () => { active = false; };
  }, [seriesId]);
  const edit = (c: CharacterRecord) => {
    setEditing(c); setName(c.name); setAliases(c.aliases.join(", ")); setDescription(c.description);
    setProfile({ ...defaultCharacterProfile(), ...c.profile });
  };
  const update = (patch: Partial<CharacterProfile>) => setProfile(prev => ({ ...prev, ...patch }));
  const save = async () => {
    if (!isTauriRuntime()) { setNotice("Mở ứng dụng desktop để lưu nhân vật."); return; }
    setBusy(true);
    try {
      await tauriApi.upsertCharacter({ id: editing?.id ?? null, seriesId, name: name.trim(),
        aliases: aliases.split(",").map(a => a.trim()).filter(Boolean), description,
        refPanelIds: editing?.ref_panel_ids ?? [], profile });
      setCharacters(await tauriApi.listCharacters(seriesId)); reset(); setNotice("Đã lưu nhân vật.");
      onChanged?.();
    } catch (err) { setNotice(`Lỗi lưu nhân vật: ${String(err)}`); }
    finally { setBusy(false); }
  };
  const remove = async (c: CharacterRecord) => {
    if (!await confirmDialog({ title: "Xóa nhân vật", message: `Xóa nhân vật “${c.name}”? Các câu đã gán sẽ dùng giọng mặc định.`, confirmLabel: "Xóa nhân vật", danger: true })) return;
    setBusy(true);
    try { await tauriApi.deleteCharacter(c.id); setCharacters(await tauriApi.listCharacters(seriesId)); if (editing?.id === c.id) reset(); onChanged?.(); }
    catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };
  return <div className="space-y-4">
    {notice && <p role="status" className="text-sm text-indigo-300">{notice}</p>}
    <div className="grid gap-4 lg:grid-cols-[240px_1fr]">
      <div className="space-y-2">
        <button disabled={busy} className={buttonClass} onClick={reset}>+ Thêm nhân vật</button>
        {characters.length === 0 && <p className="text-xs text-zinc-500">Thêm hồ sơ để AI giữ tên, xưng hô và kiểu nói nhất quán.</p>}
        {characters.map(c => <div key={c.id} className={`flex items-center gap-2 rounded-lg border p-2 ${editing?.id === c.id ? "border-indigo-500 bg-indigo-500/10" : "border-zinc-800"}`}>
          <button disabled={busy} onClick={() => edit(c)} className="min-w-0 flex-1 text-left text-sm"><span className="block truncate">{c.profile.vietnamese_name || c.name}</span><span className="text-xs text-zinc-500">{c.name}</span></button>
          <button disabled={busy} aria-label={`Xóa ${c.name}`} className="text-xs text-red-400" onClick={() => remove(c)}>Xóa</button>
        </div>)}
      </div>
      <fieldset disabled={busy} className="space-y-4 rounded-lg border border-zinc-800 p-4 disabled:opacity-50">
        <h3 className="font-medium">{editing ? "Sửa nhân vật" : "Nhân vật mới"}</h3>
        <div className="grid gap-3 sm:grid-cols-2">
          <label className="space-y-1 text-xs text-zinc-400">Tên gốc<input className={inputClass} value={name} onChange={e => setName(e.target.value)} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Tên Việt<input className={inputClass} value={profile.vietnamese_name} onChange={e => update({ vietnamese_name: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Cách đọc (chỉ dùng cho TTS)<input className={inputClass} placeholder="Sung Jin-Woo → Xung Chin U" value={profile.pronunciation} onChange={e => update({ pronunciation: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Bí danh (cách nhau bằng dấu phẩy)<input className={inputClass} value={aliases} onChange={e => setAliases(e.target.value)} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Giới tính<input className={inputClass} value={profile.gender} onChange={e => update({ gender: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Tuổi<input className={inputClass} value={profile.age} onChange={e => update({ age: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Tính cách<textarea className={inputClass} value={profile.personality} onChange={e => update({ personality: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400">Kiểu nói<textarea className={inputClass} placeholder="Ít lời, lạnh lùng; không dùng tiếng lóng…" value={profile.speech_style} onChange={e => update({ speech_style: e.target.value })} /></label>
          <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">Mô tả / nhận diện<textarea className={inputClass} value={description} onChange={e => setDescription(e.target.value)} /></label>
        </div>
        <div className="space-y-2">
          <h4 className="text-sm text-zinc-300">Xưng hô theo cặp (chiều nhân vật này → người kia)</h4>
          {profile.pronouns.map((pair, i) => <div key={i} className="grid grid-cols-[2fr_1fr_1fr_auto] gap-2">
            <select aria-label="Nói với nhân vật" className={inputClass} value={pair.target_id} onChange={e => update({ pronouns: profile.pronouns.map((p, idx) => idx === i ? { ...p, target_id: e.target.value } : p) })}>
              <option value="">Nói với…</option>{characters.filter(c => c.id !== editing?.id).map(c => <option key={c.id} value={c.id}>{c.profile.vietnamese_name || c.name}</option>)}
            </select>
            <input aria-label="Tự xưng" className={inputClass} placeholder="ta" value={pair.self_pronoun} onChange={e => update({ pronouns: profile.pronouns.map((p, idx) => idx === i ? { ...p, self_pronoun: e.target.value } : p) })} />
            <input aria-label="Gọi đối phương" className={inputClass} placeholder="ngươi" value={pair.other_pronoun} onChange={e => update({ pronouns: profile.pronouns.map((p, idx) => idx === i ? { ...p, other_pronoun: e.target.value } : p) })} />
            <button aria-label="Xóa cặp xưng hô" onClick={() => update({ pronouns: profile.pronouns.filter((_, idx) => idx !== i) })}>×</button>
          </div>)}
          <button className="text-xs text-indigo-300" onClick={() => update({ pronouns: [...profile.pronouns, { target_id: "", self_pronoun: "", other_pronoun: "" }] })}>+ Thêm cặp xưng hô</button>
        </div>
        <label className="flex items-center gap-2 text-sm text-zinc-300"><input type="checkbox" checked={!!profile.voice} onChange={e => update({ voice: e.target.checked ? { backend: tts.backend, voice: tts.voice, speed: tts.speed, pitch: tts.pitch } : null })} />Giọng riêng khi lồng tiếng</label>
        {profile.voice && <div className="space-y-2">
          <div className="grid gap-3 sm:grid-cols-3">
            <label className="space-y-1 text-xs text-zinc-400">Giọng ({tts.backend})<input className={inputClass} value={profile.voice.voice} onChange={e => update({ voice: { ...profile.voice!, backend: tts.backend, voice: e.target.value } })} /></label>
            <label className="space-y-1 text-xs text-zinc-400">Tốc độ<input type="number" min={tts.backend === "local" ? 0.5 : 0.25} max={tts.backend === "local" ? 2 : 4} step={0.05} className={inputClass} value={profile.voice.speed} onChange={e => update({ voice: { ...profile.voice!, speed: Number(e.target.value) } })} /></label>
            <label className="space-y-1 text-xs text-zinc-400">Cao độ<input type="number" min={-12} max={12} step={0.5} className={inputClass} value={profile.voice.pitch} onChange={e => update({ voice: { ...profile.voice!, pitch: Number(e.target.value) } })} /></label>
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <button type="button" disabled={previewBusy || !isTauriRuntime()} onClick={async () => {
              if (!profile.voice) return;
              setPreviewBusy(true);
              setPreviewError(null);
              try {
                const merged: TtsConfig = { ...tts, voice: profile.voice.voice || tts.voice, speed: profile.voice.speed, pitch: profile.voice.pitch };
                const wavPath = await tauriApi.previewTtsVoice(merged, DEFAULT_VOICE_PREVIEW_SAMPLE);
                setPreviewUrl(`${toAssetUrl(wavPath)}?v=${Date.now()}`);
              } catch (err) {
                setPreviewError(`Lỗi nghe thử giọng: ${String(err)}`);
              } finally {
                setPreviewBusy(false);
              }
            }} className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`}>
              {previewBusy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Volume2 className="h-3.5 w-3.5" />}
              {previewBusy ? "Đang tổng hợp…" : "Nghe thử"}
            </button>
            {previewError && <span role="status" className="text-xs text-red-300">{previewError}</span>}
          </div>
          {previewUrl && <audio key={previewUrl} controls autoPlay src={previewUrl} className="h-9 w-full" />}
        </div>}
        {profile.voice?.backend && profile.voice.backend !== tts.backend && <p className="text-xs text-amber-300">Giọng riêng đang thuộc engine {profile.voice.backend}. Nhập giọng của engine hiện tại để dùng; trong lúc đó app dùng giọng mặc định.</p>}
        <p className="text-xs text-zinc-500">Giọng riêng dùng cùng engine của bộ truyện. Chưa gán giọng hoặc chưa xác định người nói sẽ dùng giọng mặc định.</p>
        <button className={buttonClass} disabled={!name.trim()} onClick={save}>Lưu nhân vật</button>
      </fieldset>
    </div>
  </div>;
}
