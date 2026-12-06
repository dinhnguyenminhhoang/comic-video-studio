import { useCallback, useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink, Layers, Loader2, Save, Scissors, Sparkles, Upload } from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type Compilation,
  type PublishDocument,
  type PublishState,
  type YoutubePlaylist,
  type YoutubePrivacy,
  type YoutubeStatus,
  type YoutubeUploadRecord,
  type YoutubeUploadResult,
} from "../lib/tauriApi";
import { useAppStore, type JobUpdate } from "../store/useAppStore";
import { CoverageNotice } from "./CoverageNotice";
import { ShortsPublishPanel } from "./ShortsPublishPanel";
import { ThumbnailPanel } from "./ThumbnailPanel";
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
  unlisted: "Không công khai (ai có link mới xem được)",
  public: "Công khai",
};

const STATUS_LABELS: Record<YoutubeUploadRecord["status"], string> = {
  uploading: "Tải dở",
  finalizing: "Chờ xác nhận",
  completed: "Đã đăng",
  expired: "Phiên hết hạn (chưa tạo video)",
  abandoned: "Đã bỏ",
  unknown: "Không rõ — kiểm tra YouTube Studio",
};

const panelClass = "rounded-xl border border-zinc-800 bg-zinc-900/50 p-4";
const linkClass = "inline-flex items-center gap-1 text-indigo-300 underline hover:text-indigo-100";

function parseTags(text: string): string[] {
  const tags = text.split(",").map((tag) => tag.split(/\s+/).filter(Boolean).join(" ")).filter(Boolean);
  return [...new Set(tags)];
}

/** Length as YouTube counts it: separators count, and a tag with a space is quoted. */
function tagsLength(tags: string[]): number {
  return tags.reduce((sum, tag) => sum + [...tag].length + (tag.includes(" ") ? 2 : 0), 0) + Math.max(0, tags.length - 1);
}

