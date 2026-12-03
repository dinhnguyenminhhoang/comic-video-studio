import { useCallback, useEffect, useMemo, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronUp,
  CloudUpload,
  Copy,
  ExternalLink,
  Film,
  FolderOpen,
  Loader2,
  Play,
  Plus,
  Save,
  Scissors,
  Sparkles,
  Trash2,
  Upload,
} from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { defaultShortsSettings, defaultVideoCard } from "../lib/projectSettings";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type BatchShortsDriveUploadResult,
  type DriveUploadRecord,
  type FfmpegCapabilities,
  type GoogleDriveStatus,
  type ShortClipSpec,
  type ShortsPlanDocument,
  type ShortsSettings,
  type TimelineDocument,
  type TimelineSegment,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { ShortsSettingsFields } from "./ShortsSettingsFields";
import { VideoCardFields } from "./VideoCardFields";

function segTotalMs(seg: TimelineSegment): number {
  return Math.max(400, seg.duration_ms + seg.pause_ms);
}

function computeSpanMs(segments: TimelineSegment[], startIdx: number, endIdx: number): number {
  if (segments.length === 0 || startIdx > endIdx) return 0;
  let total = 0;
  const s = Math.max(0, startIdx);
  const e = Math.min(segments.length - 1, endIdx);
  for (let i = s; i <= e; i += 1) {
    total += segTotalMs(segments[i]);
  }
  return total;
}

function hydrateShortsSettings(raw?: Partial<ShortsSettings> | null): ShortsSettings {
  const base = defaultShortsSettings();
  if (!raw) return base;
  return {
    ...base,
    ...raw,
    intro: { ...defaultVideoCard(), ...raw.intro },
    outro: { ...defaultVideoCard(), ...raw.outro },
  };
}

export function ShortsView() {
  const chapterId = useAppStore((s) => s.selectedChapterId);
  return <ChapterShortsView key={chapterId ?? "none"} />;
}

