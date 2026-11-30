import { useEffect, useRef, useState } from "react";
import {
  BookOpen,
  DollarSign,
  Eye,
  Languages,
  Loader2,
  Save,
  Trash2,
  Users,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  type ChapterCostSummary,
  type ScenePanelSummary,
  type TextRegionRecord,
} from "../lib/tauriApi";
import { CharactersEditor } from "./CharactersEditor";
import { emotions, inputClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";

export function TranslateView() {
  const { seriesList, setSeriesList, selectedSeriesId, selectedChapterId } =
    useAppStore();
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);
  const autoRuns = useAppStore((s) => s.autoRuns);
  const jobs = useAppStore((s) => s.jobs);

  const [subTab, setSubTab] = useState<"dialogue" | "characters" | "glossary">(
    "dialogue"
  );
  const [regions, setRegions] = useState<TextRegionRecord[]>([]);
  const [scenes, setScenes] = useState<ScenePanelSummary[]>([]);
  const [cost, setCost] = useState<ChapterCostSummary | null>(null);

  // Glossary editor
  const [glossaryEntries, setGlossaryEntries] = useState<
    Array<{ term: string; value: string }>
  >([]);
  const [newTerm, setNewTerm] = useState("");
  const [newValue, setNewValue] = useState("");

  const inFlight = useRef(new Set<string>());
  const [workingChapters, setWorkingChapters] = useState<string[]>([]);
  const [memoryTask, setMemoryTask] = useState<import("../store/useAppStore").JobUpdate | null>(null);
  const [showEmpty, setShowEmpty] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const automaticRun = autoRuns.find(r => r.chapter_id === selectedChapterId && (r.status === "running" || r.status === "queued"));
  const currentMemoryTask = memoryTask?.chapterId === selectedChapterId ? memoryTask : null;
  const memoryInProgress = jobs.find(j => j.chapter_id === selectedChapterId && j.step === "story_memory" && (j.status === "running" || j.status === "queued"));
  const memoryJobId = currentMemoryTask
    ? (["running", "queued"].includes(currentMemoryTask.status) ? currentMemoryTask.jobId : null)
    : memoryInProgress?.id;
  const busy = !!selectedChapterId && (workingChapters.includes(selectedChapterId) || !!automaticRun);
  const emptyCount = regions.filter(r => !r.src_text.trim() && !r.translation.trim()).length;
  const visibleRegions = showEmpty ? regions : regions.filter(r => r.src_text.trim() || r.translation.trim() || r.edited || r.delivery_edited);

  const currentSeries = seriesList.find((s) => s.id === selectedSeriesId) ?? null;

  useEffect(() => {
    if (!currentSeries) {
      setGlossaryEntries([]);
      return;
    }
    try {
      const parsed = JSON.parse(currentSeries.glossary_json || "{}") as Record<
        string,
        string
      >;
      setGlossaryEntries(
        Object.entries(parsed).map(([term, value]) => ({ term, value }))
      );
    } catch {
      setGlossaryEntries([]);
    }
  }, [currentSeries]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    setRegions([]); setScenes([]); setCost(null);
    setNotice(null); setMemoryTask(null); setShowEmpty(false);
    if (selectedChapterId) {
      Promise.all([
        tauriApi.listChapterTextRegions(selectedChapterId),
        tauriApi.getChapterCost(selectedChapterId),
      ])
        .then(([regs, c]) => {
          if (!active) return;
          setRegions(regs);
          setCost(c);
        })
        .catch(() => {});
    }
    return () => { active = false; };
  }, [selectedSeriesId, selectedChapterId]);

  const reloadResults = async (chapterId: string) => {
    const seriesId = useAppStore.getState().selectedSeriesId;
    if (useAppStore.getState().selectedChapterId !== chapterId) return;
    const [regs, c, characterList, chapterList] = await Promise.all([
      tauriApi.listChapterTextRegions(chapterId),
      tauriApi.getChapterCost(chapterId),
      seriesId ? tauriApi.listCharacters(seriesId) : Promise.resolve([]),
      seriesId ? tauriApi.listChapters(seriesId) : Promise.resolve(null),
    ]);
    if (useAppStore.getState().selectedChapterId !== chapterId || useAppStore.getState().selectedSeriesId !== seriesId) return;
    setRegions(regs);
    setCost(c);
    setSpeakers(characterList);
    if (chapterList) useAppStore.getState().setChapters(chapterList);
  };

  // Show each page's dialogue as soon as its request finishes.
  const seenJobUpdate = useRef(lastJobUpdate);
  useEffect(() => {
    if (seenJobUpdate.current === lastJobUpdate) return;
    seenJobUpdate.current = lastJobUpdate;
    if (
      !lastJobUpdate ||
      lastJobUpdate.chapterId !== selectedChapterId ||
      !["vision_scene", "translate", "story_memory"].includes(lastJobUpdate.step)
    ) {
      return;
    }
    if (lastJobUpdate.step === "story_memory") {
      setMemoryTask(lastJobUpdate);
      if ((inFlight.current.has(lastJobUpdate.chapterId) || automaticRun?.status === "running")
        && ["queued", "running"].includes(lastJobUpdate.status)) {
        setNotice(lastJobUpdate.status === "queued"
          ? "Đã hiểu ảnh/dịch xong. Đang chờ lượt API để ghi Bộ nhớ truyện; có thể bỏ qua bước này."
          : "Đã hiểu ảnh/dịch xong. Đang chờ AI ghi Bộ nhớ truyện; có thể bỏ qua bước này nếu muốn tiếp tục trước.");
      }
    } else if (inFlight.current.has(lastJobUpdate.chapterId) || automaticRun?.status === "running") {
      const label = lastJobUpdate.step === "vision_scene" ? "Hiểu ảnh" : "Dịch";
      if (lastJobUpdate.message) setNotice(`${label}: ${lastJobUpdate.message.replace("Attempt", "Lần thử")}`);
    }
    if (["succeeded", "failed", "cancelled"].includes(lastJobUpdate.status)) reloadResults(lastJobUpdate.chapterId).catch(() => {});
  }, [lastJobUpdate]);

  const runAi = async (kind: "vision" | "translate" | "both", redoAll: boolean) => {
    const chapterId = selectedChapterId;
    if (!isTauriRuntime() || !chapterId || busy || inFlight.current.has(chapterId)) return;
    inFlight.current.add(chapterId); setWorkingChapters([...inFlight.current]);
    setMemoryTask(null);
    setNotice(kind === "both" ? "Đang hiểu ảnh; trang nào xong sẽ được dịch ngay..." : kind === "vision" ? "Đang hiểu ảnh..." : "Đang dịch thoại...");
    const current = () => useAppStore.getState().selectedChapterId === chapterId;
    try {
      if (kind === "vision") {
        const res = await tauriApi.runVisionScene(chapterId, redoAll);
        inFlight.current.delete(chapterId);
        if (current()) { setScenes(res); setNotice(`Đã hiểu ${res.length} khung; bỏ ${res.filter(s => s.is_story === false).length} khung quảng cáo/credit/tiêu đề khỏi nội dung.`); }
      } else {
        if (kind === "both") await tauriApi.runVisionTranslate(chapterId, redoAll);
        else await tauriApi.runTranslate(chapterId, redoAll);
        inFlight.current.delete(chapterId);
        if (current()) setNotice(kind === "both" ? "Đã hiểu ảnh và dịch xong cả chương; giữ các chỉnh sửa tay." : "Đã dịch và phân tích người nói, cảm xúc, loại chữ; giữ các chỉnh sửa tay.");
      }
    } catch (err) {
      inFlight.current.delete(chapterId);
      if (current()) setNotice(`Lỗi ${kind === "vision" ? "Hiểu ảnh" : kind === "both" ? "Hiểu ảnh & Dịch" : "Dịch"}: ${String(err)}`);
    } finally {
      await reloadResults(chapterId).catch(() => {});
      inFlight.current.delete(chapterId); setWorkingChapters([...inFlight.current]);
    }
  };
  const handleRunVision = (redoAll: boolean) => runAi("vision", redoAll);
  const handleRunTranslate = (redoAll: boolean) => runAi("translate", redoAll);
  const handleRunBoth = (redoAll: boolean) => runAi("both", redoAll);
  const skipMemory = async () => {
    if (!memoryJobId) return;
    const chapterId = selectedChapterId;
    setNotice("Đang bỏ qua ghi nhớ; bản dịch đã hoàn tất vẫn được giữ.");
    try { await tauriApi.cancelJob(memoryJobId); }
    catch (err) { if (useAppStore.getState().selectedChapterId === chapterId) setNotice(String(err)); }
  };

  const handleSaveRegion = async (
    region: TextRegionRecord,
    srcText: string,
    translation: string
  ) => {
    setRegions((prev) =>
      prev.map((r) =>
        r.id === region.id
          ? { ...r, src_text: srcText, translation, edited: true }
          : r
      )
    );
    if (!isTauriRuntime() || !selectedChapterId) return;
    try {
      await tauriApi.updateTextRegion({
        chapterId: selectedChapterId,
        regionId: region.id,
        srcText,
        translation,
      });
    } catch (err) {
      setNotice(`Lỗi lưu bản dịch: ${String(err)}`);
    }
  };

  const handleDelivery = async (reg: TextRegionRecord) => {
    if (!selectedChapterId || !isTauriRuntime()) return;
    try {
      const saved = await tauriApi.updateDialogueDelivery({ chapterId: selectedChapterId,
        regionId: reg.id, speakerId: reg.speaker_id, emotion: reg.emotion, textKind: reg.text_kind });
      setRegions(prev => prev.map(r => r.id === reg.id ? saved.find(s => s.id === reg.id) ?? r : r));
      setNotice("Đã lưu người nói, cảm xúc và loại chữ. Tạo lại kịch bản để áp dụng.");
    } catch (err) { setNotice(String(err)); }
  };
  const [speakers, setSpeakers] = useState<import("../lib/tauriApi").CharacterRecord[]>([]);
  useEffect(() => {
    let active = true;
    setSpeakers([]);
    if (selectedSeriesId && isTauriRuntime()) tauriApi.listCharacters(selectedSeriesId)
      .then(list => { if (active) setSpeakers(list); }).catch(() => {});
    return () => { active = false; };
  }, [selectedSeriesId, subTab]);

  const handleSaveGlossary = async (
    entries: Array<{ term: string; value: string }>
  ) => {
    if (!isTauriRuntime() || !selectedSeriesId) return;
    const obj: Record<string, string> = {};
    for (const item of entries) {
      if (item.term.trim()) obj[item.term.trim()] = item.value.trim();
    }
    const updatedSeries = await tauriApi.updateSeriesGlossary(
      selectedSeriesId,
      JSON.stringify(obj, null, 2)
    );
    setSeriesList(
      seriesList.map((s) => (s.id === updatedSeries.id ? updatedSeries : s))
    );
    setNotice("Đã lưu bảng thuật ngữ dùng chung cho bộ truyện.");
  };

  const handleAddGlossaryEntry = async () => {
    if (!newTerm.trim() || !newValue.trim()) return;
    const next = [
      ...glossaryEntries.filter((g) => g.term !== newTerm.trim()),
      { term: newTerm.trim(), value: newValue.trim() },
    ];
    setGlossaryEntries(next);
    setNewTerm("");
    setNewValue("");
    await handleSaveGlossary(next);
  };

  if (!selectedChapterId || !currentSeries) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một bộ truyện và chương ở <strong>Bước 1 (Nhập chương)</strong> trước.
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <datalist id="dialogue-emotions">{emotions.map(e => <option key={e} value={e} />)}</datalist>
      {notice && (
        <div className="whitespace-pre-line rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}
      {automaticRun && <p role="status" className="text-xs text-amber-300">Chương đang {automaticRun.status === "queued" ? "chờ" : "chạy"} trong Tiến trình tự động. Các nút chạy riêng được khóa để tránh gọi AI trùng.</p>}
      {currentMemoryTask && ["failed", "cancelled"].includes(currentMemoryTask.status) && <p role="status" className="whitespace-pre-line text-xs text-amber-300">Bản dịch đã được giữ. Bộ nhớ truyện {currentMemoryTask.status === "cancelled" ? "đã được bỏ qua" : `chưa cập nhật: ${currentMemoryTask.message ?? "AI ghi nhớ bị lỗi"}`}. Có thể tạo lại riêng trong Cốt truyện.</p>}
      {memoryJobId && <button type="button" className="rounded border border-amber-500/40 px-3 py-1.5 text-xs text-amber-300" onClick={skipMemory}>Bỏ qua ghi Bộ nhớ truyện</button>}

      {/* Action bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
          <button
            type="button"
            onClick={() => setSubTab("dialogue")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "dialogue"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <Languages className="h-3.5 w-3.5" />
            Dịch thoại ({regions.length - emptyCount})
          </button>
          <button
            type="button"
            onClick={() => setSubTab("characters")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "characters"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <Users className="h-3.5 w-3.5" />
            Nhân vật
          </button>
          <button
            type="button"
            onClick={() => setSubTab("glossary")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "glossary"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <BookOpen className="h-3.5 w-3.5" />
            Thuật ngữ ({glossaryEntries.length})
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {cost && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-300">
              <DollarSign className="h-3 w-3" />
              {cost.total_cost_usd.toFixed(4)} ({cost.total_calls} lượt)
            </span>
          )}
          <div className="flex items-center gap-1 rounded-lg border border-emerald-500/40 bg-zinc-950 p-1">
            <span className="px-2 text-xs text-emerald-200">Hiểu ảnh + Dịch cùng lúc</span>
            <button
              type="button"
              onClick={() => handleRunBoth(false)}
              disabled={busy}
              title="Trang nào hiểu ảnh xong thì dịch ngay, các trang khác vẫn chạy"
              className="rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
            >
              Chạy phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleRunBoth(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
            >
              Chạy lại tất cả
            </button>
          </div>
          <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
            <span className="inline-flex items-center gap-1.5 px-2 text-xs text-zinc-300">
              {busy ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Eye className="h-3.5 w-3.5" />
              )}
              AI Hiểu ảnh (Bước 5)
            </span>
            <button
              type="button"
              onClick={() => handleRunVision(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Chạy phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleRunVision(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Chạy lại tất cả
            </button>
          </div>
          <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
            <span className="inline-flex items-center gap-1.5 px-2 text-xs text-zinc-300">
              <Languages className="h-3.5 w-3.5" />
              Dịch & phân tích (Bước 6)
            </span>
            <button
              type="button"
              onClick={() => handleRunTranslate(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Dịch phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleRunTranslate(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Dịch lại tất cả
            </button>
          </div>
        </div>
      </div>

      {subTab === "dialogue" && (
        <section className="space-y-4">
          {scenes.length > 0 && (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
              <h3 className="text-xs font-semibold uppercase tracking-wide text-zinc-400">
                Tóm tắt cảnh AI Vision ({scenes.length} khung)
              </h3>
              <div className="mt-2 grid gap-2 md:grid-cols-2">
                {scenes.map((sc, i) => (
                  <div
                    key={`${sc.panel_id}-${i}`}
                    className="rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs"
                  >
                    <div className="flex items-center justify-between text-[11px] text-zinc-400">
                      <span className="font-mono">Khung #{i + 1}</span>
                      <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-zinc-300">
                        {sc.emotion}
                      </span>
                    </div>
                    <p className="mt-1 text-zinc-200">{sc.scene_summary}</p>
                    {sc.characters.length > 0 && (
                      <div className="mt-1.5 text-[11px] text-indigo-300">
                        Nhân vật: {sc.characters.join(", ")}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
            <h3 className="text-sm font-semibold text-white">
              Hai cột Gốc ↔ Dịch tiếng Việt
            </h3>
            <p className="mt-1 text-xs text-zinc-400">AI tự điền người nói, cảm xúc và loại chữ khi chạy Hiểu ảnh hoặc Dịch. Bạn chỉ cần sửa nếu AI nhận diện sai.</p>
            {emptyCount > 0 && <label className="mt-3 flex items-center gap-2 text-xs text-zinc-400"><input type="checkbox" checked={showEmpty} onChange={e => setShowEmpty(e.target.checked)} />Hiện {emptyCount} vùng chưa có chữ gốc lẫn bản dịch. Các vùng này không được tính là câu chưa dịch; cần xem ảnh để xác nhận có chữ hay không.</label>}
            {regions.length === 0 ? (
              <p className="mt-3 text-xs text-zinc-500">
                Chưa có bong bóng thoại. Chạy <strong>Phát hiện chữ</strong> ở Bước 3 hoặc <strong>AI Hiểu ảnh (Bước 5)</strong> ở trên.
              </p>
            ) : (
              <div className="mt-3 space-y-2">
                {visibleRegions.map((reg, idx) => (
                  <div
                    key={reg.id}
                    className="grid gap-2 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 md:grid-cols-12"
                  >
                    <div className="flex flex-wrap items-end gap-2 md:col-span-12">
                      <label className="text-xs text-zinc-500">Người nói
                        <select disabled={busy} aria-label={`Người nói câu ${idx + 1}`} className={inputClass} value={reg.speaker_id ?? ""} onChange={e => setRegions(prev => prev.map(r => r.id === reg.id ? { ...r, speaker_id: e.target.value || null } : r))}>
                          <option value="">{reg.text_kind === "narration" ? "Người dẫn chuyện" : reg.text_kind === "sfx" ? "Không đọc (SFX)" : "Chưa xác định được người nói"}</option>{speakers.map(c => <option key={c.id} value={c.id}>{c.profile.vietnamese_name || c.name}</option>)}
                        </select>
                      </label>
                      <label className="text-xs text-zinc-500">Cảm xúc
                        <input disabled={busy} aria-label={`Cảm xúc câu ${idx + 1}`} placeholder="AI tự phân tích khi chạy" className={inputClass} list="dialogue-emotions" value={reg.emotion} onChange={e => setRegions(prev => prev.map(r => r.id === reg.id ? { ...r, emotion: e.target.value } : r))} />
                      </label>
                      <label className="text-xs text-zinc-500">Loại chữ
                        <select disabled={busy} aria-label={`Loại chữ câu ${idx + 1}`} className={inputClass} value={reg.text_kind} onChange={e => setRegions(prev => prev.map(r => r.id === reg.id ? { ...r, text_kind: e.target.value as TextRegionRecord["text_kind"] } : r))}>
                          <option value="dialogue">Thoại</option><option value="narration">Lời dẫn</option><option value="sfx">SFX / Không đọc</option>
                        </select>
                      </label>
                      <button disabled={busy} className="rounded bg-zinc-800 px-3 py-2 text-xs text-indigo-300" onClick={() => handleDelivery(reg)}>Lưu chỉnh sửa</button>
                    </div>
                    <div className="md:col-span-5">
                      <div className="mb-1 flex items-center justify-between text-[11px] text-zinc-500">
                        <span className="font-mono">#{idx + 1} · Chữ gốc</span>
                        {reg.edited && (
                          <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-emerald-300">
                            Đã sửa
                          </span>
                        )}
                      </div>
                      <textarea
                        rows={2}
                        value={reg.src_text}
                        onChange={(e) =>
                          handleSaveRegion(reg, e.target.value, reg.translation)
                        }
                        className="w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-200"
                      />
                    </div>
                    <div className="md:col-span-6">
                      <div className="mb-1 text-[11px] text-zinc-500">
                        Bản dịch tiếng Việt
                      </div>
                      <textarea
                        rows={2}
                        value={reg.translation}
                        onChange={(e) =>
                          handleSaveRegion(reg, reg.src_text, e.target.value)
                        }
                        placeholder="Chưa dịch..."
                        className="w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                      />
                    </div>
                    <div className="flex items-end justify-end md:col-span-1">
                      <button
                        type="button"
                        onClick={() => {
                          setNewTerm(reg.src_text.trim());
                          setNewValue(reg.translation.trim());
                          setSubTab("glossary");
                        }}
                        title="Đưa vào bảng thuật ngữ"
                        className="rounded-md border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-[11px] text-zinc-300 hover:bg-zinc-800"
                      >
                        + Thuật ngữ
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </section>
      )}

      {subTab === "characters" && <CharactersEditor seriesId={currentSeries.id} tts={currentSeries.project_settings.tts} />}

      {subTab === "glossary" && (
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <h3 className="text-sm font-semibold text-white">
            Bảng thuật ngữ & xưng hô (dùng chung mọi chương)
          </h3>
          <div className="mt-3 flex flex-wrap gap-2">
            <input
              value={newTerm}
              onChange={(e) => setNewTerm(e.target.value)}
              placeholder="Từ gốc / tên riêng..."
              className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
            />
            <input
              value={newValue}
              onChange={(e) => setNewValue(e.target.value)}
              placeholder="Cách dịch cố định..."
              className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
            />
            <button
              type="button"
              onClick={handleAddGlossaryEntry}
              disabled={!newTerm.trim() || !newValue.trim()}
              className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
            >
              <Save className="h-3.5 w-3.5" />
              Thêm & Lưu
            </button>
          </div>

          <div className="mt-4 space-y-2">
            {glossaryEntries.map((item) => (
              <div
                key={item.term}
                className="flex items-center justify-between rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2 text-xs"
              >
                <div>
                  <span className="font-mono text-zinc-200">{item.term}</span>
                  <span className="mx-2 text-zinc-500">→</span>
                  <span className="text-indigo-300">{item.value}</span>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    const next = glossaryEntries.filter((g) => g.term !== item.term);
                    setGlossaryEntries(next);
                    handleSaveGlossary(next);
                  }}
                  className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
