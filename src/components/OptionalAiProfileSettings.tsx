import { CheckCircle2, Loader2, RefreshCw, XCircle } from "lucide-react";
import {
  providerConfigKey,
  type ProviderCheckResult,
  type ProviderId,
  type TaskProfile,
} from "../lib/tauriApi";

interface ProviderOption {
  value: string;
  label: string;
}

interface ProfileEditorProps {
  id: string;
  title: string;
  profile: TaskProfile;
  providers: ProviderOption[];
  providerModels: Partial<Record<string, string[]>>;
  disabled: boolean;
  busy: boolean;
  checking: Record<string, boolean>;
  checkResults: Partial<Record<string, ProviderCheckResult>>;
  configuredProviderKeys: string[];
  onChange: (profile: TaskProfile) => void;
  onTestProvider: (profile: TaskProfile) => void;
}

interface OptionalAiProfileSettingsProps {
  taskKey: string;
  title: string;
  description: string;
  inheritedLabel: string;
  inheritedProfile: TaskProfile;
  profile?: TaskProfile;
  allowFallback?: boolean;
  defaultFallbackRetries?: number;
  fallbackProfile?: TaskProfile;
  providers: ProviderOption[];
  providerModels: Partial<Record<string, string[]>>;
  busy: boolean;
  checking: Record<string, boolean>;
  checkResults: Partial<Record<string, ProviderCheckResult>>;
  configuredProviderKeys: string[];
  onProfileChange: (taskKey: string, profile: TaskProfile | undefined) => void;
  onTestProvider: (profile: TaskProfile) => void;
}

interface AiProfileFallbackSettingsProps extends Omit<ProfileEditorProps, "id" | "profile" | "disabled" | "onChange"> {
  taskKey: string;
  description: string;
  primaryProfile: TaskProfile;
  defaultFallbackRetries?: number;
  fallbackProfile?: TaskProfile;
  onProfileChange: OptionalAiProfileSettingsProps["onProfileChange"];
}

const DEFAULT_MAX_OUTPUT_TOKENS = 32768;

function enableProfile(source: TaskProfile): TaskProfile {
  return {
    ...source,
    max_output_tokens: source.max_output_tokens ?? DEFAULT_MAX_OUTPUT_TOKENS,
    timeout_secs: source.timeout_secs ?? null,
  };
}

function parseOptionalLimit(value: string, maximum: number): number | null {
  if (!value.trim()) return null;
  const parsed = Number(value);
  return Number.isFinite(parsed)
    ? Math.min(maximum, Math.max(1, Math.trunc(parsed)))
    : null;
}

function ProfileLimits({
  id,
  profile,
  disabled,
  onChange,
}: Pick<ProfileEditorProps, "id" | "profile" | "disabled" | "onChange">) {
  return (
    <fieldset disabled={disabled} className="grid min-w-0 gap-3 md:grid-cols-2">
      <legend className="sr-only">Giới hạn yêu cầu AI</legend>
      <label htmlFor={`${id}-max-output-tokens`} className="space-y-1.5 text-xs text-zinc-300">
        <span className="block">Số token đầu ra tối đa</span>
        <input
          id={`${id}-max-output-tokens`}
          type="number"
          min={1}
          max={1048576}
          step={1}
          value={profile.max_output_tokens ?? ""}
          placeholder={String(DEFAULT_MAX_OUTPUT_TOKENS)}
          aria-describedby={`${id}-tokens-hint`}
          onChange={(e) => onChange({ ...profile, max_output_tokens: parseOptionalLimit(e.target.value, 1048576) })}
          className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 placeholder-zinc-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:opacity-60"
        />
        <span id={`${id}-tokens-hint`} className="block text-[11px] text-zinc-400">
          Để trống dùng 32768 token. Từ 1 đến 1048576, tùy giới hạn model.
        </span>
      </label>
      <label htmlFor={`${id}-timeout`} className="space-y-1.5 text-xs text-zinc-300">
        <span className="block">Thời gian chờ (giây)</span>
        <input
          id={`${id}-timeout`}
          type="number"
          min={1}
          max={86400}
          step={1}
          value={profile.timeout_secs ?? ""}
          placeholder="Không giới hạn"
          aria-describedby={`${id}-timeout-hint`}
          onChange={(e) => onChange({ ...profile, timeout_secs: parseOptionalLimit(e.target.value, 86400) })}
          className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 placeholder-zinc-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:opacity-60"
        />
        <span id={`${id}-timeout-hint`} className="block text-[11px] text-zinc-400">
          Để trống để ứng dụng chờ đến khi provider trả lời. Từ 1 đến 86400 giây.
        </span>
      </label>
    </fieldset>
  );
}

