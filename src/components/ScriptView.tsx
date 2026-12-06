import { useEffect, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  DollarSign,
  Edit3,
  Loader2,
  Mic,
  Pause,
  Play,
  RefreshCw,
  Replace,
  Save,
  Search,
  SkipBack,
  SkipForward,
  Sparkles,
  Square,
  Trash2,
  Volume2,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type ChapterCostSummary,
  type ScriptSegmentRecord,
  type TtsConfig,
} from "../lib/tauriApi";
import { TtsSettingsFields } from "./TtsSettingsFields";
import { confirmDialog } from "../lib/dialog";
import { defaultTtsConfig, emotions, inputClass, sameTtsConfig, voiceLabel } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";

export function ScriptView() {
  const chapterId = useAppStore(s => s.selectedChapterId);
  return <ScriptChapterView key={chapterId ?? "none"} />;
}

function ScriptChapterView() {
  const { selectedChapterId, chapters, seriesList, setChapters, setSeriesList } = useAppStore();
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);
  const [segments, setSegments] = useState<ScriptSegmentRecord[]>([]);
  const [audioUrls, setAudioUrls] = useState<Record<string, string>>({});
  const [cost, setCost] = useState<ChapterCostSummary | null>(null);
  const [chosenMinutes, setChosenMinutes] = useState<{ chapterId: string; value: number } | null>(null);
  const [ttsCfg, setTtsCfg] = useState<TtsConfig>({ ...defaultTtsConfig });
  const [voiceAvailable, setVoiceAvailable] = useState(true);
  const [speakers, setSpeakers] = useState<import("../lib/tauriApi").CharacterRecord[]>([]);
  const [dirtyIds, setDirtyIds] = useState<Record<string, boolean>>({});
  const [rewriteInstructions, setRewriteInstructions] = useState<
    Record<string, string>
  >({});
  const [manualBusy, setBusy] = useState(false);
  const automaticRun = useAppStore(s => s.autoRuns.find(r => r.chapter_id === s.selectedChapterId && (r.status === "queued" || r.status === "running")));
  const busy = manualBusy || !!automaticRun;
  const [ttsBusyId, setTtsBusyId] = useState<string | null>(null);
  const [rewritingId, setRewritingId] = useState<string | null>(null);
  const [savingId, setSavingId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // Find & Replace state
  const [findText, setFindText] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [batchReplacing, setBatchReplacing] = useState(false);
  // Continuous Play-All review state
  const [playingIdx, setPlayingIdx] = useState<number | null>(null);
  const [playPaused, setPlayPaused] = useState(false);
  const [playbackRate, setPlaybackRate] = useState(1.25);
  const playAllAudioRef = useRef<HTMLAudioElement | null>(null);
  const scriptRequestActive = useRef(false);
  const working = busy || !!ttsBusyId || !!rewritingId || !!savingId || batchReplacing;

  const currentChapter = chapters.find((c) => c.id === selectedChapterId) ?? null;
  const currentSeries = seriesList.find(s => s.id === currentChapter?.series_id);
  const audioMode = currentChapter?.audio_mode ?? currentSeries?.audio_mode ?? "narration";
  const modeChanged = !!currentChapter && currentChapter.script_audio_mode !== audioMode;
  const selectionChanged = !!currentChapter && currentChapter.story_revision !== currentChapter.script_story_revision;
  const mustRegenerate = modeChanged || selectionChanged;
  // This session's choice, else what the chapter was last written with, else the series default.
  const targetMinutes = (chosenMinutes?.chapterId === selectedChapterId ? chosenMinutes?.value : null)
    ?? currentChapter?.target_minutes ?? currentSeries?.project_settings.automation.target_minutes ?? 5;
  const minuteChoices = [...new Set([3, 5, 8, 12, targetMinutes])].sort((a, b) => a - b);
  // A chapter keeps the length it was last written with, also in automatic runs.
  const projectMinutes = currentSeries?.project_settings.automation.target_minutes;
  const chapterMinutes = currentChapter?.target_minutes ?? null;
  const ownLength = chapterMinutes != null && projectMinutes != null && chapterMinutes !== projectMinutes;
  const unsaved = Object.values(dirtyIds).some(Boolean);
  const missingAudioCount = segments.filter(s => !s.audio_file).length;
  useEffect(() => {
    const draft = currentSeries ? useAppStore.getState().ttsDrafts[currentSeries.id] : undefined;
    setTtsCfg({ ...defaultTtsConfig, ...(draft ?? currentSeries?.project_settings.tts) });
  }, [selectedChapterId, currentSeries]);
  useEffect(() => {
    let active = true;
    setSpeakers([]); setDirtyIds({});
    if (currentSeries && isTauriRuntime()) tauriApi.listCharacters(currentSeries.id)
      .then(list => { if (active) setSpeakers(list); }).catch(() => {});
    return () => { active = false; };
  }, [currentSeries?.id, selectedChapterId]);
  const changeSegment = (id: string, patch: Partial<ScriptSegmentRecord>) => {
    setSegments(prev => prev.map(s => s.id === id ? { ...s, ...patch } : s));
    setDirtyIds(prev => ({ ...prev, [id]: true }));
  };
  const changeMode = async (mode: string) => {
    if (!selectedChapterId) return;
    setBusy(true);
    try {
      const updated = await tauriApi.setChapterAudioMode(selectedChapterId, mode === "" ? null : mode as "narration" | "dubbing");
      if (useAppStore.getState().selectedSeriesId === currentChapter?.series_id) setChapters(useAppStore.getState().chapters.map(c => c.id === updated.id ? updated : c));
      setNotice("Đã lưu chế độ của chương. Tạo lại kịch bản để áp dụng.");
    } catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };
  const saveProjectVoice = async () => {
    if (!currentSeries || !selectedChapterId) return;
    setBusy(true);
    try {
      const saved = await tauriApi.saveProjectSettings({ seriesId: currentSeries.id, name: currentSeries.name,
        sourceLang: currentSeries.source_lang, readingDir: currentSeries.reading_dir, stylePrompt: currentSeries.style_prompt,
        audioMode: currentSeries.audio_mode, settings: { ...currentSeries.project_settings, tts: ttsCfg } });
      useAppStore.getState().clearTtsDraft(saved.id);
      setSeriesList(useAppStore.getState().seriesList.map(s => s.id === saved.id ? saved : s));
      await reloadScript(selectedChapterId);
      setNotice("Đã lưu giọng đọc mặc định cho bộ truyện.");
    } catch (err) { setNotice(String(err)); } finally { setBusy(false); }
  };

  const hydrateAudioUrls = async (segs: ScriptSegmentRecord[]) => {
    if (!isTauriRuntime()) return;
    const map: Record<string, string> = {};
    for (const s of segs) {
      if (s.audio_file) {
        try {
          const abs = await tauriApi.resolveWorkspaceFile(s.audio_file);
          map[s.id] = `${toAssetUrl(abs)}?t=${Date.now()}`;
        } catch {
          // ignore
        }
      }
    }
    setAudioUrls(map);
  };

  useEffect(() => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setSegments([]);
      setCost(null);
      return;
    }
    let active = true;
    setSegments([]); setAudioUrls({}); setNotice(null);
    Promise.all([
      tauriApi.listScriptSegments(selectedChapterId),
      tauriApi.getChapterCost(selectedChapterId),
      currentChapter ? tauriApi.listChapters(currentChapter.series_id) : Promise.resolve(null),
    ])
      .then(([segs, c, chapterList]) => {
        if (!active) return;
        setSegments(segs);
        setCost(c);
        if (chapterList) setChapters(chapterList);
        hydrateAudioUrls(segs);
      })
      .catch(() => {});
    return () => { active = false; };
  }, [selectedChapterId]);

  const reloadScript = async (chapterId: string) => {
    if (useAppStore.getState().selectedChapterId !== chapterId) return;
    const seriesId = useAppStore.getState().selectedSeriesId;
    const [segs, c] = await Promise.all([
      tauriApi.listScriptSegments(chapterId),
      tauriApi.getChapterCost(chapterId),
    ]);
    if (useAppStore.getState().selectedChapterId !== chapterId || useAppStore.getState().selectedSeriesId !== seriesId) return;
    setSegments(segs);
    setCost(c);
    await hydrateAudioUrls(segs);
    setDirtyIds({});
    if (seriesId) {
      const list = await tauriApi.listChapters(seriesId);
      if (useAppStore.getState().selectedChapterId === chapterId && useAppStore.getState().selectedSeriesId === seriesId) setChapters(list);
    }
  };

  // Show each page's narration as soon as its request finishes.
  const seenJobUpdate = useRef(lastJobUpdate);
  useEffect(() => {
    if (seenJobUpdate.current === lastJobUpdate) return;
    seenJobUpdate.current = lastJobUpdate;
    if (
      !lastJobUpdate ||
      lastJobUpdate.chapterId !== selectedChapterId ||
      lastJobUpdate.status !== "succeeded"
    ) {
      return;
    }
    // The segment is updated just after its speech job reports success.
    if (lastJobUpdate.step === "tts" && busy) {
      const chapterId = lastJobUpdate.chapterId;
      window.setTimeout(() => reloadScript(chapterId).catch(() => {}), 700);
      return;
    }
    if (lastJobUpdate.step !== "script" || !lastJobUpdate.message) {
      return;
    }
    // A late progress event must not replace the final result or error.
    if (scriptRequestActive.current || automaticRun?.status === "running") setNotice(`${lastJobUpdate.message}...`);
    reloadScript(lastJobUpdate.chapterId).catch(() => {});
  }, [lastJobUpdate]);

  const handleGenerateScript = async (redoAll: boolean, withSpeech = false) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const confirm = (message: string) => confirmDialog({ title: "Tạo lại kịch bản", message, danger: true });
    if (unsaved && !await confirm("Có đoạn chưa lưu. Tiếp tục tạo kịch bản sẽ bỏ phần chưa lưu?")) return;
    if (modeChanged && segments.length > 0 && !await confirm("Đổi chế độ audio sẽ thay thế toàn bộ kịch bản và audio hiện tại, kể cả đoạn đã sửa tay. Bản dịch vẫn được giữ. Tiếp tục?")) return;
    if (selectionChanged && !modeChanged && segments.length > 0 && !await confirm("Phần nội dung giữ/bỏ đã thay đổi. Tạo lại kịch bản sẽ thay lời kể và audio cũ, kể cả đoạn sửa tay, để không đọc phần đã cắt. Tiếp tục?")) return;
    scriptRequestActive.current = true;
    setBusy(true);
    setNotice(null);
    try {
      const segs = withSpeech
        ? await tauriApi.runScriptWithSpeech(selectedChapterId, targetMinutes, redoAll, mustRegenerate, ttsCfg)
        : await tauriApi.runGenerateScript(selectedChapterId, targetMinutes, redoAll, mustRegenerate);
      const pendingAudio = segs.filter(s => !s.audio_file).length;
      scriptRequestActive.current = false;
      setNotice(
        (audioMode === "dubbing" ? `Đã tạo ${segs.length} lượt thoại từ bản dịch.` : `Đã tạo kịch bản gồm ${segs.length} đoạn (mục tiêu ~${targetMinutes} phút).`)
        + (pendingAudio > 0 ? `\nCòn ${pendingAudio} đoạn chưa có giọng đọc. Bấm “Tạo TTS cả chương” ở phần Giọng đọc để tạo audio.` : "")
      );
    } catch (err) {
      scriptRequestActive.current = false;
      setNotice(`${withSpeech ? "Lỗi tạo kịch bản + giọng" : "Lỗi tạo kịch bản"}: ${String(err)}`);
    } finally {
      await reloadScript(selectedChapterId).catch(() => {});
      setBusy(false);
    }
  };

  const handleSynthesizeAllTts = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const updated = await tauriApi.synthesizeChapterTts(
        selectedChapterId,
        ttsCfg
      );
      setSegments(updated);
      await hydrateAudioUrls(updated);
      setNotice(
        `Đã tạo xong audio TTS (${ttsCfg.backend}) cho ${updated.length} đoạn (có cache theo hash).`
      );
    } catch (err) {
      await reloadScript(selectedChapterId).catch(() => {});
      setNotice(`Lỗi tạo TTS cả chương: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSynthesizeSegmentTts = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setTtsBusyId(seg.id);
    setNotice(null);
    try {
      const updated = await tauriApi.synthesizeSegmentTts({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        config: ttsCfg,
      });
      const next = segments.map((s) => (s.id === updated.id ? updated : s));
      setSegments(next);
      if (updated.audio_file) {
        const abs = await tauriApi.resolveWorkspaceFile(updated.audio_file);
        setAudioUrls((prev) => ({
          ...prev,
          [updated.id]: `${toAssetUrl(abs)}?t=${Date.now()}`,
        }));
      }
      setNotice(
        `Đã tạo audio cho đoạn #${seg.idx + 1} (${updated.duration_ms ?? 0} ms).`
      );
    } catch (err) {
      setNotice(`Lỗi tạo TTS đoạn #${seg.idx + 1}: ${String(err)}`);
    } finally {
      setTtsBusyId(null);
    }
  };

  const handleSaveSegment = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setSavingId(seg.id);
    try {
      const updated = await tauriApi.updateScriptSegment({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        text: seg.text,
        panelIds: seg.panel_ids,
      });
      const withDelivery = await tauriApi.updateSegmentDelivery({ chapterId: selectedChapterId,
        segmentId: seg.id, speakerId: seg.speaker_id, emotion: seg.emotion });
      setSegments(prev => prev.map(s => s.id === seg.id ? withDelivery.find(row => row.id === seg.id) ?? updated : s));
      setDirtyIds(prev => ({ ...prev, [seg.id]: false }));
      setAudioUrls(prev => { const next = { ...prev }; delete next[seg.id]; return next; });
      setNotice(`Đã lưu đoạn #${seg.idx + 1} (giữ lại khi tạo lại cùng chế độ).`);
    } catch (err) {
      setNotice(`Lỗi lưu đoạn: ${String(err)}`);
    } finally { setSavingId(null); }
  };

  const handleRewriteSegment = async (seg: ScriptSegmentRecord) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const instruction =
      rewriteInstructions[seg.id]?.trim() ||
      "Viết tự nhiên, lôi cuốn và mượt mà hơn cho giọng đọc YouTube";
    setRewritingId(seg.id);
    setNotice(null);
    try {
      const updated = await tauriApi.rewriteScriptSegment({
        chapterId: selectedChapterId,
        segmentId: seg.id,
        instruction,
      });
      const c = await tauriApi.getChapterCost(selectedChapterId);
      setSegments((prev) => prev.map((s) => (s.id === updated.id ? updated : s)));
      setCost(c);
      setNotice(`Đã viết lại đoạn #${seg.idx + 1}.`);
    } catch (err) {
      setNotice(`Lỗi viết lại đoạn: ${String(err)}`);
    } finally {
      setRewritingId(null);
    }
  };

  const handleMove = async (index: number, delta: -1 | 1) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const target = index + delta;
    if (target < 0 || target >= segments.length) return;
    const next = [...segments];
    [next[index], next[target]] = [next[target], next[index]];
    const saved = await tauriApi.reorderScriptSegments(
      selectedChapterId,
      next.map((s) => s.id)
    );
    setSegments(saved);
  };

  const handleDelete = async (segId: string) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const chapterId = selectedChapterId;
    if (!await confirmDialog({ title: "Xóa đoạn kịch bản", message: "Đoạn này và giọng đọc của nó sẽ bị xóa.", confirmLabel: "Xóa đoạn", danger: true })) return;
    try {
      setSegments(await tauriApi.deleteScriptSegment(chapterId, segId));
    } catch (err) {
      setNotice(`Lỗi xóa đoạn: ${String(err)}`);
    }
  };

  // Escape regex metacharacters for literal Find & Replace
  const buildSearchRegex = (needle: string, matchCase: boolean) => {
    const escaped = needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    return new RegExp(escaped, matchCase ? "g" : "gi");
  };

  const matchingSegmentIndices = findText.trim()
    ? segments
        .map((seg, idx) =>
          buildSearchRegex(findText, caseSensitive).test(seg.text) ? idx : -1
        )
        .filter((idx) => idx >= 0)
    : [];

  const handleReplaceAll = async (regenTts: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId || !findText) return;
    const regex = buildSearchRegex(findText, caseSensitive);
    const toUpdate = segments.filter((seg) => regex.test(seg.text));
    if (toUpdate.length === 0) {
      setNotice(`Không có đoạn nào chứa “${findText}”.`);
      return;
    }
    setBatchReplacing(true);
    setNotice(
      regenTts
        ? `Đang thay thế & tạo lại giọng đọc cho ${toUpdate.length} đoạn…`
        : `Đang thay thế & lưu ${toUpdate.length} đoạn…`
    );
    try {
      const updatedMap: Record<string, ScriptSegmentRecord> = {};
      const nextAudioUrls = { ...audioUrls };
      for (const seg of toUpdate) {
        const replacedText = seg.text.replace(
          buildSearchRegex(findText, caseSensitive),
          replaceText
        );
        let saved = await tauriApi.updateScriptSegment({
          chapterId: selectedChapterId,
          segmentId: seg.id,
          text: replacedText,
          panelIds: seg.panel_ids,
        });
        delete nextAudioUrls[seg.id];
        if (regenTts && voiceAvailable && !mustRegenerate) {
          saved = await tauriApi.synthesizeSegmentTts({
            chapterId: selectedChapterId,
            segmentId: seg.id,
            config: ttsCfg,
          });
          if (saved.audio_file) {
            const abs = await tauriApi.resolveWorkspaceFile(saved.audio_file);
            nextAudioUrls[seg.id] = `${toAssetUrl(abs)}?t=${Date.now()}`;
          }
        }
        updatedMap[seg.id] = saved;
      }
      setSegments((prev) => prev.map((s) => updatedMap[s.id] ?? s));
      setAudioUrls(nextAudioUrls);
      setDirtyIds((prev) => {
        const next = { ...prev };
        for (const seg of toUpdate) next[seg.id] = false;
        return next;
      });
      setNotice(
        regenTts
          ? `Đã thay thế “${findText}” → “${replaceText}” và tạo lại TTS cho ${toUpdate.length} đoạn (giữ nguyên cache các đoạn còn lại).`
          : `Đã thay thế “${findText}” → “${replaceText}” trên ${toUpdate.length} đoạn.`
      );
    } catch (err) {
      setNotice(`Lỗi thay thế hàng loạt: ${String(err)}`);
    } finally {
      setBatchReplacing(false);
    }
  };

  const findNextPlayable = (fromIdx: number, step: 1 | -1 = 1): number | null => {
    for (let i = fromIdx; i >= 0 && i < segments.length; i += step) {
      const seg = segments[i];
      if (seg && seg.audio_file && !dirtyIds[seg.id] && audioUrls[seg.id]) {
        return i;
      }
    }
    return null;
  };

  const stopPlayAll = () => {
    if (playAllAudioRef.current) {
      playAllAudioRef.current.pause();
      playAllAudioRef.current.removeAttribute("src");
    }
    setPlayingIdx(null);
    setPlayPaused(false);
  };

  const startPlayFrom = (idx: number) => {
    const nextIdx = findNextPlayable(idx, 1);
    if (nextIdx === null) {
      setNotice("Chưa có đoạn nào từ vị trí này có file audio TTS sẵn sàng để phát.");
      stopPlayAll();
      return;
    }
    setPlayingIdx(nextIdx);
    setPlayPaused(false);
  };

  useEffect(() => {
    stopPlayAll();
  }, [selectedChapterId]);

  useEffect(() => {
    const el = playAllAudioRef.current;
    if (!el) return;
    el.playbackRate = playbackRate;
  }, [playbackRate]);

  useEffect(() => {
    const el = playAllAudioRef.current;
    if (playingIdx === null || !el) return;
    const seg = segments[playingIdx];
    const src = seg ? audioUrls[seg.id] : undefined;
    if (!seg || !src) {
      const next = findNextPlayable(playingIdx + 1, 1);
      if (next !== null) setPlayingIdx(next);
      else stopPlayAll();
      return;
    }
    document
      .getElementById(`seg-card-${seg.id}`)
      ?.scrollIntoView({ behavior: "smooth", block: "center" });
    el.src = src;
    el.playbackRate = playbackRate;
    if (!playPaused) {
      el.play().catch(() => {});
    }
  }, [playingIdx]);

  const togglePausePlayAll = () => {
    const el = playAllAudioRef.current;
    if (!el || playingIdx === null) return;
    if (playPaused) {
      el.play().catch(() => {});
      setPlayPaused(false);
    } else {
      el.pause();
      setPlayPaused(true);
    }
  };

  const jumpAndEditCurrentPlaying = () => {
    if (playingIdx === null) return;
    const seg = segments[playingIdx];
    stopPlayAll();
    if (!seg) return;
    const textarea = document.querySelector<HTMLTextAreaElement>(
      `#seg-card-${seg.id} textarea`
    );
    textarea?.scrollIntoView({ behavior: "smooth", block: "center" });
    textarea?.focus();
  };

  if (!selectedChapterId) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một chương ở <strong>Bước 1 (Nhập chương)</strong> trước khi tạo kịch bản &amp; TTS.
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {automaticRun && <p role="status" className="text-xs text-amber-300">Chương đang {automaticRun.status === "queued" ? "chờ" : "chạy"} trong Tiến trình tự động. Các nút chỉnh sửa và chạy riêng được khóa để tránh xử lý trùng.</p>}
      {notice && (
        <div className="whitespace-pre-line rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      <datalist id="script-emotions">{emotions.map(e => <option key={e} value={e} />)}</datalist>
      <div className="flex flex-wrap items-center gap-3 rounded-xl border border-zinc-800 p-3 text-sm">
        <label>Chế độ audio chương này <select aria-label="Chế độ audio chương" disabled={busy || !!ttsBusyId} className={inputClass} value={currentChapter?.audio_mode ?? ""} onChange={e => changeMode(e.target.value)}>
          <option value="">Theo bộ truyện ({currentSeries?.audio_mode === "dubbing" ? "Lồng tiếng" : "Kể chuyện"})</option>
          <option value="narration">Kể chuyện (review)</option><option value="dubbing">Lồng tiếng</option>
        </select></label>
        <span className="text-xs text-zinc-400">{audioMode === "dubbing" ? "Mỗi câu dịch là một đoạn; thời lượng theo thoại." : "AI viết lời dẫn, một giọng kể theo cảm xúc."}</span>
        {modeChanged && segments.length > 0 && <p className="w-full text-xs text-amber-300">Chế độ đã đổi. Tạo lại kịch bản trước khi tạo audio.</p>}
        {selectionChanged && segments.length > 0 && <p className="w-full text-xs text-amber-300">AI đã thay đổi phần nội dung giữ/bỏ. Tạo lại kịch bản để vào thẳng phần truyện được giữ.</p>}
        {unsaved && <p className="w-full text-xs text-amber-300">Lưu các đoạn đã sửa trước khi tạo audio.</p>}
      </div>
      {/* Script generation bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex items-center gap-3 text-xs">
          {audioMode === "narration" && <label className="flex items-center gap-2 text-zinc-300">
            <span>Độ dài mục tiêu:</span>
            <select
              value={targetMinutes}
              onChange={(e) => selectedChapterId && setChosenMinutes({ chapterId: selectedChapterId, value: Number(e.target.value) })}
              className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
            >
              {minuteChoices.map((m) => <option key={m} value={m}>{m} phút{({ 3: " (nhanh)", 5: " (tiêu chuẩn)", 8: " (chi tiết)", 12: " (phân tích sâu)" } as Record<number, string>)[m] ?? ""}</option>)}
            </select>
          </label>}
          <span className="font-mono text-zinc-500">{segments.length} đoạn</span>
        </div>

        <div className="flex items-center gap-2">
          {cost && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-300">
              <DollarSign className="h-3 w-3" />
              {cost.total_cost_usd.toFixed(4)}
            </span>
          )}
          <div className="flex items-center gap-1 rounded-lg border border-emerald-500/40 bg-zinc-950 p-1">
            <span className="px-2 text-xs text-emerald-200">Kịch bản + Giọng cùng lúc</span>
            <button
              type="button"
              onClick={() => handleGenerateScript(false, true)}
              disabled={busy || !!ttsBusyId || !voiceAvailable}
              title="Đoạn nào viết xong thì tạo giọng ngay, bằng giọng đang chọn bên dưới"
              className="rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
            >
              Chạy phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleGenerateScript(true, true)}
              disabled={busy || !!ttsBusyId || !voiceAvailable}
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
                <Sparkles className="h-3.5 w-3.5" />
              )}
              {audioMode === "dubbing" ? "Kịch bản từ thoại" : "Kịch bản (AI)"}
            </span>
            <button
              type="button"
              onClick={() => handleGenerateScript(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Tạo kịch bản thiếu
            </button>
            <button
              type="button"
              onClick={() => handleGenerateScript(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Tạo lại kịch bản
            </button>
          </div>
        </div>
        {audioMode === "narration" && ownLength && <p className="w-full text-xs text-amber-300">
          Chương này giữ độ dài riêng {chapterMinutes} phút, khác cài đặt dự án ({projectMinutes} phút). Chạy tự động cũng dùng {chapterMinutes} phút cho chương này.
          {targetMinutes !== projectMinutes
            ? <> <button type="button" disabled={busy} onClick={() => selectedChapterId && projectMinutes != null && setChosenMinutes({ chapterId: selectedChapterId, value: projectMinutes })} className="text-indigo-300 underline hover:text-indigo-200 disabled:opacity-40">Chọn {projectMinutes} phút theo dự án</button>, rồi bấm “Tạo lại kịch bản” để áp dụng.</>
            : " Bấm “Tạo lại kịch bản” để áp dụng độ dài đang chọn."}
        </p>}
      </div>

      <div className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
        <h3 className="flex items-center gap-2 text-sm font-medium"><Volume2 className="h-4 w-4 text-indigo-400" />Giọng đọc (Bước 8)</h3>
        {missingAudioCount > 0 && <p className="text-xs text-amber-300">{missingAudioCount}/{segments.length} đoạn chưa có giọng đọc. Sau khi duyệt kịch bản, bấm “Tạo TTS cả chương” để nghe và dựng video.</p>}
        <TtsSettingsFields value={ttsCfg} onChange={config => { setTtsCfg(config); if (currentSeries) useAppStore.getState().setTtsDraft(currentSeries.id, config); }} disabled={busy || !!ttsBusyId} onAvailabilityChange={setVoiceAvailable} />
        <p className="text-xs text-zinc-400">Đang chọn: {voiceLabel(ttsCfg.voice)}. Bấm “Tạo TTS” để áp dụng giọng này cho audio. Dùng “Lưu giọng cho bộ truyện” để giữ lựa chọn sau khi mở lại app.</p>
        {audioMode === "dubbing" && <p className="text-xs text-zinc-400">Trong chế độ Lồng tiếng, giọng riêng đã gán cho nhân vật được ưu tiên; các câu còn lại dùng giọng mặc định ở trên.</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <button className="rounded-md border border-zinc-700 px-3 py-2 text-xs" disabled={busy || !!ttsBusyId || unsaved} onClick={saveProjectVoice}>Lưu giọng cho bộ truyện</button>
          <button className="inline-flex items-center gap-2 rounded-md bg-emerald-600 px-3 py-2 text-xs font-medium disabled:opacity-40" disabled={busy || !!ttsBusyId || unsaved || mustRegenerate || !voiceAvailable || segments.length === 0} onClick={handleSynthesizeAllTts}><Mic className="h-4 w-4" />Tạo TTS cả chương</button>
        </div>
      </div>

      {currentChapter?.summary && (
        <div className="rounded-xl border border-zinc-800 bg-zinc-900/40 p-4 text-xs">
          <div className="font-semibold text-zinc-300">
            Tóm tắt chương (ngữ cảnh cho chương sau)
          </div>
          <p className="mt-1 text-zinc-400">{currentChapter.summary}</p>
          <button className="mt-2 text-indigo-300 hover:text-indigo-200" onClick={() => useAppStore.getState().setActiveTab("story")}>Xem và sửa trong Cốt truyện →</button>
        </div>
      )}

      {/* Find & Replace + Continuous Play-All Review Toolbar */}
      {segments.length > 0 && (
        <div className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/60 p-4 text-xs">
          <audio
            ref={playAllAudioRef}
            onEnded={() => {
              if (playingIdx === null) return;
              const next = findNextPlayable(playingIdx + 1, 1);
              if (next !== null) setPlayingIdx(next);
              else stopPlayAll();
            }}
            className="hidden"
          />

          {/* Continuous Play-All Bar */}
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              {playingIdx === null ? (
                <button
                  type="button"
                  disabled={working || Object.keys(audioUrls).length === 0}
                  onClick={() => startPlayFrom(0)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3 py-1.5 font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
                >
                  <Play className="h-3.5 w-3.5 fill-current" />
                  Nghe thông suốt cả chương (Play All)
                </button>
              ) : (
                <>
                  <button
                    type="button"
                    onClick={togglePausePlayAll}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-amber-500 px-3 py-1.5 font-semibold text-zinc-950 hover:bg-amber-400"
                  >
                    {playPaused ? (
                      <Play className="h-3.5 w-3.5 fill-current" />
                    ) : (
                      <Pause className="h-3.5 w-3.5" />
                    )}
                    {playPaused ? "Tiếp tục" : "Tạm dừng"}
                  </button>
                  <button
                    type="button"
                    disabled={playingIdx <= 0}
                    onClick={() => {
                      const prev = findNextPlayable(playingIdx - 1, -1);
                      if (prev !== null) setPlayingIdx(prev);
                    }}
                    className="rounded border border-zinc-700 bg-zinc-950 p-1.5 text-zinc-200 hover:bg-zinc-800 disabled:opacity-30"
                    title="Đoạn trước"
                  >
                    <SkipBack className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    disabled={playingIdx >= segments.length - 1}
                    onClick={() => {
                      const next = findNextPlayable(playingIdx + 1, 1);
                      if (next !== null) setPlayingIdx(next);
                    }}
                    className="rounded border border-zinc-700 bg-zinc-950 p-1.5 text-zinc-200 hover:bg-zinc-800 disabled:opacity-30"
                    title="Đoạn tiếp theo"
                  >
                    <SkipForward className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={stopPlayAll}
                    className="rounded border border-zinc-700 bg-zinc-950 p-1.5 text-red-300 hover:bg-red-500/20"
                    title="Dừng phát"
                  >
                    <Square className="h-3.5 w-3.5" />
                  </button>
                  <span className="rounded bg-emerald-500/15 px-2.5 py-1 font-mono font-semibold text-emerald-300">
                    Đang đọc Đoạn #{playingIdx + 1}/{segments.length}
                  </span>
                  <button
                    type="button"
                    onClick={jumpAndEditCurrentPlaying}
                    className="inline-flex items-center gap-1 rounded border border-indigo-500/40 bg-indigo-500/15 px-2.5 py-1 font-medium text-indigo-200 hover:bg-indigo-500/25"
                  >
                    <Edit3 className="h-3 w-3" />
                    Dừng &amp; sửa ngay đoạn này
                  </button>
                </>
              )}
            </div>

            <label className="flex items-center gap-1.5 text-zinc-400">
              <span>Tốc độ nghe duyệt:</span>
              <select
                value={playbackRate}
                onChange={(e) => setPlaybackRate(Number(e.target.value))}
                className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 font-mono text-zinc-100"
              >
                {[1, 1.25, 1.5, 1.75, 2].map((r) => (
                  <option key={r} value={r}>
                    {r}x
                  </option>
                ))}
              </select>
            </label>
          </div>

          {/* Find & Replace Bar */}
          <div className="grid items-end gap-2 border-t border-zinc-800 pt-3 sm:grid-cols-12">
            <label className="space-y-1 text-zinc-400 sm:col-span-3">
              <span className="inline-flex items-center gap-1">
                <Search className="h-3 w-3" />
                Tìm từ / tên / xưng hô
              </span>
              <input
                value={findText}
                disabled={working}
                onChange={(e) => setFindText(e.target.value)}
                placeholder="vd: Lâm Phong"
                className={inputClass}
              />
            </label>
            <label className="space-y-1 text-zinc-400 sm:col-span-3">
              <span className="inline-flex items-center gap-1">
                <Replace className="h-3 w-3" />
                Thay bằng
              </span>
              <input
                value={replaceText}
                disabled={working}
                onChange={(e) => setReplaceText(e.target.value)}
                placeholder="vd: Diệp Phàm"
                className={inputClass}
              />
            </label>
            <div className="flex flex-wrap items-center gap-2 sm:col-span-6">
              <label className="flex items-center gap-1.5 text-zinc-300">
                <input
                  type="checkbox"
                  checked={caseSensitive}
                  onChange={(e) => setCaseSensitive(e.target.checked)}
                  className="accent-indigo-500"
                />
                Hoa/thường
              </label>
              {findText.trim() && (
                <span className="rounded bg-zinc-800 px-2 py-1 font-mono text-indigo-300">
                  Khớp {matchingSegmentIndices.length} đoạn
                </span>
              )}
              <button
                type="button"
                disabled={working || !findText.trim() || matchingSegmentIndices.length === 0}
                onClick={() => handleReplaceAll(false)}
                className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
              >
                Thay &amp; Lưu ({matchingSegmentIndices.length})
              </button>
              <button
                type="button"
                disabled={
                  working ||
                  !findText.trim() ||
                  matchingSegmentIndices.length === 0 ||
                  !voiceAvailable ||
                  mustRegenerate
                }
                onClick={() => handleReplaceAll(true)}
                className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-2 font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
                title="Chỉ tạo lại TTS cho đúng những đoạn vừa bị đổi chữ"
              >
                {batchReplacing ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Mic className="h-3.5 w-3.5" />
                )}
                Thay &amp; Tạo lại TTS ({matchingSegmentIndices.length})
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Script segments */}
      <div className="space-y-3">
        {segments.length === 0 ? (
          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-500">
            Chưa có đoạn kịch bản nào. Bấm <strong>Tạo kịch bản thiếu</strong> ở trên để sinh từ kết quả Bước 5–6.
          </div>
        ) : (
          segments.map((seg, idx) => (
            <div
              id={`seg-card-${seg.id}`}
              key={seg.id}
              className={`rounded-xl border p-4 transition-colors ${
                playingIdx === idx
                  ? "border-emerald-500 bg-emerald-500/10 ring-2 ring-emerald-400/50"
                  : matchingSegmentIndices.includes(idx)
                    ? "border-indigo-500/60 bg-indigo-500/5"
                    : "border-zinc-800 bg-zinc-900/50"
              }`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 text-xs">
                  <span className="rounded bg-indigo-500/20 px-2 py-0.5 font-mono font-semibold text-indigo-300">
                    Đoạn #{idx + 1}
                  </span>
                  <span className="font-mono text-[11px] text-zinc-400">
                    {seg.panel_ids.length} khung
                  </span>
                  {seg.duration_ms != null && (
                    <span className="rounded bg-zinc-800 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                      {(seg.duration_ms / 1000).toFixed(2)}s
                    </span>
                  )}
                  {seg.edited && (
                    <span className="rounded bg-emerald-500/15 px-2 py-0.5 text-[11px] text-emerald-300">
                      Đã sửa tay
                    </span>
                  )}
                  {!seg.audio_file && <span className="text-[11px] text-zinc-500">Chưa tạo giọng đọc</span>}
                </div>

                <div className="flex items-center gap-1">
                  {seg.audio_file && !dirtyIds[seg.id] && audioUrls[seg.id] && (
                    <button
                      type="button"
                      onClick={() => startPlayFrom(idx)}
                      disabled={working}
                      className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700 disabled:opacity-40"
                      title="Nghe thông suốt bắt đầu từ đoạn này"
                    >
                      <Play className="h-3 w-3 fill-current text-emerald-400" />
                      Phát từ đây
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => handleSynthesizeSegmentTts(seg)}
                    disabled={working || !!dirtyIds[seg.id] || mustRegenerate || !voiceAvailable}
                    className="inline-flex items-center gap-1 rounded bg-emerald-600/20 px-2 py-1 text-[11px] text-emerald-300 ring-1 ring-emerald-500/30 hover:bg-emerald-600/30 disabled:opacity-40"
                  >
                    {ttsBusyId === seg.id ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <Mic className="h-3 w-3" />
                    )}
                    Tạo TTS
                  </button>
                  <button
                    type="button"
                    onClick={() => handleMove(idx, -1)}
                    disabled={working || unsaved || idx === 0}
                    className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                  >
                    <ArrowUp className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleMove(idx, 1)}
                    disabled={working || unsaved || idx === segments.length - 1}
                    className="rounded p-1 text-zinc-300 hover:bg-zinc-800 disabled:opacity-30"
                  >
                    <ArrowDown className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => handleSaveSegment(seg)}
                    disabled={working}
                    className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700"
                  >
                    <Save className="h-3 w-3" />
                    Lưu
                  </button>
                  <button
                    type="button"
                    onClick={() => handleDelete(seg.id)}
                    disabled={working || unsaved}
                    className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>

              <div className="mt-3 flex flex-wrap gap-3">
                {audioMode === "dubbing" && <label className="text-xs text-zinc-400">Người nói<select disabled={working} aria-label={`Người nói đoạn ${idx + 1}`} className={inputClass} value={seg.speaker_id ?? ""} onChange={e => changeSegment(seg.id, { speaker_id: e.target.value || null })}>
                  <option value="">Người dẫn chuyện / Giọng mặc định</option>{speakers.map(c => <option key={c.id} value={c.id}>{c.profile.vietnamese_name || c.name}</option>)}
                </select></label>}
                <label className="text-xs text-zinc-400">Cảm xúc<input disabled={working} aria-label={`Cảm xúc đoạn ${idx + 1}`} className={inputClass} list="script-emotions" value={seg.emotion} onChange={e => changeSegment(seg.id, { emotion: e.target.value })} /></label>
              </div>
              <textarea
                rows={3}
                disabled={working}
                value={seg.text}
                onChange={(e) => changeSegment(seg.id, { text: e.target.value })}
                className="mt-3 w-full rounded-lg border border-zinc-800 bg-zinc-950 p-3 text-sm leading-relaxed text-zinc-100 focus:border-indigo-500 focus:outline-none"
              />

              {seg.audio_file && !dirtyIds[seg.id] && audioUrls[seg.id] && (
                <div className="mt-2.5">
                  <p className="mb-1 text-xs text-zinc-400">Giọng của audio này: {voiceLabel(seg.audio_voice)}{seg.audio_engine ? ` · ${seg.audio_engine}` : ""}</p>
                  {!seg.audio_config ? <p className="mb-1 text-xs text-amber-300">Audio cũ chưa có thông tin xác nhận giọng. Tạo lại TTS để cập nhật.</p>
                    : !sameTtsConfig(seg.audio_config, ttsCfg) && <p className="mb-1 text-xs text-amber-300">Thiết lập đang chọn khác với audio này. Bấm “Tạo TTS” để áp dụng.</p>}
                  <audio
                    controls
                    src={audioUrls[seg.id]}
                    className="h-8 w-full"
                  />
                </div>
              )}

              {audioMode === "narration" && <div className="mt-2.5 flex gap-2">
                <input
                  value={rewriteInstructions[seg.id] ?? ""}
                  onChange={(e) =>
                    setRewriteInstructions((prev) => ({
                      ...prev,
                      [seg.id]: e.target.value,
                    }))
                  }
                  placeholder="Yêu cầu viết lại đoạn này (vd: kịch tính hơn, rút ngắn 1/2)..."
                  className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 placeholder-zinc-500"
                />
                <button
                  type="button"
                  onClick={() => handleRewriteSegment(seg)}
                  disabled={working || unsaved}
                  className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
                >
                  {rewritingId === seg.id ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <RefreshCw className="h-3.5 w-3.5" />
                  )}
                  Viết lại đoạn
                </button>
              </div>}
            </div>
          ))
        )}
      </div>
    </div>
  );
}
