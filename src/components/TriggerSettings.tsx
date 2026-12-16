import { useEffect, useState } from "react";
import { ArrowDown, ArrowUp, ClipboardPaste, Globe, Loader2, Plus, Trash2 } from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  type SeriesGrouping,
  type SeriesTrigger,
  type SeriesTriggerConfig,
  type TriggerMode,
  type TriggerSource,
} from "../lib/tauriApi";
import { defaultGrouping, defaultTrigger, defaultTriggerSource, MAX_GROUP_SIZE } from "../lib/automation";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import { confirmDialog } from "../lib/dialog";

const time = (seconds: number | null) =>
  seconds ? new Date(seconds * 1000).toLocaleString("vi-VN") : "—";

function inferDomain(rawUrl: string): string {
  const cleaned = rawUrl.trim().replace("{n}", "1");
  if (!cleaned) return "";
  try {
    return new URL(cleaned).hostname.replace(/^www\./i, "");
  } catch {
    return "";
  }
}

function hydrateSources(config: SeriesTriggerConfig): TriggerSource[] {
  if (config.sources && config.sources.length > 0) {
    return config.sources.map((s) => defaultTriggerSource(s));
  }
  if (config.source_url.trim()) {
    return [
      defaultTriggerSource({
        enabled: true,
        mode: config.mode,
        source_url: config.source_url,
        link_filter: config.link_filter,
        image_filter: config.image_filter,
      }),
    ];
  }
  return [defaultTriggerSource()];
}