function ProfileEditor({
  id,
  title,
  profile,
  providers,
  providerModels,
  disabled,
  busy,
  checking,
  checkResults,
  configuredProviderKeys,
  onChange,
  onTestProvider,
}: ProfileEditorProps) {
  const profileKey = providerConfigKey(profile.provider, profile.custom_provider_id);
  const result = checkResults[profileKey];
  const isChecking = Boolean(checking[profileKey]);
  const configured = configuredProviderKeys.includes(profileKey);

  return (
    <div className="space-y-3">
      <fieldset disabled={disabled} className="grid min-w-0 gap-3 md:grid-cols-12">
        <legend className="sr-only">{title}</legend>
        <label htmlFor={`${id}-provider`} className="space-y-1.5 text-xs text-zinc-300 md:col-span-4">
          <span className="block">Provider</span>
          <select
            id={`${id}-provider`}
            value={profileKey}
            onChange={(e) => onChange({
              ...profile,
              provider: e.target.value.startsWith("custom:") ? "custom" : e.target.value as ProviderId,
              custom_provider_id: e.target.value.startsWith("custom:") ? e.target.value.slice(7) : null,
              model: "",
            })}
            className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:opacity-60"
          >
            {!providers.some((provider) => provider.value === profileKey) && (
              <option value={profileKey}>Provider chưa có cấu hình</option>
            )}
            {providers.map((provider) => (
              <option key={provider.value} value={provider.value}>{provider.label}</option>
            ))}
          </select>
        </label>
        <label htmlFor={`${id}-model`} className="space-y-1.5 text-xs text-zinc-300 md:col-span-6">
          <span className="block">Model</span>
          <input
            id={`${id}-model`}
            list={`${id}-models`}
            value={profile.model}
            onChange={(e) => onChange({ ...profile, model: e.target.value })}
            placeholder="Nhập tên model hoặc chọn gợi ý"
            className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 placeholder-zinc-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:opacity-60"
          />
          <datalist id={`${id}-models`}>
            {(providerModels[profileKey] ?? []).map((model) => <option key={model} value={model} />)}
          </datalist>
        </label>
        <label htmlFor={`${id}-temperature`} className="space-y-1.5 text-xs text-zinc-300 md:col-span-2">
          <span className="block">Temperature</span>
          <input
            id={`${id}-temperature`}
            type="number"
            min={0}
            max={2}
            step={0.1}
            value={profile.temperature}
            onChange={(e) => onChange({ ...profile, temperature: Math.min(2, Math.max(0, Number(e.target.value))) })}
            className="w-full rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-2 text-xs text-zinc-100 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:opacity-60"
          />
        </label>
      </fieldset>
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={busy || !configured}
          onClick={() => onTestProvider(profile)}
          aria-label={`Kiểm tra key và tải model cho ${title}`}
          className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 px-3 py-2 text-xs text-zinc-200 transition-colors hover:bg-zinc-800 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400 disabled:cursor-not-allowed disabled:opacity-50 motion-reduce:transition-none"
        >
          {isChecking ? <Loader2 size={13} className="animate-spin motion-reduce:animate-none" aria-hidden="true" /> : <RefreshCw size={13} aria-hidden="true" />}
          {isChecking ? "Đang kiểm tra…" : "Kiểm tra key & tải model"}
        </button>
        <span className="text-[11px] text-zinc-400">
          {configured ? "Kiểm tra kết nối provider; model dùng cho tác vụ do bạn chọn ở trên." : "Lưu API key của provider ở phía trên để kiểm tra."}
        </span>
      </div>
      {result && (
        <div role="status" className={`flex items-start gap-1.5 break-words text-xs ${result.ok ? "text-emerald-300" : "text-red-300"}`}>
          {result.ok ? <CheckCircle2 size={14} className="mt-0.5 shrink-0" aria-hidden="true" /> : <XCircle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />}
          <span>{result.ok ? `Kết nối thành công · ${result.models.length} model · ${result.latency_ms} ms` : result.error || "Không thể kết nối provider."}</span>
        </div>
      )}
    </div>
  );
}

