import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Clock, Scissors, Upload } from "lucide-react";
import { defaultAutoCropConfig } from "../lib/automation";
import {
  isTauriRuntime,
  tauriApi,
  type AutomationSettings,
  type LogoPosition,
  type MotionPreset,
  type VideoResolution,
  type YoutubePlaylist,
  type YoutubePrivacy,
  type YoutubeScheduleMode,
  type YoutubeStatus,
} from "../lib/tauriApi";
import { inputClass } from "../lib/projectSettings";
import { useAppStore } from "../store/useAppStore";
import { YoutubePlaylistField } from "./YoutubePlaylistField";

const RESOLUTIONS: Array<{ value: VideoResolution; label: string }> = [
  { value: "uhd4k", label: "4K UHD (3840×2160) — Mặc định" },
  { value: "qhd2k", label: "2K QHD (2560×1440)" },
  { value: "fhd1080p", label: "Full HD (1920×1080)" },
];

const MOTIONS: Array<{ value: MotionPreset; label: string }> = [
  { value: "static", label: "Giữ nguyên khung" },
  { value: "zoom_in", label: "Zoom In" },
  { value: "zoom_out", label: "Zoom Out" },
  { value: "pan_right", label: "Pan trái → phải" },
  { value: "pan_left", label: "Pan phải → trái" },
  { value: "pan_down", label: "Pan trên → dưới" },
  { value: "scroll_down", label: "Cuộn dọc" },
];

const CATEGORIES = [
  { id: "24", label: "Giải trí" },
  { id: "1", label: "Phim & Hoạt hình" },
  { id: "20", label: "Trò chơi" },
  { id: "22", label: "Mọi người & Blog" },
  { id: "27", label: "Giáo dục" },
];

