import { useEffect, useState } from "react";
import {
  CheckCircle2,
  CloudUpload,
  Globe,
  HardDrive,
  KeyRound,
  Loader2,
  Plus,
  RefreshCw,
  Save,
  ShieldCheck,
  Trash2,
  XCircle,
} from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import {
  isTauriRuntime,
  providerConfigKey,
  tauriApi,
  type AppSettings,
  type CustomProviderConfig,
  type GoogleDriveCheckResult,
  type GoogleDriveStatus,
  type LocalCleanupPreview,
  type ProviderCheckResult,
  type ProviderId,
  type TaskProfile,
} from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import { AiProfileFallbackSettings, OptionalAiProfileSettings } from "./OptionalAiProfileSettings";
import { YoutubeSettings } from "./YoutubeSettings";

const DEFAULT_CUSTOM_PROXY_URL = "https://oxy.portfolio-platform.store/api-proxy";

interface ProviderCardConfig {
  id: ProviderId;
  customProviderId?: string;
  label: string;
  keyPlaceholder: string;
  baseUrlPlaceholder: string;
  highlight?: boolean;
}

const PROVIDERS: ProviderCardConfig[] = [
  {
    id: "open_ai",
    label: "OpenAI",
    keyPlaceholder: "sk-...",
    baseUrlPlaceholder: "Mặc định: https://api.openai.com (để trống hoặc ghi đè)",
  },
  {
    id: "anthropic",
    label: "Anthropic (Claude)",
    keyPlaceholder: "sk-ant-...",
    baseUrlPlaceholder: "Mặc định: https://api.anthropic.com (để trống hoặc ghi đè)",
  },
  {
    id: "gemini",
    label: "Google Gemini",
    keyPlaceholder: "AIza...",
    baseUrlPlaceholder:
      "Mặc định: https://generativelanguage.googleapis.com (để trống hoặc ghi đè)",
  },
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
    hint: "Chọn proxy dùng khi tạo giọng qua Custom Proxy",
  },
};

const DEFAULT_SETTINGS: AppSettings = {
  workspace_root: null,
  api_concurrency: 4,
  tts_concurrency: 4,
  fallback_retries: 1,
  budgets: {
    daily_limit_usd: 5.0,
    chapter_limit_usd: 1.5,
    pause_on_exceed: true,
  },
  provider_base_urls: {
    custom: DEFAULT_CUSTOM_PROXY_URL,
  },
  custom_providers: [{ id: "custom", name: "Custom 1", base_url: DEFAULT_CUSTOM_PROXY_URL }],
  task_profiles: {
    vision_scene: { provider: "custom", model: "", temperature: 0.2 },
    translate: { provider: "custom", model: "", temperature: 0.2 },
    script: { provider: "custom", model: "", temperature: 0.6 },
    metadata: { provider: "custom", model: "", temperature: 0.4 },
    tts: { provider: "custom", model: "", temperature: 0.0 },
  },
};