/** Scheduled new-chapter check of one series across primary + mirror/reup sources. */
export function TriggerSettings({ seriesId }: { seriesId: string }) {
  const [draft, setDraft] = useState<SeriesTriggerConfig>(() => defaultTrigger(seriesId));
  const [status, setStatus] = useState<SeriesTrigger | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [grouping, setGrouping] = useState<SeriesGrouping>(() => defaultGrouping(seriesId));
  const [savedGrouping, setSavedGrouping] = useState<SeriesGrouping>(() =>
    defaultGrouping(seriesId)
  );
  const [showBulkPaste, setShowBulkPaste] = useState(false);
  const [bulkLinksText, setBulkLinksText] = useState("");
  const grouped = grouping.group_size > 1;
  const regroup = (patch: Partial<SeriesGrouping>) => setGrouping((g) => ({ ...g, ...patch }));
  const [busy, setBusy] = useState<"save" | "check" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const update = (patch: Partial<SeriesTriggerConfig>) =>
    setDraft((d) => ({ ...d, ...patch }));

  const apply = (saved: SeriesTrigger) => {
    const { last_checked_at, next_check_at, last_result, last_error, ...config } = saved;
    setDraft({
      ...config,
      sources: hydrateSources(config),
    });
    setStatus(saved);
  };

  useEffect(() => {
    if (!isTauriRuntime()) return;
    Promise.all([tauriApi.getSeriesTrigger(seriesId), tauriApi.getSeriesGrouping(seriesId)])
      .then(([saved, group]) => {
        if (saved) apply(saved);
        setGrouping(group);
        setSavedGrouping(group);
        setLoaded(true);
      })
      .catch((err) => setNotice(`Lỗi tải cài đặt theo dõi: ${String(err)}`));
  }, [seriesId]);

  // Refresh only the status so that scheduled checks show up without discarding edits.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const timer = window.setInterval(() => {
      tauriApi
        .getSeriesTrigger(seriesId)
        .then((saved) => {
          if (!saved) return;
          setStatus((previous) => {
            if (previous && saved.last_chapter !== previous.last_chapter) {
              setDraft((d) =>
                d.last_chapter === previous.last_chapter
                  ? { ...d, last_chapter: saved.last_chapter }
                  : d
              );
            }
            return saved;
          });
        })
        .catch(() => {});
    }, 5000);
    return () => window.clearInterval(timer);
  }, [seriesId]);

  const sources = draft.sources && draft.sources.length > 0 ? draft.sources : [defaultTriggerSource()];

  const setSources = (next: TriggerSource[]) => {
    const normalized = next.length > 0 ? next : [defaultTriggerSource()];
    const primary = normalized.find((s) => s.enabled && s.source_url.trim()) ?? normalized[0];
    setDraft((d) => ({
      ...d,
      sources: normalized,
      mode: primary.mode,
      source_url: primary.source_url,
      link_filter: primary.link_filter,
      image_filter: primary.image_filter,
    }));
  };

  const updateSource = (idx: number, patch: Partial<TriggerSource>) => {
    const next = sources.map((item, i) => (i === idx ? { ...item, ...patch } : item));
    setSources(next);
  };

  const moveSource = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= sources.length) return;
    const next = [...sources];
    [next[idx], next[target]] = [next[target], next[idx]];
    setSources(next);
  };

  const removeSource = (idx: number) => {
    if (sources.length <= 1) {
      setSources([defaultTriggerSource()]);
      return;
    }
    setSources(sources.filter((_, i) => i !== idx));
  };

  const handleBulkAddLinks = () => {
    const lines = bulkLinksText
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (lines.length === 0) return;
    const existingUrls = new Set(
      sources.map((s) => s.source_url.trim().toLowerCase()).filter(Boolean)
    );
    const added: TriggerSource[] = [];
    for (const line of lines) {
      if (existingUrls.has(line.toLowerCase())) continue;
      existingUrls.add(line.toLowerCase());
      added.push(
        defaultTriggerSource({
          enabled: true,
          mode: line.includes("{n}") ? "template" : "list",
          source_url: line,
        })
      );
    }
    const base = sources.filter((s) => s.source_url.trim() !== "");
    setSources([...base, ...added]);
    setBulkLinksText("");
    setShowBulkPaste(false);
    setNotice(`Đã thêm ${added.length} nguồn theo dõi vào danh sách.`);
  };

  const validEnabledSources = sources.filter((s) => s.enabled && s.source_url.trim() !== "");

  const save = async (checkNow: boolean) => {
    if (!isTauriRuntime()) {
      setNotice("Mở ứng dụng desktop để lưu cài đặt theo dõi.");
      return;
    }
    const cleanedSources = sources
      .map((s) => ({
        ...s,
        label: s.label.trim(),
        source_url: s.source_url.trim(),
        link_filter: s.link_filter.trim(),
        image_filter: s.image_filter.trim(),
      }))
      .filter((s) => s.source_url !== "");
    if (cleanedSources.length === 0) {
      setNotice("Hãy nhập ít nhất 1 đường dẫn nguồn truyện hoặc web Reup.");
      return;
    }
    const primary = cleanedSources.find((s) => s.enabled) ?? cleanedSources[0];
    const payload: SeriesTriggerConfig = {
      ...draft,
      sources: cleanedSources,
      mode: primary.mode,
      source_url: primary.source_url,
      link_filter: primary.link_filter,
      image_filter: primary.image_filter,
      auto_produce: grouped ? true : draft.auto_produce,
    };

    const restarts =
      grouped &&
      (savedGrouping.group_size <= 1 || savedGrouping.range_start !== grouping.range_start);
    if (
      restarts &&
      !(await confirmDialog({
        title: "Tự động gộp chương",
        message: `Ứng dụng sẽ lần lượt tải và tạo video mọi chương từ ${
          grouping.range_start === null ? "chương đầu tiên" : `chương ${grouping.range_start}`
        }${
          grouping.range_end === null ? " tới chương mới nhất" : ` tới chương ${grouping.range_end}`
        }, mỗi video ${grouping.group_size} chương.\n\nChương chưa có video sẽ gọi API tính phí; giới hạn ngân sách trong Cài đặt vẫn áp dụng.`,
        confirmLabel: "Bắt đầu",
      }))
    )
      return;
    setBusy(checkNow ? "check" : "save");
    setNotice(null);
    try {
      apply(await tauriApi.saveSeriesTrigger(payload, grouping));
      setSavedGrouping(grouping);
      if (!checkNow) {
        setNotice(
          payload.enabled
            ? `Đã lưu ${cleanedSources.length} nguồn theo dõi. Ứng dụng sẽ tự rà soát trong ít giây, sau đó theo chu kỳ.`
            : "Đã lưu danh sách nguồn. Đang tắt kiểm tra định kỳ."
        );
        return;
      }
      const result = await tauriApi.checkSeriesTrigger(seriesId);
      setNotice(result.error ? `${result.message} ${result.error}` : result.message);
      const saved = await tauriApi.getSeriesTrigger(seriesId);
      if (saved) apply(saved);
    } catch (err) {
      setNotice(`Lỗi: ${String(err)}`);
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    if (
      !(await confirmDialog({
        title: "Xóa theo dõi",
        message:
          "Ngừng tự động lấy chương và xóa danh sách nguồn theo dõi của bộ truyện này. Các chương đã tải vẫn còn.",
        confirmLabel: "Xóa theo dõi",
        danger: true,
      }))
    )
      return;
    setBusy("save");
    try {
      await tauriApi.deleteSeriesTrigger(seriesId);
      setStatus(null);
      setDraft(defaultTrigger(seriesId));
      setGrouping(defaultGrouping(seriesId));
      setSavedGrouping(defaultGrouping(seriesId));
      setNotice("Đã xóa cài đặt theo dõi.");
    } catch (err) {
      setNotice(`Lỗi: ${String(err)}`);
    } finally {
      setBusy(null);
    }
  };

  const numberField = (
    key: "interval_minutes" | "max_per_check" | "min_dimension" | "min_pages",
    label: string,
    min: number,
    max: number
  ) => (
    <label className="space-y-1 text-xs text-zinc-400">
      {label}
      <input
        type="number"
        min={min}
        max={max}
        className={inputClass}
        value={draft[key]}
        onChange={(e) => update({ [key]: Math.trunc(Number(e.target.value)) })}
      />
    </label>
  );

  return (
    <fieldset
      disabled={busy !== null || (isTauriRuntime() && !loaded)}
      className="space-y-4 disabled:opacity-60"
    >
      <div>
        <h3 className="text-sm font-medium text-white">
          Tự động rà soát chương mới (Đa nguồn &amp; Web Reup dự phòng)
        </h3>
        <p className="mt-1 text-xs text-zinc-400">
          Cấu hình nhiều trang truyện / web Reup cho cùng một bộ truyện. Mỗi chu kỳ, hệ thống tự quét{" "}
          <strong>toàn bộ các nguồn đang bật</strong>: nếu trang chủ bị khóa, đổi tên miền, chậm ra chương hoặc lỗi tải ảnh, ứng dụng tự động lấy chương mới từ các trang Reup còn lại.
        </p>
      </div>

      <div className="flex flex-wrap gap-5">
        <label className="flex items-center gap-2 text-sm text-zinc-300">
          <input
            type="checkbox"
            checked={draft.enabled}
            onChange={(e) => update({ enabled: e.target.checked })}
            className="accent-indigo-500"
          />
          Bật kiểm tra định kỳ
        </label>
        <label className="flex items-center gap-2 text-sm text-zinc-300">
          <input
            type="checkbox"
            checked={grouped || draft.auto_produce}
            disabled={grouped}
            onChange={(e) => update({ auto_produce: e.target.checked })}
            className="accent-indigo-500"
          />
          Có chương mới là tự làm video luôn (kết hợp mục Tự động bên trên để đẩy Drive &amp; lên lịch YouTube)
        </label>
      </div>

      {/* Multi-Source Mirror / Reup List */}
      <div className="space-y-3 rounded-xl border border-indigo-500/25 bg-zinc-950/60 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h4 className="flex items-center gap-1.5 text-xs font-semibold text-indigo-200">
              <Globe className="h-3.5 w-3.5 text-indigo-400" />
              Danh sách link nguồn &amp; trang Reup ({validEnabledSources.length}/{sources.length} đang bật)
            </h4>
            <p className="text-[11px] text-zinc-500">
              Thứ tự từ trên xuống là mức ưu tiên tải ảnh khi nhiều trang cùng có chương mới.
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => setShowBulkPaste((v) => !v)}
              className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
            >
              <ClipboardPaste className="h-3.5 w-3.5" />
              Dán nhanh nhiều link
            </button>
            <button
              type="button"
              onClick={() => setSources([...sources, defaultTriggerSource()])}
              className="inline-flex items-center gap-1.5 rounded-md border border-indigo-500/40 bg-indigo-500/15 px-2.5 py-1.5 text-xs font-medium text-indigo-200 hover:bg-indigo-500/25"
            >
              <Plus className="h-3.5 w-3.5" />
              Thêm nguồn Reup
            </button>
          </div>
        </div>

        {showBulkPaste && (
          <div className="space-y-2 rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-3">
            <label className="block space-y-1 text-xs text-zinc-300">
              <span>Dán danh sách các link truyện / web Reup (mỗi dòng 1 link):</span>
              <textarea
                rows={4}
                value={bulkLinksText}
                onChange={(e) => setBulkLinksText(e.target.value)}
                placeholder={"https://trangchu.com/truyen/van-co-chi-ton\nhttps://reup1.net/doc-truyen/van-co-chi-ton\nhttps://reup2.org/van-co-chi-ton/chap-{n}"}
                className={`${inputClass} font-mono text-xs`}
              />
            </label>
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setShowBulkPaste(false)}
                className={secondaryButtonClass}
              >
                Đóng
              </button>
              <button
                type="button"
                disabled={!bulkLinksText.trim()}
                onClick={handleBulkAddLinks}
                className={buttonClass}
              >
                Tách &amp; thêm vào danh sách
              </button>
            </div>
          </div>
        )}

        <div className="space-y-2.5">
          {sources.map((src, idx) => {
            const domainHint = inferDomain(src.source_url);
            return (
              <div
                key={idx}
                className={`space-y-2.5 rounded-lg border p-3 ${
                  src.enabled
                    ? "border-zinc-800 bg-zinc-900/70"
                    : "border-zinc-800/60 bg-zinc-900/30 opacity-60"
                }`}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={src.enabled}
                      onChange={(e) => updateSource(idx, { enabled: e.target.checked })}
                      title="Bật/tắt quét nguồn này"
                      className="h-4 w-4 accent-indigo-500"
                    />
                    <span className="rounded bg-zinc-800 px-1.5 py-0.5 font-mono text-[11px] font-semibold text-indigo-300">
                      #{idx + 1}
                    </span>
                    <input
                      type="text"
                      value={src.label}
                      onChange={(e) => updateSource(idx, { label: e.target.value })}
                      placeholder={
                        domainHint
                          ? `Tên gợi nhớ (${domainHint})`
                          : idx === 0
                            ? "Nguồn chính / Trang chủ"
                            : `Web Reup #${idx}`
                      }
                      className="w-48 rounded border border-zinc-800 bg-zinc-950 px-2 py-1 text-xs text-zinc-200 placeholder-zinc-500"
                    />
                  </div>

                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      disabled={idx === 0}
                      onClick={() => moveSource(idx, -1)}
                      title="Tăng ưu tiên lên trên"
                      className="rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-white disabled:opacity-30"
                    >
                      <ArrowUp className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      disabled={idx === sources.length - 1}
                      onClick={() => moveSource(idx, 1)}
                      title="Giảm ưu tiên xuống dưới"
                      className="rounded p-1 text-zinc-400 hover:bg-zinc-800 hover:text-white disabled:opacity-30"
                    >
                      <ArrowDown className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => removeSource(idx)}
                      title="Xóa nguồn này"
                      className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>

                <div className="grid gap-2 sm:grid-cols-12">
                  <label className="space-y-1 text-[11px] text-zinc-400 sm:col-span-3">
                    <span>Cách tìm chương</span>
                    <select
                      className={`${inputClass} py-1.5 text-xs`}
                      value={src.mode}
                      onChange={(e) =>
                        updateSource(idx, { mode: e.target.value as TriggerMode })
                      }
                    >
                      <option value="list">Trang mục lục truyện</option>
                      <option value="template">Mẫu link có {"{n}"}</option>
                    </select>
                  </label>
                  <label className="space-y-1 text-[11px] text-zinc-400 sm:col-span-9">
                    <span>
                      {src.mode === "list"
                        ? "Link trang mục lục bộ truyện"
                        : "Mẫu link chương (dùng {n} ở vị trí số chương)"}
                    </span>
                    <input
                      className={`${inputClass} py-1.5 font-mono text-xs`}
                      placeholder={
                        src.mode === "list"
                          ? "https://reup-site.com/truyen/ten-truyen"
                          : "https://reup-site.com/truyen/ten-truyen/chuong-{n}"
                      }
                      value={src.source_url}
                      onChange={(e) => {
                        const val = e.target.value;
                        updateSource(idx, {
                          source_url: val,
                          ...(val.includes("{n}") && src.mode === "list"
                            ? { mode: "template" as TriggerMode }
                            : {}),
                        });
                      }}
                    />
                  </label>
                </div>

                <div className="grid gap-2 sm:grid-cols-2">
                  {src.mode === "list" ? (
                    <label className="space-y-1 text-[11px] text-zinc-400">
                      <span>Lọc link chương riêng cho trang này (tùy chọn)</span>
                      <input
                        className={`${inputClass} py-1 text-xs`}
                        placeholder="Trống: tự lấy theo slug tên truyện (vd: chuong-)"
                        value={src.link_filter}
                        onChange={(e) =>
                          updateSource(idx, { link_filter: e.target.value })
                        }
                      />
                    </label>
                  ) : (
                    <div className="hidden sm:block" />
                  )}
                  <label className="space-y-1 text-[11px] text-zinc-400">
                    <span>Lọc URL ảnh CDN riêng cho trang này (tùy chọn)</span>
                    <input
                      className={`${inputClass} py-1 text-xs`}
                      placeholder="Trống: lấy mọi ảnh truyện đủ kích thước"
                      value={src.image_filter}
                      onChange={(e) =>
                        updateSource(idx, { image_filter: e.target.value })
                      }
                    />
                  </label>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      {/* Grouping */}
      <div className="space-y-3 rounded-lg border border-zinc-800 p-3">
        <div className="grid gap-4 sm:grid-cols-3">
          <label className="space-y-1 text-xs text-zinc-400">
            Số chương mỗi video (bước nhảy)
            <input
              type="number"
              min={1}
              max={MAX_GROUP_SIZE}
              className={inputClass}
              value={grouping.group_size || ""}
              onChange={(e) => regroup({ group_size: Math.trunc(Number(e.target.value)) })}
              onBlur={() => regroup({ group_size: grouping.group_size || 1 })}
            />
          </label>
          {grouped && (
            <>
              <label className="space-y-1 text-xs text-zinc-400">
                Từ chương
                <input
                  type="number"
                  min={0}
                  step="any"
                  className={inputClass}
                  placeholder="Trống: chương đầu tiên"
                  value={grouping.range_start ?? ""}
                  onChange={(e) =>
                    regroup({
                      range_start: e.target.value === "" ? null : Number(e.target.value),
                    })
                  }
                />
              </label>
              <label className="space-y-1 text-xs text-zinc-400">
                Đến chương
                <input
                  type="number"
                  min={0}
                  step="any"
                  className={inputClass}
                  placeholder="Trống: tới chương mới nhất"
                  value={grouping.range_end ?? ""}
                  onChange={(e) =>
                    regroup({
                      range_end: e.target.value === "" ? null : Number(e.target.value),
                    })
                  }
                />
              </label>
            </>
          )}
        </div>
        {grouped ? (
          <>
            <label className="flex items-center gap-2 text-sm text-zinc-300">
              <input
                type="checkbox"
                checked={grouping.merge_partial}
                onChange={(e) => regroup({ merge_partial: e.target.checked })}
                className="accent-indigo-500"
              />
              Nhóm cuối chưa đủ số chương vẫn dựng video ngắn hơn (mặc định: chờ đủ)
            </label>
            <p className="text-xs text-zinc-500">
              Tải một nhóm từ các nguồn Reup, dựng và ghép xong mới tải nhóm tiếp theo. Xem tiến độ ở{" "}
              <strong>Tiến trình tự động</strong>.
              {status?.last_chapter != null &&
                savedGrouping.group_size > 1 &&
                ` Đã xếp hàng tới chương ${status.last_chapter}.`}
            </p>
            {!draft.enabled && (
              <p className="text-xs text-amber-300">
                Chưa bật kiểm tra định kỳ: chỉ làm một nhóm mỗi lần bấm “Lưu &amp; kiểm tra ngay”.
              </p>
            )}
          </>
        ) : (
          <p className="text-xs text-zinc-500">
            1 = mỗi chương một video. Nhập từ 2 trở lên để tự động gộp nhiều chương thành 1 video.
          </p>
        )}
      </div>

      <div className="grid gap-4 sm:grid-cols-4">
        {!grouped && (
          <label className="space-y-1 text-xs text-zinc-400">
            Chỉ lấy chương sau số
            <input
              type="number"
              min={0}
              step="any"
              className={inputClass}
              placeholder="Trống: sau chương lớn nhất đã có"
              value={draft.last_chapter ?? ""}
              onChange={(e) =>
                update({
                  last_chapter: e.target.value === "" ? null : Number(e.target.value),
                })
              }
            />
          </label>
        )}
        {numberField("interval_minutes", "Kiểm tra mỗi (phút)", 5, 10080)}
        {!grouped && numberField("max_per_check", "Tối đa chương mỗi lần", 1, 20)}
        {numberField("min_dimension", "Ảnh tối thiểu (px)", 64, 2000)}
        {numberField("min_pages", "Số trang tối thiểu / chương", 1, 50)}
      </div>

      {status && (
        <div className="rounded-lg bg-zinc-950 p-3 text-xs text-zinc-400">
          <p>
            Lần kiểm tra gần nhất: {time(status.last_checked_at)} · Lần tới:{" "}
            {status.enabled ? time(status.next_check_at) : "đang tắt"}
          </p>
          {status.last_result && <p className="mt-1 text-zinc-200">{status.last_result}</p>}
          {status.last_error && <p className="mt-1 text-red-300">{status.last_error}</p>}
        </div>
      )}

      {notice && (
        <p role="status" className="rounded-lg bg-indigo-500/10 p-3 text-sm text-indigo-200">
          {notice}
        </p>
      )}

      <div className="flex flex-wrap gap-3">
        <button
          type="button"
          className={buttonClass}
          disabled={validEnabledSources.length === 0}
          onClick={() => save(false)}
        >
          {busy === "save" ? "Đang lưu…" : "Lưu theo dõi đa nguồn"}
        </button>
        <button
          type="button"
          className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 px-3 py-2 text-sm disabled:opacity-40"
          disabled={validEnabledSources.length === 0}
          onClick={() => save(true)}
        >
          {busy === "check" && <Loader2 className="h-4 w-4 animate-spin" />}
          {busy === "check" ? "Đang quét các nguồn…" : "Lưu & quét kiểm tra ngay"}
        </button>
        {status && (
          <button
            type="button"
            className="ml-auto rounded-md border border-zinc-700 px-3 py-2 text-sm text-red-300 hover:bg-red-500/10"
            onClick={remove}
          >
            Xóa theo dõi
          </button>
        )}
      </div>
    </fieldset>
  );
}