/** Choices used by "Tạo toàn bộ video" and by automatically downloaded chapters. */
export function AutomationSettingsFields({
  value,
  seriesName = "",
  onChange,
}: {
  value: AutomationSettings;
  seriesName?: string;
  onChange: (value: AutomationSettings) => void;
}) {
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const [ytStatus, setYtStatus] = useState<YoutubeStatus | null>(null);
  const [playlists, setPlaylists] = useState<YoutubePlaylist[]>([]);
  const [loadingPlaylists, setLoadingPlaylists] = useState(false);
  const [ytNotice, setYtNotice] = useState<string | null>(null);

  const ytEnabled = Boolean(value.upload_youtube || value.upload_youtube_shorts);

  const loadPlaylists = useCallback(async (silent = true) => {
    if (!isTauriRuntime()) return;
    setLoadingPlaylists(true);
    try {
      setPlaylists(await tauriApi.listYoutubePlaylists());
    } catch (err) {
      if (!silent) setYtNotice(`Không tải được danh sách phát: ${String(err)}`);
    } finally {
      setLoadingPlaylists(false);
    }
  }, []);

  useEffect(() => {
    if (!isTauriRuntime() || !ytEnabled) return;
    tauriApi
      .getYoutubeStatus()
      .then((st) => {
        setYtStatus(st);
        if (st.connected) loadPlaylists(true);
      })
      .catch(() => {});
  }, [ytEnabled, loadPlaylists]);

  const update = (patch: Partial<AutomationSettings>) => onChange({ ...value, ...patch });
  const toggle = (
    key:
      | "split_panels"
      | "clean_text"
      | "local_ocr"
      | "burn_subtitles"
      | "upload_drive"
      | "overlap_chapters",
    label: string,
    disabled = false
  ) => (
    <label className={`flex items-center gap-2 text-sm text-zinc-300 ${disabled ? "opacity-40" : ""}`}>
      <input
        type="checkbox"
        disabled={disabled}
        checked={Boolean(value[key])}
        onChange={(e) => update({ [key]: e.target.checked })}
        className="accent-indigo-500"
      />
      {label}
    </label>
  );

  const pickFile = async (
    key: "bgm_path" | "logo_path",
    name: string,
    extensions: string[]
  ) => {
    if (!isTauriRuntime()) return;
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name, extensions }],
    });
    if (typeof selected === "string") update({ [key]: selected });
  };

  const filePicker = (
    key: "bgm_path" | "logo_path",
    label: string,
    name: string,
    extensions: string[]
  ) => (
    <div className="space-y-1 text-xs text-zinc-400">
      {label}
      <div className="flex gap-2">
        <input
          aria-label={label}
          className={inputClass}
          placeholder="Không dùng"
          value={value[key] ?? ""}
          onChange={(e) => update({ [key]: e.target.value || null })}
        />
        <button
          type="button"
          className="shrink-0 rounded-md border border-zinc-700 px-3 text-sm text-zinc-200"
          onClick={() => pickFile(key, name, extensions)}
        >
          Chọn…
        </button>
      </div>
    </div>
  );

  const scheduleMode: YoutubeScheduleMode = value.youtube_schedule_mode ?? "immediate";

  return (
    <div className="space-y-5">
      <p className="text-xs text-zinc-500">
        Dùng cho nút <strong>Tạo toàn bộ video</strong> và các chương tải tự động từ web Reup. Nhấn{" "}
        <strong>Lưu cài đặt dự án</strong> ở cuối trang để áp dụng.
      </p>

      <div className="grid gap-2 sm:grid-cols-2">
        {toggle("split_panels", "Tách khung trang")}
        {toggle("clean_text", "Phát hiện và xóa chữ trên ảnh")}
        {toggle("local_ocr", "Đọc chữ bằng OCR local (tắt: AI Vision đọc)", !value.clean_text)}
        {toggle("burn_subtitles", "Gắn phụ đề vào video")}
        {toggle("upload_drive", "Đẩy Google Drive (khi tự động tải lên đã bật ở Cài đặt)")}
        {toggle(
          "overlap_chapters",
          "Chạy gối đầu: chương sau bắt đầu khi chương trước đã có Cốt truyện và sang bước kịch bản/render"
        )}
      </div>

      <div className="grid gap-4 sm:grid-cols-2">
        <label className="space-y-1 text-xs text-zinc-400">
          Thời lượng mục tiêu (phút, chế độ kể chuyện)
          <input
            type="number"
            min={1}
            max={30}
            step={0.5}
            className={inputClass}
            value={value.target_minutes}
            onChange={(e) => update({ target_minutes: Number(e.target.value) })}
          />
          <span className="block text-[11px] text-zinc-500">
            Áp dụng cho chương chưa có kịch bản. Chương đã tạo kịch bản giữ độ dài riêng.
          </span>
        </label>
        <label className="space-y-1 text-xs text-zinc-400">
          Độ phân giải xuất video
          <select
            className={inputClass}
            value={value.resolution ?? "uhd4k"}
            onChange={(e) => update({ resolution: e.target.value as VideoResolution })}
          >
            {RESOLUTIONS.map((r) => (
              <option key={r.value} value={r.value}>
                {r.label}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1 text-xs text-zinc-400">
          Chuyển động khung
          <select
            className={inputClass}
            value={value.motion}
            onChange={(e) => update({ motion: e.target.value as MotionPreset })}
          >
            {MOTIONS.map((m) => (
              <option key={m.value} value={m.value}>
                {m.label}
              </option>
            ))}
          </select>
        </label>
        {filePicker("bgm_path", "Nhạc nền", "Audio", ["mp3", "wav", "m4a", "ogg"])}
        <label className="space-y-1 text-xs text-zinc-400">
          Âm lượng nhạc nền: {Math.round(value.bgm_volume * 100)}%
          <input
            type="range"
            min={0}
            max={1}
            step={0.01}
            className="block w-full accent-indigo-500"
            value={value.bgm_volume}
            onChange={(e) => update({ bgm_volume: Number(e.target.value) })}
          />
        </label>
        {filePicker("logo_path", "Logo", "Ảnh logo", ["png", "webp", "jpg", "jpeg"])}
        <div className="grid grid-cols-2 gap-2">
          <label className="space-y-1 text-xs text-zinc-400">
            Vị trí logo
            <select
              className={inputClass}
              value={value.logo_position}
              onChange={(e) => update({ logo_position: e.target.value as LogoPosition })}
            >
              <option value="top_left">Trên trái</option>
              <option value="top_right">Trên phải</option>
              <option value="bottom_left">Dưới trái</option>
              <option value="bottom_right">Dưới phải</option>
            </select>
          </label>
          <label className="space-y-1 text-xs text-zinc-400">
            Độ rõ logo: {Math.round(value.logo_opacity * 100)}%
            <input
              type="range"
              min={0.1}
              max={1}
              step={0.05}
              className="block w-full accent-indigo-500"
              value={value.logo_opacity}
              onChange={(e) => update({ logo_opacity: Number(e.target.value) })}
            />
          </label>
        </div>
      </div>

      {/* Auto-Crop Rules on Chapter Import */}
      <div className="space-y-3 rounded-xl border border-indigo-500/25 bg-zinc-950/70 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h4 className="flex items-center gap-1.5 text-sm font-semibold text-white">
              <Scissors className="h-4 w-4 text-indigo-400" />
              Tự động cắt banner / quảng cáo khi nhập chương mới
            </h4>
            <p className="text-xs text-zinc-400">
              Tự động cắt bỏ phần banner mở đầu trang #1, phần credit cuối trang cuối hoặc watermark mép trang ngay khi tải chương mới về (vẫn sao lưu ảnh gốc để khôi phục bất kỳ lúc nào).
            </p>
          </div>
          <label className="flex items-center gap-2 text-sm text-zinc-200">
            <input
              type="checkbox"
              checked={Boolean(value.auto_crop?.enabled)}
              onChange={(e) =>
                update({
                  auto_crop: {
                    ...defaultAutoCropConfig(),
                    ...value.auto_crop,
                    enabled: e.target.checked,
                  },
                })
              }
              className="accent-indigo-500"
            />
            Bật tự cắt
          </label>
        </div>

        {value.auto_crop?.enabled && (
          <div className="grid gap-3 border-t border-zinc-800 pt-3 text-xs sm:grid-cols-4">
            <label className="space-y-1 text-zinc-400">
              <span>Cắt đầu Trang #1 (%)</span>
              <input
                type="number"
                min={0}
                max={80}
                step={0.5}
                className={inputClass}
                value={value.auto_crop?.first_page_top_pct ?? 0}
                onChange={(e) =>
                  update({
                    auto_crop: {
                      ...defaultAutoCropConfig(),
                      ...value.auto_crop,
                      first_page_top_pct: Math.max(0, Math.min(80, Number(e.target.value) || 0)),
                    },
                  })
                }
              />
            </label>
            <label className="space-y-1 text-zinc-400">
              <span>Cắt cuối Trang cuối (%)</span>
              <input
                type="number"
                min={0}
                max={80}
                step={0.5}
                className={inputClass}
                value={value.auto_crop?.last_page_bottom_pct ?? 0}
                onChange={(e) =>
                  update({
                    auto_crop: {
                      ...defaultAutoCropConfig(),
                      ...value.auto_crop,
                      last_page_bottom_pct: Math.max(0, Math.min(80, Number(e.target.value) || 0)),
                    },
                  })
                }
              />
            </label>
            <label className="space-y-1 text-zinc-400">
              <span>Cắt mép trên mọi trang (%)</span>
              <input
                type="number"
                min={0}
                max={45}
                step={0.5}
                className={inputClass}
                value={value.auto_crop?.all_pages_top_pct ?? 0}
                onChange={(e) =>
                  update({
                    auto_crop: {
                      ...defaultAutoCropConfig(),
                      ...value.auto_crop,
                      all_pages_top_pct: Math.max(0, Math.min(45, Number(e.target.value) || 0)),
                    },
                  })
                }
              />
            </label>
            <label className="space-y-1 text-zinc-400">
              <span>Cắt mép dưới mọi trang (%)</span>
              <input
                type="number"
                min={0}
                max={45}
                step={0.5}
                className={inputClass}
                value={value.auto_crop?.all_pages_bottom_pct ?? 0}
                onChange={(e) =>
                  update({
                    auto_crop: {
                      ...defaultAutoCropConfig(),
                      ...value.auto_crop,
                      all_pages_bottom_pct: Math.max(0, Math.min(45, Number(e.target.value) || 0)),
                    },
                  })
                }
              />
            </label>
          </div>
        )}
      </div>

      {/* Closed-loop Auto YouTube Publish + Smart Prime-Time Schedule */}
      <div className="space-y-4 rounded-xl border border-red-500/25 bg-zinc-950/70 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h4 className="flex items-center gap-1.5 text-sm font-semibold text-white">
              <Upload className="h-4 w-4 text-red-400" />
              Tự động Đăng YouTube khép kín &amp; Xếp lịch giờ vàng
            </h4>
            <p className="text-xs text-zinc-400">
              Khi hoàn tất xuất video (hoặc khi gộp tập xong nếu bật gộp chương), tự động viết tiêu đề/mô tả AI, tạo Thumbnail, gắn Playlist và đăng/hẹn giờ lên YouTube.
            </p>
          </div>
          {ytEnabled && (
            ytStatus?.connected ? (
              <span className="rounded bg-emerald-500/15 px-2.5 py-1 text-xs text-emerald-300">
                Kênh: <strong>{ytStatus.channel?.title}</strong>
              </span>
            ) : (
              <button
                type="button"
                onClick={() => setActiveTab("settings")}
                className="rounded border border-amber-500/40 bg-amber-500/10 px-2.5 py-1 text-xs text-amber-200 hover:bg-amber-500/20"
              >
                Chưa kết nối kênh YouTube → Mở Cài đặt
              </button>
            )
          )}
        </div>

        <div className="grid gap-2 sm:grid-cols-2">
          <label className="flex items-center gap-2 text-sm text-zinc-200">
            <input
              type="checkbox"
              checked={Boolean(value.upload_youtube)}
              onChange={(e) => update({ upload_youtube: e.target.checked })}
              className="accent-indigo-500"
            />
            Tự động đăng video chính (chương lẻ hoặc tập gộp) lên YouTube
          </label>
          <label className="flex items-center gap-2 text-sm text-zinc-200">
            <input
              type="checkbox"
              checked={Boolean(value.upload_youtube_shorts)}
              onChange={(e) => update({ upload_youtube_shorts: e.target.checked })}
              className="accent-indigo-500"
            />
            Tự động đăng luôn Video Short lên YouTube (khi bật tự tạo Short)
          </label>
        </div>

        {ytEnabled && (
          <div className="space-y-4 border-t border-zinc-800 pt-4 text-xs">
            {ytNotice && (
              <p className="rounded bg-amber-500/10 px-3 py-2 text-amber-200">{ytNotice}</p>
            )}

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="flex items-center gap-2 text-zinc-300">
                <input
                  type="checkbox"
                  checked={value.youtube_ai_metadata ?? true}
                  onChange={(e) => update({ youtube_ai_metadata: e.target.checked })}
                  className="accent-indigo-500"
                />
                AI tự viết tiêu đề, mô tả &amp; thẻ thu hút trước khi đăng
              </label>
              <label className="flex items-center gap-2 text-zinc-300">
                <input
                  type="checkbox"
                  checked={value.youtube_notify_subscribers ?? true}
                  onChange={(e) => update({ youtube_notify_subscribers: e.target.checked })}
                  className="accent-indigo-500"
                />
                Thông báo cho người đăng ký kênh
              </label>
            </div>

            <YoutubePlaylistField
              playlists={playlists}
              loading={loadingPlaylists}
              connected={!!ytStatus?.connected}
              value={value.youtube_playlist_id}
              defaultNewTitle={seriesName}
              label="Danh sách phát (Playlist) tự động gắn khi đăng"
              onChange={(playlistId) => update({ youtube_playlist_id: playlistId })}
              onRefresh={() => loadPlaylists(false)}
              onPlaylistCreated={(created) =>
                setPlaylists((prev) => [created, ...prev.filter((p) => p.id !== created.id)])
              }
              onError={(msg) => setYtNotice(msg)}
            />

            {/* Smart Schedule Configuration */}
            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-900/60 p-3">
              <div className="flex items-center gap-1.5 font-medium text-zinc-200">
                <Clock className="h-3.5 w-3.5 text-indigo-400" />
                Lịch công khai tự động trên YouTube
              </div>
              <div className="grid gap-3 sm:grid-cols-2">
                <label className="space-y-1 text-zinc-400">
                  <span>Kiểu lên lịch đăng</span>
                  <select
                    className={inputClass}
                    value={scheduleMode}
                    onChange={(e) =>
                      update({ youtube_schedule_mode: e.target.value as YoutubeScheduleMode })
                    }
                  >
                    <option value="immediate">Đăng ngay khi render xong</option>
                    <option value="interval_hours">Giãn cách đều giữa các video (cách N giờ)</option>
                    <option value="daily_slots">Khung giờ vàng cố định mỗi ngày (HH:MM)</option>
                  </select>
                </label>

                {scheduleMode === "immediate" && (
                  <label className="space-y-1 text-zinc-400">
                    <span>Chế độ hiển thị khi đăng ngay</span>
                    <select
                      className={inputClass}
                      value={value.youtube_privacy ?? "public"}
                      onChange={(e) =>
                        update({ youtube_privacy: e.target.value as YoutubePrivacy })
                      }
                    >
                      <option value="public">Công khai ngay</option>
                      <option value="unlisted">Không công khai</option>
                      <option value="private">Riêng tư (duyệt tay sau)</option>
                    </select>
                  </label>
                )}

                {scheduleMode === "interval_hours" && (
                  <div className="space-y-1 text-zinc-400">
                    <span>Mỗi video cách nhau (giờ)</span>
                    <input
                      type="number"
                      min={0.5}
                      max={168}
                      step={0.5}
                      className={inputClass}
                      value={value.youtube_schedule_interval_hours ?? 4}
                      onChange={(e) =>
                        update({
                          youtube_schedule_interval_hours: Math.max(
                            0.25,
                            Math.min(168, Number(e.target.value) || 4)
                          ),
                        })
                      }
                    />
                    <div className="flex flex-wrap gap-1 pt-1 text-[11px]">
                      {[2, 4, 6, 12, 24].map((h) => (
                        <button
                          key={h}
                          type="button"
                          onClick={() => update({ youtube_schedule_interval_hours: h })}
                          className="rounded border border-zinc-700 bg-zinc-950 px-2 py-0.5 text-zinc-300 hover:bg-zinc-800"
                        >
                          {h}h
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {scheduleMode === "daily_slots" && (
                  <div className="space-y-1 text-zinc-400">
                    <span>Khung giờ vàng hằng ngày (cách nhau dấu phẩy)</span>
                    <input
                      type="text"
                      placeholder="11:30, 19:30"
                      className={`${inputClass} font-mono`}
                      value={value.youtube_daily_slots ?? "11:30, 19:30"}
                      onChange={(e) => update({ youtube_daily_slots: e.target.value })}
                    />
                    <div className="flex flex-wrap gap-1 pt-1 text-[11px]">
                      {["19:30", "11:30, 19:30", "07:00, 12:00, 20:00"].map((preset) => (
                        <button
                          key={preset}
                          type="button"
                          onClick={() => update({ youtube_daily_slots: preset })}
                          className="rounded border border-zinc-700 bg-zinc-950 px-2 py-0.5 font-mono text-zinc-300 hover:bg-zinc-800"
                        >
                          {preset}
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </div>
              {scheduleMode !== "immediate" && (
                <p className="text-[11px] text-zinc-500">
                  Video sẽ được tải lên ở chế độ hẹn giờ và YouTube tự động chuyển sang <strong>Công khai</strong> đúng khung giờ kế tiếp chưa có video đặt lịch.
                </p>
              )}
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1 text-zinc-400">
                <span>Danh mục YouTube</span>
                <select
                  className={inputClass}
                  value={value.youtube_category_id ?? "24"}
                  onChange={(e) => update({ youtube_category_id: e.target.value })}
                >
                  {CATEGORIES.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="space-y-1 text-zinc-400">
                <span>Khai báo đối tượng người xem</span>
                <select
                  className={inputClass}
                  value={value.youtube_made_for_kids ? "yes" : "no"}
                  onChange={(e) => update({ youtube_made_for_kids: e.target.value === "yes" })}
                >
                  <option value="no">Không, không dành cho trẻ em</option>
                  <option value="yes">Có, dành cho trẻ em</option>
                </select>
              </label>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
