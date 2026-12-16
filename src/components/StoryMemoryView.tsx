import { useEffect, useRef, useState } from "react";
import { BookOpen, Loader2, Plus, RefreshCw, Save, Trash2 } from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import { isTauriRuntime, tauriApi, type Chapter, type CharacterRecord, type MemoryDocument, type Series, type StoryMemoryState } from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { CharactersEditor } from "./CharactersEditor";

const tabs = [
  ["summary", "Mạch truyện"], ["characters", "Nhân vật"], ["relationships", "Quan hệ & Xưng hô"],
  ["glossary", "Thuật ngữ"], ["threads", "Sự kiện & Tuyến còn dở"], ["profiles", "Hồ sơ & Gộp trùng"],
] as const;
type MemoryTab = typeof tabs[number][0];
const emptyDocument = (summary = ""): MemoryDocument => ({ summary, rolling_summary: "", characters: [], relationships: [], glossary: [], events: [], open_threads: [] });
const cardClass = "space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/40 p-4";

export function StoryMemoryView() {
  const series = useAppStore(s => s.seriesList.find(x => x.id === s.selectedSeriesId));
  const chapter = useAppStore(s => s.chapters.find(x => x.id === s.selectedChapterId));
  if (!series) return <p className="text-sm text-zinc-400">Chọn một bộ truyện để xem bộ nhớ.</p>;
  if (!chapter || chapter.series_id !== series.id) return <p className="text-sm text-zinc-400">Chọn hoặc nhập một chương để xem bộ nhớ truyện.</p>;
  return <MemoryWorkspace key={`${series.id}:${chapter.id}`} series={series} chapter={chapter} />;
}