export function SettingsView() {
  const settings = useAppStore((state) => state.settings);
  const setSettings = useAppStore((state) => state.setSettings);
  const keyStatuses = useAppStore((state) => state.keyStatuses);
  const setKeyStatuses = useAppStore((state) => state.setKeyStatuses);
  const providerModels = useAppStore((state) => state.providerModels);
  const setProviderModels = useAppStore((state) => state.setProviderModels);

  const [draftSettings, setDraftSettings] = useState<AppSettings>(
    settings ?? DEFAULT_SETTINGS
  );
  const [keyInputs, setKeyInputs] = useState<Record<string, string>>({});
  const [checking, setChecking] = useState<Record<string, boolean>>({});
  const [savingKeys, setSavingKeys] = useState<Record<string, boolean>>({});
  const [checkResults, setCheckResults] = useState<
    Partial<Record<string, ProviderCheckResult>>
  >({});
  const [driveStatus, setDriveStatus] = useState<GoogleDriveStatus | null>(null);
  const [driveCheck, setDriveCheck] = useState<GoogleDriveCheckResult | null>(null);
  const [checkingDrive, setCheckingDrive] = useState(false);
  const [driveClientId, setDriveClientId] = useState("");
  const [driveClientSecret, setDriveClientSecret] = useState("");
  const [driveRefreshToken, setDriveRefreshToken] = useState("");
  const [cleanupPreview, setCleanupPreview] =
    useState<LocalCleanupPreview | null>(null);
  const [includeRenderCache, setIncludeRenderCache] = useState(true);
  const [includeUnuploaded, setIncludeUnuploaded] = useState(false);
  const [scanningCleanup, setScanningCleanup] = useState(false);
  const [cleaningAllLocal, setCleaningAllLocal] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [settingsGroup, setSettingsGroup] = useState("providers");
  const providerBusy = savingSettings || Object.values(checking).some(Boolean) || Object.values(savingKeys).some(Boolean);
  const providerCards: ProviderCardConfig[] = [
    ...draftSettings.custom_providers.map((config) => ({
      id: "custom" as const,
      customProviderId: config.id,
      label: config.name,
      keyPlaceholder: "Proxy API key (sk-...)",
      baseUrlPlaceholder: "https://your-proxy.example/v1",
      highlight: true,
    })),
    ...PROVIDERS,
  ];

  useEffect(() => {
    if (!isTauriRuntime()) return;
    Promise.all([
      tauriApi.getSettings(),
      tauriApi.listApiKeyStatuses(),
      tauriApi.getGoogleDriveStatus(),
      tauriApi.previewUploadedLocalCleanup({ includeRenderCache: true }).catch(() => null),
    ])
      .then(([loadedSettings, statuses, gdrive, preview]) => {
        const merged: AppSettings = {
          ...DEFAULT_SETTINGS,
          ...loadedSettings,
          provider_base_urls: {
            custom: DEFAULT_CUSTOM_PROXY_URL,
            ...(loadedSettings.provider_base_urls ?? {}),
          },
          google_drive: {
            enabled: loadedSettings.google_drive?.enabled ?? gdrive.enabled,
            folder_id:
              loadedSettings.google_drive?.folder_id || gdrive.folder_id || "",
            auto_upload_1080p:
              loadedSettings.google_drive?.auto_upload_1080p ?? true,
            auto_upload_shorts:
              loadedSettings.google_drive?.auto_upload_shorts ??
              gdrive.auto_upload_shorts ??
              true,
            upload_srt: loadedSettings.google_drive?.upload_srt ?? true,
            delete_local_after_upload:
              loadedSettings.google_drive?.delete_local_after_upload ??
              gdrive.delete_local_after_upload ??
              false,
          },
        };
        setSettings(merged);
        setDraftSettings(merged);
        setKeyStatuses(statuses);
        setDriveStatus(gdrive);
        if (preview) setCleanupPreview(preview);
      })
      .catch((err) => setNotice(`Không tải được cài đặt: ${String(err)}`));
  }, [setKeyStatuses, setSettings]);

  const clearProviderModels = (key: string) => {
    setProviderModels(key, []);
    setCheckResults((prev) => {
      const next = { ...prev };
      delete next[key];
      return next;
    });
  };

  const setBaseUrl = (provider: ProviderId, value: string, customProviderId?: string) => {
    clearProviderModels(providerConfigKey(provider, customProviderId));
    setDraftSettings((prev) => customProviderId ? {
      ...prev,
      custom_providers: prev.custom_providers.map((config) =>
        config.id === customProviderId ? { ...config, base_url: value } : config),
    } : {
      ...prev,
      provider_base_urls: { ...prev.provider_base_urls, [provider]: value },
    });
  };

  const addCustomProvider = () => {
    const id = crypto.randomUUID();
    setDraftSettings((prev) => {
      let number = 1;
      while (prev.custom_providers.some((config) => config.name === `Custom ${number}`)) number++;
      return {
        ...prev,
        custom_providers: [...prev.custom_providers, {
          id, name: `Custom ${number}`, base_url: "",
        }],
      };
    });
    setNotice("Đã thêm Custom Proxy. Nhập tên, Base URL và API key rồi bấm Lưu.");
  };

  const removeCustomProvider = (config: CustomProviderConfig) => {
    const usedBy = Object.entries(draftSettings.task_profiles)
      .filter(([, profile]) => profile.provider === "custom" && (profile.custom_provider_id ?? "custom") === config.id)
      .map(([task]) => TASK_LABELS[task]?.title ?? task);
    if (usedBy.length) {
      setNotice(`${config.name} đang dùng cho: ${usedBy.join(", ")}. Hãy đổi proxy của các tác vụ này trước khi xóa.`);
      return;
    }
    setDraftSettings((prev) => ({ ...prev, custom_providers: prev.custom_providers.filter((p) => p.id !== config.id) }));
    const key = providerConfigKey("custom", config.id);
    clearProviderModels(key);
    setKeyInputs((prev) => { const next = { ...prev }; delete next[key]; return next; });
    setNotice(`Đã bỏ ${config.name}. Bấm Lưu cấu hình để xóa cấu hình và key đã lưu.`);
  };

  const handleSaveKey = async (provider: ProviderId, label: string, customProviderId?: string) => {
    const key = providerConfigKey(provider, customProviderId);
    const value = (keyInputs[key] ?? "").trim();
    if (!isTauriRuntime()) {
      setNotice("Chạy trong app Tauri (`pnpm tauri dev`) để lưu vào Windows Credential Manager.");
      return;
    }
    setSavingKeys((prev) => ({ ...prev, [key]: true }));
    try {
      const saved = await tauriApi.updateSettings(draftSettings);
      setSettings(saved);
      await tauriApi.saveApiKey(provider, value, customProviderId);
      const updated = await tauriApi.listApiKeyStatuses();
      setKeyStatuses(updated);
      clearProviderModels(key);
      setKeyInputs((prev) => ({ ...prev, [key]: "" }));
      setNotice(`Đã lưu cấu hình ${label}; API key được lưu trong Windows Credential Manager.`);
    } catch (err) {
      setNotice(`Lỗi lưu key: ${String(err)}`);
    } finally {
      setSavingKeys((prev) => ({ ...prev, [key]: false }));
    }
  };

  const handleClearKey = async (provider: ProviderId, label: string, customProviderId?: string) => {
    if (!isTauriRuntime()) return;
    const key = providerConfigKey(provider, customProviderId);
    setSavingKeys((prev) => ({ ...prev, [key]: true }));
    try {
      await tauriApi.saveApiKey(provider, "", customProviderId);
      setKeyStatuses(await tauriApi.listApiKeyStatuses());
      clearProviderModels(key);
      setNotice(`Đã xóa API key của ${label}.`);
    } catch (err) {
      setNotice(`Lỗi xóa key: ${String(err)}`);
    } finally {
      setSavingKeys((prev) => ({ ...prev, [key]: false }));
    }
  };

  const handleVerifyKey = async (provider: ProviderId, customProviderId?: string) => {
    if (!isTauriRuntime()) {
      setNotice("Chức năng kiểm tra key cần chạy qua Tauri Rust backend.");
      return;
    }
    const key = providerConfigKey(provider, customProviderId);
    setChecking((prev) => ({ ...prev, [key]: true }));
    try {
      // Persist any Base URL edits before testing
      await tauriApi.updateSettings(draftSettings);
      setSettings(draftSettings);
      const baseUrl = customProviderId
        ? draftSettings.custom_providers.find((config) => config.id === customProviderId)?.base_url.trim()
        : draftSettings.provider_base_urls?.[provider]?.trim();
      const res = await tauriApi.verifyProviderKey(provider, baseUrl || null, customProviderId);
      setCheckResults((prev) => ({ ...prev, [key]: res }));
      setProviderModels(key, res.ok ? res.models : []);
    } catch (err) {
      setNotice(`Lỗi kiểm tra key: ${String(err)}`);
    } finally {
      setChecking((prev) => ({ ...prev, [key]: false }));
    }
  };

  const patchDrive = (
    patch: Partial<NonNullable<AppSettings["google_drive"]>>
  ) => {
    setDraftSettings((prev) => ({
      ...prev,
      google_drive: {
        enabled: prev.google_drive?.enabled ?? true,
        folder_id: prev.google_drive?.folder_id ?? "",
        auto_upload_1080p: prev.google_drive?.auto_upload_1080p ?? true,
        auto_upload_shorts: prev.google_drive?.auto_upload_shorts ?? true,
        upload_srt: prev.google_drive?.upload_srt ?? true,
        delete_local_after_upload:
          prev.google_drive?.delete_local_after_upload ?? false,
        ...patch,
      },
    }));
  };

  const handleScanLocalCleanup = async (
    withCache = includeRenderCache,
    withUnuploaded = includeUnuploaded,
  ) => {
    if (!isTauriRuntime()) return;
    setScanningCleanup(true);
    try {
      const preview = await tauriApi.previewUploadedLocalCleanup({
        includeRenderCache: withCache,
        includeUnuploaded: withUnuploaded,
      });
      setCleanupPreview(preview);
    } catch (err) {
      setNotice(`Lỗi quét dung lượng local: ${String(err)}`);
    } finally {
      setScanningCleanup(false);
    }
  };

  const handleCleanupAllLocal = async () => {
    if (!isTauriRuntime()) return;
    setCleaningAllLocal(true);
    try {
      const preview = await tauriApi.previewUploadedLocalCleanup({
        includeRenderCache,
        includeUnuploaded,
      });
      setCleanupPreview(preview);
      const totalFiles =
        preview.video_files + preview.short_files + preview.srt_files;
      const totalMb = (preview.total_bytes / (1024 * 1024)).toFixed(1);
      if (preview.total_bytes === 0 && totalFiles === 0) {
        setNotice("Không có file local hay thư mục cache nào cần dọn.");
        return;
      }
      const ok = await confirmDialog({
        title: includeUnuploaded
          ? "Xóa toàn bộ video local (bao gồm cả video chưa upload)"
          : "Dọn dẹp file đã lên cả Google Drive & YouTube",
        message: includeUnuploaded
          ? `Xóa TOÀN BỘ ${totalFiles} file video/Short/SRT trên máy (kể cả video CHƯA đăng YouTube và CHƯA đẩy lên Google Drive)${
              includeRenderCache ? " và cache render" : ""
            } (~${totalMb} MB)?\n\nẢnh trang, bản dịch, kịch bản và giọng đọc vẫn được giữ nguyên. Các chương đang chạy hoặc chờ ghép tổng hợp sẽ được bỏ qua an toàn.`
          : `Xóa ${totalFiles} file video/Short/SRT đã xác nhận có mặt trên CẢ Google Drive lẫn YouTube${
              includeRenderCache ? " và cache render" : ""
            } (~${totalMb} MB)? Video chưa đăng YouTube, chưa đẩy Drive, đã sửa sau khi upload hoặc đang chạy sẽ được giữ lại an toàn.`,
        confirmLabel: includeUnuploaded
          ? "Xóa toàn bộ video local"
          : "Xóa để giải phóng dung lượng",
        danger: true,
      });
      if (!ok) return;
      const res = await tauriApi.cleanupUploadedLocalFiles({
        includeRenderCache,
        includeUnuploaded,
      });
      const freedMb = (res.freed_bytes / (1024 * 1024)).toFixed(1);
      const deletedFiles =
        res.deleted_videos + res.deleted_shorts + res.deleted_srts;
      setNotice(
        `Đã xóa ${deletedFiles} file local & ${res.deleted_cache_dirs} thư mục cache (giải phóng ${freedMb} MB).`
      );
      const refreshed = await tauriApi
        .previewUploadedLocalCleanup({ includeRenderCache, includeUnuploaded })
        .catch(() => null);
      if (refreshed) setCleanupPreview(refreshed);
    } catch (err) {
      setNotice(`Lỗi dọn dẹp local: ${String(err)}`);
    } finally {
      setCleaningAllLocal(false);
    }
  };

  const handleSaveDriveSecrets = async () => {
    if (!isTauriRuntime()) return;
    try {
      await tauriApi.updateSettings(draftSettings);
      const st = await tauriApi.saveGoogleDriveCredentials({
        clientId: driveClientId.trim() || null,
        clientSecret: driveClientSecret.trim() || null,
        refreshToken: driveRefreshToken.trim() || null,
      });
      setDriveStatus(st);
      setDriveClientId("");
      setDriveClientSecret("");
      setDriveRefreshToken("");
      setNotice("Đã lưu thông tin Google Drive vào Windows Credential Manager.");
    } catch (err) {
      setNotice(`Lỗi lưu Google Drive: ${String(err)}`);
    }
  };

  const handleTestDrive = async () => {
    if (!isTauriRuntime()) return;
    setCheckingDrive(true);
    try {
      await tauriApi.updateSettings(draftSettings);
      const res = await tauriApi.testGoogleDriveConnection();
      setDriveCheck(res);
      const st = await tauriApi.getGoogleDriveStatus();
      setDriveStatus(st);
    } catch (err) {
      setNotice(`Lỗi kiểm tra Google Drive: ${String(err)}`);
    } finally {
      setCheckingDrive(false);
    }
  };

  const handleSaveSettings = async () => {
    const normalized = {
      ...draftSettings,
      api_concurrency: draftSettings.api_concurrency || 4,
      tts_concurrency: draftSettings.tts_concurrency ?? 4,
      fallback_retries: draftSettings.fallback_retries ?? 1,
    };
    if (![normalized.api_concurrency, normalized.tts_concurrency].every((value) => Number.isInteger(value) && value >= 1 && value <= 64)
      || !Number.isInteger(normalized.fallback_retries) || normalized.fallback_retries < 0 || normalized.fallback_retries > 10) {
      setNotice("Số slot phải là số nguyên từ 1 đến 64; số retry trước fallback phải từ 0 đến 10.");
      return;
    }
    if (Object.values(normalized.task_profiles).some((profile) => profile.fallback_retries != null
      && (!Number.isInteger(profile.fallback_retries) || profile.fallback_retries < 0 || profile.fallback_retries > 10))) {
      setNotice("Số retry riêng của tác vụ phải là số nguyên từ 0 đến 10, hoặc để trống để dùng cài đặt chung.");
      return;
    }
    const incompleteFallback = Object.entries(normalized.task_profiles).find(([key, profile]) => key.endsWith("_fallback") && !profile.model.trim());
    if (incompleteFallback) {
      setNotice(`Chưa chọn model cho ${incompleteFallback[0]}. Hãy chọn model dự phòng hoặc tắt cấu hình đó trước khi lưu.`);
      return;
    }
    if (!isTauriRuntime()) {
      setSettings(normalized);
      setDraftSettings(normalized);
      setNotice("Đã cập nhật cấu hình tạm trên browser preview.");
      return;
    }
    setSavingSettings(true);
    try {
      const saved = await tauriApi.updateSettings(normalized);
      setSettings(saved);
      setDraftSettings(saved);
      setKeyStatuses(await tauriApi.listApiKeyStatuses());
      setNotice("Đã lưu cấu hình. Giới hạn AI/API và TTS đã áp dụng; tác vụ đang chạy được hoàn tất trước khi giảm số slot.");
    } catch (err) {
      setNotice(`Lỗi lưu cấu hình: ${String(err)}`);
    } finally {
      setSavingSettings(false);
    }
  };

  const applyCustomProxyToAllTasks = (config: CustomProviderConfig) => {
    setDraftSettings((prev) => {
      const nextProfiles = { ...prev.task_profiles };
      const taskKeys = [
        ...Object.keys(TASK_LABELS),
        ...["vision_scene_fallback", "script_fallback", "story_memory", "story_memory_fallback", "continuity_review"].filter((key) => nextProfiles[key]),
      ];
      for (const k of taskKeys) {
        nextProfiles[k] = {
          ...(nextProfiles[k] ?? { provider: "custom", model: "", temperature: 0.3 }),
          provider: "custom",
          custom_provider_id: config.id,
          model: (nextProfiles[k]?.provider === "custom" && (nextProfiles[k]?.custom_provider_id ?? "custom") === config.id)
            ? nextProfiles[k].model : "",
        };
      }
      return {
        ...prev,
        task_profiles: nextProfiles,
      };
    });
    setNotice(`Đã chọn ${config.name} cho mọi tác vụ. Hãy chọn model rồi bấm Lưu cấu hình.`);
  };

  const setOptionalTaskProfile = (taskKey: string, profile: TaskProfile | undefined) => {
    setDraftSettings((prev) => {
      const taskProfiles = { ...prev.task_profiles };
      if (profile) taskProfiles[taskKey] = profile;
      else delete taskProfiles[taskKey];
      return { ...prev, task_profiles: taskProfiles };
    });
  };

  const optionalProfileProps = {
    defaultFallbackRetries: draftSettings.fallback_retries ?? 1,
    providers: providerCards.map((provider) => ({
      value: providerConfigKey(provider.id, provider.customProviderId),
      label: provider.label,
    })),
    providerModels,
    busy: providerBusy,
    checking,
    checkResults,
    configuredProviderKeys: keyStatuses
      .filter((status) => status.configured)
      .map((status) => providerConfigKey(status.provider, status.custom_provider_id)),
    onProfileChange: setOptionalTaskProfile,
    onTestProvider: (profile: TaskProfile) => {
      void handleVerifyKey(profile.provider, profile.custom_provider_id ?? undefined);
    },
  };

  return (
    <div className="settings-page min-w-0 space-y-6 pb-8">
      <nav aria-label="Nhóm cài đặt" className="sticky top-0 z-10 flex flex-wrap items-center gap-2 rounded-xl border border-zinc-800 bg-zinc-950 p-3">
        {[
          ["providers", "API & Provider"], ["tasks", "Tác vụ AI"],
          ["execution", "Slot & Retry"], ["storage", "Drive & Dọn dẹp"], ["youtube", "YouTube"],
        ].map(([value, label]) => <button key={value} type="button" aria-pressed={settingsGroup === value}
          onClick={(event) => {
            setSettingsGroup(value);
            event.currentTarget.closest("[data-workspace-scroll]")?.scrollTo({ top: 0 });
          }}
          className={`rounded-md px-3 py-2 text-xs ${settingsGroup === value ? "bg-indigo-600 text-white" : "bg-zinc-900 text-zinc-300 hover:bg-zinc-800"}`}>{label}</button>)}
        <button type="button" onClick={handleSaveSettings} disabled={providerBusy}
          className="ml-auto rounded-md bg-indigo-600 px-3 py-2 text-xs font-medium text-white disabled:opacity-50">
          {savingSettings ? "Đang lưu…" : "Lưu cấu hình"}
        </button>
      </nav>
      {notice && (
        <div className="rounded-lg border border-indigo-500/30 bg-indigo-500/10 px-4 py-2.5 text-sm text-indigo-200">
          {notice}
        </div>
      )}

      {/* 1. API Keys & Custom Proxy Base URLs */}
      <section hidden={settingsGroup !== "providers"} className="rounded-xl border border-zinc-800 bg-zinc-900 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <ShieldCheck className="h-4 w-4 text-emerald-400" />
            <h3 className="text-sm font-semibold text-white">
              API Keys &amp; Custom Proxy Endpoint (Windows Credential Manager)
            </h3>
          </div>
          <button
            type="button"
            onClick={addCustomProvider}
            disabled={providerBusy}
            className="inline-flex items-center gap-1.5 rounded-md border border-indigo-500/40 bg-indigo-500/15 px-3 py-1 text-xs font-medium text-indigo-200 hover:bg-indigo-500/25"
          >
            <Plus className="h-3.5 w-3.5" />
            Thêm Custom Proxy
          </button>
        </div>
        <p className="mt-1 text-xs text-zinc-400">
          Thêm nhiều Custom Proxy chuẩn OpenAI, mỗi cấu hình có tên, Base URL, key và danh sách model riêng. API key được lưu trong Windows Credential Manager.
        </p>

        <div className="mt-4 grid gap-4 md:grid-cols-2">
          {providerCards.map(({ id, customProviderId, label, keyPlaceholder, baseUrlPlaceholder, highlight }) => {
            const key = providerConfigKey(id, customProviderId);
            const config = draftSettings.custom_providers.find((p) => p.id === customProviderId);
            const st = keyStatuses.find((k) => providerConfigKey(k.provider, k.custom_provider_id) === key);
            const check = checkResults[key];
            const isChecking = Boolean(checking[key]);
            const baseVal = config?.base_url ?? draftSettings.provider_base_urls?.[id] ?? "";
            return (
              <div
                key={key}
                data-provider-key={key}
                className={`flex flex-col justify-between rounded-lg border p-4 ${
                  highlight
                    ? "border-indigo-500/40 bg-indigo-950/20"
                    : "border-zinc-800 bg-zinc-950/60"
                }`}
              >
                <div>
                  <div className="flex items-center justify-between gap-3">
                    {config ? (
                      <input
                        aria-label={`Tên cấu hình ${label}`}
                        value={config.name}
                        disabled={providerBusy}
                        onChange={(e) => setDraftSettings((prev) => ({
                          ...prev,
                          custom_providers: prev.custom_providers.map((p) => p.id === config.id ? { ...p, name: e.target.value } : p),
                        }))}
                        placeholder="Tên Custom Proxy"
                        className="min-w-0 flex-1 rounded-md border border-indigo-500/20 bg-zinc-900 px-2.5 py-1.5 text-sm font-medium text-zinc-100 focus:border-indigo-500 focus:outline-none"
                      />
                    ) : <span className="text-sm font-medium text-zinc-100">{label}</span>}
                    {st?.configured ? (
                      <span className="shrink-0 rounded bg-emerald-500/15 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
                        ••••{st.last4}
                      </span>
                    ) : (
                      <span className="shrink-0 rounded bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-400">
                        Chưa cấu hình
                      </span>
                    )}
                  </div>

                  <div className="mt-2.5">
                    <label htmlFor={`base-url-${key}`} className="block text-[11px] text-zinc-400">Base URL</label>
                    <input
                      id={`base-url-${key}`}
                      value={baseVal}
                      disabled={providerBusy}
                      onChange={(e) => setBaseUrl(id, e.target.value, customProviderId)}
                      placeholder={baseUrlPlaceholder}
                      className="mt-1 w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 font-mono text-xs text-zinc-100 placeholder-zinc-500 focus:border-indigo-500 focus:outline-none"
                    />
                  </div>

                  <div className="mt-2.5 flex gap-2">
                    <input
                      type="password"
                      aria-label={`API key ${label}`}
                      name={`api-key-${key}`}
                      autoComplete="new-password"
                      value={keyInputs[key] ?? ""}
                      disabled={providerBusy}
                      onChange={(e) =>
                        setKeyInputs((prev) => ({ ...prev, [key]: e.target.value }))
                      }
                      placeholder={keyPlaceholder}
                      className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100 placeholder-zinc-500 focus:border-indigo-500 focus:outline-none"
                    />
                    <button
                      type="button"
                      onClick={() => handleSaveKey(id, label, customProviderId)}
                      disabled={providerBusy || !(keyInputs[key] ?? "").trim()}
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
                      onClick={() => handleVerifyKey(id, customProviderId)}
                      disabled={providerBusy || !st?.configured}
                      className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
                    >
                      {isChecking ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : null}
                      Kiểm tra key &amp; tải model
                    </button>
                    {st?.configured && (
                      <button
                        type="button"
                        onClick={() => handleClearKey(id, label, customProviderId)}
                        disabled={providerBusy}
                        title={`Xóa key ${label}`}
                        aria-label={`Xóa key ${label}`}
                        className="rounded-md border border-zinc-800 p-1.5 text-zinc-400 hover:border-red-500/40 hover:text-red-300"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>

                  {config && (
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <button
                        type="button"
                        onClick={() => applyCustomProxyToAllTasks(config)}
                        disabled={providerBusy}
                        className="inline-flex items-center gap-1.5 text-[11px] text-indigo-300 hover:text-indigo-200 disabled:opacity-40"
                      >
                        <Globe className="h-3.5 w-3.5" />
                        Dùng cho mọi tác vụ
                      </button>
                      <button
                        type="button"
                        onClick={() => removeCustomProvider(config)}
                        disabled={providerBusy}
                        aria-label={`Xóa cấu hình ${label}`}
                        className="inline-flex items-center gap-1 text-[11px] text-zinc-500 hover:text-red-300 disabled:opacity-40"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        Xóa cấu hình
                      </button>
                    </div>
                  )}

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
                      <span className="break-all">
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
      <section hidden={settingsGroup !== "tasks"} className="rounded-xl border border-zinc-800 bg-zinc-900 p-5">
        <h3 className="text-sm font-semibold text-white">Profile AI theo tác vụ</h3>
        <p className="mt-1 text-xs text-zinc-400">
          Chọn provider, model (tự điền gợi ý sau khi bấm &quot;Kiểm tra key &amp; tải model&quot;) và temperature riêng cho từng bước.
        </p>

        <div className="mt-4 space-y-3">
          {Object.entries(TASK_LABELS).map(([taskKey, meta]) => {
            const profile = draftSettings.task_profiles[taskKey] ?? {
              provider: "custom" as ProviderId,
              model: "",
              temperature: 0.3,
            };
            const profileKey = providerConfigKey(profile.provider, profile.custom_provider_id);
            const availableModels = providerModels[profileKey] ?? [];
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
                    aria-label={`Provider ${meta.title}`}
                    value={profileKey}
                    disabled={providerBusy}
                    onChange={(e) =>
                      setDraftSettings((prev) => ({
                        ...prev,
                        task_profiles: {
                          ...prev.task_profiles,
                          [taskKey]: {
                            ...profile,
                            provider: e.target.value.startsWith("custom:") ? "custom" : e.target.value as ProviderId,
                            custom_provider_id: e.target.value.startsWith("custom:") ? e.target.value.slice(7) : null,
                            model: "",
                          },
                        },
                      }))
                    }
                    className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-100"
                  >
                    {providerCards.map((p) => (
                      <option key={providerConfigKey(p.id, p.customProviderId)} value={providerConfigKey(p.id, p.customProviderId)}>
                        {p.label}
                      </option>
                    ))}
                  </select>
                </div>

                <div className="md:col-span-3">
                  <input
                    list={listId}
                    aria-label={`Model ${meta.title}`}
                    disabled={providerBusy}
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
                    placeholder="Tên model (vd: gemini-2.5-flash, gpt-4o)"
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
                {taskKey === "vision_scene" && (
                  <div className="min-w-0 md:col-span-12">
                    <AiProfileFallbackSettings
                      {...optionalProfileProps}
                      taskKey="vision_scene"
                      title="Hiểu ảnh & đọc thoại"
                      description="Tự động chuyển sang dự phòng ngay khi model chính lặp lại cùng lỗi API/kết nối đến ngưỡng retry đã cấu hình. Kết quả sai định dạng hoặc chất lượng sau lượt sửa cũng được thử bằng dự phòng; kết quả rỗng sẽ được tách nhỏ để khôi phục. Model dự phòng cần hỗ trợ Vision."
                      primaryProfile={profile}
                      fallbackProfile={draftSettings.task_profiles.vision_scene_fallback}
                    />
                  </div>
                )}
                {taskKey === "script" && (
                  <div className="min-w-0 md:col-span-12">
                    <AiProfileFallbackSettings
                      {...optionalProfileProps}
                      taskKey="script"
                      title="Viết kịch bản thuyết minh"
                      description="Tự động chuyển sang dự phòng ngay khi model chính lặp lại cùng lỗi API/kết nối đến ngưỡng retry đã cấu hình, hoặc trả kết quả rỗng, sai định dạng, không đạt chất lượng sau lượt sửa. Nếu vẫn lỗi đầu ra sẽ tiếp tục tách nhỏ lô."
                      primaryProfile={profile}
                      fallbackProfile={draftSettings.task_profiles.script_fallback}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </section>

      <div hidden={settingsGroup !== "tasks"} className="space-y-3" aria-label="Profile bộ nhớ và đối chiếu truyện">
        <OptionalAiProfileSettings
          {...optionalProfileProps}
          taskKey="story_memory"
          title="Bộ nhớ truyện (Story Memory)"
          description="Provider và model dùng để xây dựng, cập nhật bộ nhớ truyện. Có thể chọn cấu hình riêng cho bước này."
          inheritedLabel="Dịch thoại (translate)"
          inheritedProfile={{
            ...(draftSettings.task_profiles.translate ?? DEFAULT_SETTINGS.task_profiles.translate),
            temperature: 0.1,
          }}
          profile={draftSettings.task_profiles.story_memory}
          allowFallback
          fallbackProfile={draftSettings.task_profiles.story_memory_fallback}
        />
        <OptionalAiProfileSettings
          {...optionalProfileProps}
          taskKey="continuity_review"
          title="Đối chiếu nhân vật & mạch truyện"
          description="Cần model hỗ trợ Vision để đọc ảnh đối chiếu nhân vật và kiểm tra mạch truyện."
          inheritedLabel="Viết kịch bản (script)"
          inheritedProfile={{
            ...(draftSettings.task_profiles.script ?? DEFAULT_SETTINGS.task_profiles.script),
            temperature: 0.1,
          }}
          profile={draftSettings.task_profiles.continuity_review}
        />
      </div>

      {/* 4. Google Drive Storage */}
      <section hidden={settingsGroup !== "storage"} className="rounded-xl border border-zinc-800 bg-zinc-900 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <CloudUpload className="h-4 w-4 text-emerald-400" />
            <h3 className="text-sm font-semibold text-white">
              Lưu trữ Google Drive (Đẩy thẳng video sau khi render)
            </h3>
          </div>
          {driveStatus?.configured ? (
            <span className="rounded bg-emerald-500/15 px-2 py-0.5 font-mono text-[11px] text-emerald-300">
              Đã cấu hình ({driveStatus.source === "dotenv" ? "từ .env" : "Credential Manager"} · ••••
              {driveStatus.refresh_token_last4})
            </span>
          ) : (
            <span className="rounded bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-400">
              Chưa cấu hình
            </span>
          )}
        </div>

        <div className="mt-4 grid gap-3 md:grid-cols-2">
          <label className="block text-xs">
            <span className="text-zinc-400">Google Drive Folder ID (thư mục gốc)</span>
            <input
              value={draftSettings.google_drive?.folder_id ?? ""}
              onChange={(e) => patchDrive({ folder_id: e.target.value })}
              placeholder="1yfIV_0A5AIkePVgFiyAj3f6r3xF-ybVI"
              className="mt-1 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 font-mono text-xs text-zinc-100"
            />
            <span className="mt-1 block text-[11px] text-zinc-500">
              Tự chia thư mục:{" "}
              <code className="text-zinc-300">video/&lt;Bộ truyện&gt;/Chương &lt;số&gt;/</code> và{" "}
              <code className="text-zinc-300">shorts/&lt;Bộ truyện&gt;/Chương &lt;số&gt;/</code>
            </span>
          </label>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-2 pt-4 text-xs text-zinc-300">
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draftSettings.google_drive?.enabled ?? true}
                onChange={(e) => patchDrive({ enabled: e.target.checked })}
                className="h-4 w-4 accent-emerald-500"
              />
              Bật Google Drive
            </label>
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draftSettings.google_drive?.auto_upload_1080p ?? true}
                onChange={(e) =>
                  patchDrive({ auto_upload_1080p: e.target.checked })
                }
                className="h-4 w-4 accent-emerald-500"
              />
              Tự đẩy sau khi Render 1080p
            </label>
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draftSettings.google_drive?.auto_upload_shorts ?? true}
                onChange={(e) =>
                  patchDrive({ auto_upload_shorts: e.target.checked })
                }
                className="h-4 w-4 accent-emerald-500"
              />
              Tự đẩy Video Short lên Drive
            </label>
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draftSettings.google_drive?.upload_srt ?? true}
                onChange={(e) => patchDrive({ upload_srt: e.target.checked })}
                className="h-4 w-4 accent-emerald-500"
              />
              Đẩy kèm .srt
            </label>
            <label className="flex items-center gap-2 text-amber-200">
              <input
                type="checkbox"
                checked={
                  draftSettings.google_drive?.delete_local_after_upload ?? false
                }
                onChange={(e) =>
                  patchDrive({ delete_local_after_upload: e.target.checked })
                }
                className="h-4 w-4 accent-amber-500"
              />
              Tự xóa file local sau khi đẩy lên Drive
            </label>
          </div>
        </div>

        <div className="mt-3 grid gap-2 md:grid-cols-3">
          <input
            type="password"
            value={driveClientId}
            onChange={(e) => setDriveClientId(e.target.value)}
            placeholder="Client ID mới (tùy chọn)"
            className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
          />
          <input
            type="password"
            value={driveClientSecret}
            onChange={(e) => setDriveClientSecret(e.target.value)}
            placeholder="Client Secret mới (tùy chọn)"
            className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
          />
          <input
            type="password"
            value={driveRefreshToken}
            onChange={(e) => setDriveRefreshToken(e.target.value)}
            placeholder="Refresh Token mới (tùy chọn)"
            className="rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
          />
        </div>

        <div className="mt-3 flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={handleTestDrive}
            disabled={checkingDrive}
            className="inline-flex items-center gap-1.5 rounded-md border border-emerald-500/40 bg-emerald-500/15 px-3 py-1.5 text-xs font-medium text-emerald-200 hover:bg-emerald-500/25 disabled:opacity-40"
          >
            {checkingDrive ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}
            Kiểm tra kết nối Google Drive
          </button>
          {(driveClientId || driveClientSecret || driveRefreshToken) && (
            <button
              type="button"
              onClick={handleSaveDriveSecrets}
              className="inline-flex items-center gap-1.5 rounded-md bg-indigo-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-indigo-500"
            >
              <KeyRound className="h-3.5 w-3.5" />
              Lưu token vào Credential Manager
            </button>
          )}
        </div>

        {driveCheck && (
          <div
            className={`mt-3 flex items-start gap-2 rounded-md p-2.5 text-xs ${
              driveCheck.ok
                ? "bg-emerald-500/10 text-emerald-300"
                : "bg-red-500/10 text-red-300"
            }`}
          >
            {driveCheck.ok ? (
              <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />
            ) : (
              <XCircle className="mt-0.5 h-4 w-4 shrink-0" />
            )}
            <div className="break-all">
              {driveCheck.ok ? (
                <>
                  Kết nối thành công! Tài khoản:{" "}
                  <strong>{driveCheck.account_email ?? "Google Drive"}</strong>
                  {driveCheck.folder_name && (
                    <>
                      {" "}
                      · Thư mục đích: <strong>{driveCheck.folder_name}</strong>
                    </>
                  )}
                </>
              ) : (
                driveCheck.error ?? "Kết nối thất bại"
              )}
            </div>
          </div>
        )}

        <div className="mt-4 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3.5 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2 font-semibold text-zinc-200">
              <HardDrive className="h-4 w-4 text-amber-400" />
              Dọn dẹp file video local
            </div>
            <div className="flex flex-wrap items-center gap-4">
              <label className="flex items-center gap-2 text-zinc-300">
                <input
                  type="checkbox"
                  checked={includeRenderCache}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setIncludeRenderCache(checked);
                    handleScanLocalCleanup(checked, includeUnuploaded);
                  }}
                  className="h-3.5 w-3.5 accent-amber-500"
                />
                Bao gồm cache render tạm (segments, clips)
              </label>
              <label className="flex items-center gap-2 text-rose-300">
                <input
                  type="checkbox"
                  checked={includeUnuploaded}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setIncludeUnuploaded(checked);
                    handleScanLocalCleanup(includeRenderCache, checked);
                  }}
                  className="h-3.5 w-3.5 accent-rose-500"
                />
                Bao gồm cả video chưa đăng YouTube & chưa đẩy Drive
              </label>
            </div>
          </div>

          <div className="mt-2 flex flex-wrap items-center justify-between gap-3">
            <div className="text-zinc-400">
              {cleanupPreview ? (
                <>
                  Sẵn sàng xóa:{" "}
                  <strong className="text-zinc-100">
                    {cleanupPreview.video_files} video,{" "}
                    {cleanupPreview.short_files} short,{" "}
                    {cleanupPreview.srt_files} srt
                  </strong>{" "}
                  (
                  {(cleanupPreview.total_bytes / (1024 * 1024)).toFixed(1)} MB)
                  {cleanupPreview.cache_bytes > 0 && (
                    <>
                      {" "}
                      · cache render:{" "}
                      <strong className="text-zinc-100">
                        {(cleanupPreview.cache_bytes / (1024 * 1024)).toFixed(1)} MB
                      </strong>
                    </>
                  )}
                  {cleanupPreview.skipped_busy_or_changed > 0 && (
                    <span className="ml-2 text-amber-300">
                      · Giữ an toàn: {cleanupPreview.skipped_busy_or_changed} mục
                      (chưa đăng YouTube / đang chạy / chờ ghép tập)
                    </span>
                  )}
                </>
              ) : (
                "Bấm Quét dung lượng để kiểm tra các file đã đồng bộ lên cả Drive & YouTube."
              )}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={scanningCleanup || cleaningAllLocal}
                onClick={() => handleScanLocalCleanup()}
                className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-40"
              >
                {scanningCleanup ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="h-3.5 w-3.5" />
                )}
                Quét dung lượng
              </button>
              <button
                type="button"
                disabled={
                  cleaningAllLocal ||
                  scanningCleanup ||
                  (cleanupPreview?.total_bytes ?? 0) === 0
                }
                onClick={handleCleanupAllLocal}
                className={`inline-flex items-center gap-1.5 rounded-md border px-3 py-1 text-xs font-medium disabled:opacity-40 ${
                  includeUnuploaded
                    ? "border-rose-500/50 bg-rose-500/15 text-rose-200 hover:bg-rose-500/25"
                    : "border-amber-500/40 bg-amber-500/15 text-amber-200 hover:bg-amber-500/25"
                }`}
              >
                {cleaningAllLocal ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Trash2 className="h-3.5 w-3.5" />
                )}
                {includeUnuploaded
                  ? "Xóa toàn bộ video local (kể cả chưa upload)"
                  : "Dọn dẹp file đã lên Drive & YouTube"}
              </button>
            </div>
          </div>
        </div>
      </section>

      <div hidden={settingsGroup !== "youtube"}><YoutubeSettings /></div>

      {/* 3. Budgets & Concurrency */}
      <section hidden={settingsGroup !== "execution"} className="rounded-xl border border-zinc-800 bg-zinc-900 p-5">
        <h3 className="text-sm font-semibold text-white">Ngân sách API &amp; Tài nguyên</h3>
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
            <span className="text-zinc-400">Số tác vụ AI/API đồng thời</span>
            <input
              type="number"
              min={1}
              max={64}
              step={1}
              placeholder="Mặc định: 4"
              value={draftSettings.api_concurrency || ""}
              onChange={(e) =>
                setDraftSettings((prev) => ({
                  ...prev,
                  api_concurrency: e.target.value === "" ? 0 : Number(e.target.value),
                }))
              }
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100"
            />
          </label>

          <label className="block text-xs">
            <span className="text-zinc-400">Số tác vụ TTS đồng thời (pool riêng)</span>
            <input type="number" min={1} max={64} step={1} placeholder="Mặc định: 4"
              value={draftSettings.tts_concurrency ?? ""}
              onChange={(e) => setDraftSettings((prev) => ({ ...prev, tts_concurrency: e.target.value === "" ? null : Number(e.target.value) }))}
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100" />
            <p className="mt-1 text-zinc-400">Áp dụng cho tổng TTS của các chương trong app. VieNeu dùng chung một worker và một model, gom chunk cùng giọng thành lô tối đa 4. Edge dùng các slot độc lập.</p>
          </label>

          <label className="block text-xs">
            <span className="text-zinc-400">Số lần thử lại trước khi chuyển fallback</span>
            <input type="number" min={0} max={10} step={1} placeholder="Mặc định: 1"
              value={draftSettings.fallback_retries ?? ""}
              onChange={(e) => setDraftSettings((prev) => ({ ...prev, fallback_retries: e.target.value === "" ? null : Number(e.target.value) }))}
              className="mt-1.5 w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100" />
            <p className="mt-1 text-zinc-400">Mặc định 1 lượt thử lại: cùng lỗi 2 lần liên tiếp thì chuyển model dự phòng. Giá trị 0 chuyển ngay sau lỗi đầu tiên. Chỉ áp dụng khi đã cấu hình fallback; không tự chọn model.</p>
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
            disabled={providerBusy}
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