/** RFC 3339 -> the local value a `datetime-local` input expects. */
function toLocalInput(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

const COMPILATION_STATUS: Record<Compilation["status"], string> = {
  waiting: "Chờ đủ video",
  merging: "Đang ghép",
  succeeded: "Đã gộp",
  blocked: "Đang dừng",
  cancelled: "Đã hủy",
};

function compilationRangeLabel(c: Compilation): string {
  return c.from_number === c.to_number
    ? `Chương ${c.from_number}`
    : `Chương ${c.from_number}–${c.to_number}`;
}

type PublishTarget =
  | { kind: "chapter"; id: string }
  | { kind: "compilation"; id: string; label: string };

export function PublishView() {
  const chapterId = useAppStore((s) => s.selectedChapterId);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const selectedCompilationId = useAppStore((s) => s.selectedCompilationId);
  const setSelectedCompilationId = useAppStore((s) => s.setSelectedCompilationId);
  const publishMode = useAppStore((s) => s.publishMode);
  const setPublishMode = useAppStore((s) => s.setPublishMode);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const [compilations, setCompilations] = useState<Compilation[]>([]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    tauriApi
      .listCompilations()
      .then((list) => {
        if (active) setCompilations(list);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [selectedSeriesId, publishMode]);

  const seriesCompilations = selectedSeriesId
    ? compilations.filter((c) => c.series_id === selectedSeriesId)
    : compilations;

  const activeCompilation =
    seriesCompilations.find((c) => c.id === selectedCompilationId) ??
    seriesCompilations.find((c) => c.status === "succeeded") ??
    seriesCompilations[0] ??
    null;

  return (
    <div className="space-y-4">
      <div className={`${panelClass} flex flex-wrap items-center justify-between gap-3 text-xs`}>
        <div className="inline-flex rounded-lg border border-zinc-800 bg-zinc-950 p-1">
          <button
            type="button"
            onClick={() => setPublishMode("chapter")}
            className={`rounded-md px-3 py-1.5 font-medium transition-colors ${
              publishMode === "chapter"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-zinc-100"
            }`}
          >
            Chương lẻ
          </button>
          <button
            type="button"
            onClick={() => setPublishMode("compilation")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 font-medium transition-colors ${
              publishMode === "compilation"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-zinc-100"
            }`}
          >
            <Layers className="h-3.5 w-3.5" />
            Tập gộp ({seriesCompilations.length})
          </button>
          <button
            type="button"
            onClick={() => setPublishMode("shorts")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 font-medium transition-colors ${
              publishMode === "shorts"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-zinc-100"
            }`}
          >
            <Scissors className="h-3.5 w-3.5" />
            Video Short
          </button>
        </div>

        {publishMode === "compilation" && (
          <div className="flex flex-wrap items-center gap-2">
            <select
              aria-label="Chọn tập gộp"
              value={activeCompilation?.id ?? ""}
              onChange={(e) => setSelectedCompilationId(e.target.value || null)}
              disabled={seriesCompilations.length === 0}
              className="max-w-xs rounded-md border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 disabled:opacity-50"
            >
              {seriesCompilations.length === 0 && (
                <option value="">Chưa có tập gộp nào</option>
              )}
              {seriesCompilations.map((c) => (
                <option key={c.id} value={c.id}>
                  {compilationRangeLabel(c)} · {COMPILATION_STATUS[c.status]}
                </option>
              ))}
            </select>
            <button
              type="button"
              className={secondaryButtonClass}
              onClick={() => setActiveTab("automation")}
            >
              Quản lý tập gộp
            </button>
          </div>
        )}
      </div>

      {publishMode === "shorts" ? (
        !chapterId ? (
          <div className={`${panelClass} text-xs text-zinc-400`}>
            Hãy chọn một chương ở <strong>Bước 1</strong> trước khi đăng Video Short lên YouTube.
          </div>
        ) : (
          <ShortsPublishPanel key={`shorts:${chapterId}`} chapterId={chapterId} />
        )
      ) : publishMode === "compilation" ? (
        activeCompilation ? (
          <TargetPublish
            key={`compilation:${activeCompilation.id}`}
            target={{
              kind: "compilation",
              id: activeCompilation.id,
              label: compilationRangeLabel(activeCompilation),
            }}
          />
        ) : (
          <div className={`${panelClass} space-y-2 text-xs text-zinc-400`}>
            <p>Bộ truyện này chưa có tập gộp nào. Hãy vào mục Tự động để gộp các chương thành một video trước khi làm banner và đăng YouTube.</p>
            <button
              type="button"
              className={secondaryButtonClass}
              onClick={() => setActiveTab("automation")}
            >
              Mở Tiến trình tự động · Gộp chương
            </button>
          </div>
        )
      ) : !chapterId ? (
        <div className={`${panelClass} text-xs text-zinc-400`}>
          Hãy chọn một chương ở <strong>Bước 1</strong> (hoặc chuyển sang tab <strong>Tập gộp</strong> ở trên) trước khi đăng YouTube.
        </div>
      ) : (
        // Keyed so that nothing typed for one chapter can be published for another.
        <TargetPublish key={`chapter:${chapterId}`} target={{ kind: "chapter", id: chapterId }} />
      )}
    </div>
  );
}

function TargetPublish({ target }: { target: PublishTarget }) {
  const isCompilation = target.kind === "compilation";
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const seriesList = useAppStore((s) => s.seriesList);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);
  const thumbnailSectionRef = useRef<HTMLDivElement>(null);
  const [state, setState] = useState<PublishState | null>(null);
  const [account, setAccount] = useState<YoutubeStatus | null>(null);
  const [playlists, setPlaylists] = useState<YoutubePlaylist[]>([]);
  const [loadingPlaylists, setLoadingPlaylists] = useState(false);
  const [form, setForm] = useState<PublishDocument | null>(null);
  const [tagsText, setTagsText] = useState("");
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState<"save" | "suggest" | "publish" | "thumbnail" | "playlist" | null>(null);
  const [progress, setProgress] = useState<JobUpdate | null>(null);
  const [allowDuplicate, setAllowDuplicate] = useState(false);
  const [result, setResult] = useState<YoutubeUploadResult | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [loadedAt, setLoadedAt] = useState(0);

  /** Reloads files and history; the form is only filled the first time. */
  const reload = useCallback(async () => {
    const next = isCompilation
      ? await tauriApi.getCompilationYoutubePublishState(target.id)
      : await tauriApi.getYoutubePublishState(target.id);
    setState(next);
    setLoadedAt(Date.now());
    setForm((current) => {
      if (current) return current;
      setTagsText(next.document.tags.join(", "));
      return next.document;
    });
  }, [isCompilation, target.id]);

  const loadPlaylists = useCallback(async (silent = true) => {
    if (!isTauriRuntime()) return;
    setLoadingPlaylists(true);
    try {
      setPlaylists(await tauriApi.listYoutubePlaylists());
    } catch (error) {
      if (!silent) {
        setNotice(`Không tải được danh sách phát YouTube: ${String(error)}`);
      }
    } finally {
      setLoadingPlaylists(false);
    }
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    reload().catch((error) => setNotice(`Không tải được thông tin đăng video: ${String(error)}`));
    tauriApi
      .getYoutubeStatus()
      .then((st) => {
        setAccount(st);
        if (st.connected) {
          loadPlaylists(true);
        }
      })
      .catch((error) => setNotice(String(error)));
  }, [reload, loadPlaylists]);

  useEffect(() => {
    const matches = isCompilation
      ? lastJobUpdate?.itemKey === `compilation_upload:${target.id}`
      : lastJobUpdate?.chapterId === target.id && lastJobUpdate.itemKey === "youtube_upload";
    if (matches && lastJobUpdate) {
      setProgress(lastJobUpdate);
    }
  }, [lastJobUpdate, isCompilation, target.id]);

  // An upload started before leaving this screen is still running: watch it until it ends.
  const uploading = busy === "publish" || !!state?.uploading;
  useEffect(() => {
    if (!state?.uploading) return;
    const timer = window.setInterval(() => reload().catch(() => {}), 3000);
    return () => window.clearInterval(timer);
  }, [state?.uploading, reload]);

  if (!form || !state) {
    return (
      <div className={`${panelClass} text-xs text-zinc-400`}>
        {notice ?? <span className="flex items-center gap-2"><Loader2 className="h-4 w-4 animate-spin" />Đang tải…</span>}
      </div>
    );
  }

  const change = (patch: Partial<PublishDocument>) => {
    setForm({ ...form, ...patch });
    setDirty(true);
  };
  const draft: PublishDocument = { ...form, tags: parseTags(tagsText) };
  const titleLength = [...draft.title].length;
  const descriptionBytes = new TextEncoder().encode(draft.description).length;
  const tagLength = tagsLength(draft.tags);
  const draftProblems = [
    titleLength > 100 && "Tiêu đề dài quá 100 ký tự.",
    descriptionBytes > 5000 && "Mô tả dài quá 5000 byte.",
    tagLength > 500 && "Thẻ dài quá 500 ký tự.",
    [draft.title, draft.description, ...draft.tags].some((t) => /[<>]/.test(t)) && "Không dùng ký tự < hoặc >.",
  ].filter((p): p is string => !!p);
  const publishProblems = [
    ...draftProblems,
    !account?.connected && "Chưa kết nối kênh YouTube.",
    !state.video && (isCompilation ? "Chưa có video tập gộp (hãy ghép ở Tiến trình tự động)." : "Chưa có video 1080p."),
    !draft.title.trim() && "Chưa nhập tiêu đề.",
    draft.made_for_kids === null && "Chưa chọn đối tượng người xem.",
    !!draft.publish_at && new Date(draft.publish_at).getTime() <= Date.now() && "Giờ hẹn đăng phải ở tương lai.",
  ].filter((p): p is string => !!p);
  const published = state.uploads.some((u) => u.status === "completed" || u.status === "unknown");
  const locked = busy !== null || uploading;

  const save = async () => {
    if (isCompilation) {
      await tauriApi.saveCompilationYoutubePublishDocument(target.id, draft);
    } else {
      await tauriApi.saveYoutubePublishDocument(target.id, draft);
    }
    setForm(draft);
    setTagsText(draft.tags.join(", "));
    setDirty(false);
  };

  const handleSave = async () => {
    setBusy("save");
    setNotice(null);
    try {
      await save();
      setNotice(isCompilation ? "Đã lưu publish.json của tập gộp." : "Đã lưu render/publish.json.");
    } catch (error) {
      setNotice(`Lỗi lưu: ${String(error)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleSuggest = async () => {
    const ok = await confirmDialog({
      title: "AI gợi ý thông tin video",
      message: "Tiêu đề, mô tả và thẻ đang có sẽ được thay bằng gợi ý mới (chưa lưu cho đến khi bạn bấm Lưu). Lượt gọi AI này tính phí.",
    });
    if (!ok) return;
    setBusy("suggest");
    setNotice(null);
    try {
      const meta = isCompilation
        ? await tauriApi.generateCompilationMetadata(target.id)
        : await tauriApi.generateChapterMetadata(target.id);
      setForm((current) => current && { ...current, title: meta.title, description: meta.description });
      setTagsText(meta.tags.join(", "));
      setDirty(true);
    } catch (error) {
      setNotice(`AI chưa gợi ý được: ${String(error)}`);
    } finally {
      setBusy(null);
    }
  };

  const handlePublish = async () => {
    const when = draft.publish_at ? `\nHẹn công khai lúc: ${new Date(draft.publish_at).toLocaleString("vi-VN")}` : "";
    const chosenPlaylist = draft.playlist_id
      ? playlists.find((p) => p.id === draft.playlist_id)?.title ?? draft.playlist_id
      : null;
    const playlistLine = chosenPlaylist ? `\nDanh sách phát: ${chosenPlaylist}` : "";
    const ok = await confirmDialog({
      title: isCompilation ? `Đăng video tập gộp (${target.label}) lên YouTube` : "Đăng video lên YouTube",
      message: `Kênh: ${account?.channel?.title ?? ""}\nTiêu đề: ${draft.title}\nChế độ: ${PRIVACY_LABELS[draft.privacy]}${playlistLine}${when}${allowDuplicate ? "\n\nBạn đang cho phép đăng thêm một bản trùng." : ""}`,
      confirmLabel: "Đăng",
    });
    if (!ok) return;
    setBusy("publish");
    setNotice(null);
    setResult(null);
    setProgress(null);
    try {
      await save();
      const uploaded = isCompilation
        ? await tauriApi.publishCompilationToYoutube(target.id, allowDuplicate)
        : await tauriApi.publishChapterToYoutube(target.id, allowDuplicate);
      setResult(uploaded);
      setAllowDuplicate(false);
    } catch (error) {
      setNotice(`Chưa đăng được: ${String(error)}`);
    } finally {
      setBusy(null);
      setProgress(null);
      reload().catch(() => {});
      // A rejected sign-in disconnects the channel.
      tauriApi.getYoutubeStatus().then(setAccount).catch(() => {});
    }
  };

  const handleThumbnail = async (videoId: string) => {
    setBusy("thumbnail");
    setNotice(null);
    try {
      if (isCompilation) {
        await tauriApi.setCompilationYoutubeThumbnail(target.id, videoId);
      } else {
        await tauriApi.setYoutubeThumbnail(target.id, videoId);
      }
      setNotice("Đã đặt thumbnail đang chọn cho video.");
      await reload();
    } catch (error) {
      setNotice(`Chưa đặt được thumbnail: ${String(error)}`);
    } finally {
      setBusy(null);
    }
  };

  const handleAddToPlaylist = async (videoId: string) => {
    const playlistId = form.playlist_id?.trim();
    if (!playlistId) return;
    setBusy("playlist");
    setNotice(null);
    try {
      await tauriApi.addYoutubeVideoToPlaylist(playlistId, videoId);
      const plTitle = playlists.find((p) => p.id === playlistId)?.title ?? playlistId;
      setNotice(`Đã thêm video vào danh sách phát “${plTitle}”.`);
    } catch (error) {
      setNotice(`Chưa thêm được vào danh sách phát: ${String(error)}`);
    } finally {
      setBusy(null);
    }
  };

  const seriesName = seriesList.find((s) => s.id === selectedSeriesId)?.name ?? "";
  const open = (url: string) => openUrl(url).catch((error) => setNotice(String(error)));
  const watchUrl = (id: string) => `https://www.youtube.com/watch?v=${id}`;
  const studioUrl = (id: string) => `https://studio.youtube.com/video/${id}/edit`;
  const videoFileName = state.video
    ? state.video.abs_path.split(/[\\/]/).pop() ?? "video.mp4"
    : "";

  return (
    <div className="space-y-4">
      {notice && (
        <div role="status" className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      {!isCompilation && <CoverageNotice chapterId={target.id} revision={state.video?.size_bytes} />}

      <div className={`${panelClass} flex flex-wrap items-center justify-between gap-3 text-xs`}>
        {account?.connected ? (
          <span className="text-zinc-300">Đăng lên kênh <strong className="text-white">{account.channel?.title}</strong></span>
        ) : (
          <span className="text-amber-300">Chưa kết nối kênh YouTube.</span>
        )}
        <button type="button" className={secondaryButtonClass} onClick={() => setActiveTab("settings")}>
          {account?.connected ? "Đổi kênh" : "Kết nối trong Cài đặt"}
        </button>
      </div>

      <div className="grid gap-4 lg:grid-cols-12">
        <fieldset disabled={locked} className={`${panelClass} space-y-3 text-xs disabled:opacity-60 lg:col-span-7`}>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold text-white">Thông tin video</h3>
            <button type="button" onClick={handleSuggest} className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`}>
              {busy === "suggest" ? <Loader2 className="h-4 w-4 animate-spin" /> : <Sparkles className="h-4 w-4" />}
              AI gợi ý
            </button>
          </div>
          <label className="block space-y-1 text-zinc-400">
            <span>Tiêu đề ({titleLength}/100)</span>
            <input className={inputClass} value={form.title} onChange={(e) => change({ title: e.target.value })} />
          </label>
          <label className="block space-y-1 text-zinc-400">
            <span>Mô tả ({descriptionBytes}/5000 byte)</span>
            <textarea rows={7} className={inputClass} value={form.description} onChange={(e) => change({ description: e.target.value })} />
          </label>
          <label className="block space-y-1 text-zinc-400">
            <span>Thẻ, cách nhau bằng dấu phẩy ({tagLength}/500)</span>
            <input className={inputClass} value={tagsText} onChange={(e) => { setTagsText(e.target.value); setDirty(true); }} />
          </label>
          <div className="grid gap-3 md:grid-cols-2">
            <label className="block space-y-1 text-zinc-400">
              <span>Danh mục</span>
              <select className={inputClass} value={form.category_id} onChange={(e) => change({ category_id: e.target.value })}>
                {CATEGORIES.map((c) => <option key={c.id} value={c.id}>{c.label}</option>)}
                {!CATEGORIES.some((c) => c.id === form.category_id) && <option value={form.category_id}>Mã {form.category_id}</option>}
              </select>
            </label>
            <label className="block space-y-1 text-zinc-400">
              <span>Chế độ hiển thị</span>
              <select
                className={inputClass}
                value={form.privacy}
                onChange={(e) => {
                  const privacy = e.target.value as YoutubePrivacy;
                  change({ privacy, publish_at: privacy === "private" ? form.publish_at : null });
                }}
              >
                {Object.entries(PRIVACY_LABELS).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
              </select>
            </label>
          </div>
          <YoutubePlaylistField
            playlists={playlists}
            loading={loadingPlaylists}
            connected={!!account?.connected}
            value={form.playlist_id}
            disabled={locked}
            defaultNewTitle={seriesName}
            onChange={(playlistId) => change({ playlist_id: playlistId })}
            onRefresh={() => loadPlaylists(false)}
            onPlaylistCreated={(created) =>
              setPlaylists((prev) => [created, ...prev.filter((p) => p.id !== created.id)])
            }
            onError={(msg) => setNotice(msg)}
          />
          {form.privacy === "private" && (
            <label className="block space-y-1 text-zinc-400">
              <span>Hẹn giờ công khai (để trống nếu giữ riêng tư)</span>
              <input
                type="datetime-local"
                className={inputClass}
                value={toLocalInput(form.publish_at)}
                onChange={(e) => change({ publish_at: e.target.value ? new Date(e.target.value).toISOString() : null })}
              />
            </label>
          )}
          <fieldset className="space-y-1 text-zinc-300">
            <legend className="text-zinc-400">Video này có dành cho trẻ em không? (bắt buộc, bạn chịu trách nhiệm khai báo)</legend>
            {([[false, "Không, không dành cho trẻ em"], [true, "Có, dành cho trẻ em"]] as const).map(([value, label]) => (
              <label key={label} className="mr-4 inline-flex items-center gap-2">
                <input type="radio" name="made-for-kids" checked={form.made_for_kids === value} onChange={() => change({ made_for_kids: value })} className="accent-indigo-500" />
                {label}
              </label>
            ))}
          </fieldset>
          {([
            ["contains_synthetic_media", "Khai báo nội dung chỉnh sửa hoặc tổng hợp bằng AI (giọng đọc, hình ảnh)"],
            ["notify_subscribers", "Thông báo cho người đăng ký kênh"],
            [
              "upload_thumbnail",
              isCompilation
                ? "Đặt thumbnail / banner đang chọn của tập gộp"
                : "Đặt thumbnail đang chọn ở Bước 9",
            ],
          ] as const).map(([key, label]) => (
            <label key={key} className="flex items-center gap-2 text-zinc-300">
              <input type="checkbox" checked={form[key]} onChange={(e) => change({ [key]: e.target.checked })} className="h-4 w-4 accent-indigo-500" />
              {label}
            </label>
          ))}
          <div className="flex items-center gap-3">
            <button type="button" onClick={handleSave} disabled={draftProblems.length > 0} className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`}>
              <Save className="h-4 w-4" />Lưu
            </button>
            {dirty && <span className="text-amber-300">Có thay đổi chưa lưu.</span>}
          </div>
        </fieldset>

        <div className="space-y-4 text-xs lg:col-span-5">
          <div className={`${panelClass} space-y-3`}>
            <h3 className="text-sm font-semibold text-white">Video &amp; thumbnail</h3>
            {state.video ? (
              <>
                <video controls src={`${toAssetUrl(state.video.abs_path)}?v=${state.video.size_bytes}`} className="aspect-video w-full rounded-lg bg-black" />
                <p className="truncate font-mono text-[11px] text-zinc-400" title={state.video.abs_path}>
                  {videoFileName} · {(state.video.size_bytes / 1_048_576).toFixed(1)} MB
                </p>
              </>
            ) : (
              <p className="text-amber-300">
                {isCompilation
                  ? "Chưa có video tập gộp (hãy ghép ở Tiến trình tự động)."
                  : "Chưa có video 1080p."}
              </p>
            )}
            {state.thumbnail_abs_path ? (
              <img src={`${toAssetUrl(state.thumbnail_abs_path)}?v=${loadedAt}`} alt="Thumbnail sẽ dùng" className="aspect-video w-full rounded-lg bg-black object-contain" />
            ) : (
              <p className="text-zinc-500">Chưa có thumbnail.</p>
            )}
            {isCompilation ? (
              <button
                type="button"
                className={secondaryButtonClass}
                onClick={() => thumbnailSectionRef.current?.scrollIntoView({ behavior: "smooth", block: "start" })}
              >
                Tạo / sửa banner bên dưới
              </button>
            ) : (
              <button type="button" className={secondaryButtonClass} onClick={() => setActiveTab("timeline")}>
                Sửa ở Bước 9
              </button>
            )}
          </div>

          <div className={`${panelClass} space-y-3`}>
            {published && (
              <label className="flex items-start gap-2 text-amber-200">
                <input type="checkbox" checked={allowDuplicate} disabled={locked} onChange={(e) => setAllowDuplicate(e.target.checked)} className="mt-0.5 h-4 w-4 accent-amber-500" />
                Đăng thêm bản mới dù video này có thể đã có trên kênh
              </label>
            )}
            <button type="button" onClick={handlePublish} disabled={locked || publishProblems.length > 0} className={`inline-flex w-full items-center justify-center gap-2 font-semibold ${buttonClass}`}>
              {uploading ? <Loader2 className="h-4 w-4 animate-spin" /> : <Upload className="h-4 w-4" />}
              {uploading ? "Đang tải lên…" : "Đăng lên YouTube"}
            </button>
            {!uploading && publishProblems.length > 0 && (
              <ul className="list-disc space-y-0.5 pl-4 text-amber-300">
                {publishProblems.map((problem) => <li key={problem}>{problem}</li>)}
              </ul>
            )}
            {uploading && progress && progress.status === "running" && (
              <div className="space-y-1.5">
                <div className="h-2 overflow-hidden rounded bg-zinc-800">
                  <div className="h-full bg-indigo-500" style={{ width: `${progress.pct}%` }} />
                </div>
                <p className="text-zinc-300">{progress.message ?? "Đang chuẩn bị…"}</p>
                <button type="button" className={secondaryButtonClass} onClick={() => tauriApi.cancelJob(progress.jobId).catch((error) => setNotice(String(error)))}>
                  Dừng tải (có thể tiếp tục sau)
                </button>
              </div>
            )}
            {result && (
              <div className="space-y-2 rounded-lg border border-emerald-500/30 bg-emerald-500/10 p-3 text-emerald-200">
                <p className="font-semibold">
                  {result.resumed ? "Đã tải xong phần còn lại." : "Đã đăng video."}
                  {result.playlist_added ? " Đã thêm vào danh sách phát." : ""} YouTube có thể cần thêm thời gian để xử lý.
                </p>
                <div className="flex flex-wrap gap-3">
                  <button type="button" className={linkClass} onClick={() => open(result.watch_url)}>Xem video<ExternalLink className="h-3 w-3" /></button>
                  <button type="button" className={linkClass} onClick={() => open(result.studio_url)}>Mở YouTube Studio<ExternalLink className="h-3 w-3" /></button>
                </div>
                {result.warnings.map((warning) => <p key={warning} className="text-amber-200">{warning}</p>)}
              </div>
            )}
          </div>

          {state.uploads.length > 0 && (
            <div className={`${panelClass} space-y-2`}>
              <h3 className="text-sm font-semibold text-white">Lịch sử đăng</h3>
              {state.uploads.map((upload, index) => (
                <div key={`${upload.video_id}-${index}`} className="space-y-1 border-t border-zinc-800 pt-2 text-zinc-300">
                  <p className="truncate font-medium text-zinc-100">{upload.title}</p>
                  <p className="text-zinc-500">
                    {STATUS_LABELS[upload.status]}
                    {upload.status === "uploading" && upload.total_bytes > 0 && ` · ${Math.floor((upload.bytes_sent / upload.total_bytes) * 100)}% · bấm Đăng để tiếp tục`}
                    {upload.privacy && ` · ${upload.privacy}`}
                    {` · ${new Date(`${upload.updated_at.replace(" ", "T")}Z`).toLocaleString("vi-VN")}`}
                  </p>
                  {upload.video_id && (
                    <div className="flex flex-wrap items-center gap-3">
                      <button type="button" className={linkClass} onClick={() => open(watchUrl(upload.video_id!))}>Xem</button>
                      <button type="button" className={linkClass} onClick={() => open(studioUrl(upload.video_id!))}>Studio</button>
                      <button type="button" disabled={locked || !state.thumbnail_abs_path || !account?.connected} className="text-indigo-300 hover:text-indigo-100 disabled:opacity-40" onClick={() => handleThumbnail(upload.video_id!)}>
                        {upload.thumbnail_set ? "Cập nhật thumbnail" : "Đặt thumbnail"}
                      </button>
                      {form.playlist_id && (
                        <button
                          type="button"
                          disabled={locked || !account?.connected}
                          className="text-indigo-300 hover:text-indigo-100 disabled:opacity-40"
                          onClick={() => handleAddToPlaylist(upload.video_id!)}
                        >
                          Thêm vào playlist đang chọn
                        </button>
                      )}
                    </div>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>
      </div>

      {isCompilation && (
        <div ref={thumbnailSectionRef}>
          <ThumbnailPanel
            key={`comp-thumb:${target.id}`}
            compilationId={target.id}
            onUpdated={() => {
              reload().catch(() => {});
            }}
          />
        </div>
      )}
    </div>
  );
}
