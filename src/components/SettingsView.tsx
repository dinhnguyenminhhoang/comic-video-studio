import { useEffect, useState } from "react";
import { CheckCircle2, KeyRound, Loader2, Save, ShieldCheck, Trash2, XCircle } from "lucide-react";
import {
  isTauriRuntime,
  tauriApi,
  type AppSettings,
  type ProviderCheckResult,
  type ProviderId,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";

const PROVIDERS: Array<{ id: ProviderId; label: string; placeholder: string }> = [
  { id: "open_ai", label: "OpenAI", placeholder: "sk-..." },
  { id: "anthropic", label: "Anthropic (Claude)", placeholder: "sk-ant-..." },
  { id: "gemini", label: "Google Gemini", placeholder: "AIza..." },
];

const TASK_LABELS: Record<string, { title: string; hint: string }> = {
  vision_scene: {
    title: "Hiểu ảnh & đọc thoại (vision_scene)",
    hint: "Cần model hỗ trợ Vision",
  },
  translate: {
    title: "Dịch thoại (translate)",
    hint: "Model nhanh/rẻ, temperature thấp",
  },
  script: {
    title: "Viết kịch bản thuyết minh (script)",
    hint: "Model mạnh nhất để kịch bản hay",
  },
  metadata: {
    title: "Metadata YouTube (metadata)",
    hint: "Sinh tiêu đề, mô tả, tags",
  },
  tts: {
    title: "Giọng đọc TTS (tts)",
    hint: "API TTS hoặc local worker",
  },
};

const DEFAULT_SETTINGS: AppSettings = {
  workspace_root: null,
  api_concurrency: 3,
  budgets: {
    daily_limit_usd: 5.0,
    chapter_limit_usd: 1.5,
    pause_on_exceed: true,
  },
  task_profiles: {
    vision_scene: { provider: "gemini", model: "", temperature: 0.2 },
    translate: { provider: "gemini", model: "", temperature: 0.2 },
    script: { provider: "anthropic", model: "", temperature: 0.6 },
    metadata: { provider: "open_ai", model: "", temperature: 0.4 },
    tts: { provider: "open_ai", model: "", temperature: 0.0 },
  },
};

export function SettingsView() {
  const {
    settings,
    setSettings,
    keyStatuses,
    setKeyStatuses,
    providerModels,
    setProviderModels,
  } = useAppStore();

  const [draftSettings, setDraftSettings] = useState<AppSettings>(
    settings ?? DEFAULT_SETTINGS
  );
  const [keyInputs, setKeyInputs] = useState<Record<ProviderId, string>>({
    open_ai: "",
    anthropic: "",
    gemini: "",
  });
  const [checking, setChecking] = useState<Partial<Record<ProviderId, boolean>>>({});
  const [checkResults, setCheckResults] = useState<
    Partial<Record<ProviderId, ProviderCheckResult>>
  >({});
  const [savingSettings, setSavingSettings] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    Promise.all([tauriApi.getSettings(), tauriApi.listApiKeyStatuses()])
      .then(([loadedSettings, statuses]) => {
        setSettings(loadedSettings);
        setDraftSettings(loadedSettings);
        setKeyStatuses(statuses);
      })
      .catch((err) => setNotice(`Không tải được cài đặt: ${String(err)}`));
  }, [setKeyStatuses, setSettings]);

  const handleSaveKey = async (provider: ProviderId) => {
    const value = keyInputs[provider].trim();
    if (!isTauriRuntime()) {
      setNotice("Chạy trong app Tauri (`pnpm tauri dev`) để lưu vào Windows Credential Manager.");
      return;
    }
    try {
      await tauriApi.saveApiKey(provider, value);
      const updated = await tauriApi.listApiKeyStatuses();
      setKeyStatuses(updated);
      setKeyInputs((prev) => ({ ...prev, [provider]: "" }));
      setNotice(
        value
          ? `Đã lưu key cho ${provider} vào Windows Credential Manager.`
          : `Đã xóa key cho ${provider}.`
      );
    } catch (err) {
      setNotice(`Lỗi lưu key: ${String(err)}`);
    }
  };

  const handleClearKey = async (provider: ProviderId) => {
    if (!isTauriRuntime()) return;
    await tauriApi.saveApiKey(provider, "");
    const updated = await tauriApi.listApiKeyStatuses();
    setKeyStatuses(updated);
    setNotice(`Đã xóa API key của ${provider}.`);
  };

  const handleVerifyKey = async (provider: ProviderId) => {
    if (!isTauriRuntime()) {
      setNotice("Chức năng kiểm tra key cần chạy qua Tauri Rust backend.");
      return;
    }
    setChecking((prev) => ({ ...prev, [provider]: true }));
    try {
      const res = await tauriApi.verifyProviderKey(provider);
      setCheckResults((prev) => ({ ...prev, [provider]: res }));
      if (res.ok) {
        setProviderModels(provider, res.models);
      }
    } catch (err) {
      setNotice(`Lỗi kiểm tra key: ${String(err)}`);
    } finally {
      setChecking((prev) => ({ ...prev, [provider]: false }));
    }
  };

  const handleSaveSettings = async () => {
    if (!isTauriRuntime()) {
      setSettings(draftSettings);
      setNotice("Đã cập nhật cấu hình tạm trên browser preview.");
      return;
    }
    setSavingSettings(true);
    try {
      const saved = await tauriApi.updateSettings(draftSettings);
      setSettings(saved);
      setNotice("Đã lưu cấu hình profile tác vụ và ngân sách API vào SQLite.");
    } catch (err) {
      setNotice(`Lỗi lưu cấu hình: ${String(err)}`);
    } finally {
      setSavingSettings(false);
    }
  };

  return (
    <div className="space-y-6">
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
          {notice}
        </div>
      )}

      {/* 1. API Keys */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex items-center gap-2">
          <ShieldCheck className="h-4 w-4 text-emerald-400" />
          <h3 className="text-sm font-semibold text-white">
            API Keys (Windows Credential Manager)
          </h3>
        </div>
        <p className="mt-1 text-xs text-zinc-400">
          Key đi một chiều từ UI xuống Rust, không lưu trong SQLite hay log. UI chỉ hiển thị 4 ký tự cuối.
        </p>

        <div className="mt-4 grid gap-4 md:grid-cols-3">
          {PROVIDERS.map(({ id, label, placeholder }) => {
            const st = keyStatuses.find((k) => k.provider === id);
            const check = checkResults[id];
            const isChecking = Boolean(checking[id]);
            return (
              <div
                key={id}
                className="flex flex-col justify-between rounded-lg border border-zinc-800 bg-zinc-950/60 p-4"
              >
                <div>
                  <div className="flex items-center justify-between">
                    <span className="text-sm font-medium text-zinc-100">{label}</span>
                    {st?.configured ? (
                      <span className="rounded bg-emerald-500/15 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                        ••••{st.last4}
                      </span>
                    ) : (
                      <span className="rounded bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-400">
                        Chưa cấu hình
                      </span>
                    )}
                  </div>

                  <div className="mt-3 flex gap-2">
                    <input
                      type="password"
                      value={keyInputs[id]}
                      onChange={(e) =>
                        setKeyInputs((prev) => ({ ...prev, [id]: e.target.value }))
                      }
                      placeholder={placeholder}
                      className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100 placeholder-zinc-500 focus:border-indigo-500 focus:outline-none"
                    />
                    <button
                      type="button"
                      onClick={() => handleSaveKey(id)}
                      disabled={!keyInputs[id].trim()}
                      className="inline-flex items-center gap-1 rounded-md bg-indigo-600 px-2.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-40"
                    >
                      <KeyRound className="h-3.5 w-3.5" />
                      Lưu
                    </button>
                  </div>
                </div>

                <div className="mt-3 space-y-2">
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => handleVerifyKey(id)}
                      disabled={isChecking || !st?.configured}
                      className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
                    >
                      {isChecking ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : null}
                      Kiểm tra key & tải model
                    </button>
                    {st?.configured && (
                      <button
                        type="button"
                        onClick={() => handleClearKey(id)}
                        title="Xóa key"
                        className="rounded-md border border-zinc-800 p-1.5 text-zinc-400 hover:border-red-500/40 hover:text-red-300"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>

                  {check && (
                    <div
                      className={`flex items-start gap-1.5 rounded-md p-2 text-[11px] ${
                        check.ok
                          ? "bg-emerald-500/10 text-emerald-300"
                          : "bg-red-500/10 text-red-300"
                      }`}
                    >
                      {check.ok ? (
                        <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                      ) : (
                        <XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                      )}
                      <span>
                        {check.ok
                          ? `Hợp lệ (${check.latency_ms} ms) · ${check.models.length} model`
                          : check.error ?? "Kiểm tra thất bại"}
                      </span>
                    </div>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* 2. Task Profiles */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h3 className="text-sm font-semibold text-white">Profile AI theo tác vụ</h3>
        <p className="mt-1 text-xs text-zinc-400">
          Chọn provider, model (tự điền sau khi bấm &quot;Kiểm tra key&quot;) và temperature riêng cho từng bước.
        </p>

        <div className="mt-4 space-y-3">
          {Object.entries(TASK_LABELS).map(([taskKey, meta]) => {
            const profile = draftSettings.task_profiles[taskKey] ?? {
              provider: "gemini" as ProviderId,
              model: "",
              temperature: 0.3,
            };
            const availableModels = providerModels[profile.provider] ?? [];
            const listId = `models-${taskKey}`;

            return (
              <div
                key={taskKey}
                className="grid items-center gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 md:grid-cols-12"
              >
                <div className="md:col-span-4">
                  <div className="text-xs font-medium text-zinc-100">{meta.title}</div>
                  <div className="text-[11px] text-zinc-500">{meta.hint}</div>
                </div>

                <div className="md:col-span-3">
                  <select
                    value={profile.provider}
                    onChange={(e) =>
                      setDraftSettings((prev) => ({
                        ...prev,
                        task_profiles: {
                          ...prev.task_profiles,
                          [taskKey]: {
                            ...profile,
                            provider: e.target.value as ProviderId,
                          },
                        },
                      }))
                    }
                    className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
                  >
                    {PROVIDERS.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.label}
                      </option>
                    ))}
                  </select>
                </div>

                <div className="md:col-span-3">
                  <input
                    list={listId}
                    value={profile.model}
                    onChange={(e) =>
                      setDraftSettings((prev) => ({
                        ...prev,
                        task_profiles: {
                          ...prev.task_profiles,
                          [taskKey]: { ...profile, model: e.target.value },
                        },
                      }))
                    }
                    placeholder="Tên model (vd: gemini-2.5-flash)"
                    className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100 placeholder-zinc-500"
                  />
                  <datalist id={listId}>
                    {availableModels.map((m) => (
                      <option key={m} value={m} />
                    ))}
                  </datalist>
                </div>

                <div className="flex items-center gap-2 md:col-span-2">
                  <span className="text-[11px] text-zinc-400">Temp</span>
                  <input
                    type="number"
                    min={0}
                    max={2}
                    step={0.1}
                    value={profile.temperature}
                    onChange={(e) =>
                      setDraftSettings((prev) => ({
                        ...prev,
                        task_profiles: {
                          ...prev.task_profiles,
                          [taskKey]: {
                            ...profile,
                            temperature: Number(e.target.value),
                          },
                        },
                      }))
                    }
                    className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2 py-1.5 text-xs text-zinc-100"
                  />
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* 3. Budgets & Concurrency */}
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h3 className="text-sm font-semibold text-white">Ngân sách API & Tài nguyên</h3>
        <div className="mt-4 grid gap-4 md:grid-cols-4">
          <label className="block text-xs">
            <span className="text-zinc-400">Ngân sách ngày (USD)</span>
            <input
              type="number"
              min={0}
              step={0.5}
              value={draftSettings.budgets.daily_limit_usd}
              onChange={(e) =>
                setDraftSettings((prev) => ({
                  ...prev,
                  budgets: {
                    ...prev.budgets,
                    daily_limit_usd: Number(e.target.value),
                  },
                }))
              }
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
            />
          </label>

          <label className="block text-xs">
            <span className="text-zinc-400">Ngân sách / chương (USD)</span>
            <input
              type="number"
              min={0}
              step={0.25}
              value={draftSettings.budgets.chapter_limit_usd}
              onChange={(e) =>
                setDraftSettings((prev) => ({
                  ...prev,
                  budgets: {
                    ...prev.budgets,
                    chapter_limit_usd: Number(e.target.value),
                  },
                }))
              }
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
            />
          </label>

          <label className="block text-xs">
            <span className="text-zinc-400">Số request API song song</span>
            <input
              type="number"
              min={1}
              max={10}
              value={draftSettings.api_concurrency}
              onChange={(e) =>
                setDraftSettings((prev) => ({
                  ...prev,
                  api_concurrency: Math.max(1, Number(e.target.value)),
                }))
              }
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
            />
          </label>

          <label className="flex items-center gap-2 pt-5 text-xs text-zinc-300">
            <input
              type="checkbox"
              checked={draftSettings.budgets.pause_on_exceed}
              onChange={(e) =>
                setDraftSettings((prev) => ({
                  ...prev,
                  budgets: {
                    ...prev.budgets,
                    pause_on_exceed: e.target.checked,
                  },
                }))
              }
              className="h-4 w-4 accent-indigo-500"
            />
            Tạm dừng khi vượt ngân sách
          </label>
        </div>

        <div className="mt-5 flex justify-end">
          <button
            type="button"
            onClick={handleSaveSettings}
            disabled={savingSettings}
            className="inline-flex items-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-xs font-semibold text-white hover:bg-indigo-500 disabled:opacity-50"
          >
            {savingSettings ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Save className="h-3.5 w-3.5" />
            )}
            Lưu cấu hình
          </button>
        </div>
      </section>
    </div>
  );
}
