import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Clapperboard,
  CloudUpload,
  Cpu,
  ExternalLink,
  FileText,
  Film,
  ImagePlus,
  Loader2,
  Music,
  RefreshCw,
  Save,
  Scissors,
  Subtitles,
  Trash2,
} from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type Compilation,
  type DriveUploadRecord,
  type FfmpegCapabilities,
  type GoogleDriveStatus,
  type GoogleDriveUploadResult,
  type LogoPosition,
  type MotionPreset,
  type RenderResult,
  type ShortsPlanDocument,
  type ShortsSettings,
  type TimelineDocument,
  type VideoResolution,
} from "../lib/tauriApi";

const RESOLUTION_PRESETS: Array<{ value: VideoResolution; label: string; shortLabel: string; width: number; height: number }> = [
  { value: "uhd4k", label: "4K UHD (3840×2160)", shortLabel: "4K", width: 3840, height: 2160 },
  { value: "qhd2k", label: "2K QHD (2560×1440)", shortLabel: "2K", width: 2560, height: 1440 },
  { value: "fhd1080p", label: "Full HD (1920×1080)", shortLabel: "1080p", width: 1920, height: 1080 },
];

function resolutionPresetFor(width?: number, height?: number) {
  return (
    RESOLUTION_PRESETS.find((r) => r.width === width && r.height === height) ??
    RESOLUTION_PRESETS[0]
  );
}
import { defaultShortsSettings, defaultVideoCard } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";
import { CoverageNotice } from "./CoverageNotice";
import { ShortsSettingsFields } from "./ShortsSettingsFields";
import { ThumbnailPanel } from "./ThumbnailPanel";
import { VideoCardFields } from "./VideoCardFields";

const MOTION_OPTIONS: Array<{ value: MotionPreset; label: string }> = [
  { value: "static", label: "Giữ nguyên khung (Tĩnh - mặc định)" },
  { value: "zoom_in", label: "Zoom In mượt" },
  { value: "zoom_out", label: "Zoom Out mượt" },
  { value: "pan_right", label: "Pan trái → phải" },
  { value: "pan_left", label: "Pan phải → trái" },
  { value: "pan_down", label: "Pan trên → dưới" },
  { value: "scroll_down", label: "Cuộn dọc (Scroll - tùy chọn)" },
];

export function TimelineView() {
  const chapterId = useAppStore(s => s.selectedChapterId);
  return <ChapterTimelineView key={chapterId ?? "none"} />;
}

