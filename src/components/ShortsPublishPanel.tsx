import { useCallback, useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  CheckSquare,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  Loader2,
  Play,
  Save,
  Scissors,
  Square,
  Upload,
} from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type BatchShortPublishResult,
  type ChapterShortsPublishState,
  type PublishDocument,
  type ShortPublishDraftInput,
  type ShortPublishItem,
  type YoutubePlaylist,
  type YoutubePrivacy,
  type YoutubeStatus,
  type YoutubeUploadRecord,
} from "../lib/tauriApi";
import { useAppStore, type JobUpdate } from "../store/useAppStore";
import { YoutubePlaylistField } from "./YoutubePlaylistField";

const CATEGORIES = [
  { id: "24", label: "Giải trí" },
  { id: "1", label: "Phim & Hoạt hình" },
  { id: "20", label: "Trò chơi" },
  { id: "22", label: "Mọi người & Blog" },
  { id: "27", label: "Giáo dục" },
];

const PRIVACY_LABELS: Record<YoutubePrivacy, string> = {
  private: "Riêng tư",
  unlisted: "Không công khai",
  public: "Công khai",
};

const STATUS_LABELS: Record<YoutubeUploadRecord["status"], string> = {
  uploading: "Tải dở",
  finalizing: "Chờ xác nhận",
  completed: "Đã đăng",
  expired: "Phiên hết hạn",
  abandoned: "Đã bỏ",
  unknown: "Không rõ — kiểm tra Studio",
};

const panelClass = "rounded-xl border border-zinc-800 bg-zinc-900/50 p-4";
const linkClass = "inline-flex items-center gap-1 text-indigo-300 underline hover:text-indigo-100";

function parseTags(text: string): string[] {
  const tags = text
    .split(",")
    .map((tag) => tag.split(/\s+/).filter(Boolean).join(" "))
    .filter(Boolean);
  return [...new Set(tags)];
}

function tagsLength(tags: string[]): number {
  return (
    tags.reduce((sum, tag) => sum + [...tag].length + (tag.includes(" ") ? 2 : 0), 0) +
    Math.max(0, tags.length - 1)
  );
}

function toLocalInput(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000)
    .toISOString()
    .slice(0, 16);
}

function validateDocForUpload(doc: PublishDocument, index: number): string[] {
  const errs: string[] = [];
  if (!doc.title.trim()) errs.push(`Phần ${index}: chưa nhập tiêu đề.`);
  if ([...doc.title].length > 100) errs.push(`Phần ${index}: tiêu đề vượt quá 100 ký tự.`);
  if (new TextEncoder().encode(doc.description).length > 5000) {
    errs.push(`Phần ${index}: mô tả vượt quá 5000 byte.`);
  }
  if (tagsLength(doc.tags) > 500) errs.push(`Phần ${index}: thẻ vượt quá 500 ký tự.`);
  if ([doc.title, doc.description, ...doc.tags].some((t) => /[<>]/.test(t))) {
    errs.push(`Phần ${index}: không được dùng ký tự < hoặc >.`);
  }
  if (doc.made_for_kids === null) {
    errs.push(`Phần ${index}: chưa chọn đối tượng trẻ em.`);
  }
  if (doc.publish_at && new Date(doc.publish_at).getTime() <= Date.now()) {
    errs.push(`Phần ${index}: giờ hẹn đăng phải ở tương lai.`);
  }
  return errs;
}

