import { useCallback, useEffect, useMemo, useState } from "react";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { CloudUpload, ExternalLink, Loader2 } from "lucide-react";
import { compareChapters } from "../lib/chapterOrder";
import { MAX_GROUP_SIZE } from "../lib/automation";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass } from "../lib/projectSettings";
import {
  isTauriRuntime,
  tauriApi,
  toAssetUrl,
  type ChapterOverview,
  type Compilation,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const STATUS: Record<Compilation["status"], { label: string; className: string }> = {
  waiting: { label: "Chờ đủ video chương", className: "bg-zinc-800 text-zinc-300" },
  merging: { label: "Đang ghép", className: "bg-indigo-500/20 text-indigo-300" },
  succeeded: { label: "Xong", className: "bg-emerald-500/15 text-emerald-300" },
  blocked: { label: "Đang dừng", className: "bg-red-500/15 text-red-300" },
  cancelled: { label: "Đã hủy", className: "bg-zinc-800 text-zinc-400" },
};

const STEP_OPTIONS = [2, 3, 4, 5, 6, 8, 10, 12, 15, 20, 25, 30, 50, MAX_GROUP_SIZE];
const smallButton = "rounded bg-zinc-800 px-2 py-1 hover:bg-zinc-700";

function extractChapterValue(raw: string): number | null {
  const match = raw.trim().match(/\d+(?:\.\d+)?/);
  if (!match) return null;
  const parsed = Number(match[0]);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

function formatChapterOption(row: ChapterOverview): string {
  const hasVideo = !!(row.video_1080p || row.video_540p);
  const status = hasVideo
    ? `Đã có video${row.video_final_label ? ` ${row.video_final_label}` : ""}`
    : `${row.chapter.page_count} trang · chưa xuất video`;
  const shortTitle = row.chapter.title
    ? ` — ${row.chapter.title.length > 32 ? `${row.chapter.title.slice(0, 32)}…` : row.chapter.title}`
    : "";
  return `Chương ${row.chapter.number}${shortTitle} (${status})`;
}

/** Videos made of several chapters: select from imported chapters and follow every group. */
export function CompilationPanel() {
  const seriesList = useAppStore((s) => s.seriesList);
  const selectedSeriesId = useAppStore((s) => s.selectedSeriesId);
  const setSelectedSeriesId = useAppStore((s) => s.setSelectedSeriesId);
  const setSelectedCompilationId = useAppStore((s) => s.setSelectedCompilationId);
  const setPublishMode = useAppStore((s) => s.setPublishMode);
  const setActiveTab = useAppStore((s) => s.setActiveTab);
  const [seriesId, setSeriesId] = useState(selectedSeriesId ?? "");
  const [seriesChapters, setSeriesChapters] = useState<ChapterOverview[]>([]);
  const [loadingChapters, setLoadingChapters] = useState(false);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [step, setStep] = useState("");
  const [items, setItems] = useState<Compilation[]>([]);
  const [watching, setWatching] = useState<string | null>(null);
  const [uploadingDriveId, setUploadingDriveId] = useState<string | null>(null);
  const [driveLinks, setDriveLinks] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const series = seriesList.some((s) => s.id === seriesId) ? seriesId : seriesList[0]?.id ?? "";

  const availableChapters = useMemo(
    () =>
      seriesChapters
        .filter((r) => r.chapter.page_count > 0 && extractChapterValue(r.chapter.number) !== null)
        .sort((a, b) => compareChapters(a.chapter, b.chapter, "asc")),
    [seriesChapters],
  );

  // Sync default selection with global selectedSeriesId if user hasn't picked another valid series.
  useEffect(() => {
    if (selectedSeriesId && !seriesId) {
      setSeriesId(selectedSeriesId);
    }
  }, [selectedSeriesId, seriesId]);

  useEffect(() => {
    if (!isTauriRuntime() || !series) {
      setSeriesChapters([]);
      setFrom("");
      setTo("");
      return;
    }
    let active = true;
    setLoadingChapters(true);
    tauriApi
      .getSeriesOverview(series)
      .then((overview) => {
        if (!active) return;
        setSeriesChapters(overview);
        const imported = overview
          .filter((r) => r.chapter.page_count > 0 && extractChapterValue(r.chapter.number) !== null)
          .sort((a, b) => compareChapters(a.chapter, b.chapter, "asc"));
        if (imported.length === 0) {
          setFrom("");
          setTo("");
          return;
        }
        const firstVal = String(extractChapterValue(imported[0].chapter.number));
        const lastVal = String(extractChapterValue(imported[imported.length - 1].chapter.number));
        setFrom((prev) =>
          imported.some((r) => String(extractChapterValue(r.chapter.number)) === prev)
            ? prev
            : firstVal,
        );
        setTo((prev) =>
          imported.some((r) => String(extractChapterValue(r.chapter.number)) === prev)
            ? prev
            : lastVal,
        );
      })
      .catch((error) => {
        if (active) setNotice(`Không tải được danh sách chương: ${String(error)}`);
      })
      .finally(() => {
        if (active) setLoadingChapters(false);
      });
    return () => {
      active = false;
    };
  }, [series]);

  const refresh = useCallback(async () => {
    const next = await tauriApi.listCompilations();
    // Unchanged lists keep their identity, so a playing video is not disturbed.
    setItems((current) => (JSON.stringify(current) === JSON.stringify(next) ? current : next));
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    refresh().catch((error) => setNotice(`Không tải được danh sách tập gộp: ${String(error)}`));
    const timer = window.setInterval(() => refresh().catch(() => {}), 3000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const act = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setNotice(null);
    try {
      const result = await action();
      if (typeof result === "string") setNotice(result);
      await refresh();
    } catch (error) {
      setNotice(String(error));
    } finally {
      setBusy(false);
    }
  };

  const fromNumber = Number(from);
  const toNumber = Number(to);
  const stepNumber = step === "" ? null : Number(step);

  const toOptions = useMemo(
    () =>
      availableChapters.filter((r) => {
        const val = extractChapterValue(r.chapter.number);
        return val !== null && (from === "" || val >= fromNumber);
      }),
    [availableChapters, from, fromNumber],
  );

  const selectedRangeChapters = useMemo(
    () =>
      from !== "" && to !== "" && fromNumber <= toNumber
        ? availableChapters.filter((r) => {
            const val = extractChapterValue(r.chapter.number);
            return val !== null && val >= fromNumber && val <= toNumber;
          })
        : [],
    [availableChapters, from, to, fromNumber, toNumber],
  );

  const handleFromChange = (nextFrom: string) => {
    setFrom(nextFrom);
    const nextFromVal = Number(nextFrom);
    if (to === "" || Number(to) < nextFromVal) {
      const last = availableChapters[availableChapters.length - 1];
      const fallback = last ? String(extractChapterValue(last.chapter.number)) : nextFrom;
      setTo(Number(fallback) >= nextFromVal ? fallback : nextFrom);
    }
  };

  const valid =
    !!series &&
    from !== "" &&
    to !== "" &&
    fromNumber >= 0 &&
    fromNumber <= toNumber &&
    selectedRangeChapters.length > 0 &&
    (stepNumber === null
      ? selectedRangeChapters.length <= MAX_GROUP_SIZE
      : Number.isInteger(stepNumber) && stepNumber >= 1 && stepNumber <= MAX_GROUP_SIZE);

  const readyInRange = selectedRangeChapters.filter((r) => !!r.video_1080p).length;

  const create = async () => {
    const split = stepNumber ? `, mỗi video ${stepNumber} chương` : " thành một video";
    const ok = await confirmDialog({
      title: "Gộp chương",
      message: `Gộp ${selectedRangeChapters.length} chương đã tải (từ Chương ${fromNumber} đến Chương ${toNumber})${split}.\n\nĐã có video: ${readyInRange}/${selectedRangeChapters.length} chương. Chương chưa có video 1080p sẽ được tạo tự động (có gọi API tính phí); chương đã có video được dùng lại.`,
      confirmLabel: "Gộp",
    });
    if (!ok) return;
    await act(async () => {
      const created = await tauriApi.createCompilations(series, fromNumber, toNumber, stepNumber);
      return `Đã xếp hàng ${created.length} tập gộp.`;
    });
  };

  const cancel = async (item: Compilation) => {
    const ok = await confirmDialog({
      title: "Hủy tập gộp",
      message:
        item.source === "trigger"
          ? "Dừng tập này và các chương đang chờ của nó. Theo dõi tự động sẽ chuyển sang nhóm sau; muốn dừng hẳn, tắt “Bật kiểm tra định kỳ” của bộ truyện."
          : "Dừng tập này và các chương đang chờ của nó.",
      confirmLabel: "Hủy tập",
      danger: true,
    });
    if (ok) await act(() => tauriApi.cancelCompilation(item.id));
  };

  const remove = async (item: Compilation) => {
    const ok = await confirmDialog({
      title: "Xóa tập gộp",
      message: "Xóa tập khỏi danh sách cùng video đã ghép. Các chương và video từng chương vẫn còn.",
      confirmLabel: "Xóa",
      danger: true,
    });
    if (ok) await act(() => tauriApi.deleteCompilation(item.id));
  };

  const uploadDrive = async (item: Compilation) => {
    if (!isTauriRuntime() || uploadingDriveId) return;
    setUploadingDriveId(item.id);
    setNotice(`Đang đẩy tập gộp Chương ${item.from_number}–${item.to_number} lên Google Drive…`);
    try {
      const up = await tauriApi.uploadCompilationToGoogleDrive(item.id);
      setDriveLinks((prev) => ({ ...prev, [item.id]: up.web_view_link }));
      const mb = (up.size_bytes / 1_048_576).toFixed(1);
      setNotice(
        `Đã đẩy "${up.file_name}" (${mb} MB)${up.srt_file_id ? " kèm .srt" : ""} lên Google Drive!`
      );
      await refresh();
    } catch (err) {
      setNotice(`Lỗi đẩy tập gộp lên Google Drive: ${String(err)}`);
    } finally {
      setUploadingDriveId(null);
    }
  };

  return (
    <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
      <h3 className="text-sm font-semibold text-white">Gộp chương thành một video</h3>
      <p className="mt-1 text-xs text-zinc-500">
        Chọn bộ truyện rồi chọn khoảng chương đã có ảnh trong thư viện. Muốn tự tải từ link và gộp lần lượt tới chương mới nhất: <strong>Cài đặt bộ truyện → Tự động</strong>.
      </p>

      <div className="mt-3 grid items-end gap-3 sm:grid-cols-5">
        <label className="space-y-1 text-xs text-zinc-400 sm:col-span-2">Bộ truyện
          <select
            className={inputClass}
            value={series}
            onChange={(e) => {
              setFrom("");
              setTo("");
              setSeriesId(e.target.value);
            }}
          >
            {seriesList.length === 0 && <option value="">Chưa có bộ truyện</option>}
            {seriesList.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
        </label>

        <label className="space-y-1 text-xs text-zinc-400">Từ chương
          <select
            className={inputClass}
            value={from}
            disabled={loadingChapters || availableChapters.length === 0}
            onChange={(e) => handleFromChange(e.target.value)}
          >
            {loadingChapters && <option value="">Đang tải chương…</option>}
            {!loadingChapters && availableChapters.length === 0 && (
              <option value="">Chưa có chương đã tải</option>
            )}
            {!loadingChapters &&
              availableChapters.map((row) => {
                const val = String(extractChapterValue(row.chapter.number));
                return (
                  <option key={row.chapter.id} value={val}>
                    {formatChapterOption(row)}
                  </option>
                );
              })}
          </select>
        </label>

        <label className="space-y-1 text-xs text-zinc-400">Đến chương
          <select
            className={inputClass}
            value={to}
            disabled={loadingChapters || toOptions.length === 0}
            onChange={(e) => setTo(e.target.value)}
          >
            {loadingChapters && <option value="">Đang tải chương…</option>}
            {!loadingChapters && toOptions.length === 0 && (
              <option value="">Chưa có chương đã tải</option>
            )}
            {!loadingChapters &&
              toOptions.map((row) => {
                const val = String(extractChapterValue(row.chapter.number));
                return (
                  <option key={row.chapter.id} value={val}>
                    {formatChapterOption(row)}
                  </option>
                );
              })}
          </select>
        </label>

        <label className="space-y-1 text-xs text-zinc-400">Bước nhảy (tùy chọn)
          <select className={inputClass} value={step} onChange={(e) => setStep(e.target.value)}>
            <option value="">Gộp hết (tối đa {MAX_GROUP_SIZE} chương)</option>
            {STEP_OPTIONS.map((n) => (
              <option key={n} value={String(n)}>
                Mỗi video {n} chương
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button type="button" className={buttonClass} disabled={busy || !valid} onClick={create}>
          Gộp chương
        </button>
        {selectedRangeChapters.length > 0 && (
          <span className="text-xs text-zinc-400">
            Đã chọn <strong className="text-zinc-200">{selectedRangeChapters.length}</strong> chương ({readyInRange} đã có video
            {selectedRangeChapters.length - readyInRange > 0
              ? `, ${selectedRangeChapters.length - readyInRange} sẽ tự tạo`
              : ""}
            )
          </span>
        )}
      </div>

      {stepNumber === null && selectedRangeChapters.length > MAX_GROUP_SIZE && (
        <p role="status" className="mt-2 text-xs text-amber-300">
          Mỗi video gộp tối đa {MAX_GROUP_SIZE} chương. Chọn bước nhảy để chia thành nhiều video.
        </p>
      )}
      {notice && <p role="status" className="mt-3 rounded-lg bg-indigo-500/10 p-3 text-xs text-indigo-200">{notice}</p>}

      {items.length > 0 && <ul className="mt-4 divide-y divide-zinc-800">
        {items.map((item) => {
          const active = item.status === "waiting" || item.status === "merging";
          return <li key={item.id} className="space-y-1 py-3 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <span className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${STATUS[item.status].className}`}>
                {item.status === "merging" && <Loader2 className="h-3 w-3 animate-spin" />}{STATUS[item.status].label}
              </span>
              <span className="text-sm text-zinc-100">{item.series_name} · Chương {item.from_number === item.to_number ? item.from_number : `${item.from_number}–${item.to_number}`}</span>
              <span className="text-zinc-500">{item.source === "trigger" ? "Tự động" : "Thủ công"}</span>
              <span className="text-zinc-400">{item.ready_count}/{item.chapter_ids.length} chương có video</span>
              <span className="ml-auto flex gap-2">
                {active && <button type="button" disabled={busy} className={smallButton} onClick={() => cancel(item)}>Hủy</button>}
                {(item.status === "blocked" || item.status === "cancelled") && <button type="button" disabled={busy} className={smallButton} onClick={() => act(() => tauriApi.retryCompilation(item.id))}>Chạy tiếp</button>}
                {item.status === "succeeded" && <button type="button" disabled={busy} className={smallButton} title="Dùng sau khi sửa và render lại một chương" onClick={() => act(() => tauriApi.retryCompilation(item.id))}>Ghép lại</button>}
                {item.video_path && !active && <>
                  <button type="button" className={smallButton} onClick={() => setWatching(watching === item.id ? null : item.id)}>{watching === item.id ? "Đóng video" : "Xem video"}</button>
                  <button type="button" className={smallButton} onClick={() => revealItemInDir(item.video_path!).catch((error) => setNotice(String(error)))}>Mở thư mục</button>
                  <button
                    type="button"
                    disabled={!!uploadingDriveId}
                    onClick={() => uploadDrive(item)}
                    className="inline-flex items-center gap-1 rounded bg-emerald-600/20 px-2 py-1 text-emerald-200 ring-1 ring-emerald-500/30 hover:bg-emerald-600/30 disabled:opacity-40"
                    title="Đẩy video tập gộp và phụ đề .srt lên Google Drive"
                  >
                    {uploadingDriveId === item.id ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <CloudUpload className="h-3 w-3" />
                    )}
                    {uploadingDriveId === item.id ? "Đang đẩy…" : "Đẩy Drive"}
                  </button>
                </>}
                {driveLinks[item.id] && (
                  <button
                    type="button"
                    onClick={() => openUrl(driveLinks[item.id]).catch((e) => setNotice(String(e)))}
                    className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-1 text-indigo-300 hover:bg-zinc-700"
                  >
                    Drive <ExternalLink className="h-3 w-3" />
                  </button>
                )}
                {!active && item.status !== "cancelled" && (
                  <button
                    type="button"
                    className={
                      item.video_path
                        ? "rounded bg-indigo-600 px-2 py-1 font-medium text-white hover:bg-indigo-500"
                        : smallButton
                    }
                    onClick={() => {
                      setSelectedSeriesId(item.series_id);
                      setSelectedCompilationId(item.id);
                      setPublishMode("compilation");
                      setActiveTab("publish");
                    }}
                  >
                    Banner &amp; Đăng YT
                  </button>
                )}
                {!active && <button type="button" disabled={busy} className={`${smallButton} text-red-300`} onClick={() => remove(item)}>Xóa</button>}
              </span>
            </div>
            {item.error && <p className="whitespace-pre-line text-red-300">{item.error}</p>}
            {item.video_path && <p className="truncate font-mono text-[11px] text-zinc-500" title={item.video_path}>{item.video_path}</p>}
            {watching === item.id && item.video_path && !active && <video controls className="aspect-video w-full max-w-3xl rounded-lg bg-black" src={`${toAssetUrl(item.video_path)}?v=${encodeURIComponent(item.finished_at ?? "")}`} />}
          </li>;
        })}
      </ul>}
    </section>
  );
}
