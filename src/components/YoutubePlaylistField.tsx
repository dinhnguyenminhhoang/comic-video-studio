import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink, ListVideo, Loader2, Plus, RefreshCw } from "lucide-react";
import { inputClass } from "../lib/projectSettings";
import {
  tauriApi,
  type YoutubePlaylist,
  type YoutubePrivacy,
} from "../lib/tauriApi";

const PRIVACY_SHORT: Record<string, string> = {
  public: "Công khai",
  unlisted: "Không công khai",
  private: "Riêng tư",
};

export function YoutubePlaylistField({
  playlists,
  loading,
  connected,
  value,
  disabled = false,
  defaultNewTitle = "",
  label = "Danh sách phát (Playlist)",
  onChange,
  onRefresh,
  onPlaylistCreated,
  onError,
}: {
  playlists: YoutubePlaylist[];
  loading: boolean;
  connected: boolean;
  value: string | null | undefined;
  disabled?: boolean;
  defaultNewTitle?: string;
  label?: string;
  onChange: (playlistId: string | null) => void;
  onRefresh: () => void;
  onPlaylistCreated: (playlist: YoutubePlaylist) => void;
  onError?: (message: string) => void;
}) {
  const [creating, setCreating] = useState(false);
  const [newTitle, setNewTitle] = useState("");
  const [newPrivacy, setNewPrivacy] = useState<YoutubePrivacy>("public");
  const [submitting, setSubmitting] = useState(false);

  const selectedId = value?.trim() || "";
  const selectedPlaylist = playlists.find((p) => p.id === selectedId) ?? null;

  const openCreateForm = () => {
    setNewTitle((prev) => prev.trim() || defaultNewTitle.trim());
    setCreating(true);
  };

  const handleCreate = async () => {
    const trimmed = newTitle.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    try {
      const created = await tauriApi.createYoutubePlaylist({
        title: trimmed,
        privacy: newPrivacy,
      });
      onPlaylistCreated(created);
      onChange(created.id);
      setCreating(false);
      setNewTitle("");
    } catch (err) {
      onError?.(`Chưa tạo được danh sách phát: ${String(err)}`);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-2 text-zinc-400">
        <span className="inline-flex items-center gap-1.5">
          <ListVideo className="h-3.5 w-3.5 text-indigo-400" />
          {label}
        </span>
        <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
          {selectedId && (
            <button
              type="button"
              onClick={() =>
                openUrl(`https://www.youtube.com/playlist?list=${encodeURIComponent(selectedId)}`).catch(
                  (e) => onError?.(String(e))
                )
              }
              className="inline-flex items-center gap-1 text-indigo-300 hover:text-indigo-200"
              title="Mở danh sách phát trên YouTube"
            >
              Xem playlist
              <ExternalLink className="h-3 w-3" />
            </button>
          )}
          <button
            type="button"
            disabled={disabled || !connected || loading}
            onClick={onRefresh}
            className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-950 px-2 py-0.5 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
            title="Tải lại danh sách phát từ kênh YouTube"
          >
            <RefreshCw className={`h-3 w-3 ${loading ? "animate-spin" : ""}`} />
            Làm mới
          </button>
          <button
            type="button"
            disabled={disabled || !connected || submitting}
            onClick={() => (creating ? setCreating(false) : openCreateForm())}
            className="inline-flex items-center gap-1 rounded border border-indigo-500/40 bg-indigo-500/10 px-2 py-0.5 text-indigo-200 hover:bg-indigo-500/20 disabled:opacity-40"
            title="Tạo danh sách phát mới trực tiếp trên kênh YouTube"
          >
            <Plus className="h-3 w-3" />
            Tạo mới
          </button>
        </div>
      </div>

      <select
        aria-label={label}
        disabled={disabled || !connected}
        className={inputClass}
        value={selectedId}
        onChange={(e) => onChange(e.target.value || null)}
      >
        <option value="">
          {!connected
            ? "— Kết nối kênh YouTube để chọn danh sách phát —"
            : loading && playlists.length === 0
              ? "Đang tải danh sách phát từ kênh…"
              : "— Không thêm vào danh sách phát —"}
        </option>
        {playlists.map((pl) => (
          <option key={pl.id} value={pl.id}>
            {pl.title} ({pl.item_count} video · {PRIVACY_SHORT[pl.privacy] ?? pl.privacy})
          </option>
        ))}
        {selectedId && !selectedPlaylist && (
          <option value={selectedId}>
            {loading
              ? `Đang tải… (${selectedId})`
              : `Danh sách phát đã lưu (${selectedId})`}
          </option>
        )}
      </select>

      {creating && (
        <div className="grid gap-2 rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-2.5 sm:grid-cols-12">
          <input
            type="text"
            placeholder="Tên danh sách phát mới (vd: Vạn Cổ Chí Tôn)"
            value={newTitle}
            disabled={submitting}
            onChange={(e) => setNewTitle(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                handleCreate();
              }
            }}
            className={`${inputClass} sm:col-span-6`}
          />
          <select
            value={newPrivacy}
            disabled={submitting}
            onChange={(e) => setNewPrivacy(e.target.value as YoutubePrivacy)}
            className={`${inputClass} sm:col-span-3`}
          >
            <option value="public">Công khai</option>
            <option value="unlisted">Không công khai</option>
            <option value="private">Riêng tư</option>
          </select>
          <div className="flex items-center gap-1.5 sm:col-span-3">
            <button
              type="button"
              disabled={submitting || !newTitle.trim()}
              onClick={handleCreate}
              className="inline-flex flex-1 items-center justify-center gap-1 rounded-md bg-indigo-600 px-2.5 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
            >
              {submitting && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              Tạo
            </button>
            <button
              type="button"
              disabled={submitting}
              onClick={() => setCreating(false)}
              className="rounded-md border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
            >
              Hủy
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