export function ShortsPublishPanel({ chapterId }: { chapterId: string }) {
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const seriesList = useAppStore((s) => s.seriesList);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);

  const [state, setState] = useState<ChapterShortsPublishState | null>(null);
  const [account, setAccount] = useState<YoutubeStatus | null>(null);
  const [playlists, setPlaylists] = useState<YoutubePlaylist[]>([]);
  const [loadingPlaylists, setLoadingPlaylists] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, PublishDocument>>({});
  const [tagsTextById, setTagsTextById] = useState<Record<string, string>>({});
  const [dirtyIds, setDirtyIds] = useState<Record<string, boolean>>({});
  const [selectedIds, setSelectedIds] = useState<Record<string, boolean>>({});
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [allowDuplicate, setAllowDuplicate] = useState(false);

  // Bulk settings bar state
  const [bulkPrivacy, setBulkPrivacy] = useState<YoutubePrivacy>("private");
  const [bulkCategory, setBulkCategory] = useState("24");
  const [bulkKids, setBulkKids] = useState<boolean | null>(false);
  const [bulkSynthetic, setBulkSynthetic] = useState(true);
  const [bulkNotify, setBulkNotify] = useState(false);
  const [bulkPlaylistId, setBulkPlaylistId] = useState<string | null>(null);
  const [bulkStartAt, setBulkStartAt] = useState("");
  const [bulkStepHours, setBulkStepHours] = useState(4);

  const [busyMode, setBusyMode] = useState<"batch" | "save" | null>(null);
  const [publishingClipId, setPublishingClipId] = useState<string | null>(null);
  const [progressByClip, setProgressByClip] = useState<Record<string, JobUpdate>>({});
  const [batchResult, setBatchResult] = useState<BatchShortPublishResult | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const reload = useCallback(async () => {
    const next = await tauriApi.getChapterShortsYoutubePublishState(chapterId);
    setState(next);
    setDrafts((current) => {
      const merged: Record<string, PublishDocument> = {};
      for (const item of next.items) {
        merged[item.clip_id] = current[item.clip_id] ?? item.document;
      }
      return merged;
    });
    setTagsTextById((current) => {
      const merged: Record<string, string> = {};
      for (const item of next.items) {
        merged[item.clip_id] = current[item.clip_id] ?? item.document.tags.join(", ");
      }
      return merged;
    });
    setSelectedIds((current) => {
      if (Object.keys(current).length > 0) return current;
      const initial: Record<string, boolean> = {};
      for (const item of next.items) {
        const alreadyDone = item.uploads.some(
          (u) => u.status === "completed" || u.status === "unknown"
        );
        if (item.video && !alreadyDone) {
          initial[item.clip_id] = true;
        }
      }
      return initial;
    });
  }, [chapterId]);

  const loadPlaylists = useCallback(async (silent = true) => {
    if (!isTauriRuntime()) return;
    setLoadingPlaylists(true);
    try {
      setPlaylists(await tauriApi.listYoutubePlaylists());
    } catch (err) {
      if (!silent) {
        setNotice(`Không tải được danh sách phát YouTube: ${String(err)}`);
      }
    } finally {
      setLoadingPlaylists(false);
    }
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    reload()
      .then(() => {})
      .catch((err) => setNotice(`Không tải được danh sách Video Short: ${String(err)}`));
    tauriApi
      .getYoutubeStatus()
      .then((st) => {
        setAccount(st);
        if (st.connected) {
          loadPlaylists(true);
        }
      })
      .catch((err) => setNotice(String(err)));
  }, [reload, loadPlaylists]);

  useEffect(() => {
    if (!state?.items.length) return;
    setBulkPlaylistId((prev) => prev ?? state.items[0]?.document.playlist_id ?? null);
  }, [state?.items]);

  useEffect(() => {
    if (
      lastJobUpdate &&
      lastJobUpdate.chapterId === chapterId &&
      lastJobUpdate.itemKey.startsWith("short_upload:")
    ) {
      const cid = lastJobUpdate.itemKey.slice("short_upload:".length);
      setProgressByClip((prev) => ({ ...prev, [cid]: lastJobUpdate }));
    }
  }, [lastJobUpdate, chapterId]);

  const anyRemoteUploading = !!state?.items.some((i) => i.uploading);
  useEffect(() => {
    if (!anyRemoteUploading) return;
    const timer = window.setInterval(() => reload().catch(() => {}), 3000);
    return () => window.clearInterval(timer);
  }, [anyRemoteUploading, reload]);

  if (!state) {
    return (
      <div className={`${panelClass} text-xs text-zinc-400`}>
        {notice ?? (
          <span className="flex items-center gap-2">
            <Loader2 className="h-4 w-4 animate-spin" />
            Đang tải danh sách Video Short…
          </span>
        )}
      </div>
    );
  }

  if (state.items.length === 0) {
    return (
      <div className={`${panelClass} space-y-3 text-xs text-zinc-300`}>
        <p>
          Chương này chưa có Video Short nào. Hãy sang <strong>Bước 9b · Video Short</strong> để cắt và xuất video trước khi đăng lên YouTube.
        </p>
        <button
          type="button"
          className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500"
          onClick={() => setActiveTab("shorts")}
        >
          <Scissors className="h-3.5 w-3.5" />
          Mở Bước 9b · Video Short
        </button>
      </div>
    );
  }

  const getDraft = (item: ShortPublishItem): PublishDocument => {
    const base = drafts[item.clip_id] ?? item.document;
    const tagsStr = tagsTextById[item.clip_id] ?? base.tags.join(", ");
    return { ...base, tags: parseTags(tagsStr) };
  };

  const updateDraft = (clipId: string, patch: Partial<PublishDocument>) => {
    const fallback = state.items.find((i) => i.clip_id === clipId)?.document;
    if (!fallback) return;
    setDrafts((prev) => ({
      ...prev,
      [clipId]: { ...(prev[clipId] ?? fallback), ...patch },
    }));
    setDirtyIds((prev) => ({ ...prev, [clipId]: true }));
  };

  const renderedItems = state.items.filter((i) => !!i.video);
  const selectedItems = renderedItems.filter((i) => !!selectedIds[i.clip_id]);
  const isLocked = busyMode !== null || publishingClipId !== null || anyRemoteUploading;

  const selectUnpublished = () => {
    const next: Record<string, boolean> = {};
    for (const item of renderedItems) {
      const done = item.uploads.some((u) => u.status === "completed" || u.status === "unknown");
      if (!done) next[item.clip_id] = true;
    }
    setSelectedIds(next);
  };

  const selectAllRendered = () => {
    const next: Record<string, boolean> = {};
    for (const item of renderedItems) {
      next[item.clip_id] = true;
    }
    setSelectedIds(next);
  };

  const clearSelection = () => setSelectedIds({});

  const applyBulkSettings = () => {
    const targets = selectedItems.length > 0 ? selectedItems : state.items;
    if (targets.length === 0) return;

    const startMs =
      bulkPrivacy === "private" && bulkStartAt
        ? new Date(bulkStartAt).getTime()
        : null;
    const stepMs = Math.max(0, bulkStepHours) * 3600_000;

    setDrafts((prev) => {
      const next = { ...prev };
      targets.forEach((item, idx) => {
        const cur = next[item.clip_id] ?? item.document;
        const scheduledIso =
          startMs !== null && Number.isFinite(startMs)
            ? new Date(startMs + idx * stepMs).toISOString()
            : null;
        next[item.clip_id] = {
          ...cur,
          privacy: bulkPrivacy,
          category_id: bulkCategory,
          made_for_kids: bulkKids,
          contains_synthetic_media: bulkSynthetic,
          notify_subscribers: bulkNotify,
          playlist_id: bulkPlaylistId,
          publish_at: bulkPrivacy === "private" ? scheduledIso : null,
        };
      });
      return next;
    });
    setDirtyIds((prev) => {
      const next = { ...prev };
      targets.forEach((item) => {
        next[item.clip_id] = true;
      });
      return next;
    });
    setNotice(
      `Đã áp dụng cấu hình chung cho ${targets.length} Video Short${
        startMs !== null ? ` (hẹn đăng cách nhau ${bulkStepHours}h)` : ""
      }.`
    );
  };

  const saveOne = async (item: ShortPublishItem) => {
    const doc = getDraft(item);
    await tauriApi.saveShortYoutubePublishDocument(chapterId, item.clip_id, doc);
    setDrafts((prev) => ({ ...prev, [item.clip_id]: doc }));
    setTagsTextById((prev) => ({ ...prev, [item.clip_id]: doc.tags.join(", ") }));
    setDirtyIds((prev) => ({ ...prev, [item.clip_id]: false }));
  };

  const handleSaveOne = async (item: ShortPublishItem) => {
    setBusyMode("save");
    setNotice(null);
    try {
      await saveOne(item);
      setNotice(`Đã lưu thông tin đăng cho Phần ${item.index}.`);
    } catch (err) {
      setNotice(`Lỗi lưu Phần ${item.index}: ${String(err)}`);
    } finally {
      setBusyMode(null);
    }
  };

  const handlePublishSingle = async (item: ShortPublishItem) => {
    const doc = getDraft(item);
    const errs = validateDocForUpload(doc, item.index);
    if (!account?.connected) errs.unshift("Chưa kết nối kênh YouTube.");
    if (!item.video) errs.unshift(`Phần ${item.index}: chưa xuất file MP4.`);
    if (errs.length > 0) {
      setNotice(errs.join(" "));
      return;
    }

    const chosenPlaylist = doc.playlist_id
      ? playlists.find((p) => p.id === doc.playlist_id)?.title ?? doc.playlist_id
      : null;
    const ok = await confirmDialog({
      title: `Đăng Video Short Phần ${item.index}`,
      message: `Kênh: ${account?.channel?.title ?? ""}\nTiêu đề: ${doc.title}\nChế độ: ${PRIVACY_LABELS[doc.privacy]}${chosenPlaylist ? `\nDanh sách phát: ${chosenPlaylist}` : ""}${allowDuplicate ? "\n\nCho phép đăng bản mới dù đã từng đăng." : ""}`,
      confirmLabel: "Đăng Short",
    });
    if (!ok) return;

    setPublishingClipId(item.clip_id);
    setNotice(null);
    setBatchResult(null);
    try {
      await saveOne(item);
      const res = await tauriApi.publishShortToYoutube(
        chapterId,
        item.clip_id,
        allowDuplicate
      );
      setBatchResult({
        succeeded: 1,
        failed: 0,
        items: [
          {
            clip_id: item.clip_id,
            index: item.index,
            title: doc.title,
            ok: true,
            result: res,
            error: null,
          },
        ],
      });
      setNotice(`Đã đăng Phần ${item.index} lên YouTube Shorts!`);
    } catch (err) {
      setNotice(`Chưa đăng được Phần ${item.index}: ${String(err)}`);
    } finally {
      setPublishingClipId(null);
      reload().catch(() => {});
      tauriApi.getYoutubeStatus().then(setAccount).catch(() => {});
    }
  };

  const selectedValidationErrors = selectedItems.flatMap((item) =>
    validateDocForUpload(getDraft(item), item.index)
  );
  const batchProblems = [
    !account?.connected && "Chưa kết nối kênh YouTube.",
    selectedItems.length === 0 && "Chưa chọn Video Short nào đã xuất MP4.",
    ...selectedValidationErrors,
  ].filter((x): x is string => !!x);

  const anySelectedPublished = selectedItems.some((item) =>
    item.uploads.some((u) => u.status === "completed" || u.status === "unknown")
  );

  const handlePublishBatch = async () => {
    if (batchProblems.length > 0) {
      setNotice(batchProblems.slice(0, 3).join(" "));
      return;
    }
    const ok = await confirmDialog({
      title: `Đăng hàng loạt ${selectedItems.length} Video Short`,
      message: `Kênh: ${account?.channel?.title ?? ""}\nSố lượng: ${selectedItems.length} Short sẽ được tải lần lượt lên YouTube.${allowDuplicate ? "\n\nĐang bật cho phép đăng thêm bản mới." : ""}`,
      confirmLabel: `Đăng ${selectedItems.length} Short`,
    });
    if (!ok) return;

    setBusyMode("batch");
    setNotice(`Đang tải ${selectedItems.length} Video Short lên YouTube…`);
    setBatchResult(null);
    try {
      const payload: ShortPublishDraftInput[] = selectedItems.map((item) => ({
        clip_id: item.clip_id,
        document: getDraft(item),
      }));
      await tauriApi.saveChapterShortsYoutubePublishDocuments(chapterId, payload);
      setDirtyIds((prev) => {
        const next = { ...prev };
        selectedItems.forEach((item) => {
          next[item.clip_id] = false;
        });
        return next;
      });
      const res = await tauriApi.publishChapterShortsToYoutube(
        chapterId,
        selectedItems.map((i) => i.clip_id),
        allowDuplicate
      );
      setBatchResult(res);
      setNotice(
        `Hoàn tất đăng hàng loạt: ${res.succeeded} thành công${res.failed > 0 ? `, ${res.failed} lỗi` : ""}.`
      );
      if (res.failed === 0) setAllowDuplicate(false);
    } catch (err) {
      setNotice(`Lỗi đăng hàng loạt: ${String(err)}`);
    } finally {
      setBusyMode(null);
      reload().catch(() => {});
      tauriApi.getYoutubeStatus().then(setAccount).catch(() => {});
    }
  };

  const open = (url: string) => openUrl(url).catch((err) => setNotice(String(err)));
  const shortsWatchUrl = (id: string) => `https://www.youtube.com/shorts/${id}`;
  const studioUrl = (id: string) => `https://studio.youtube.com/video/${id}/edit`;
  const seriesName = seriesList.find((s) => s.id === selectedSeriesId)?.name ?? "";
  const defaultShortsPlaylistTitle = seriesName ? `${seriesName} - Shorts` : "Shorts";

  return (
    <div className="space-y-4 text-xs">
      {notice && (
        <div
          role="status"
          className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-indigo-200"
        >
          {notice}
        </div>
      )}

      {/* Channel Connection Bar */}
      <div className={`${panelClass} flex flex-wrap items-center justify-between gap-3`}>
        {account?.connected ? (
          <span className="text-zinc-300">
            Đăng lên kênh <strong className="text-white">{account.channel?.title}</strong>
          </span>
        ) : (
          <span className="text-amber-300">Chưa kết nối kênh YouTube.</span>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            className={secondaryButtonClass}
            onClick={() => setActiveTab("shorts")}
          >
            Quay lại Bước 9b · Video Short
          </button>
          <button
            type="button"
            className={secondaryButtonClass}
            onClick={() => setActiveTab("settings")}
          >
            {account?.connected ? "Đổi kênh" : "Kết nối trong Cài đặt"}
          </button>
        </div>
      </div>

      {/* Bulk Selection, Quick Settings & Batch Publish Bar */}
      <div className={`${panelClass} space-y-3`}>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h3 className="text-sm font-semibold text-white">
              Đăng hàng loạt hoặc chọn từng Video Short ({selectedItems.length}/{renderedItems.length} sẵn sàng)
            </h3>
            <p className="text-[11px] text-zinc-400">
              Áp nhanh chế độ hiển thị, đối tượng trẻ em hoặc hẹn giờ giãn cách rồi đăng toàn bộ các phần đã chọn.
            </p>
          </div>
          <div className="flex flex-wrap gap-1.5">
            <button
              type="button"
              disabled={isLocked}
              onClick={selectUnpublished}
              className="rounded bg-zinc-800 px-2.5 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700 disabled:opacity-40"
            >
              Chọn chưa đăng
            </button>
            <button
              type="button"
              disabled={isLocked}
              onClick={selectAllRendered}
              className="rounded bg-zinc-800 px-2.5 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700 disabled:opacity-40"
            >
              Chọn tất cả đã xuất
            </button>
            <button
              type="button"
              disabled={isLocked}
              onClick={clearSelection}
              className="rounded border border-zinc-700 px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
            >
              Bỏ chọn
            </button>
          </div>
        </div>

        <div className="grid gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 sm:grid-cols-2 lg:grid-cols-4">
          <label className="space-y-1 text-zinc-400">
            <span>Chế độ hiển thị</span>
            <select
              className={inputClass}
              value={bulkPrivacy}
              onChange={(e) => setBulkPrivacy(e.target.value as YoutubePrivacy)}
            >
              {Object.entries(PRIVACY_LABELS).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-zinc-400">
            <span>Danh mục</span>
            <select
              className={inputClass}
              value={bulkCategory}
              onChange={(e) => setBulkCategory(e.target.value)}
            >
              {CATEGORIES.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.label}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-zinc-400">
            <span>Dành cho trẻ em</span>
            <select
              className={inputClass}
              value={bulkKids === null ? "" : bulkKids ? "yes" : "no"}
              onChange={(e) =>
                setBulkKids(e.target.value === "" ? null : e.target.value === "yes")
              }
            >
              <option value="no">Không dành cho trẻ em</option>
              <option value="yes">Có, dành cho trẻ em</option>
            </select>
          </label>
          <div className="flex flex-col justify-end gap-1.5">
            <label className="flex items-center gap-2 text-zinc-300">
              <input
                type="checkbox"
                checked={bulkSynthetic}
                onChange={(e) => setBulkSynthetic(e.target.checked)}
                className="h-3.5 w-3.5 accent-indigo-500"
              />
              Khai báo nội dung AI
            </label>
            <label className="flex items-center gap-2 text-zinc-300">
              <input
                type="checkbox"
                checked={bulkNotify}
                onChange={(e) => setBulkNotify(e.target.checked)}
                className="h-3.5 w-3.5 accent-indigo-500"
              />
              Thông báo đăng ký
            </label>
          </div>

          <div className="sm:col-span-2 lg:col-span-3">
            <YoutubePlaylistField
              playlists={playlists}
              loading={loadingPlaylists}
              connected={!!account?.connected}
              value={bulkPlaylistId}
              disabled={isLocked}
              defaultNewTitle={defaultShortsPlaylistTitle}
              label="Danh sách phát (Playlist) áp dụng chung"
              onChange={(playlistId) => setBulkPlaylistId(playlistId)}
              onRefresh={() => loadPlaylists(false)}
              onPlaylistCreated={(created) =>
                setPlaylists((prev) => [created, ...prev.filter((p) => p.id !== created.id)])
              }
              onError={(msg) => setNotice(msg)}
            />
          </div>

          {bulkPrivacy === "private" && (
            <>
              <label className="space-y-1 text-zinc-400 sm:col-span-2">
                <span>Hẹn giờ công khai bắt đầu (tùy chọn)</span>
                <input
                  type="datetime-local"
                  className={inputClass}
                  value={bulkStartAt}
                  onChange={(e) => setBulkStartAt(e.target.value)}
                />
              </label>
              <label className="space-y-1 text-zinc-400">
                <span>Mỗi Short cách nhau (giờ)</span>
                <input
                  type="number"
                  min={0}
                  max={168}
                  step={1}
                  className={inputClass}
                  value={bulkStepHours}
                  onChange={(e) =>
                    setBulkStepHours(Math.max(0, Math.min(168, Number(e.target.value) || 0)))
                  }
                />
              </label>
            </>
          )}

          <div className="flex items-end">
            <button
              type="button"
              disabled={isLocked}
              onClick={applyBulkSettings}
              className={`w-full ${secondaryButtonClass}`}
            >
              Áp dụng cho {selectedItems.length > 0 ? `${selectedItems.length} Short đã chọn` : "tất cả"}
            </button>
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3">
          {anySelectedPublished ? (
            <label className="flex items-center gap-2 text-amber-200">
              <input
                type="checkbox"
                checked={allowDuplicate}
                disabled={isLocked}
                onChange={(e) => setAllowDuplicate(e.target.checked)}
                className="h-4 w-4 accent-amber-500"
              />
              Cho phép đăng thêm bản mới dù Short đã có trên kênh
            </label>
          ) : (
            <span className="text-[11px] text-zinc-500">
              Mẹo: Nên giữ tiêu đề ngắn dưới 100 ký tự kèm #shorts để YouTube nhận diện đúng định dạng Shorts.
            </span>
          )}

          <button
            type="button"
            disabled={isLocked || batchProblems.length > 0}
            onClick={handlePublishBatch}
            className={`inline-flex items-center gap-2 font-semibold ${buttonClass}`}
          >
            {busyMode === "batch" ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <Upload className="h-4 w-4" />
            )}
            {busyMode === "batch"
              ? "Đang đăng hàng loạt…"
              : `Đăng hàng loạt (${selectedItems.length} Short)`}
          </button>
        </div>

        {!isLocked && batchProblems.length > 0 && selectedItems.length > 0 && (
          <ul className="list-disc space-y-0.5 pl-4 text-amber-300">
            {batchProblems.slice(0, 5).map((p) => (
              <li key={p}>{p}</li>
            ))}
          </ul>
        )}
      </div>

      {/* Batch Upload Summary */}
      {batchResult && (
        <div className={`${panelClass} space-y-2 border-emerald-500/30 bg-emerald-500/5`}>
          <div className="font-semibold text-white">
            Kết quả đăng: {batchResult.succeeded} thành công
            {batchResult.failed > 0 ? `, ${batchResult.failed} thất bại` : ""}
          </div>
          <div className="space-y-1.5">
            {batchResult.items.map((r) => (
              <div
                key={r.clip_id}
                className="flex flex-wrap items-center justify-between gap-2 rounded border border-zinc-800 bg-zinc-950/60 px-3 py-1.5"
              >
                <span className="truncate text-zinc-200">
                  Phần {r.index} · {r.title}
                </span>
                {r.ok && r.result ? (
                  <div className="flex flex-wrap items-center gap-3 text-emerald-300">
                    <span>Đã đăng ({r.result.privacy})</span>
                    <button
                      type="button"
                      className={linkClass}
                      onClick={() => open(r.result!.watch_url)}
                    >
                      Xem Shorts <ExternalLink className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      className={linkClass}
                      onClick={() => open(r.result!.studio_url)}
                    >
                      Studio <ExternalLink className="h-3 w-3" />
                    </button>
                  </div>
                ) : (
                  <span className="text-red-300">{r.error ?? "Lỗi không xác định"}</span>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Per-Short List */}
      <div className="space-y-3">
        {state.items.map((item) => {
          const doc = getDraft(item);
          const tagsStr = tagsTextById[item.clip_id] ?? doc.tags.join(", ");
          const selected = !!selectedIds[item.clip_id];
          const expanded = expandedId === item.clip_id;
          const previewOpen = previewId === item.clip_id;
          const dirty = !!dirtyIds[item.clip_id];
          const clipUploading = publishingClipId === item.clip_id || item.uploading;
          const prog = progressByClip[item.clip_id];
          const published = item.uploads.some(
            (u) => u.status === "completed" || u.status === "unknown"
          );
          const docProblems = validateDocForUpload(doc, item.index);
          const canSinglePublish =
            !isLocked && !!account?.connected && !!item.video && docProblems.length === 0;

          return (
            <div key={item.clip_id} className={`${panelClass} space-y-3`}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    disabled={isLocked || !item.video}
                    onClick={() =>
                      setSelectedIds((prev) => ({
                        ...prev,
                        [item.clip_id]: !prev[item.clip_id],
                      }))
                    }
                    className="inline-flex items-center gap-1.5 font-semibold text-white disabled:opacity-40"
                    title={item.video ? "Chọn để đăng hàng loạt" : "Cần xuất MP4 trước"}
                  >
                    {selected ? (
                      <CheckSquare className="h-4 w-4 text-indigo-400" />
                    ) : (
                      <Square className="h-4 w-4 text-zinc-500" />
                    )}
                    Phần {item.index}
                  </button>
                  <span className="rounded bg-zinc-800 px-2 py-0.5 font-mono text-[11px] text-zinc-300">
                    Đoạn #{item.start_segment_idx + 1}→#{item.end_segment_idx + 1} ·{" "}
                    {(item.duration_ms / 1000).toFixed(1)}s
                  </span>
                  {item.video ? (
                    <span className="rounded bg-emerald-500/15 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                      {(item.video.size_bytes / 1_048_576).toFixed(1)} MB
                    </span>
                  ) : (
                    <span className="rounded bg-amber-500/15 px-2 py-0.5 text-[11px] text-amber-300">
                      Chưa xuất MP4
                    </span>
                  )}
                  {published && (
                    <span className="rounded bg-indigo-500/20 px-2 py-0.5 text-[11px] text-indigo-200">
                      Đã đăng
                    </span>
                  )}
                  {dirty && (
                    <span className="text-[11px] text-amber-300">Chưa lưu</span>
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  {item.video && (
                    <button
                      type="button"
                      onClick={() => setPreviewId(previewOpen ? null : item.clip_id)}
                      className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2.5 py-1 text-[11px] text-zinc-200 hover:bg-zinc-700"
                    >
                      <Play className="h-3 w-3" />
                      {previewOpen ? "Ẩn video" : "Xem video"}
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={isLocked}
                    onClick={() => handleSaveOne(item)}
                    className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-[11px] text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
                  >
                    <Save className="h-3 w-3" />
                    Lưu
                  </button>
                  <button
                    type="button"
                    onClick={() => setExpandedId(expanded ? null : item.clip_id)}
                    className="inline-flex items-center gap-1 rounded border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-[11px] text-zinc-200 hover:bg-zinc-800"
                  >
                    {expanded ? (
                      <ChevronUp className="h-3 w-3" />
                    ) : (
                      <ChevronDown className="h-3 w-3" />
                    )}
                    Chỉnh chi tiết
                  </button>
                  <button
                    type="button"
                    disabled={!canSinglePublish}
                    onClick={() => handlePublishSingle(item)}
                    className="inline-flex items-center gap-1 rounded bg-indigo-600 px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
                  >
                    {clipUploading ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <Upload className="h-3 w-3" />
                    )}
                    {clipUploading ? "Đang tải…" : "Đăng riêng"}
                  </button>
                </div>
              </div>

              {/* Inline quick title + privacy summary */}
              <div className="grid gap-2 sm:grid-cols-12">
                <label className="space-y-1 text-zinc-400 sm:col-span-9">
                  <span>Tiêu đề ({[...doc.title].length}/100)</span>
                  <input
                    disabled={isLocked}
                    className={inputClass}
                    value={doc.title}
                    onChange={(e) => updateDraft(item.clip_id, { title: e.target.value })}
                  />
                </label>
                <label className="space-y-1 text-zinc-400 sm:col-span-3">
                  <span>Hiển thị</span>
                  <select
                    disabled={isLocked}
                    className={inputClass}
                    value={doc.privacy}
                    onChange={(e) => {
                      const privacy = e.target.value as YoutubePrivacy;
                      updateDraft(item.clip_id, {
                        privacy,
                        publish_at: privacy === "private" ? doc.publish_at : null,
                      });
                    }}
                  >
                    {Object.entries(PRIVACY_LABELS).map(([k, v]) => (
                      <option key={k} value={k}>
                        {v}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              {clipUploading && prog && prog.status === "running" && (
                <div className="space-y-1.5 rounded-lg border border-indigo-500/30 bg-indigo-500/10 p-2.5">
                  <div className="h-2 overflow-hidden rounded bg-zinc-800">
                    <div className="h-full bg-indigo-500" style={{ width: `${prog.pct}%` }} />
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-zinc-200">{prog.message ?? "Đang tải lên…"}</span>
                    <button
                      type="button"
                      className="rounded border border-zinc-700 px-2 py-0.5 text-[11px] text-zinc-200 hover:bg-zinc-800"
                      onClick={() =>
                        tauriApi.cancelJob(prog.jobId).catch((e) => setNotice(String(e)))
                      }
                    >
                      Dừng tải
                    </button>
                  </div>
                </div>
              )}

              {previewOpen && item.video && (
                <div className="flex justify-center rounded-lg bg-black p-2">
                  <video
                    controls
                    src={`${toAssetUrl(item.video.abs_path)}?v=${item.video.size_bytes}`}
                    className="max-h-[420px] rounded bg-black"
                  />
                </div>
              )}

              {expanded && (
                <fieldset
                  disabled={isLocked}
                  className="space-y-3 border-t border-zinc-800 pt-3 disabled:opacity-60"
                >
                  <label className="block space-y-1 text-zinc-400">
                    <span>
                      Mô tả ({new TextEncoder().encode(doc.description).length}/5000 byte)
                    </span>
                    <textarea
                      rows={4}
                      className={inputClass}
                      value={doc.description}
                      onChange={(e) =>
                        updateDraft(item.clip_id, { description: e.target.value })
                      }
                    />
                  </label>
                  <div className="grid gap-3 md:grid-cols-2">
                    <label className="block space-y-1 text-zinc-400">
                      <span>Thẻ, cách nhau bằng dấu phẩy ({tagsLength(doc.tags)}/500)</span>
                      <input
                        className={inputClass}
                        value={tagsStr}
                        onChange={(e) => {
                          setTagsTextById((prev) => ({
                            ...prev,
                            [item.clip_id]: e.target.value,
                          }));
                          setDirtyIds((prev) => ({ ...prev, [item.clip_id]: true }));
                        }}
                      />
                    </label>
                    <label className="block space-y-1 text-zinc-400">
                      <span>Danh mục</span>
                      <select
                        className={inputClass}
                        value={doc.category_id}
                        onChange={(e) =>
                          updateDraft(item.clip_id, { category_id: e.target.value })
                        }
                      >
                        {CATEGORIES.map((c) => (
                          <option key={c.id} value={c.id}>
                            {c.label}
                          </option>
                        ))}
                      </select>
                    </label>
                  </div>

                  <YoutubePlaylistField
                    playlists={playlists}
                    loading={loadingPlaylists}
                    connected={!!account?.connected}
                    value={doc.playlist_id}
                    disabled={isLocked}
                    defaultNewTitle={defaultShortsPlaylistTitle}
                    onChange={(playlistId) =>
                      updateDraft(item.clip_id, { playlist_id: playlistId })
                    }
                    onRefresh={() => loadPlaylists(false)}
                    onPlaylistCreated={(created) =>
                      setPlaylists((prev) => [created, ...prev.filter((p) => p.id !== created.id)])
                    }
                    onError={(msg) => setNotice(msg)}
                  />

                  {doc.privacy === "private" && (
                    <label className="block space-y-1 text-zinc-400">
                      <span>Hẹn giờ công khai (tùy chọn)</span>
                      <input
                        type="datetime-local"
                        className={inputClass}
                        value={toLocalInput(doc.publish_at)}
                        onChange={(e) =>
                          updateDraft(item.clip_id, {
                            publish_at: e.target.value
                              ? new Date(e.target.value).toISOString()
                              : null,
                          })
                        }
                      />
                    </label>
                  )}

                  <fieldset className="space-y-1 text-zinc-300">
                    <legend className="text-zinc-400">
                      Video này có dành cho trẻ em không?
                    </legend>
                    {([
                      [false, "Không, không dành cho trẻ em"],
                      [true, "Có, dành cho trẻ em"],
                    ] as const).map(([val, lbl]) => (
                      <label key={lbl} className="mr-4 inline-flex items-center gap-2">
                        <input
                          type="radio"
                          name={`kids-${item.clip_id}`}
                          checked={doc.made_for_kids === val}
                          onChange={() =>
                            updateDraft(item.clip_id, { made_for_kids: val })
                          }
                          className="accent-indigo-500"
                        />
                        {lbl}
                      </label>
                    ))}
                  </fieldset>

                  <div className="flex flex-wrap gap-4 text-zinc-300">
                    <label className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        checked={doc.contains_synthetic_media}
                        onChange={(e) =>
                          updateDraft(item.clip_id, {
                            contains_synthetic_media: e.target.checked,
                          })
                        }
                        className="h-4 w-4 accent-indigo-500"
                      />
                      Khai báo nội dung AI
                    </label>
                    <label className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        checked={doc.notify_subscribers}
                        onChange={(e) =>
                          updateDraft(item.clip_id, {
                            notify_subscribers: e.target.checked,
                          })
                        }
                        className="h-4 w-4 accent-indigo-500"
                      />
                      Thông báo người đăng ký
                    </label>
                  </div>
                </fieldset>
              )}

              {item.uploads.length > 0 && (
                <div className="space-y-1 border-t border-zinc-800 pt-2 text-[11px] text-zinc-400">
                  {item.uploads.slice(0, 3).map((u, idx) => (
                    <div
                      key={`${u.video_id ?? idx}-${u.updated_at}`}
                      className="flex flex-wrap items-center justify-between gap-2"
                    >
                      <span>
                        {STATUS_LABELS[u.status]}
                        {u.status === "uploading" &&
                          u.total_bytes > 0 &&
                          ` · ${Math.floor((u.bytes_sent / u.total_bytes) * 100)}%`}
                        {u.privacy && ` · ${u.privacy}`}
                        {` · ${new Date(`${u.updated_at.replace(" ", "T")}Z`).toLocaleString("vi-VN")}`}
                      </span>
                      {u.video_id && (
                        <div className="flex items-center gap-3">
                          <button
                            type="button"
                            className={linkClass}
                            onClick={() => open(shortsWatchUrl(u.video_id!))}
                          >
                            Xem Shorts
                          </button>
                          <button
                            type="button"
                            className={linkClass}
                            onClick={() => open(studioUrl(u.video_id!))}
                          >
                            Studio
                          </button>
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
