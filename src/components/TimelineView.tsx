import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Clapperboard,
  Cpu,
  FileText,
  Film,
  ImagePlus,
  Loader2,
  Music,
  RefreshCw,
  Save,
  Subtitles,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type FfmpegCapabilities,
  type LogoPosition,
  type MotionPreset,
  type RenderResult,
  type TimelineDocument,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const MOTION_OPTIONS: Array<{ value: MotionPreset; label: string }> = [
  { value: "scroll_down", label: "Cuộn dọc đọc truyện (Manhua/Webtoon)" },
  { value: "zoom_in", label: "Zoom In chậm" },
  { value: "zoom_out", label: "Zoom Out chậm" },
  { value: "pan_right", label: "Pan trái → phải" },
  { value: "pan_left", label: "Pan phải → trái" },
  { value: "pan_down", label: "Pan trên → dưới" },
  { value: "static", label: "Tĩnh" },
];

export function TimelineView() {
  const { selectedChapterId } = useAppStore();
  const [timeline, setTimeline] = useState<TimelineDocument | null>(null);
  const [caps, setCaps] = useState<FfmpegCapabilities | null>(null);
  const [srtPreview, setSrtPreview] = useState<string>("");
  const [lastRender, setLastRender] = useState<RenderResult | null>(null);
  const [videoVersion, setVideoVersion] = useState(0);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi.getFfmpegCapabilities().then(setCaps).catch(() => {});
  }, []);

  useEffect(() => {
    if (!isTauriRuntime() || !selectedChapterId) {
      setTimeline(null);
      return;
    }
    tauriApi
      .getChapterTimeline(selectedChapterId)
      .then(setTimeline)
      .catch(() => {});
  }, [selectedChapterId]);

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

  const handleRender = async (preview540p: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(
      preview540p
        ? "Đang render bản xem trước 540p..."
        : "Đang render bản cuối 1080p MP4..."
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
      setNotice(
        `Render xong (${res.encoder_used}): ${res.segments_rendered} đoạn mới, tái sử dụng ${res.segments_reused_from_cache} đoạn cache.`
      );
    } catch (err) {
      setNotice(`Lỗi render: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  if (!selectedChapterId) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một chương ở <strong>Bước 1</strong> trước khi dựng timeline và render.
      </div>
    );
  }

  const totalSec = timeline
    ? timeline.segments.reduce((acc, s) => acc + (s.duration_ms + s.pause_ms) / 1000, 0)
    : 0;

  return (
    <div className="space-y-4">
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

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
              {timeline.segments.length} đoạn · Tổng ~{totalSec.toFixed(1)}s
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
          <button
            type="button"
            onClick={() => handleRender(false)}
            disabled={busy || !timeline}
            className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
          >
            <Film className="h-3.5 w-3.5" />
            Render 1080p
          </button>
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
            </div>
          ) : (
            <div className="mt-3 flex aspect-video items-center justify-center rounded-lg border border-dashed border-zinc-800 bg-zinc-950 text-xs text-zinc-500">
              Bấm &quot;Xem trước 540p&quot; hoặc &quot;Render 1080p&quot; để phát video tại đây.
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

      {/* Segment timeline tracks */}
      {timeline && (
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
          <h3 className="text-sm font-semibold text-white">
            Track đoạn kịch bản ({timeline.segments.length})
          </h3>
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