function ChapterTimelineView() {
  const {
    selectedChapterId,
    selectedSeriesId,
    seriesList,
    selectedCompilationId,
    setSelectedCompilationId,
    setPublishMode,
    setActiveTab,
  } = useAppStore();
  const series = seriesList.find((s) => s.id === selectedSeriesId) ?? null;
  const [compilations, setCompilations] = useState<Compilation[]>([]);
  const [bannerMode, setBannerMode] = useState<"chapter" | "compilation">("chapter");
  const [timeline, setTimeline] = useState<TimelineDocument | null>(null);
  const [shortsPlan, setShortsPlan] = useState<ShortsPlanDocument | null>(null);
  const [autoMakeShorts, setAutoMakeShorts] = useState<boolean>(
    () => !!series?.project_settings?.shorts?.auto_generate
  );
  const [inlineShortsSettings, setInlineShortsSettings] = useState<ShortsSettings>(() => ({
    ...defaultShortsSettings(),
    ...series?.project_settings?.shorts,
    intro: { ...defaultVideoCard(), ...series?.project_settings?.shorts?.intro },
    outro: { ...defaultVideoCard(), ...series?.project_settings?.shorts?.outro },
  }));
  const [showInlineShorts, setShowInlineShorts] = useState(false);
  const [chapterPageCount, setChapterPageCount] = useState<number>(0);
  const [caps, setCaps] = useState<FfmpegCapabilities | null>(null);
  const [srtPreview, setSrtPreview] = useState<string>("");
  const [lastRender, setLastRender] = useState<RenderResult | null>(null);
  const [driveStatus, setDriveStatus] = useState<GoogleDriveStatus | null>(null);
  const [autoUploadDrive, setAutoUploadDrive] = useState(true);
  const [uploadingDrive, setUploadingDrive] = useState(false);
  const [lastDriveUpload, setLastDriveUpload] =
    useState<GoogleDriveUploadResult | null>(null);
  const [driveUploads, setDriveUploads] = useState<DriveUploadRecord[]>([]);
  const [cleaningDriveLocal, setCleaningDriveLocal] = useState(false);
  const [videoVersion, setVideoVersion] = useState(0);
  const [manualBusy, setBusy] = useState(false);
  const automaticRun = useAppStore(s => s.autoRuns.find(r => r.chapter_id === s.selectedChapterId && (r.status === "queued" || r.status === "running")));
  const busy = manualBusy || !!automaticRun;
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi.getFfmpegCapabilities().then(setCaps).catch(() => {});
    tauriApi
      .getGoogleDriveStatus()
      .then((st) => {
        setDriveStatus(st);
        setAutoUploadDrive(st.enabled && st.auto_upload_1080p);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setTimeline(null);
      setShortsPlan(null);
      setChapterPageCount(0);
      setDriveUploads([]);
      return;
    }
    tauriApi
      .getChapterTimeline(selectedChapterId)
      .then(setTimeline)
      .catch(() => {});
    tauriApi
      .listChapterDriveUploads(selectedChapterId)
      .then(setDriveUploads)
      .catch(() => {});
    tauriApi
      .getChapterShortsPlan(selectedChapterId)
      .then((plan) => {
        setShortsPlan(plan);
        const raw = plan?.settings ?? series?.project_settings?.shorts;
        const hydrated: ShortsSettings = {
          ...defaultShortsSettings(),
          ...raw,
          intro: { ...defaultVideoCard(), ...raw?.intro },
          outro: { ...defaultVideoCard(), ...raw?.outro },
        };
        setInlineShortsSettings(hydrated);
        setAutoMakeShorts(plan ? plan.settings.auto_generate : !!series?.project_settings?.shorts?.auto_generate);
      })
      .catch(() => {});
    tauriApi
      .listChapterPages(selectedChapterId)
      .then((pgs) => setChapterPageCount(pgs.length))
      .catch(() => {});
  }, [selectedChapterId, series?.project_settings?.shorts]);

  const handleBuildTimeline = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const doc = await tauriApi.buildChapterTimeline(selectedChapterId);
      setTimeline(doc);
      setNotice(`Đã dựng timeline gồm ${doc.segments.length} đoạn từ kịch bản & audio.`);
    } catch (err) {
      setNotice(`Lỗi dựng timeline: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSaveTimeline = async () => {
    if (!isTauriRuntime() || !timeline) return;
    setBusy(true);
    try {
      const saved = await tauriApi.saveChapterTimeline(timeline);
      setTimeline(saved);
      setNotice("Đã lưu timeline.json.");
    } catch (err) {
      setNotice(`Lỗi lưu timeline: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleGenerateSrt = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    try {
      if (timeline) {
        await tauriApi.saveChapterTimeline(timeline);
      }
      const srt = await tauriApi.generateChapterSrt(selectedChapterId);
      setSrtPreview(srt);
      setNotice("Đã sinh file phụ đề render/subs.srt.");
    } catch (err) {
      setNotice(`Lỗi sinh phụ đề SRT: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handlePickBgm = async () => {
    if (!isTauriRuntime() || !timeline) return;
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "Audio", extensions: ["mp3", "wav", "m4a", "ogg"] }],
    });
    if (typeof selected === "string") {
      setTimeline({ ...timeline, bgm_path: selected });
    }
  };

  const handlePickLogo = async () => {
    if (!isTauriRuntime() || !timeline) return;
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "Logo PNG", extensions: ["png", "webp", "jpg", "jpeg"] }],
    });
    if (typeof selected === "string") {
      setTimeline({ ...timeline, logo_path: selected });
    }
  };

  const handleUploadToDrive = async (
    preview540p: boolean,
    explicitPath?: string
  ) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setUploadingDrive(true);
    setNotice("Đang tải video lên Google Drive...");
    try {
      const up = await tauriApi.uploadChapterToGoogleDrive({
        chapterId: selectedChapterId,
        preview540p,
        filePath: explicitPath ?? lastRender?.output_abs_path ?? null,
      });
      setLastDriveUpload(up);
      tauriApi
        .listChapterDriveUploads(selectedChapterId)
        .then(setDriveUploads)
        .catch(() => {});
      const mb = (up.size_bytes / (1024 * 1024)).toFixed(1);
      setNotice(
        `Đã đẩy "${up.file_name}" (${mb} MB) lên Google Drive${
          up.srt_file_id ? " kèm file phụ đề .srt" : ""
        }${up.local_deleted ? " (đã tự xóa file local)" : ""}!`
      );
    } catch (err) {
      setNotice(`Lỗi đẩy Google Drive: ${String(err)}`);
    } finally {
      setUploadingDrive(false);
    }
  };

  const activeResolution = resolutionPresetFor(timeline?.width, timeline?.height);

  const handleRender = async (preview540p: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(
      preview540p
        ? "Đang render bản xem trước 540p..."
        : `Đang render bản cuối ${activeResolution.shortLabel} (${activeResolution.width}×${activeResolution.height}) MP4...`
    );
    try {
      if (timeline) {
        await tauriApi.saveChapterTimeline(timeline);
      }
      const res = await tauriApi.renderChapterVideo(
        selectedChapterId,
        preview540p
      );
      setLastRender(res);
      setVideoVersion((n) => n + 1);
      let statusMsg = `Render xong (${res.encoder_used}): ${res.segments_rendered} đoạn mới, tái sử dụng ${res.segments_reused_from_cache} đoạn cache.${res.thumbnail_warning ? ` ${res.thumbnail_warning}` : ""}`;
      if (!preview540p && autoMakeShorts) {
        setNotice(`${statusMsg} Đang phân tích & xuất Video Short…`);
        const nextShortSettings: ShortsSettings = {
          ...inlineShortsSettings,
          auto_generate: true,
        };
        if (shortsPlan) {
          const savedPlan = await tauriApi.saveChapterShortsPlan({
            ...shortsPlan,
            settings: nextShortSettings,
          });
          setShortsPlan(savedPlan);
        } else {
          const planned = await tauriApi.planChapterShorts(
            selectedChapterId,
            nextShortSettings,
            false
          );
          setShortsPlan(planned);
        }
        const shortsRes = await tauriApi.renderChapterShorts(selectedChapterId, null);
        const updatedPlan = await tauriApi.getChapterShortsPlan(selectedChapterId);
        if (updatedPlan) setShortsPlan(updatedPlan);
        statusMsg += ` Video Short: ${shortsRes.rendered_count} mới, ${shortsRes.reused_count} cache (xem ở Bước 9b · Video Short).`;
      }
      setNotice(statusMsg);
      if (!preview540p && autoUploadDrive && driveStatus?.configured) {
        await handleUploadToDrive(false, res.output_abs_path);
        if (autoMakeShorts && (driveStatus.auto_upload_shorts ?? true)) {
          setNotice("Đang đẩy Video Short lên Google Drive...");
          try {
            const shortsDrive = await tauriApi.uploadChapterShortsToDrive({
              chapterId: selectedChapterId,
            });
            const uploads = await tauriApi
              .listChapterDriveUploads(selectedChapterId)
              .catch(() => []);
            setDriveUploads(uploads);
            setNotice(
              `Đã đẩy video chính & ${shortsDrive.succeeded} Video Short lên Google Drive!`
            );
          } catch (shortErr) {
            setNotice(`Video chính đã đẩy Drive; lỗi đẩy Short: ${String(shortErr)}`);
          }
        }
      }
    } catch (err) {
      setNotice(`Lỗi render: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi
      .listCompilations()
      .then((list) => setCompilations(list))
      .catch(() => {});
  }, [selectedSeriesId]);

  const seriesCompilations = selectedSeriesId
    ? compilations.filter((c) => c.series_id === selectedSeriesId)
    : compilations;
  const activeCompilation =
    seriesCompilations.find((c) => c.id === selectedCompilationId) ??
    seriesCompilations.find((c) => c.status === "succeeded") ??
    seriesCompilations[0] ??
    null;

  if (!selectedChapterId) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một chương ở <strong>Bước 1</strong> trước khi dựng timeline và render.
      </div>
    );
  }

  const uploadedLocalVideos = driveUploads.filter(
    (u) => u.kind === "video" && u.local_exists && !u.local_deleted_at
  );

  const handleCleanupLocalVideo = async () => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setCleaningDriveLocal(true);
    try {
      const ok = await confirmDialog({
        title: "Dọn file video đã đẩy lên Google Drive",
        message:
          "Xóa file video & SRT local đã xác nhận có trên Google Drive cùng thư mục cache render tạm của chương này? Video 1080p đang chờ ghép tổng hợp sẽ tự động được giữ lại.",
        confirmLabel: "Dọn file local",
        danger: true,
      });
      if (!ok) return;
      const res = await tauriApi.cleanupUploadedLocalFiles({
        chapterId: selectedChapterId,
        includeRenderCache: true,
        kindFilter: "video",
      });
      const uploads = await tauriApi
        .listChapterDriveUploads(selectedChapterId)
        .catch(() => []);
      setDriveUploads(uploads);
      const freedMb = (res.freed_bytes / (1024 * 1024)).toFixed(1);
      const deletedCount = res.deleted_videos + res.deleted_srts;
      const skipNote =
        res.skipped.length > 0 ? ` (${res.skipped[0]})` : "";
      setNotice(
        `Đã xóa ${deletedCount} file local & ${res.deleted_cache_dirs} thư mục cache (giải phóng ${freedMb} MB)${skipNote}.`
      );
    } catch (err) {
      setNotice(`Lỗi dọn file local: ${String(err)}`);
    } finally {
      setCleaningDriveLocal(false);
    }
  };

  const totalSec = timeline
    ? timeline.segments.reduce((acc, s) => acc + (s.duration_ms + s.pause_ms) / 1000, 0)
    : 0;
  const totalClips = timeline
    ? timeline.segments.reduce((acc, s) => acc + s.clips.length, 0)
    : 0;
  const coveredPages = timeline
    ? new Set(
        timeline.segments.flatMap((s) =>
          s.clips.map((c) => c.image_abs_path.split(/[\\/]/).pop() ?? c.image_abs_path)
        )
      ).size
    : 0;

  return (
    <div className="space-y-4">
      {automaticRun && <p role="status" className="text-xs text-amber-300">Chương đang {automaticRun.status === "queued" ? "chờ" : "chạy"} trong Tiến trình tự động. Chờ lượt hiện tại xong hoặc hủy trước khi xuất video riêng.</p>}
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      <CoverageNotice chapterId={selectedChapterId} revision={timeline} />

      {/* Top toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span
            className={`inline-flex items-center gap-1 rounded px-2 py-1 font-mono text-[11px] ${
              caps?.ffmpeg_path
                ? "bg-emerald-500/15 text-emerald-300"
                : "bg-amber-500/15 text-amber-300"
            }`}
          >
            <Cpu className="h-3 w-3" />
            {caps?.ffmpeg_path
              ? `FFmpeg OK · ${caps.recommended_encoder}`
              : "Chưa thấy FFmpeg (đặt vào src-tauri/binaries/ hoặc PATH)"}
          </span>
          {timeline && (
            <span className="font-mono text-zinc-400">
              {timeline.segments.length} đoạn · {totalClips} khung ({coveredPages}/{chapterPageCount || coveredPages} trang) · Tổng ~{totalSec.toFixed(1)}s
              {timeline.intro?.enabled ? " · Mở đầu" : ""}
              {timeline.outro?.enabled ? " · Kết thúc" : ""}
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={handleBuildTimeline}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            Đồng bộ Timeline
          </button>
          <button
            type="button"
            onClick={handleSaveTimeline}
            disabled={busy || !timeline}
            className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
          >
            <Save className="h-3.5 w-3.5" />
            Lưu
          </button>
          <button
            type="button"
            onClick={handleGenerateSrt}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
          >
            <Subtitles className="h-3.5 w-3.5" />
            Sinh SRT
          </button>
          <button
            type="button"
            onClick={() => handleRender(true)}
            disabled={busy || !timeline}
            className="inline-flex items-center gap-1.5 rounded-md bg-amber-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-amber-500 disabled:opacity-40"
          >
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Clapperboard className="h-3.5 w-3.5" />}
            Xem trước 540p
          </button>
          <select
            aria-label="Độ phân giải render"
            disabled={busy || !timeline}
            value={activeResolution.value}
            onChange={(e) => {
              if (!timeline) return;
              const preset = RESOLUTION_PRESETS.find((r) => r.value === e.target.value);
              if (preset) {
                setTimeline({ ...timeline, width: preset.width, height: preset.height });
              }
            }}
            className="rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 disabled:opacity-40"
          >
            {RESOLUTION_PRESETS.map((r) => (
              <option key={r.value} value={r.value}>
                {r.label}
              </option>
            ))}
          </select>
          <button
            type="button"
            onClick={() => handleRender(false)}
            disabled={busy || uploadingDrive || !timeline}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            <Film className="h-3.5 w-3.5" />
            Render {activeResolution.shortLabel}
          </button>
          <button
            type="button"
            onClick={() => handleUploadToDrive(false)}
            disabled={busy || uploadingDrive || !driveStatus?.configured}
            title={
              driveStatus?.configured
                ? `Đẩy thẳng lên Google Drive (Thư mục gốc: ${driveStatus.folder_id || "Root"}/video/...)`
                : "Chưa cấu hình Google Drive (vào tab Cài đặt)"
            }
            className="inline-flex items-center gap-1.5 rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-emerald-500 disabled:opacity-40"
          >
            {uploadingDrive ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <CloudUpload className="h-3.5 w-3.5" />
            )}
            Đẩy Google Drive
          </button>
          {uploadedLocalVideos.length > 0 && (
            <button
              type="button"
              onClick={handleCleanupLocalVideo}
              disabled={busy || uploadingDrive || cleaningDriveLocal}
              title="Xóa bản video local đã xác nhận có trên Google Drive để tiết kiệm dung lượng"
              className="inline-flex items-center gap-1.5 rounded-md border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs font-medium text-amber-200 hover:bg-amber-500/20 disabled:opacity-40"
            >
              {cleaningDriveLocal ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Trash2 className="h-3.5 w-3.5" />
              )}
              Dọn file đã lên Drive
            </button>
          )}
        </div>
      </div>

      {/* Video preview player + Global render options */}
      <div className="grid gap-4 lg:grid-cols-12">
        <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-7">
          <h3 className="text-sm font-semibold text-white">Xem trước video (Điểm duyệt 3)</h3>
          {lastRender ? (
            <div className="mt-3 space-y-2">
              <video
                key={videoVersion}
                controls
                src={`${toAssetUrl(lastRender.output_abs_path)}?v=${videoVersion}`}
                className="aspect-video w-full rounded-lg bg-black"
              />
              <div className="flex flex-wrap justify-between font-mono text-[11px] text-zinc-400">
                <span className="truncate">{lastRender.output_abs_path}</span>
                <span>{(lastRender.total_duration_ms / 1000).toFixed(1)}s</span>
              </div>
              {lastDriveUpload && (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-200">
                  <span className="truncate">
                    Drive: <strong>{lastDriveUpload.file_name}</strong>
                    {lastDriveUpload.local_deleted && " (đã dọn máy)"}
                  </span>
                  <div className="flex flex-wrap items-center gap-3">
                    {lastDriveUpload.folder_url && (
                      <a
                        href={lastDriveUpload.folder_url}
                        target="_blank"
                        rel="noreferrer"
                        className="inline-flex items-center gap-1 font-medium text-teal-300 underline hover:text-teal-100"
                      >
                        Mở thư mục Drive
                        <ExternalLink className="h-3 w-3" />
                      </a>
                    )}
                    <a
                      href={lastDriveUpload.web_view_link}
                      target="_blank"
                      rel="noreferrer"
                      className="inline-flex items-center gap-1 font-medium text-emerald-300 underline hover:text-emerald-100"
                    >
                      Mở trên Google Drive
                      <ExternalLink className="h-3 w-3" />
                    </a>
                  </div>
                </div>
              )}
            </div>
          ) : (
            <div className="mt-3 space-y-2">
              <div className="flex aspect-video items-center justify-center rounded-lg border border-dashed border-zinc-800 bg-zinc-950 text-xs text-zinc-500">
                Bấm &quot;Xem trước 540p&quot; hoặc &quot;Render 1080p&quot; để phát video tại đây.
              </div>
              {lastDriveUpload && (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-200">
                  <span className="truncate">
                    Drive: <strong>{lastDriveUpload.file_name}</strong>
                    {lastDriveUpload.local_deleted && " (đã dọn máy)"}
                  </span>
                  <div className="flex flex-wrap items-center gap-3">
                    {lastDriveUpload.folder_url && (
                      <a
                        href={lastDriveUpload.folder_url}
                        target="_blank"
                        rel="noreferrer"
                        className="inline-flex items-center gap-1 font-medium text-teal-300 underline hover:text-teal-100"
                      >
                        Mở thư mục Drive
                        <ExternalLink className="h-3 w-3" />
                      </a>
                    )}
                    <a
                      href={lastDriveUpload.web_view_link}
                      target="_blank"
                      rel="noreferrer"
                      className="inline-flex items-center gap-1 font-medium text-emerald-300 underline hover:text-emerald-100"
                    >
                      Mở trên Google Drive
                      <ExternalLink className="h-3 w-3" />
                    </a>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="space-y-4 lg:col-span-5">
          {timeline && (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 text-xs">
              <h3 className="text-sm font-semibold text-white">Nhạc nền &amp; Phụ đề</h3>
              <div className="mt-3 space-y-3">
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={handlePickBgm}
                    className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
                  >
                    <Music className="h-3.5 w-3.5" />
                    Chọn nhạc nền
                  </button>
                  <span className="truncate font-mono text-[11px] text-zinc-400">
                    {timeline.bgm_path ?? "Không dùng nhạc nền"}
                  </span>
                </div>

                <label className="flex items-center justify-between gap-3 text-zinc-300">
                  <span>Âm lượng nhạc nền ({Math.round(timeline.bgm_volume * 100)}%)</span>
                  <input
                    type="range"
                    min={0}
                    max={0.5}
                    step={0.02}
                    value={timeline.bgm_volume}
                    onChange={(e) =>
                      setTimeline({ ...timeline, bgm_volume: Number(e.target.value) })
                    }
                    className="w-32 accent-indigo-500"
                  />
                </label>

                <label className="flex items-center gap-2 text-zinc-200">
                  <input
                    type="checkbox"
                    checked={timeline.burn_subtitles}
                    onChange={(e) =>
                      setTimeline({ ...timeline, burn_subtitles: e.target.checked })
                    }
                    className="h-4 w-4 accent-indigo-500"
                  />
                  Gắn cứng phụ đề (burn-in SRT vào video)
                </label>

                <label className="flex items-center gap-2 text-emerald-200">
                  <input
                    type="checkbox"
                    checked={autoUploadDrive}
                    disabled={!driveStatus?.configured}
                    onChange={(e) => setAutoUploadDrive(e.target.checked)}
                    className="h-4 w-4 accent-emerald-500"
                  />
                  <span>
                    Tự đẩy lên Google Drive sau khi Render 1080p{" "}
                    {driveStatus?.configured ? (
                      <span className="font-mono text-[10px] text-emerald-400">
                        (OK · {driveStatus.source})
                      </span>
                    ) : (
                      <span className="text-[10px] text-zinc-500">(chưa cấu hình)</span>
                    )}
                  </span>
                </label>

                <div className="border-t border-zinc-800 pt-3 space-y-2.5">
                  <div className="font-semibold text-zinc-200">Logo kênh (Watermark)</div>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={handlePickLogo}
                      className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
                    >
                      <ImagePlus className="h-3.5 w-3.5" />
                      Chọn logo PNG
                    </button>
                    {timeline.logo_path && (
                      <button
                        type="button"
                        onClick={() => setTimeline({ ...timeline, logo_path: null })}
                        className="rounded px-2 py-1 text-[11px] text-zinc-400 hover:bg-zinc-800 hover:text-red-300"
                      >
                        Bỏ logo
                      </button>
                    )}
                    <span className="truncate font-mono text-[11px] text-zinc-400">
                      {timeline.logo_path ?? "Chưa chọn logo"}
                    </span>
                  </div>

                  {timeline.logo_path && (
                    <div className="grid grid-cols-2 gap-2">
                      <select
                        value={timeline.logo_position ?? "top_right"}
                        onChange={(e) =>
                          setTimeline({
                            ...timeline,
                            logo_position: e.target.value as LogoPosition,
                          })
                        }
                        className="rounded border border-zinc-800 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                      >
                        <option value="top_right">Góc trên-phải</option>
                        <option value="top_left">Góc trên-trái</option>
                        <option value="bottom_right">Góc dưới-phải</option>
                        <option value="bottom_left">Góc dưới-trái</option>
                      </select>
                      <label className="flex items-center gap-1.5 text-zinc-300">
                        <span>Mờ {Math.round((timeline.logo_opacity ?? 0.85) * 100)}%</span>
                        <input
                          type="range"
                          min={0.2}
                          max={1.0}
                          step={0.05}
                          value={timeline.logo_opacity ?? 0.85}
                          onChange={(e) =>
                            setTimeline({
                              ...timeline,
                              logo_opacity: Number(e.target.value),
                            })
                          }
                          className="w-20 accent-indigo-500"
                        />
                      </label>
                    </div>
                  )}
                </div>
              </div>
            </div>
          )}

          {timeline && (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 text-xs space-y-2.5">
              <div className="font-semibold text-white">Mở đầu &amp; Kết thúc video</div>
              <VideoCardFields
                compact
                title="Mở đầu (Intro)"
                subtitle="Chạy trước nội dung truyện"
                placeholder="Chào mừng bạn đến với…"
                value={timeline.intro ?? defaultVideoCard()}
                onChange={(intro) => setTimeline({ ...timeline, intro })}
              />
              <VideoCardFields
                compact
                title="Kết thúc (Outro)"
                subtitle="Chạy sau khi hết nội dung"
                placeholder="Cảm ơn bạn đã theo dõi, nhớ ủng hộ mình nhé!"
                value={timeline.outro ?? defaultVideoCard()}
                onChange={(outro) => setTimeline({ ...timeline, outro })}
              />
            </div>
          )}

          {timeline && (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 text-xs space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div className="inline-flex items-center gap-1.5 font-semibold text-white">
                  <Scissors className="h-3.5 w-3.5 text-indigo-400" />
                  Tạo kèm Video Short khi Render
                </div>
                <button
                  type="button"
                  onClick={() => setActiveTab("shorts")}
                  className="text-[11px] font-medium text-indigo-300 hover:text-indigo-100 underline"
                >
                  Mở mục Video Short (9b) →
                </button>
              </div>
              <label className="flex cursor-pointer items-start gap-2 text-zinc-200">
                <input
                  type="checkbox"
                  checked={autoMakeShorts}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setAutoMakeShorts(checked);
                    setInlineShortsSettings((prev) => ({ ...prev, auto_generate: checked }));
                  }}
                  className="mt-0.5 h-4 w-4 accent-indigo-500"
                />
                <span>
                  Tự động cắt &amp; xuất Video Short ngay sau khi Render {activeResolution.shortLabel}
                </span>
              </label>

              {autoMakeShorts && (
                <div className="space-y-2 border-t border-zinc-800 pt-2">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-zinc-400">
                    <span>
                      {inlineShortsSettings.aspect === "vertical9x16" ? "9:16 Dọc" : "16:9 Ngang"} ·{" "}
                      {inlineShortsSettings.mode === "sequential" ? "Cắt trọn bộ" : "Highlight"} · ~{inlineShortsSettings.target_duration_sec}s
                      {(inlineShortsSettings.intro?.enabled || inlineShortsSettings.outro?.enabled)
                        ? " · Có Intro/Outro Short riêng"
                        : ""}
                    </span>
                    <button
                      type="button"
                      onClick={() => setShowInlineShorts((v) => !v)}
                      className="rounded border border-zinc-700 bg-zinc-950 px-2 py-0.5 text-[11px] text-zinc-200 hover:bg-zinc-800"
                    >
                      {showInlineShorts ? "Thu gọn" : "Chỉnh mở đầu / kết thúc Short"}
                    </button>
                  </div>
                  {showInlineShorts && (
                    <div className="pt-1">
                      <ShortsSettingsFields
                        compactCards
                        value={inlineShortsSettings}
                        onChange={setInlineShortsSettings}
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )}

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 text-xs">
            <div className="flex items-center gap-1.5 font-semibold text-white">
              <FileText className="h-3.5 w-3.5 text-indigo-400" />
              Xem trước SRT
            </div>
            <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap rounded-lg bg-zinc-950 p-2.5 font-mono text-[11px] text-zinc-300">
              {srtPreview || "Bấm 'Sinh SRT' để xem phụ đề được chia thời gian."}
            </pre>
          </div>
        </div>
      </div>

      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 px-4 py-2.5 text-xs">
          <div className="inline-flex rounded-lg border border-zinc-800 bg-zinc-950 p-1">
            <button
              type="button"
              onClick={() => setBannerMode("chapter")}
              className={`rounded-md px-3 py-1 font-medium transition-colors ${
                bannerMode === "chapter"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-zinc-100"
              }`}
            >
              Banner chương lẻ
            </button>
            <button
              type="button"
              onClick={() => setBannerMode("compilation")}
              className={`rounded-md px-3 py-1 font-medium transition-colors ${
                bannerMode === "compilation"
                  ? "bg-indigo-600 text-white"
                  : "text-zinc-400 hover:text-zinc-100"
              }`}
            >
              Banner tập gộp ({seriesCompilations.length})
            </button>
          </div>
          {bannerMode === "compilation" && (
            <div className="flex flex-wrap items-center gap-2">
              <select
                aria-label="Chọn tập gộp làm banner"
                value={activeCompilation?.id ?? ""}
                onChange={(e) => setSelectedCompilationId(e.target.value || null)}
                disabled={seriesCompilations.length === 0}
                className="max-w-xs rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100 disabled:opacity-50"
              >
                {seriesCompilations.length === 0 && (
                  <option value="">Chưa có tập gộp</option>
                )}
                {seriesCompilations.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.from_number === c.to_number
                      ? `Chương ${c.from_number}`
                      : `Chương ${c.from_number}–${c.to_number}`}
                  </option>
                ))}
              </select>
              {activeCompilation && (
                <button
                  type="button"
                  onClick={() => {
                    setSelectedCompilationId(activeCompilation.id);
                    setPublishMode("compilation");
                    setActiveTab("publish");
                  }}
                  className="rounded-md border border-indigo-500/40 bg-indigo-500/10 px-2.5 py-1 text-xs font-medium text-indigo-200 hover:bg-indigo-500/20"
                >
                  Sang Bước 10 · Đăng tập gộp
                </button>
              )}
            </div>
          )}
        </div>

        {bannerMode === "compilation" ? (
          activeCompilation ? (
            <ThumbnailPanel
              key={`timeline-comp:${activeCompilation.id}`}
              compilationId={activeCompilation.id}
            />
          ) : (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 text-xs text-zinc-400">
              Bộ truyện này chưa có tập gộp nào. Hãy gộp video ở mục Tiến trình tự động trước.
            </div>
          )
        ) : (
          <ThumbnailPanel key={selectedChapterId} chapterId={selectedChapterId} refreshToken={videoVersion} />
        )}
      </div>

      {/* Segment timeline tracks */}
      {timeline && (
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold text-white">
              Track đoạn kịch bản ({timeline.segments.length})
            </h3>
            <label className="flex items-center gap-2 text-xs text-zinc-400">
              <span>Áp dụng cả chương:</span>
              <select
                defaultValue=""
                onChange={(e) => {
                  const val = e.target.value as MotionPreset | "";
                  if (!val) return;
                  setTimeline({
                    ...timeline,
                    segments: timeline.segments.map((s) => ({
                      ...s,
                      motion: val,
                      clips: s.clips.map((c) => ({ ...c, motion: val })),
                    })),
                  });
                  setNotice(
                    `Đã chuyển toàn bộ ${timeline.segments.length} đoạn sang chế độ "${
                      MOTION_OPTIONS.find((o) => o.value === val)?.label ?? val
                    }".`
                  );
                }}
                className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
              >
                <option value="">-- Chọn kiểu cho tất cả --</option>
                {MOTION_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <div className="mt-3 space-y-2">
            {timeline.segments.map((seg, i) => (
              <div
                key={seg.segment_id}
                className="grid items-center gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs md:grid-cols-12"
              >
                <div className="md:col-span-5">
                  <div className="font-mono text-[11px] text-indigo-300">
                    Đoạn #{i + 1} · {seg.clips.length} khung
                  </div>
                  <p className="mt-0.5 line-clamp-2 text-zinc-300">{seg.text}</p>
                </div>

                <label className="md:col-span-2">
                  <span className="text-[11px] text-zinc-500">Audio (ms)</span>
                  <input
                    type="number"
                    min={400}
                    step={100}
                    value={seg.duration_ms}
                    onChange={(e) => {
                      const val = Math.max(400, Number(e.target.value));
                      setTimeline({
                        ...timeline,
                        segments: timeline.segments.map((s, idx) =>
                          idx === i
                            ? {
                                ...s,
                                duration_ms: val,
                                clips: s.clips.map((c) => ({
                                  ...c,
                                  duration_ms: Math.max(
                                    400,
                                    Math.round((val + s.pause_ms) / Math.max(1, s.clips.length))
                                  ),
                                })),
                              }
                            : s
                        ),
                      });
                    }}
                    className="mt-1 w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 font-mono text-xs text-zinc-100"
                  />
                </label>

                <label className="md:col-span-2">
                  <span className="text-[11px] text-zinc-500">Nghỉ (ms)</span>
                  <input
                    type="number"
                    min={0}
                    step={50}
                    value={seg.pause_ms}
                    onChange={(e) => {
                      const val = Math.max(0, Number(e.target.value));
                      setTimeline({
                        ...timeline,
                        segments: timeline.segments.map((s, idx) =>
                          idx === i ? { ...s, pause_ms: val } : s
                        ),
                      });
                    }}
                    className="mt-1 w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 font-mono text-xs text-zinc-100"
                  />
                </label>

                <label className="md:col-span-3">
                  <span className="text-[11px] text-zinc-500">Chuyển động</span>
                  <select
                    value={seg.motion}
                    onChange={(e) => {
                      const motion = e.target.value as MotionPreset;
                      setTimeline({
                        ...timeline,
                        segments: timeline.segments.map((s, idx) =>
                          idx === i
                            ? {
                                ...s,
                                motion,
                                clips: s.clips.map((c) => ({ ...c, motion })),
                              }
                            : s
                        ),
                      });
                    }}
                    className="mt-1 w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                  >
                    {MOTION_OPTIONS.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
