import { useEffect, useRef, useState } from "react";
import {
  BookOpen,
  DollarSign,
  Eye,
  Languages,
  Loader2,
  Plus,
  Save,
  Trash2,
  Users,
} from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  type ChapterCostSummary,
  type CharacterRecord,
  type ScenePanelSummary,
  type TextRegionRecord,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

export function TranslateView() {
  const { seriesList, setSeriesList, selectedSeriesId, selectedChapterId } =
    useAppStore();
  const lastJobUpdate = useAppStore((s) => s.lastJobUpdate);

  const [subTab, setSubTab] = useState<"dialogue" | "characters" | "glossary">(
    "dialogue"
  );
  const [regions, setRegions] = useState<TextRegionRecord[]>([]);
  const [scenes, setScenes] = useState<ScenePanelSummary[]>([]);
  const [characters, setCharacters] = useState<CharacterRecord[]>([]);
  const [cost, setCost] = useState<ChapterCostSummary | null>(null);

  // Character form
  const [charName, setCharName] = useState("");
  const [charAliases, setCharAliases] = useState("");
  const [charDesc, setCharDesc] = useState("");

  // Glossary editor
  const [glossaryEntries, setGlossaryEntries] = useState<
    Array<{ term: string; value: string }>
  >([]);
  const [newTerm, setNewTerm] = useState("");
  const [newValue, setNewValue] = useState("");

  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const currentSeries = seriesList.find((s) => s.id === selectedSeriesId) ?? null;

  useEffect(() => {
    if (!currentSeries) {
      setGlossaryEntries([]);
      return;
    }
    try {
      const parsed = JSON.parse(currentSeries.glossary_json || "{}") as Record<
        string,
        string
      >;
      setGlossaryEntries(
        Object.entries(parsed).map(([term, value]) => ({ term, value }))
      );
    } catch {
      setGlossaryEntries([]);
    }
  }, [currentSeries]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    if (selectedSeriesId) {
      tauriApi
        .listCharacters(selectedSeriesId)
        .then(setCharacters)
        .catch(() => {});
    }
    if (selectedChapterId) {
      Promise.all([
        tauriApi.listChapterTextRegions(selectedChapterId),
        tauriApi.getChapterCost(selectedChapterId),
      ])
        .then(([regs, c]) => {
          setRegions(regs);
          setCost(c);
        })
        .catch(() => {});
    }
  }, [selectedSeriesId, selectedChapterId]);

  const reloadResults = async (chapterId: string) => {
    const [regs, c] = await Promise.all([
      tauriApi.listChapterTextRegions(chapterId),
      tauriApi.getChapterCost(chapterId),
    ]);
    setRegions(regs);
    setCost(c);
  };

  // Show each page's dialogue as soon as its request finishes.
  const seenJobUpdate = useRef(lastJobUpdate);
  useEffect(() => {
    if (seenJobUpdate.current === lastJobUpdate) return;
    seenJobUpdate.current = lastJobUpdate;
    if (
      !lastJobUpdate ||
      lastJobUpdate.chapterId !== selectedChapterId ||
      lastJobUpdate.status !== "succeeded" ||
      !["vision_scene", "translate"].includes(lastJobUpdate.step)
    ) {
      return;
    }
    // A late progress event must not replace the final result or error.
    if (busy && lastJobUpdate.message) setNotice(`${lastJobUpdate.message}...`);
    reloadResults(lastJobUpdate.chapterId).catch(() => {});
  }, [lastJobUpdate]);

  const handleRunVision = async (redoAll: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      const res = await tauriApi.runVisionScene(selectedChapterId, redoAll);
      setScenes(res);
      setNotice(`Đã phân tích AI Vision cho ${res.length} khung và lưu scenes.json.`);
    } catch (err) {
      setNotice(`Lỗi AI Vision: ${String(err)}`);
    } finally {
      await reloadResults(selectedChapterId).catch(() => {});
      setBusy(false);
    }
  };

  const handleRunTranslate = async (redoAll: boolean) => {
    if (!isTauriRuntime() || !selectedChapterId) return;
    setBusy(true);
    setNotice(null);
    try {
      await tauriApi.runTranslate(selectedChapterId, redoAll);
      setNotice(`Đã dịch xong thoại cho chương (bảo toàn các dòng đã sửa tay).`);
    } catch (err) {
      setNotice(`Lỗi dịch thoại: ${String(err)}`);
    } finally {
      await reloadResults(selectedChapterId).catch(() => {});
      setBusy(false);
    }
  };

  const handleSaveRegion = async (
    region: TextRegionRecord,
    srcText: string,
    translation: string
  ) => {
    setRegions((prev) =>
      prev.map((r) =>
        r.id === region.id
          ? { ...r, src_text: srcText, translation, edited: true }
          : r
      )
    );
    if (!isTauriRuntime() || !selectedChapterId) return;
    try {
      await tauriApi.updateTextRegion({
        chapterId: selectedChapterId,
        regionId: region.id,
        srcText,
        translation,
      });
    } catch (err) {
      setNotice(`Lỗi lưu bản dịch: ${String(err)}`);
    }
  };

  const handleAddCharacter = async () => {
    if (!isTauriRuntime() || !selectedSeriesId || !charName.trim()) return;
    try {
      await tauriApi.upsertCharacter({
        id: null,
        seriesId: selectedSeriesId,
        name: charName.trim(),
        aliases: charAliases
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        description: charDesc.trim(),
        refPanelIds: [],
      });
      const updated = await tauriApi.listCharacters(selectedSeriesId);
      setCharacters(updated);
      setCharName("");
      setCharAliases("");
      setCharDesc("");
    } catch (err) {
      setNotice(`Lỗi thêm nhân vật: ${String(err)}`);
    }
  };

  const handleDeleteCharacter = async (id: string) => {
    if (!isTauriRuntime() || !selectedSeriesId) return;
    await tauriApi.deleteCharacter(id);
    setCharacters(await tauriApi.listCharacters(selectedSeriesId));
  };

  const handleSaveGlossary = async (
    entries: Array<{ term: string; value: string }>
  ) => {
    if (!isTauriRuntime() || !selectedSeriesId) return;
    const obj: Record<string, string> = {};
    for (const item of entries) {
      if (item.term.trim()) obj[item.term.trim()] = item.value.trim();
    }
    const updatedSeries = await tauriApi.updateSeriesGlossary(
      selectedSeriesId,
      JSON.stringify(obj, null, 2)
    );
    setSeriesList(
      seriesList.map((s) => (s.id === updatedSeries.id ? updatedSeries : s))
    );
    setNotice("Đã lưu bảng thuật ngữ dùng chung cho bộ truyện.");
  };

  const handleAddGlossaryEntry = async () => {
    if (!newTerm.trim() || !newValue.trim()) return;
    const next = [
      ...glossaryEntries.filter((g) => g.term !== newTerm.trim()),
      { term: newTerm.trim(), value: newValue.trim() },
    ];
    setGlossaryEntries(next);
    setNewTerm("");
    setNewValue("");
    await handleSaveGlossary(next);
  };

  if (!selectedChapterId || !currentSeries) {
    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-xs text-zinc-400">
        Hãy chọn một bộ truyện và chương ở <strong>Bước 1 (Nhập chương)</strong> trước.
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {notice && (
        <div className="whitespace-pre-line rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2 text-xs text-indigo-200">
          {notice}
        </div>
      )}

      {/* Action bar */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-3">
        <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
          <button
            type="button"
            onClick={() => setSubTab("dialogue")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "dialogue"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <Languages className="h-3.5 w-3.5" />
            Dịch thoại ({regions.length})
          </button>
          <button
            type="button"
            onClick={() => setSubTab("characters")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "characters"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <Users className="h-3.5 w-3.5" />
            Nhân vật ({characters.length})
          </button>
          <button
            type="button"
            onClick={() => setSubTab("glossary")}
            className={`inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs ${
              subTab === "glossary"
                ? "bg-indigo-600 text-white"
                : "text-zinc-400 hover:text-white"
            }`}
          >
            <BookOpen className="h-3.5 w-3.5" />
            Thuật ngữ ({glossaryEntries.length})
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {cost && (
            <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-300">
              <DollarSign className="h-3 w-3" />
              {cost.total_cost_usd.toFixed(4)} ({cost.total_calls} lượt)
            </span>
          )}
          <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
            <span className="inline-flex items-center gap-1.5 px-2 text-xs text-zinc-300">
              {busy ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Eye className="h-3.5 w-3.5" />
              )}
              AI Hiểu ảnh (Bước 5)
            </span>
            <button
              type="button"
              onClick={() => handleRunVision(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Chạy phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleRunVision(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Chạy lại tất cả
            </button>
          </div>
          <div className="flex items-center gap-1 rounded-lg bg-zinc-950 p-1">
            <span className="inline-flex items-center gap-1.5 px-2 text-xs text-zinc-300">
              <Languages className="h-3.5 w-3.5" />
              Dịch thoại (Bước 6)
            </span>
            <button
              type="button"
              onClick={() => handleRunTranslate(false)}
              disabled={busy}
              className="rounded-md bg-indigo-600 font-semibold text-white hover:bg-indigo-500 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Dịch phần thiếu
            </button>
            <button
              type="button"
              onClick={() => handleRunTranslate(true)}
              disabled={busy}
              className="rounded-md bg-zinc-800 font-medium text-zinc-100 hover:bg-zinc-700 px-3 py-1.5 text-xs disabled:opacity-40"
            >
              Dịch lại tất cả
            </button>
          </div>
        </div>
      </div>

      {subTab === "dialogue" && (
        <section className="space-y-4">
          {scenes.length > 0 && (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
              <h3 className="text-xs font-semibold uppercase tracking-wide text-zinc-400">
                Tóm tắt cảnh AI Vision ({scenes.length} khung)
              </h3>
              <div className="mt-2 grid gap-2 md:grid-cols-2">
                {scenes.map((sc, i) => (
                  <div
                    key={`${sc.panel_id}-${i}`}
                    className="rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs"
                  >
                    <div className="flex items-center justify-between text-[11px] text-zinc-400">
                      <span className="font-mono">Khung #{i + 1}</span>
                      <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-zinc-300">
                        {sc.emotion}
                      </span>
                    </div>
                    <p className="mt-1 text-zinc-200">{sc.scene_summary}</p>
                    {sc.characters.length > 0 && (
                      <div className="mt-1.5 text-[11px] text-indigo-300">
                        Nhân vật: {sc.characters.join(", ")}
                      </div>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
            <h3 className="text-sm font-semibold text-white">
              Hai cột Gốc ↔ Dịch tiếng Việt
            </h3>
            {regions.length === 0 ? (
              <p className="mt-3 text-xs text-zinc-500">
                Chưa có bong bóng thoại. Chạy <strong>Phát hiện chữ</strong> ở Bước 3 hoặc <strong>AI Hiểu ảnh (Bước 5)</strong> ở trên.
              </p>
            ) : (
              <div className="mt-3 space-y-2">
                {regions.map((reg, idx) => (
                  <div
                    key={reg.id}
                    className="grid gap-2 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 md:grid-cols-12"
                  >
                    <div className="md:col-span-5">
                      <div className="mb-1 flex items-center justify-between text-[11px] text-zinc-500">
                        <span className="font-mono">#{idx + 1} · Chữ gốc</span>
                        {reg.edited && (
                          <span className="rounded bg-emerald-500/15 px-1.5 py-0.5 text-emerald-300">
                            Đã sửa
                          </span>
                        )}
                      </div>
                      <textarea
                        rows={2}
                        value={reg.src_text}
                        onChange={(e) =>
                          handleSaveRegion(reg, e.target.value, reg.translation)
                        }
                        className="w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-200"
                      />
                    </div>
                    <div className="md:col-span-6">
                      <div className="mb-1 text-[11px] text-zinc-500">
                        Bản dịch tiếng Việt
                      </div>
                      <textarea
                        rows={2}
                        value={reg.translation}
                        onChange={(e) =>
                          handleSaveRegion(reg, reg.src_text, e.target.value)
                        }
                        placeholder="Chưa dịch..."
                        className="w-full rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-100"
                      />
                    </div>
                    <div className="flex items-end justify-end md:col-span-1">
                      <button
                        type="button"
                        onClick={() => {
                          setNewTerm(reg.src_text.trim());
                          setNewValue(reg.translation.trim());
                          setSubTab("glossary");
                        }}
                        title="Đưa vào bảng thuật ngữ"
                        className="rounded-md border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-[11px] text-zinc-300 hover:bg-zinc-800"
                      >
                        + Thuật ngữ
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </section>
      )}

      {subTab === "characters" && (
        <section className="grid gap-4 lg:grid-cols-12">
          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-5">
            <h3 className="text-sm font-semibold text-white">Thêm nhân vật</h3>
            <div className="mt-3 space-y-2.5">
              <input
                value={charName}
                onChange={(e) => setCharName(e.target.value)}
                placeholder="Tên nhân vật..."
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
              />
              <input
                value={charAliases}
                onChange={(e) => setCharAliases(e.target.value)}
                placeholder="Bí danh / cách gọi (ngăn bằng dấu phẩy)"
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
              />
              <textarea
                rows={3}
                value={charDesc}
                onChange={(e) => setCharDesc(e.target.value)}
                placeholder="Ngoại hình, tính cách, cách xưng hô..."
                className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
              />
              <button
                type="button"
                onClick={handleAddCharacter}
                disabled={!charName.trim()}
                className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
              >
                <Plus className="h-3.5 w-3.5" />
                Lưu vào hồ sơ bộ truyện
              </button>
            </div>
          </div>

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-7">
            <h3 className="text-sm font-semibold text-white">
              Hồ sơ nhân vật ({characters.length})
            </h3>
            <div className="mt-3 space-y-2">
              {characters.map((ch) => (
                <div
                  key={ch.id}
                  className="flex items-start justify-between rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs"
                >
                  <div>
                    <div className="font-semibold text-zinc-100">
                      {ch.name}
                      {ch.aliases.length > 0 && (
                        <span className="ml-2 font-normal text-zinc-400">
                          ({ch.aliases.join(", ")})
                        </span>
                      )}
                    </div>
                    <p className="mt-1 text-zinc-400">{ch.description || "Chưa có mô tả"}</p>
                  </div>
                  <button
                    type="button"
                    onClick={() => handleDeleteCharacter(ch.id)}
                    className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              ))}
              {characters.length === 0 && (
                <p className="text-xs text-zinc-500">Chưa có nhân vật nào.</p>
              )}
            </div>
          </div>
        </section>
      )}

      {subTab === "glossary" && (
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <h3 className="text-sm font-semibold text-white">
            Bảng thuật ngữ & xưng hô (dùng chung mọi chương)
          </h3>
          <div className="mt-3 flex flex-wrap gap-2">
            <input
              value={newTerm}
              onChange={(e) => setNewTerm(e.target.value)}
              placeholder="Từ gốc / tên riêng..."
              className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
            />
            <input
              value={newValue}
              onChange={(e) => setNewValue(e.target.value)}
              placeholder="Cách dịch cố định..."
              className="flex-1 rounded-md border border-zinc-800 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
            />
            <button
              type="button"
              onClick={handleAddGlossaryEntry}
              disabled={!newTerm.trim() || !newValue.trim()}
              className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-40"
            >
              <Save className="h-3.5 w-3.5" />
              Thêm & Lưu
            </button>
          </div>

          <div className="mt-4 space-y-2">
            {glossaryEntries.map((item) => (
              <div
                key={item.term}
                className="flex items-center justify-between rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2 text-xs"
              >
                <div>
                  <span className="font-mono text-zinc-200">{item.term}</span>
                  <span className="mx-2 text-zinc-500">→</span>
                  <span className="text-indigo-300">{item.value}</span>
                </div>
                <button
                  type="button"
                  onClick={() => {
                    const next = glossaryEntries.filter((g) => g.term !== item.term);
                    setGlossaryEntries(next);
                    handleSaveGlossary(next);
                  }}
                  className="rounded p-1 text-zinc-400 hover:bg-red-500/20 hover:text-red-300"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