export function AiProfileFallbackSettings({
  taskKey,
  title,
  description,
  primaryProfile,
  defaultFallbackRetries = 1,
  fallbackProfile,
  onProfileChange,
  ...editorProps
}: AiProfileFallbackSettingsProps) {
  const fallbackKey = `${taskKey}_fallback`;
  const duplicateFallback = fallbackProfile
    && providerConfigKey(fallbackProfile.provider, fallbackProfile.custom_provider_id) === providerConfigKey(primaryProfile.provider, primaryProfile.custom_provider_id)
    && fallbackProfile.model.trim().length > 0
    && fallbackProfile.model.trim() === primaryProfile.model.trim();

  return (
    <div className="space-y-3 border-t border-zinc-800 pt-4">
      <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-zinc-200">
        <input
          type="checkbox"
          checked={Boolean(fallbackProfile)}
          disabled={editorProps.busy}
          aria-describedby={`${fallbackKey}-hint`}
          onChange={(e) => onProfileChange(fallbackKey, e.target.checked ? { ...enableProfile(primaryProfile), model: "" } : undefined)}
          className="h-4 w-4 accent-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400"
        />
        Bật provider/model dự phòng cho {title}
      </label>
      <p id={`${fallbackKey}-hint`} className="text-[11px] text-zinc-400">{description}</p>
      <label className="block space-y-1 text-xs text-zinc-400">
        Số lần thử lại trước fallback cho tác vụ này
        <input aria-label={`Số retry trước fallback: ${title}`} type="number" min={0} max={10} step={1}
          disabled={editorProps.busy} value={primaryProfile.fallback_retries ?? ""}
          placeholder={`Theo cài đặt chung: ${defaultFallbackRetries}`}
          onChange={(e) => onProfileChange(taskKey, {
            ...primaryProfile,
            fallback_retries: e.target.value === "" ? undefined : Number(e.target.value),
          })}
          className="block w-full rounded-md border border-zinc-800 bg-zinc-950 px-2 py-1.5 text-xs text-zinc-100" />
      </label>
      {!fallbackProfile && <p className="text-xs text-amber-200">
        Chưa cấu hình model dự phòng. Lỗi API tạm thời được thử tối đa 3 lượt tác vụ rồi báo lỗi; lỗi cấu hình hoặc đầu ra có thể dừng sớm. Không tự chọn model khác.
      </p>}
      {fallbackProfile && !fallbackProfile.model.trim() && <p role="status" className="text-xs text-amber-200">
        Chưa chọn model dự phòng. Chọn model hoặc tắt cấu hình dự phòng trước khi lưu; không tự dùng lại model chính.
      </p>}
      {fallbackProfile && (
        <>
          {duplicateFallback && (
            <p role="status" className="rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">
              Dự phòng đang trùng provider và model với cấu hình chính; thay đổi giới hạn token không loại bỏ nguy cơ lặp lại cùng lỗi.
            </p>
          )}
          <ProfileEditor
            {...editorProps}
            id={fallbackKey}
            title={`${title} dự phòng`}
            profile={fallbackProfile}
            disabled={editorProps.busy}
            onChange={(next) => onProfileChange(fallbackKey, next)}
          />
          <ProfileLimits
            id={fallbackKey}
            profile={fallbackProfile}
            disabled={editorProps.busy}
            onChange={(next) => onProfileChange(fallbackKey, next)}
          />
        </>
      )}
    </div>
  );
}

export function OptionalAiProfileSettings({
  taskKey,
  title,
  description,
  inheritedLabel,
  inheritedProfile,
  profile,
  allowFallback = false,
  defaultFallbackRetries = 1,
  fallbackProfile,
  providers,
  providerModels,
  busy,
  checking,
  checkResults,
  configuredProviderKeys,
  onProfileChange,
  onTestProvider,
}: OptionalAiProfileSettingsProps) {
  const effectiveProfile = profile ?? inheritedProfile;
  const sharedEditorProps = {
    providers,
    providerModels,
    busy,
    checking,
    checkResults,
    configuredProviderKeys,
    onTestProvider,
  };
  return (
    <section aria-labelledby={`${taskKey}-title`} className="space-y-4 rounded-lg border border-zinc-800 bg-zinc-950/60 p-4">
      <div className="space-y-2">
        <h4 id={`${taskKey}-title`} className="text-sm font-medium text-zinc-100">{title}</h4>
        <p className="text-xs text-zinc-400">{description}</p>
        <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-zinc-200">
          <input
            type="checkbox"
            checked={Boolean(profile)}
            disabled={busy}
            onChange={(e) => onProfileChange(taskKey, e.target.checked ? enableProfile(inheritedProfile) : undefined)}
            aria-label={`Dùng cấu hình riêng cho ${title}`}
            className="h-4 w-4 accent-indigo-500 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400"
          />
          Dùng cấu hình riêng cho {title}
        </label>
        {!profile && (
          <p className="text-xs text-indigo-300">Đang kế thừa provider và model từ {inheritedLabel}. Bật cấu hình riêng để chỉnh các trường bên dưới.</p>
        )}
      </div>
      <ProfileEditor
        {...sharedEditorProps}
        id={taskKey}
        title={title}
        profile={effectiveProfile}
        disabled={busy || !profile}
        onChange={(next) => onProfileChange(taskKey, next)}
      />
      <details className="group border-t border-zinc-800 pt-3">
        <summary className="cursor-pointer rounded text-xs font-medium text-zinc-300 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-indigo-400">
          Nâng cao
        </summary>
        <div className="mt-4 space-y-4">
          <ProfileLimits
            id={taskKey}
            profile={effectiveProfile}
            disabled={busy || !profile}
            onChange={(next) => onProfileChange(taskKey, next)}
          />
          {allowFallback && (
            <AiProfileFallbackSettings
              {...sharedEditorProps}
              taskKey={taskKey}
              defaultFallbackRetries={defaultFallbackRetries}
              title={title}
              description="Tự động chuyển sang dự phòng ngay khi model chính lặp lại cùng lỗi API/kết nối đến ngưỡng retry đã cấu hình, hoặc trả bộ nhớ bị cắt, sai định dạng hay không đạt chất lượng sau lượt sửa."
              primaryProfile={effectiveProfile}
              fallbackProfile={fallbackProfile}
              onProfileChange={onProfileChange}
            />
          )}
        </div>
      </details>
    </section>
  );
}