function ChapterShortsView() {
  const {
    selectedChapterId,
    selectedSeriesId,
    seriesList,
    setSeriesList,
    setPublishMode,
    setActiveTab,
  } = useAppStore();
  const series = seriesList.find((s) => s.id === selectedSeriesId) ?? null;
  const automaticRun = useAppStore((s) =>
    s.autoRuns.find(
      (r) =>
        r.chapter_id === s.selectedChapterId &&
        (r.status === "queued" || r.status === "running")
    )
  );

  const [timeline, setTimeline] = useState<TimelineDocument | null>(null);
  const [plan, setPlan] = useState<ShortsPlanDocument | null>(null);
  const [draftSettings, setDraftSettings] = useState<ShortsSettings>(() =>
    hydrateShortsSettings(series?.project_settings?.shorts)
  );
  const [caps, setCaps] = useState<FfmpegCapabilities | null>(null);
  const [loading, setLoading] = useState(true);
  const [manualBusy, setBusy] = useState(false);
  const [renderingClipId, setRenderingClipId] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [showSettings, setShowSettings] = useState(true);
  const [expandedCardClipId, setExpandedCardClipId] = useState<string | null>(null);
  const [previewClipId, setPreviewClipId] = useState<string | null>(null);
  const [videoVersion, setVideoVersion] = useState(0);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [driveStatus, setDriveStatus] = useState<GoogleDriveStatus | null>(null);
  const [driveUploads, setDriveUploads] = useState<DriveUploadRecord[]>([]);
  const [uploadingDrive, setUploadingDrive] = useState(false);
  const [cleaningLocal, setCleaningLocal] = useState(false);
  const [lastDriveBatch, setLastDriveBatch] =
    useState<BatchShortsDriveUploadResult | null>(null);

  const busy = manualBusy || !!automaticRun;

  const loadState = useCallback(async () => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setTimeline(null);
      setPlan(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    try {
      const [tl, existingPlan, ffmpegCaps, gdrive, uploads] = await Promise.all([
        tauriApi.getChapterTimeline(selectedChapterId),
        tauriApi.getChapterShortsPlan(selectedChapterId),
        tauriApi.getFfmpegCapabilities(),
        tauriApi.getGoogleDriveStatus().catch(() => null),
        tauriApi.listChapterDriveUploads(selectedChapterId).catch(() => []),
      ]);
      setTimeline(tl);
      setPlan(existingPlan);
      setCaps(ffmpegCaps);
      setDriveStatus(gdrive);
      setDriveUploads(uploads);
      if (existingPlan) {
        setDraftSettings(hydrateShortsSettings(existingPlan.settings));
        const firstRendered = existingPlan.clips.find((c) => c.output_abs_path);
        if (firstRendered) setPreviewClipId(firstRendered.id);
      } else {
        setDraftSettings(hydrateShortsSettings(series?.project_settings?.shorts));
      }
    } catch (err) {
      setNotice(`Lỗi tải dữ liệu Video Short: ${String(err)}`);
    } finally {
      setLoading(false);
    }
  }, [selectedChapterId, series?.project_settings?.shorts]);

  useEffect(() => {
    loadState();
  }, [loadState]);

  const timelineStale = useMemo(() => {
    if (!timeline || !plan || plan.clips.length === 0) return false;
    // Compare clip body bounds against current timeline length as a quick check
    const maxIdx = timeline.segments.length - 1;
    return plan.clips.some((c) => c.end_segment_idx > maxIdx);
  }, [timeline, plan]);

  const driveUploadByClipId = useMemo(() => {
    const map = new Map<string, DriveUploadRecord>();
    for (const u of driveUploads) {
      if (u.kind === "short" && u.clip_id && !map.has(u.clip_id)) {
        map.set(u.clip_id, u);
      }
    }
    return map;
  }, [driveUploads]);

  const cleanableShortUploadsCount = useMemo(
    () =>
      Array.from(driveUploadByClipId.values()).filter(
        (u) => u.local_exists && !u.local_deleted_at
      ).length,
    [driveUploadByClipId]
  );

  const handlePlan = async (forceAi = false) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(
      draftSettings.use_ai_cuts
        ? "Đang phân tích điểm cắt cao trào bằng AI & thuật toán nhịp…"
        : "Đang cắt phân đoạn theo nhịp cao trào thông minh…"
    );
    try {
      const nextPlan = await tauriApi.planChapterShorts(
        selectedChapterId,
        draftSettings,
        forceAi
      );
      setPlan(nextPlan);
      setDraftSettings(hydrateShortsSettings(nextPlan.settings));
      setNotice(
        `Đã chia ${nextPlan.clips.length} Video Short (${
          nextPlan.planner_source === "ai" ? "AI" : "Thuật toán nhịp kịch tính"
        }).${nextPlan.planner_note ? ` ${nextPlan.planner_note}` : ""}`
      );
    } catch (err) {
      setNotice(`Lỗi phân tích Video Short: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSavePlan = async () => {
    if (!isTauriRuntime() || !plan) return;
    setBusy(true);
    try {
      const saved = await tauriApi.saveChapterShortsPlan({
        ...plan,
        settings: draftSettings,
      });
      setPlan(saved);
      setNotice("Đã lưu phương án cắt Video Short.");
    } catch (err) {
      setNotice(`Lỗi lưu phương án: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSaveAsSeriesDefault = async () => {
    if (!isTauriRuntime() || !series) return;
    setBusy(true);
    try {
      const saved = await tauriApi.saveProjectSettings({
        seriesId: series.id,
        name: series.name,
        sourceLang: series.source_lang,
        readingDir: series.reading_dir,
        stylePrompt: series.style_prompt,
        audioMode: series.audio_mode,
        settings: {
          ...series.project_settings,
          shorts: draftSettings,
        },
      });
      setSeriesList(
        useAppStore
          .getState()
          .seriesList.map((s) => (s.id === saved.id ? saved : s))
      );
      setNotice("Đã lưu cấu hình Video Short làm mặc định cho cả bộ truyện.");
    } catch (err) {
      setNotice(`Lỗi lưu mặc định bộ truyện: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRender = async (clipIds: string[] | null) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setRenderingClipId(clipIds && clipIds.length === 1 ? clipIds[0] : "all");
    setNotice(
      clipIds
        ? "Đang xuất Video Short đã chọn…"
        : "Đang xuất toàn bộ Video Short (tận dụng cache khung hình & giọng đọc)…"
    );
    try {
      if (plan) {
        const saved = await tauriApi.saveChapterShortsPlan({
          ...plan,
          settings: draftSettings,
        });
        setPlan(saved);
      } else {
        const planned = await tauriApi.planChapterShorts(
          selectedChapterId,
          draftSettings,
          false
        );
        setPlan(planned);
      }
      const res = await tauriApi.renderChapterShorts(selectedChapterId, clipIds);
      const updatedPlan = await tauriApi.getChapterShortsPlan(selectedChapterId);
      if (updatedPlan) setPlan(updatedPlan);
      setVideoVersion((v) => v + 1);
      const firstReady = res.clips.find((c) => c.output_abs_path && (!clipIds || clipIds.includes(c.id)));
      if (firstReady) setPreviewClipId(firstReady.id);
      setNotice(
        `Đã xuất xong (${res.encoder_used}): ${res.rendered_count} video mới, tái sử dụng ${res.reused_count} video cache.`
      );
    } catch (err) {
      setNotice(`Lỗi xuất Video Short: ${String(err)}`);
    } finally {
      setBusy(false);
      setRenderingClipId(null);
    }
  };

  const refreshDriveAndPlan = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const [updatedPlan, uploads] = await Promise.all([
      tauriApi.getChapterShortsPlan(selectedChapterId).catch(() => null),
      tauriApi.listChapterDriveUploads(selectedChapterId).catch(() => []),
    ]);
    if (updatedPlan) setPlan(updatedPlan);
    setDriveUploads(uploads);
  };

  const handleUploadShortsToDrive = async (clipIds: string[] | null) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setUploadingDrive(true);
    setNotice(
      clipIds?.length === 1
        ? "Đang đẩy Video Short lên Google Drive..."
        : "Đang đẩy toàn bộ Video Short lên Google Drive..."
    );
    try {
      const res = await tauriApi.uploadChapterShortsToDrive({
        chapterId: selectedChapterId,
        clipIds,
      });
      setLastDriveBatch(res);
      await refreshDriveAndPlan();
      const deletedNote =
        res.deleted_local_count > 0
          ? ` (đã tự xóa ${res.deleted_local_count} file local)`
          : "";
      const failedNote = res.failed > 0 ? ` · ${res.failed} lỗi` : "";
      setNotice(
        `Đã đẩy ${res.succeeded} Video Short lên Google Drive${deletedNote}${failedNote}!`
      );
    } catch (err) {
      setNotice(`Lỗi đẩy Video Short lên Drive: ${String(err)}`);
    } finally {
      setUploadingDrive(false);
    }
  };

  const handleCleanupLocalShorts = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setCleaningLocal(true);
    try {
      const preview = await tauriApi.previewUploadedLocalCleanup({
        chapterId: selectedChapterId,
        includeRenderCache: true,
      });
      const mb = (
        (preview.short_bytes + preview.cache_bytes) /
        (1024 * 1024)
      ).toFixed(1);
      const ok = await confirmDialog({
        title: "Dọn file Video Short đã đẩy lên Drive",
        message: `Xóa ${cleanableShortUploadsCount} Video Short đã xác nhận có trên Google Drive cùng cache render tạm của chương này (~${mb} MB)? Cấu hình phân đoạn và link Drive vẫn được giữ nguyên.`,
        confirmLabel: "Dọn file local",
        danger: true,
      });
      if (!ok) return;
      const res = await tauriApi.cleanupUploadedLocalFiles({
        chapterId: selectedChapterId,
        includeRenderCache: true,
        kindFilter: "short",
      });
      await refreshDriveAndPlan();
      const freedMb = (res.freed_bytes / (1024 * 1024)).toFixed(1);
      const deletedCount = res.deleted_shorts + res.deleted_srts;
      setNotice(
        `Đã xóa ${deletedCount} file local & ${res.deleted_cache_dirs} thư mục cache (giải phóng ${freedMb} MB).`
      );
    } catch (err) {
      setNotice(`Lỗi dọn file local: ${String(err)}`);
    } finally {
      setCleaningLocal(false);
    }
  };

  const handleDeleteClipVideo = async (clip: ShortClipSpec) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    const ok = await confirmDialog({
      title: `Xóa file Video Short Phần ${clip.index}`,
      message: "Xóa file MP4 & SRT đã xuất của phân đoạn này? Bạn vẫn giữ lại cấu hình để xuất lại bất cứ lúc nào.",
      confirmLabel: "Xóa file",
      danger: true,
    });
    if (!ok) return;
    setBusy(true);
    try {
      const updated = await tauriApi.deleteShortClipVideo(selectedChapterId, clip.id);
      setPlan(updated);
      if (previewClipId === clip.id) setPreviewClipId(null);
      setNotice(`Đã xóa file MP4 Phần ${clip.index}.`);
    } catch (err) {
      setNotice(`Lỗi xóa file: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const updateClip = (clipId: string, patch: Partial<ShortClipSpec>) => {
    if (!plan || !timeline) return;
    setPlan({
      ...plan,
      planner_source: "manual",
      clips: plan.clips.map((c) => {
        if (c.id !== clipId) return c;
        const next = { ...c, ...patch };
        next.body_duration_ms = computeSpanMs(
          timeline.segments,
          next.start_segment_idx,
          next.end_segment_idx
        );
        return next;
      }),
    });
  };

  const addManualClip = () => {
    if (!timeline || timeline.segments.length === 0) return;
    const baseClips = plan?.clips ?? [];
    const lastEnd = baseClips.length > 0 ? baseClips[baseClips.length - 1].end_segment_idx : -1;
    const startIdx = Math.min(lastEnd + 1, timeline.segments.length - 1);
    const endIdx = Math.min(startIdx + 2, timeline.segments.length - 1);
    const nextIdx = baseClips.length + 1;
    const newClip: ShortClipSpec = {
      id: `short_manual_${Date.now().toString(36)}`,
      index: nextIdx,
      enabled: true,
      hook_title: timeline.segments[startIdx].text.slice(0, 48).trim() || `Phần ${nextIdx}`,
      caption: `${series?.name ?? "Truyện tranh"} — Phần ${nextIdx} #truyentranh #shorts`,
      cut_reason: "Phân đoạn thêm thủ công",
      start_segment_idx: startIdx,
      end_segment_idx: endIdx,
      body_duration_ms: computeSpanMs(timeline.segments, startIdx, endIdx),
    };
    const nextPlan: ShortsPlanDocument = plan
      ? {
          ...plan,
          planner_source: "manual",
          clips: [...plan.clips, newClip],
        }
      : {
          chapter_id: selectedChapterId ?? "",
          source_timeline_hash: "",
          planner_source: "manual",
          settings: draftSettings,
          clips: [newClip],
        };
    setPlan(nextPlan);
  };

  const removeClipSpec = (clipId: string) => {
    if (!plan) return;
    setPlan({
      ...plan,
      planner_source: "manual",
      clips: plan.clips
        .filter((c) => c.id !== clipId)
        .map((c, i) => ({ ...c, index: i + 1 })),
    });
  };

  const copyCaption = async (clip: ShortClipSpec) => {
    try {
      await navigator.clipboard.writeText(clip.caption);
      setCopiedId(clip.id);
      window.setTimeout(() => setCopiedId((id) => (id === clip.id ? null : id)), 1500);
    } catch {
      // Clipboard may be unavailable in restricted contexts
    }
  };

  if (!selectedChapterId) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn bộ truyện và chương trước khi cắt Video Short.
      </div>
    );
  }

  if (loading) {
    return (
      <div className="flex items-center gap-2 rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        <Loader2 className="h-4 w-4 animate-spin" />
        Đang tải dữ liệu Video Short…
      </div>
    );
  }

  if (!timeline || timeline.segments.length === 0) {
    return (
      <div className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-300">
        <p>
          Chương này chưa có Timeline (hoặc chưa có kịch bản &amp; giọng đọc). Video Short cắt trực tiếp từ các phân đoạn của Timeline Bước 9 để đạt hiệu suất tối đa 100%.
        </p>
        <button
          type="button"
          onClick={() => setActiveTab("timeline")}
          className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500"
        >
          <Film className="h-3.5 w-3.5" />
          Sang Bước 9 · Xuất video để Đồng bộ Timeline
        </button>
      </div>
    );
  }

  const enabledCount = plan?.clips.filter((c) => c.enabled).length ?? 0;
  const renderedClips = plan?.clips.filter((c) => c.output_abs_path) ?? [];
  const previewClip =
    plan?.clips.find((c) => c.id === previewClipId && c.output_abs_path) ??
    renderedClips[0] ??
    null;

  return (
    <div className="space-y-4">
      {automaticRun && (
        <p role="status" className="text-xs text-amber-300">
          Chương đang {automaticRun.status === "queued" ? "chờ" : "chạy"} trong Tiến trình tự động. Chờ lượt hiện tại xong hoặc hủy trước khi chỉnh Video Short.
        </p>
      )}
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}
      {lastDriveBatch && lastDriveBatch.folder_url && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-4 py-2 text-xs text-emerald-200">
          <span>
            Google Drive: đã đồng bộ <strong>{lastDriveBatch.succeeded}</strong> Video Short vào thư mục chương.
          </span>
          <a
            href={lastDriveBatch.folder_url}
            target="_blank"
            rel="noreferrer"
            className="inline-flex items-center gap-1 font-medium text-emerald-300 underline hover:text-emerald-100"
          >
            Mở thư mục Drive
            <ExternalLink className="h-3.5 w-3.5" />
          </a>
        </div>
      )}
      {timelineStale && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 px-4 py-2 text-xs text-amber-200">
          <span className="inline-flex items-center gap-1.5">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            Timeline Bước 9 đã thay đổi so với phương án Short hiện tại. Hãy bấm &quot;Phân tích &amp; cắt lại&quot; để đồng bộ.
          </span>
          <button
            type="button"
            disabled={busy}
            onClick={() => handlePlan(false)}
            className="rounded bg-amber-500 px-2.5 py-1 font-semibold text-black hover:bg-amber-400 disabled:opacity-40"
          >
            Cắt lại ngay
          </button>
        </div>
      )}

      {/* Top Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex flex-wrap items-center gap-2 text-xs text-zinc-400">
          <span className="rounded bg-zinc-800 px-2 py-1 font-mono text-[11px] text-zinc-200">
            Nguồn: {timeline.segments.length} đoạn ({(timeline.segments.reduce((a, s) => a + segTotalMs(s), 0) / 1000).toFixed(0)}s)
          </span>
          <span className="rounded bg-zinc-800 px-2 py-1 font-mono text-[11px] text-indigo-300">
            {draftSettings.aspect === "vertical9x16" ? "9:16 Dọc (1080×1920)" : `16:9 Ngang (${timeline.width}×${timeline.height})`}
          </span>
          {caps?.ffmpeg_path && (
            <span className="rounded bg-emerald-500/15 px-2 py-1 font-mono text-[11px] text-emerald-300">
              {caps.recommended_encoder}
            </span>
          )}
          {plan && (
            <span className="font-mono text-[11px] text-zinc-300">
              {plan.clips.length} phần ({renderedClips.length} đã xuất)
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => handlePlan(true)}
            className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
          >
            {busy && !renderingClipId ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Scissors className="h-3.5 w-3.5 text-indigo-400" />
            )}
            Phân tích &amp; cắt Short
          </button>

          <button
            type="button"
            disabled={busy || !plan}
            onClick={handleSavePlan}
            className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
          >
            <Save className="h-3.5 w-3.5" />
            Lưu phương án
          </button>

          <button
            type="button"
            disabled={busy || (plan ? enabledCount === 0 : false)}
            onClick={() => handleRender(null)}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            {renderingClipId === "all" ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Sparkles className="h-3.5 w-3.5" />
            )}
            Xuất tất cả Short ({plan ? enabledCount : "Tự cắt"})
          </button>

          {renderedClips.length > 0 && (
            <>
              <button
                type="button"
                onClick={() => {
                  const target = renderedClips[0].output_abs_path;
                  if (target) revealItemInDir(target).catch(() => {});
                }}
                className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
              >
                <FolderOpen className="h-3.5 w-3.5" />
                Mở thư mục
              </button>
              <button
                type="button"
                disabled={busy || uploadingDrive || !driveStatus?.configured}
                onClick={() => handleUploadShortsToDrive(null)}
                title={
                  driveStatus?.configured
                    ? "Đẩy toàn bộ Video Short đã xuất lên Google Drive (shorts/<Bộ truyện>/Chương ...)"
                    : "Chưa cấu hình Google Drive (vào tab Cài đặt)"
                }
                className="inline-flex items-center gap-1.5 rounded-md bg-teal-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-teal-500 disabled:opacity-40"
              >
                {uploadingDrive ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <CloudUpload className="h-3.5 w-3.5" />
                )}
                Đẩy Drive tất cả Short
              </button>
              {cleanableShortUploadsCount > 0 && (
                <button
                  type="button"
                  disabled={busy || uploadingDrive || cleaningLocal}
                  onClick={handleCleanupLocalShorts}
                  title="Xóa bản local của các Video Short đã xác nhận có trên Google Drive"
                  className="inline-flex items-center gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs font-medium text-amber-200 hover:bg-amber-500/20 disabled:opacity-40"
                >
                  {cleaningLocal ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Trash2 className="h-3.5 w-3.5" />
                  )}
                  Dọn file đã lên Drive ({cleanableShortUploadsCount})
                </button>
              )}
              <button
                type="button"
                onClick={() => {
                  setPublishMode("shorts");
                  setActiveTab("publish");
                }}
                className="inline-flex items-center gap-1.5 rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500"
              >
                <Upload className="h-3.5 w-3.5" />
                Đăng Short lên YouTube
              </button>
            </>
          )}
          {renderedClips.length === 0 && cleanableShortUploadsCount > 0 && (
            <button
              type="button"
              disabled={busy || cleaningLocal}
              onClick={handleCleanupLocalShorts}
              className="inline-flex items-center gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs font-medium text-amber-200 hover:bg-amber-500/20 disabled:opacity-40"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Dọn cache / file đã lên Drive
            </button>
          )}
        </div>
      </div>

      {/* Collapsible Short Configuration & Separate Intro/Outro */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            type="button"
            onClick={() => setShowSettings((v) => !v)}
            className="inline-flex items-center gap-2 text-sm font-semibold text-white"
          >
            {showSettings ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
            Tùy chọn Video Short, Mở đầu &amp; Kết thúc riêng (khác video chính)
          </button>
          {series && (
            <button
              type="button"
              disabled={busy}
              onClick={handleSaveAsSeriesDefault}
              className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
            >
              Lưu làm mặc định bộ truyện
            </button>
          )}
        </div>
        {showSettings && (
          <div className="mt-4 border-t border-zinc-800 pt-4">
            <ShortsSettingsFields
              compactCards
              value={draftSettings}
              onChange={setDraftSettings}
            />
          </div>
        )}
      </section>

      {/* Main Workspace: Segments List + Vertical/Horizontal Preview */}
      <div className="grid gap-4 lg:grid-cols-12">
        <div className="space-y-3 lg:col-span-7">
          <div className="flex items-center justify-between">
            <h3 className="text-sm font-semibold text-white">
              Danh sách phân đoạn Short ({plan?.clips.length ?? 0})
            </h3>
            <button
              type="button"
              disabled={busy}
              onClick={addManualClip}
              className="inline-flex items-center gap-1 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
            >
              <Plus className="h-3.5 w-3.5" />
              Thêm phân đoạn thủ công
            </button>
          </div>

          {!plan || plan.clips.length === 0 ? (
            <div className="rounded-xl border border-dashed border-zinc-800 bg-zinc-900/40 p-6 text-center text-xs text-zinc-400">
              Bấm <strong>&quot;Phân tích &amp; cắt Short&quot;</strong> để AI/thuật toán tự chia chương thành từng phân đoạn Short hấp dẫn đúng điểm cao trào, hoặc bấm <strong>&quot;Thêm phân đoạn thủ công&quot;</strong>.
            </div>
          ) : (
            <div className="space-y-3">
              {plan.clips.map((clip) => {
                const bodySec = (clip.body_duration_ms / 1000).toFixed(1);
                const hasCustomCard =
                  !!clip.intro_override?.enabled || !!clip.outro_override?.enabled;
                const cardExpanded = expandedCardClipId === clip.id;
                const driveRec = driveUploadByClipId.get(clip.id);
                return (
                  <div
                    key={clip.id}
                    className={`rounded-xl border p-3.5 text-xs transition-colors ${
                      clip.enabled
                        ? "border-zinc-800 bg-zinc-900/60"
                        : "border-zinc-800/60 bg-zinc-950/40 opacity-65"
                    }`}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <label className="inline-flex cursor-pointer items-center gap-2 font-semibold text-white">
                        <input
                          type="checkbox"
                          checked={clip.enabled}
                          onChange={(e) => updateClip(clip.id, { enabled: e.target.checked })}
                          className="h-4 w-4 accent-indigo-500"
                        />
                        <span>Phần {clip.index}</span>
                        <span className="rounded bg-zinc-800 px-1.5 py-0.5 font-mono text-[11px] font-normal text-indigo-300">
                          Đoạn #{clip.start_segment_idx + 1} → #{clip.end_segment_idx + 1} · {bodySec}s
                        </span>
                        {clip.output_abs_path ? (
                          <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] text-emerald-300">
                            Đã xuất
                          </span>
                        ) : driveRec?.local_deleted_at ? (
                          <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] text-amber-300">
                            Đã dọn máy · Còn trên Drive
                          </span>
                        ) : null}
                        {driveRec && (
                          <a
                            href={driveRec.web_view_link}
                            target="_blank"
                            rel="noreferrer"
                            className="inline-flex items-center gap-0.5 rounded bg-teal-500/15 px-1.5 py-0.5 text-[10px] text-teal-300 hover:text-teal-100"
                          >
                            Đã lên Drive
                            <ExternalLink className="h-2.5 w-2.5" />
                          </a>
                        )}
                      </label>

                      <div className="flex flex-wrap items-center gap-1.5">
                        {clip.output_abs_path && (
                          <button
                            type="button"
                            onClick={() => setPreviewClipId(clip.id)}
                            className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700"
                          >
                            <Play className="h-3 w-3" />
                            Xem
                          </button>
                        )}
                        {clip.output_abs_path && (
                          <button
                            type="button"
                            disabled={busy || uploadingDrive || !driveStatus?.configured}
                            onClick={() => handleUploadShortsToDrive([clip.id])}
                            title={
                              driveStatus?.configured
                                ? "Đẩy Video Short này lên Google Drive"
                                : "Chưa cấu hình Google Drive"
                            }
                            className="inline-flex items-center gap-1 rounded bg-teal-600 px-2 py-1 text-[11px] font-medium text-white hover:bg-teal-500 disabled:opacity-40"
                          >
                            <CloudUpload className="h-3 w-3" />
                            Đẩy Drive
                          </button>
                        )}
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => handleRender([clip.id])}
                          className="inline-flex items-center gap-1 rounded bg-indigo-600 px-2.5 py-1 text-[11px] font-medium text-white hover:bg-indigo-500 disabled:opacity-40"
                        >
                          {renderingClipId === clip.id ? (
                            <Loader2 className="h-3 w-3 animate-spin" />
                          ) : (
                            <Film className="h-3 w-3" />
                          )}
                          {clip.output_abs_path ? "Xuất lại" : "Xuất phần này"}
                        </button>
                        {clip.output_abs_path && (
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => handleDeleteClipVideo(clip)}
                            title="Xóa file MP4 đã xuất"
                            className="rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-red-300"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        )}
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => removeClipSpec(clip.id)}
                          className="rounded px-1.5 py-1 text-[11px] text-zinc-500 hover:bg-zinc-800 hover:text-red-300"
                        >
                          Bỏ
                        </button>
                      </div>
                    </div>

                    {clip.cut_reason && (
                      <p className="mt-1.5 text-[11px] italic text-zinc-400">{clip.cut_reason}</p>
                    )}

                    <div className="mt-2.5 grid gap-2 sm:grid-cols-2">
                      <label className="block space-y-1">
                        <span className="text-[11px] text-zinc-400">Từ đoạn</span>
                        <select
                          value={clip.start_segment_idx}
                          onChange={(e) => {
                            const s = Number(e.target.value);
                            const end = Math.max(s, clip.end_segment_idx);
                            updateClip(clip.id, {
                              start_segment_idx: s,
                              end_segment_idx: end,
                            });
                          }}
                          className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                        >
                          {timeline.segments.map((seg, i) => (
                            <option key={seg.segment_id} value={i}>
                              #{i + 1} ({(segTotalMs(seg) / 1000).toFixed(1)}s) — {seg.text.slice(0, 42)}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="block space-y-1">
                        <span className="text-[11px] text-zinc-400">Đến đoạn</span>
                        <select
                          value={clip.end_segment_idx}
                          onChange={(e) => {
                            const end = Math.max(clip.start_segment_idx, Number(e.target.value));
                            updateClip(clip.id, { end_segment_idx: end });
                          }}
                          className="w-full rounded border border-zinc-800 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                        >
                          {timeline.segments.map((seg, i) => (
                            <option
                              key={seg.segment_id}
                              value={i}
                              disabled={i < clip.start_segment_idx}
                            >
                              #{i + 1} ({(segTotalMs(seg) / 1000).toFixed(1)}s) — {seg.text.slice(0, 42)}
                            </option>
                          ))}
                        </select>
                      </label>
                    </div>

                    <label className="mt-2.5 block space-y-1">
                      <span className="text-[11px] text-zinc-400">
                        Tiêu đề Hook sáng tạo (hiển thị trên đầu video)
                      </span>
                      <input
                        type="text"
                        value={clip.hook_title}
                        onChange={(e) => updateClip(clip.id, { hook_title: e.target.value })}
                        placeholder="Ví dụ: Cú lật kèo khiến cả tông môn chết lặng!"
                        className="w-full rounded border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 focus:border-indigo-500 focus:outline-none"
                      />
                    </label>

                    <div className="mt-2 space-y-1">
                      <div className="flex items-center justify-between">
                        <span className="text-[11px] text-zinc-400">Caption &amp; Hashtag đăng bài</span>
                        <button
                          type="button"
                          onClick={() => copyCaption(clip)}
                          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-indigo-300 hover:bg-zinc-800"
                        >
                          {copiedId === clip.id ? (
                            <>
                              <Check className="h-3 w-3 text-emerald-400" /> Đã chép
                            </>
                          ) : (
                            <>
                              <Copy className="h-3 w-3" /> Chép caption
                            </>
                          )}
                        </button>
                      </div>
                      <textarea
                        rows={2}
                        value={clip.caption}
                        onChange={(e) => updateClip(clip.id, { caption: e.target.value })}
                        className="w-full rounded border border-zinc-800 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-200 focus:border-indigo-500 focus:outline-none"
                      />
                    </div>

                    <div className="mt-2 border-t border-zinc-800/80 pt-2">
                      <button
                        type="button"
                        onClick={() =>
                          setExpandedCardClipId(cardExpanded ? null : clip.id)
                        }
                        className="inline-flex items-center gap-1 text-[11px] text-zinc-400 hover:text-zinc-200"
                      >
                        {cardExpanded ? (
                          <ChevronUp className="h-3 w-3" />
                        ) : (
                          <ChevronDown className="h-3 w-3" />
                        )}
                        Tùy chỉnh Mở đầu / Kết thúc riêng cho riêng Phần {clip.index}
                        {hasCustomCard && (
                          <span className="ml-1 rounded bg-indigo-500/20 px-1.5 py-0.5 text-[10px] text-indigo-300">
                            Đang ghi đè
                          </span>
                        )}
                      </button>

                      {cardExpanded && (
                        <div className="mt-2 grid gap-2 sm:grid-cols-2">
                          <VideoCardFields
                            compact
                            title={`Mở đầu riêng Phần ${clip.index}`}
                            subtitle="Bật để ghi đè Mở đầu Short mặc định"
                            placeholder="{hook}"
                            value={clip.intro_override ?? defaultVideoCard()}
                            onChange={(card) =>
                              updateClip(clip.id, {
                                intro_override: card.enabled ? card : null,
                              })
                            }
                            extraPlaceholders={["{part}", "{total}", "{hook}"]}
                          />
                          <VideoCardFields
                            compact
                            title={`Kết thúc riêng Phần ${clip.index}`}
                            subtitle="Bật để ghi đè Kết thúc Short mặc định"
                            placeholder="Xem tiếp phần {part}…"
                            value={clip.outro_override ?? defaultVideoCard()}
                            onChange={(card) =>
                              updateClip(clip.id, {
                                outro_override: card.enabled ? card : null,
                              })
                            }
                            extraPlaceholders={["{part}", "{total}", "{hook}"]}
                          />
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        {/* Preview Player */}
        <div className="lg:col-span-5">
          <div className="sticky top-0 rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 space-y-3">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold text-white">
                Xem trước Video Short{previewClip ? ` · Phần ${previewClip.index}` : ""}
              </h3>
              {previewClip?.output_abs_path && (
                <button
                  type="button"
                  onClick={() => revealItemInDir(previewClip.output_abs_path!).catch(() => {})}
                  className="text-[11px] text-indigo-300 underline hover:text-indigo-100"
                >
                  Mở file
                </button>
              )}
            </div>

            {previewClip?.output_abs_path ? (
              <div className="space-y-2">
                <div className="flex justify-center rounded-lg bg-black p-2">
                  <video
                    key={`${previewClip.id}-${videoVersion}`}
                    controls
                    src={`${toAssetUrl(previewClip.output_abs_path)}?v=${videoVersion}`}
                    className={
                      draftSettings.aspect === "vertical9x16"
                        ? "max-h-[520px] aspect-[9/16] rounded bg-black"
                        : "aspect-video w-full rounded bg-black"
                    }
                  />
                </div>
                <div className="flex flex-wrap justify-between font-mono text-[11px] text-zinc-400">
                  <span className="truncate max-w-[75%]">{previewClip.output_abs_path}</span>
                  <span>
                    {previewClip.rendered_duration_ms
                      ? `${(previewClip.rendered_duration_ms / 1000).toFixed(1)}s`
                      : ""}
                  </span>
                </div>
              </div>
            ) : (
              <div
                className={`flex items-center justify-center rounded-lg border border-dashed border-zinc-800 bg-zinc-950 p-6 text-center text-xs text-zinc-500 ${
                  draftSettings.aspect === "vertical9x16" ? "mx-auto aspect-[9/16] max-h-[460px]" : "aspect-video"
                }`}
              >
                Xuất một hoặc tất cả Video Short để xem trực tiếp tại đây.
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