function MemoryWorkspace({ series, chapter }: { series: Series; chapter: Chapter }) {
  const [state, setState] = useState<StoryMemoryState | null>(null);
  const [plot, setPlot] = useState("");
  const [savedPlot, setSavedPlot] = useState("");
  const plotChanged = plot.trim() !== savedPlot;
  const [draft, setDraft] = useState<MemoryDocument>(emptyDocument(chapter.summary));
  const [dirty, setDirty] = useState(false);
  const [tab, setTab] = useState<MemoryTab>("summary");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [profilesVersion, setProfilesVersion] = useState(0);
  const [mergeVersion, setMergeVersion] = useState(0);
  const active = useRef(true);
  const stored = state?.memories.find(m => m.chapter_id === chapter.id);
  const refresh = async () => {
    const [next, chapters, reference] = await Promise.all([
      tauriApi.getStoryMemory(series.id), tauriApi.listChapters(series.id), tauriApi.getNovelPlot(chapter.id),
    ]);
    if (!active.current) return;
    setPlot(reference);
    setSavedPlot(reference);
    setState(next);
    setDraft(next.memories.find(m => m.chapter_id === chapter.id)?.document ?? emptyDocument(chapters.find(c => c.id === chapter.id)?.summary));
    setDirty(false);
    if (useAppStore.getState().selectedSeriesId === series.id) useAppStore.getState().setChapters(chapters);
  };
  useEffect(() => {
    active.current = true;
    if (isTauriRuntime()) refresh().catch(err => { if (active.current) setError(String(err)); });
    return () => { active.current = false; };
    // Each chapter gets its own component; cleanup ignores late responses from the previous chapter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const update = (patch: Partial<MemoryDocument>) => { setDraft(d => ({ ...d, ...patch })); setDirty(true); };
  const discard = async () => (!dirty && !plotChanged) || await confirmDialog({ title: "Bản sửa chưa lưu", message: "Bỏ các thay đổi chưa lưu của bộ nhớ chương này?", confirmLabel: "Bỏ thay đổi" });
  const run = async (work: () => Promise<void>) => {
    setBusy(true); setError(""); setNotice("");
    try { await work(); } catch (err) { if (active.current) setError(String(err)); }
    finally { if (active.current) setBusy(false); }
  };
  const generate = async () => {
    if (!await discard()) return;
    if (stored?.edited && !await confirmDialog({ title: "Tạo lại bộ nhớ", message: "AI sẽ thay bản bộ nhớ bạn đã sửa tay bằng một bản mới từ nội dung chương. Bộ nhớ các chương sau sẽ cần cập nhật.", confirmLabel: "Tạo lại bằng AI" })) return;
    await run(async () => { await tauriApi.generateStoryMemory(chapter.id, true); await refresh(); if (active.current) setNotice("Đã tạo bộ nhớ từ nội dung chương."); });
  };
  const save = async () => {
    if (!state) return;
    const document: MemoryDocument = { ...draft,
      characters: draft.characters.map(c => ({ ...c, name: c.name.trim(), appearance: (c.appearance ?? "").trim(), aliases: c.aliases.map(a => a.trim()).filter(Boolean) })),
      events: draft.events.map(s => s.trim()).filter(Boolean), open_threads: draft.open_threads.map(s => s.trim()).filter(Boolean),
    };
    await run(async () => { await tauriApi.saveStoryMemory(chapter.id, document, state.revision); await refresh(); if (active.current) setNotice("Đã lưu. Bộ nhớ các chương sau được đánh dấu cần cập nhật."); });
  };
  const remove = async () => {
    if (!state || !await confirmDialog({ title: "Xóa bộ nhớ chương", message: `Xóa tóm tắt và các dữ kiện của chương ${chapter.number}? Bản dịch được giữ. Bộ nhớ các chương sau sẽ cần cập nhật.`, confirmLabel: "Xóa bộ nhớ", danger: true })) return;
    await run(async () => { await tauriApi.deleteStoryMemory(chapter.id, state.revision); await refresh(); if (active.current) setNotice("Đã xóa bộ nhớ chương."); });
  };
  const backfill = async () => {
    if (!state || !await discard()) return;
    const order = (number: string) => /^\d+(\.\d+)?$/.test(number.trim()) ? Number(number) : Infinity;
    const chapters = [...useAppStore.getState().chapters].filter(c => c.page_count > 0).sort((a,b) => order(a.number) - order(b.number) || a.number.localeCompare(b.number));
    const first = chapters.findIndex(c => { const m = state.memories.find(m => m.chapter_id === c.id); return !m || m.stale; });
    // An earlier regeneration invalidates later snapshots, including ones previously up to date.
    const candidates = first < 0 ? [] : chapters.slice(first);
    if (!await confirmDialog({ title: "Tạo bù bộ nhớ", message: `Kiểm tra và cập nhật lần lượt ${candidates.length} chương từ chương thiếu đầu tiên trở đi. Mỗi chương cần cập nhật dùng khoảng một lượt AI đọc chữ với model Dịch và ngân sách hiện tại. Bản sửa tay được giữ để bạn tự duyệt.`, confirmLabel: "Tạo bù theo thứ tự" })) return;
    await run(async () => {
      let done = 0; const failures: string[] = [];
      for (const c of candidates) {
        if (!active.current) break;
        setNotice(`Đang tạo bộ nhớ chương ${c.number} (${done + failures.length + 1}/${candidates.length})…`);
        try { await tauriApi.generateStoryMemory(c.id); done++; }
        catch (err) { failures.push(`Chương ${c.number}: ${String(err)}`); }
      }
      if (!active.current) return;
      await refresh(); setNotice(`Đã kiểm tra và cập nhật ${done} chương.`);
      if (failures.length) setError(failures.join("\n"));
    });
  };
  const staleCount = state?.memories.filter(m => m.stale).length ?? 0;
  const approveStale = async () => {
    if (!state || staleCount === 0 || !await discard()) return;
    if (!await confirmDialog({ title: "Duyệt nhanh bộ nhớ cũ", message: `Đánh dấu toàn bộ ${staleCount} chương bộ nhớ đang "Cần cập nhật" thành hợp lệ để AI dùng lại ngay mà không tốn lượt tạo lại?`, confirmLabel: "Duyệt dùng lại ngay" })) return;
    await run(async () => {
      const count = await tauriApi.approveStaleStoryMemories(series.id, state.revision);
      await refresh();
      if (active.current) setNotice(`Đã duyệt dùng lại ${count} chương bộ nhớ.`);
    });
  };
  const missingCount = useAppStore(s => s.chapters.filter(c => c.page_count > 0 && !state?.memories.some(m => m.chapter_id === c.id && !m.stale)).length);
  const ready = isTauriRuntime() && !!state;
  const savePlot = async () => {
    if (!state || dirty || !plotChanged) return;
    await run(async () => {
      await tauriApi.saveNovelPlot(chapter.id, plot, state.revision);
      await refresh();
      if (active.current) setNotice("Đã cập nhật tham khảo. Chạy lại từ bước Hiểu ảnh để áp dụng cho chương này.");
    });
  };
  const names = [...new Set(draft.characters.flatMap(c => [c.name, ...c.aliases]).filter(Boolean))];

  return <div className="space-y-5">
    <div className={cardClass}>
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="space-y-1">
          <h3 className="flex items-center gap-2 font-semibold"><BookOpen className="h-4 w-4 text-indigo-300" />Bộ nhớ đến hết chương {chapter.number}</h3>
          <p className="max-w-3xl text-sm text-zinc-400">AI đọc bản dịch sau khi dịch xong, cho cả kể chuyện và lồng tiếng. Khi làm chương N, Hiểu ảnh, Dịch và Kịch bản chỉ dùng bộ nhớ trước N, cùng dữ kiện liên quan.</p>
          <p className="text-xs text-zinc-500">Dữ kiện bên dưới thuộc chương này. Hồ sơ nhân vật và từ điển bạn nhập tay áp dụng cho cả bộ truyện.</p>
        </div>
        <span className={`rounded-full px-3 py-1 text-xs ${stored?.stale ? "bg-amber-500/15 text-amber-300" : stored ? "bg-emerald-500/15 text-emerald-300" : "bg-zinc-800 text-zinc-400"}`}>
          {stored?.stale ? "Cần cập nhật" : stored?.edited ? "Đã sửa tay" : stored ? "AI đã ghi nhớ" : "Chưa có bộ nhớ"}
        </span>
      </div>
      {stored?.stale && <p className="text-sm text-amber-300">Nội dung chương hoặc bộ nhớ trước đó đã đổi. Bản này tạm không được đưa vào AI. Kiểm tra và lưu lại, hoặc tạo lại bằng AI.</p>}
      {!/^\d+(\.\d+)?$/.test(chapter.number.trim()) && <p className="text-sm text-amber-300">Chương cần có số như 12 hoặc 12.5 để tự lấy bộ nhớ đúng thứ tự. Chương có tên đặc biệt không được dùng làm ngữ cảnh cho chương khác.</p>}
      <div className="flex flex-wrap gap-2">
        <button className={buttonClass} disabled={busy || !ready} onClick={generate}>{busy ? <Loader2 className="mr-1 inline h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="mr-1 inline h-3.5 w-3.5" />}{stored ? "Tạo lại chương này" : "Tạo bộ nhớ chương này"}</button>
        <button className={secondaryButtonClass} disabled={busy || !ready || missingCount === 0} onClick={backfill}>Tạo bù chương thiếu ({missingCount})</button>
        {staleCount > 0 && <button className={secondaryButtonClass} disabled={busy || !ready} onClick={approveStale}>Duyệt lại chương cần cập nhật ({staleCount})</button>}
        <button className={secondaryButtonClass} disabled={busy || !isTauriRuntime()} onClick={async () => { if (await discard()) await run(refresh); }}>Tải lại</button>
        <button className={`${secondaryButtonClass} text-red-300`} disabled={busy || !ready || (!stored && !chapter.summary)} onClick={remove}><Trash2 className="mr-1 inline h-3.5 w-3.5" />Xóa bộ nhớ</button>
      </div>
    </div>
    <section className={cardClass} aria-label="Tham khảo truyện chữ">
      <label htmlFor="novel-plot" className="block text-sm font-medium text-zinc-200">
        Cốt truyện chữ tương ứng chương {chapter.number} (tùy chọn)
      </label>
      <p id="novel-help" className="my-2 text-xs text-zinc-400">
        Dán tóm tắt đoạn truyện chữ khớp với ảnh, gồm tên nhân vật, ai nói với ai và sự kiện chính.
        AI sẽ đối chiếu khi hiểu ảnh, dịch, ghi nhớ và viết kịch bản. Để trống rồi lưu để bỏ tham khảo.
      </p>
      <textarea id="novel-plot" aria-describedby="novel-help" rows={4} maxLength={4000}
        className={inputClass} value={plot} disabled={busy || !ready || dirty}
        onChange={e => setPlot(e.target.value)} />
      <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
        <span className="text-xs text-zinc-400">{plot.length}/4000 · {dirty ? "Lưu bản sửa bộ nhớ trước" : plotChanged ? "Chưa lưu" : savedPlot ? "Đã lưu" : "Chưa dùng"}</span>
        <button type="button" className={secondaryButtonClass} disabled={busy || !ready || dirty || !plotChanged}
          onClick={savePlot}>Lưu tham khảo</button>
      </div>
      {plotChanged && <p className="mt-2 text-xs text-amber-300">Khi lưu, bộ nhớ chương này và các chương sau sẽ cần kiểm tra lại.</p>}
    </section>
    {notice && <p role="status" className="whitespace-pre-line text-sm text-indigo-300">{notice}</p>}
    {error && <p role="alert" className="whitespace-pre-line rounded-lg border border-red-500/30 bg-red-500/10 p-3 text-sm text-red-200">{error}</p>}
    {!isTauriRuntime() && <p className="text-sm text-amber-300">Mở ứng dụng desktop để tải và lưu bộ nhớ truyện.</p>}
    <div className="flex flex-wrap gap-1 border-b border-zinc-800 pb-2" role="tablist" aria-label="Nội dung bộ nhớ">
      {tabs.map(([id,label]) => <button key={id} role="tab" aria-selected={tab === id} className={`rounded-lg px-3 py-2 text-sm ${tab === id ? "bg-indigo-500/15 text-indigo-300" : "text-zinc-400 hover:bg-zinc-800"}`} onClick={() => setTab(id)}>{label}</button>)}
    </div>
    <datalist id="memory-character-names">{names.map(n => <option key={n} value={n} />)}</datalist>
    {tab === "profiles" ? <div className="space-y-5">
      <p className="text-sm text-zinc-400">Hồ sơ cố định dùng cho tên Việt, tính cách, cách nói và giọng đọc. Phe, trạng thái và quan hệ thay đổi theo chương được lưu ở các tab bên cạnh.</p>
      <CharactersEditor key={`profiles:${profilesVersion}`} seriesId={series.id} tts={series.project_settings.tts} onChanged={() => {
        setMergeVersion(v => v + 1);
        tauriApi.getStoryMemory(series.id).then(next => { if (active.current) setState(next); }).catch(err => { if (active.current) setError(String(err)); });
      }} />
      <MergeCharacters key={`merge:${mergeVersion}`} series={series} hasUnsavedMemory={dirty || plotChanged} onChanged={async () => { await refresh(); if (active.current) { setProfilesVersion(v => v + 1); setMergeVersion(v => v + 1); setNotice("Đã gộp nhân vật. Tạo lại audio để dùng hồ sơ giọng đã gộp."); } }} />
    </div> : <fieldset disabled={busy || !ready || plotChanged} className="space-y-4 disabled:opacity-60">
      {tab === "summary" && <>
        <label className="block space-y-2 text-sm text-zinc-300">Tóm tắt chương {chapter.number}<textarea className={inputClass} rows={5} maxLength={1800} value={draft.summary} onChange={e => update({ summary: e.target.value })} /><span className="block text-xs text-zinc-500">{draft.summary.length}/1800 ký tự · Diễn biến riêng của chương này</span></label>
        <label className="block space-y-2 text-sm text-zinc-300">Mạch truyện từ đầu đến hết chương {chapter.number}<textarea className={inputClass} rows={9} maxLength={8000} value={draft.rolling_summary} onChange={e => update({ rolling_summary: e.target.value })} /><span className="block text-xs text-zinc-500">{draft.rolling_summary.length}/8000 ký tự · Giữ các bước ngoặt cũ, mục tiêu và thông tin đã được xác nhận</span></label>
      </>}
      {tab === "characters" && <>
        <p className="text-sm text-zinc-400">Thông tin mới được xác nhận trong chương này. Chỉ thêm bí danh khi chắc chắn đó là cùng một người.</p>
        {draft.characters.map((c,i) => <div key={i} className={cardClass}>
          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">{([['name','Tên nhân vật'],['appearance','Ngoại hình'],['faction','Phe / Thế lực'],['status','Trạng thái'],['personality','Tính cách'],['speech_style','Cách nói']] as const).map(([field,label]) => <label key={field} className="space-y-1 text-xs text-zinc-400">{label}<input className={inputClass} maxLength={500} value={c[field] ?? ""} onChange={e => update({ characters: draft.characters.map((x,n) => n === i ? { ...x, [field]: e.target.value } : x) })} /></label>)}
            <label className="space-y-1 text-xs text-zinc-400">Bí danh (cách nhau bằng dấu phẩy)<input className={inputClass} value={c.aliases.join(",")} onChange={e => update({ characters: draft.characters.map((x,n) => n === i ? { ...x, aliases: e.target.value.split(",") } : x) })} /></label>
          </div><button className="text-xs text-red-300" onClick={() => update({ characters: draft.characters.filter((_,n) => n !== i) })}>Xóa dữ kiện nhân vật</button>
        </div>)}
        <button className={secondaryButtonClass} disabled={draft.characters.length >= 24} onClick={() => update({ characters: [...draft.characters,{ name:"", aliases:[], faction:"", status:"", personality:"", speech_style:"", appearance:"" }] })}><Plus className="mr-1 inline h-3.5 w-3.5" />Thêm nhân vật vào bộ nhớ</button>
      </>}
      {tab === "relationships" && <>
        <p className="text-sm text-zinc-400">Quan hệ có hướng: cách nhân vật bên trái tự xưng và gọi nhân vật bên phải.</p>
        {draft.relationships.map((r,i) => <div key={i} className={cardClass}><div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">{([['from','Người nói'],['to','Đối phương'],['relation','Quan hệ'],['self_pronoun','Tự xưng'],['other_pronoun','Gọi đối phương']] as const).map(([field,label]) => <label key={field} className="space-y-1 text-xs text-zinc-400">{label}<input className={inputClass} list={field === "from" || field === "to" ? "memory-character-names" : undefined} maxLength={500} value={r[field]} onChange={e => update({ relationships: draft.relationships.map((x,n) => n === i ? { ...x, [field]: e.target.value } : x) })} /></label>)}</div><button className="text-xs text-red-300" onClick={() => update({ relationships: draft.relationships.filter((_,n) => n !== i) })}>Xóa quan hệ</button></div>)}
        <button className={secondaryButtonClass} disabled={draft.relationships.length >= 32} onClick={() => update({ relationships: [...draft.relationships,{ from:"",to:"",relation:"",self_pronoun:"",other_pronoun:"" }] })}>+ Thêm quan hệ</button>
      </>}
      {tab === "glossary" && <>
        <p className="text-sm text-zinc-400">Thuật ngữ được xác nhận trong chương này. Từ điển nhập tay ở Hiểu ảnh & Dịch vẫn được ưu tiên.</p>
        {draft.glossary.map((t,i) => <div key={i} className={cardClass}><div className="grid gap-3 sm:grid-cols-3">{([['term','Nguyên ngữ'],['translation','Bản dịch thống nhất'],['kind','Loại: chiêu thức / địa danh / vật phẩm']] as const).map(([field,label]) => <label key={field} className="space-y-1 text-xs text-zinc-400">{label}<input className={inputClass} maxLength={500} value={t[field]} onChange={e => update({ glossary: draft.glossary.map((x,n) => n === i ? { ...x, [field]: e.target.value } : x) })} /></label>)}</div><button className="text-xs text-red-300" onClick={() => update({ glossary: draft.glossary.filter((_,n) => n !== i) })}>Xóa thuật ngữ</button></div>)}
        <button className={secondaryButtonClass} disabled={draft.glossary.length >= 40} onClick={() => update({ glossary: [...draft.glossary,{term:"",translation:"",kind:""}] })}>+ Thêm thuật ngữ</button>
      </>}
      {tab === "threads" && <>
        <label className="block space-y-2 text-sm text-zinc-300">Sự kiện / Thay đổi trạng thái trong chương<textarea className={inputClass} rows={6} value={draft.events.join("\n")} onChange={e => update({ events: e.target.value.split("\n") })} /><span className="text-xs text-zinc-500">Mỗi dòng một sự kiện, tối đa 12 dòng, 500 ký tự mỗi dòng.</span></label>
        <label className="block space-y-2 text-sm text-zinc-300">Tuyến truyện còn dở tính đến cuối chương<textarea className={inputClass} rows={6} value={draft.open_threads.join("\n")} onChange={e => update({ open_threads: e.target.value.split("\n") })} /><span className="text-xs text-zinc-500">Giữ tuyến cũ chưa giải quyết; xóa tuyến đã kết thúc. Tối đa 20 dòng, 500 ký tự mỗi dòng.</span></label>
      </>}
      <div className="flex items-center gap-3 border-t border-zinc-800 pt-4"><button className={buttonClass} disabled={!draft.summary.trim() || !draft.rolling_summary.trim() || (!dirty && !!stored && !stored.stale)} onClick={save}><Save className="mr-1 inline h-3.5 w-3.5" />Lưu bộ nhớ chương</button><span className="text-xs text-zinc-500">{dirty ? "Có thay đổi chưa lưu" : "Lưu để xác nhận nội dung đã duyệt"}</span></div>
    </fieldset>}
  </div>;
}

function MergeCharacters({ series, onChanged, hasUnsavedMemory }: { series: Series; onChanged: () => Promise<void>; hasUnsavedMemory: boolean }) {
  const [characters, setCharacters] = useState<CharacterRecord[]>([]);
  const [sourceId, setSourceId] = useState(""); const [targetId, setTargetId] = useState("");
  const [busy, setBusy] = useState(false); const [notice, setNotice] = useState("");
  useEffect(() => { let ignore = false; if (isTauriRuntime()) tauriApi.listCharacters(series.id).then(c => { if (!ignore) setCharacters(c); }).catch(e => { if (!ignore) setNotice(String(e)); }); return () => { ignore = true; }; }, [series.id]);
  const merge = async () => {
    const source = characters.find(c => c.id === sourceId); const target = characters.find(c => c.id === targetId);
    if (!source || !target || !await confirmDialog({ title: "Gộp nhân vật trùng", message: `Xác nhận “${source.name}” và “${target.name}” là cùng một người? Giữ hồ sơ và giọng đã lưu của “${target.name}”, chuyển bí danh, thoại và quan hệ sang hồ sơ này. Audio cần được tạo lại.${hasUnsavedMemory ? " Các chỉnh sửa bộ nhớ chưa lưu sẽ bị bỏ." : ""} Hãy lưu hồ sơ nhân vật trước khi gộp nếu vừa sửa hồ sơ.`, confirmLabel: "Gộp nhân vật", danger: true })) return;
    setBusy(true); setNotice("");
    try { const state = await tauriApi.getStoryMemory(series.id); await tauriApi.mergeStoryCharacters(series.id, sourceId, targetId, state.revision); await onChanged(); setNotice("Đã gộp nhân vật."); }
    catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };
  return <fieldset disabled={busy} className={cardClass}><h3 className="font-medium">Gộp hai hồ sơ trùng</h3><p className="text-xs text-zinc-400">Chỉ gộp khi bạn đã xác nhận hai tên chỉ cùng một người. Hồ sơ nguồn sẽ được chuyển sang hồ sơ đích.</p><div className="grid gap-3 sm:grid-cols-2">{([[sourceId,setSourceId,"Hồ sơ nguồn"],[targetId,setTargetId,"Giữ hồ sơ đích"]] as const).map(([value,setValue,label]) => <label key={label} className="space-y-1 text-xs text-zinc-400">{label}<select aria-label={label} className={inputClass} value={value} onChange={e => setValue(e.target.value)}><option value="">Chọn nhân vật</option>{characters.map(c => <option key={c.id} value={c.id}>{c.profile.vietnamese_name || c.name} · {c.name}</option>)}</select></label>)}</div><button className={secondaryButtonClass} disabled={!sourceId || !targetId || sourceId === targetId || !isTauriRuntime()} onClick={merge}>Gộp vào hồ sơ đích</button>{notice && <p role="status" className="text-sm text-indigo-300">{notice}</p>}</fieldset>;
}
