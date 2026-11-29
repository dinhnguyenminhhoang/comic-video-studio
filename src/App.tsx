import { useEffect, useState } from "react";
import {
  Activity,
  Eraser,
  Film,
  FolderInput,
  Languages,
  LayoutGrid,
  ScrollText,
  Settings,
  Upload,
  Zap,
} from "lucide-react";
import { AutomationView } from "./components/AutomationView";
import { CleanView } from "./components/CleanView";
import { ImportView } from "./components/ImportView";
import { JobsView } from "./components/JobsView";
import { PanelsView } from "./components/PanelsView";
import { ScriptView } from "./components/ScriptView";
import { SettingsView } from "./components/SettingsView";
import { TimelineView } from "./components/TimelineView";
import { TranslateView } from "./components/TranslateView";
import { ProjectSettingsView } from "./components/ProjectSettingsView";
import { isTauriRuntime, tauriApi } from "./lib/tauriApi";
import { useAppStore, type WorkspaceTab } from "./store/useAppStore";

const NAV_ITEMS: Array<{
  id: WorkspaceTab;
  label: string;
  step: string;
  icon: typeof FolderInput;
  reviewGate?: string;
}> = [
  { id: "project", label: "Cài đặt dự án", step: "Bộ truyện", icon: Settings },
  { id: "import", label: "Nhập chương", step: "Bước 1", icon: FolderInput },
  { id: "panels", label: "Khung & Bố cục", step: "Bước 2", icon: LayoutGrid },
  {
    id: "clean",
    label: "OCR & Xóa chữ",
    step: "Bước 3–4",
    icon: Eraser,
    reviewGate: "Điểm duyệt 1",
  },
  { id: "translate", label: "Hiểu ảnh & Dịch", step: "Bước 5–6", icon: Languages },
  {
    id: "script",
    label: "Kịch bản & TTS",
    step: "Bước 7–8",
    icon: ScrollText,
    reviewGate: "Điểm duyệt 2",
  },
  {
    id: "timeline",
    label: "Timeline & Render",
    step: "Bước 9",
    icon: Film,
    reviewGate: "Điểm duyệt 3",
  },
  { id: "publish", label: "Đăng YouTube", step: "Bước 10", icon: Upload },
  { id: "automation", label: "Tự động hóa", step: "Nhanh", icon: Zap },
  { id: "jobs", label: "Hàng đợi Job", step: "Engine", icon: Activity },
  { id: "settings", label: "Cài đặt", step: "Hệ thống", icon: Settings },
];

export default function App() {
  const {
    activeTab,
    setActiveTab,
    bootstrap,
    setBootstrap,
    setJobs,
    setLastJobUpdate,
    setAutoRuns,
  } = useAppStore();
  const [runtimeMode, setRuntimeMode] = useState<"tauri" | "browser">("browser");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const tauri = isTauriRuntime();
    setRuntimeMode(tauri ? "tauri" : "browser");
    if (!tauri) return;

    tauriApi
      .getBootstrapInfo()
      .then((info) => setBootstrap(info))
      .catch((err: unknown) => setError(String(err)));

    tauriApi
      .subscribeJobs((evt) => {
        if (evt.event === "updated") setLastJobUpdate(evt.data);
        tauriApi.listJobs().then(setJobs).catch(() => {});
      })
      .catch(() => {});
  }, [setBootstrap, setJobs, setLastJobUpdate]);

  // Runs also start from the scheduler, so poll instead of waiting for a user action.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const refresh = () => {
      tauriApi.listAutoRuns().then((runs) => {
        // Skip unchanged results so that screens do not re-render every few seconds.
        if (JSON.stringify(runs) !== JSON.stringify(useAppStore.getState().autoRuns)) setAutoRuns(runs);
      }).catch(() => {});
    };
    refresh();
    const timer = window.setInterval(refresh, 3000);
    return () => window.clearInterval(timer);
  }, [setAutoRuns]);

  const currentItem =
    NAV_ITEMS.find((item) => item.id === activeTab) ?? NAV_ITEMS[0];

  const renderContent = () => {
    if (activeTab === "project") return <ProjectSettingsView />;
    if (activeTab === "import") return <ImportView />;
    if (activeTab === "panels") return <PanelsView />;
    if (activeTab === "clean") return <CleanView />;
    if (activeTab === "translate") return <TranslateView />;
    if (activeTab === "script") return <ScriptView />;
    if (activeTab === "timeline") return <TimelineView />;
    if (activeTab === "settings") return <SettingsView />;
    if (activeTab === "jobs") return <JobsView />;
    if (activeTab === "automation") return <AutomationView />;

    return (
      <div className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-6 text-sm text-zinc-300">
        <h3 className="font-semibold text-white">{currentItem.label}</h3>
        <p className="mt-2 text-xs text-zinc-400">
          Màn hình Đăng YouTube sẽ được triển khai ở Giai đoạn 5 (OAuth Desktop loopback + PKCE, upload resumable, thumbnail, metadata).
        </p>
      </div>
    );
  };

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-zinc-950 text-zinc-100">
      <aside className="flex w-64 shrink-0 flex-col border-r border-zinc-800 bg-zinc-900/60">
        <div className="border-b border-zinc-800 px-4 py-4">
          <h1 className="text-base font-semibold tracking-tight text-white">
            Comic Video Studio
          </h1>
          <p className="mt-1 text-xs text-zinc-400">
            Tauri 2 · Rust Core · Local GPU
          </p>
        </div>

        <nav className="flex-1 space-y-1 overflow-y-auto p-2">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = activeTab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setActiveTab(item.id)}
                className={`flex w-full items-center justify-between rounded-lg px-3 py-2 text-left text-sm transition-colors ${
                  active
                    ? "bg-indigo-600/20 text-indigo-300 ring-1 ring-indigo-500/40"
                    : "text-zinc-300 hover:bg-zinc-800/70 hover:text-white"
                }`}
              >
                <span className="flex items-center gap-2.5">
                  <Icon className="h-4 w-4 shrink-0" />
                  <span>{item.label}</span>
                </span>
                <span className="text-[11px] text-zinc-500">{item.step}</span>
              </button>
            );
          })}
        </nav>

        <div className="border-t border-zinc-800 px-4 py-3 text-xs text-zinc-400">
          <div className="flex items-center justify-between">
            <span>Runtime</span>
            <span className="rounded bg-zinc-800 px-1.5 py-0.5 font-mono text-[11px] text-zinc-200">
              {runtimeMode}
            </span>
          </div>
          {bootstrap && (
            <div
              className="mt-1.5 truncate font-mono text-[11px] text-zinc-500"
              title={bootstrap.workspace_root}
            >
              v{bootstrap.app_version} · DB {bootstrap.db_initialized ? "OK" : "Pending"}
              {bootstrap.recovered_jobs > 0 ? ` · +${bootstrap.recovered_jobs} resumed` : ""}
            </div>
          )}
        </div>
      </aside>

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex items-center justify-between border-b border-zinc-800 px-6 py-4">
          <div>
            <div className="flex items-center gap-2">
              <h2 className="text-lg font-semibold text-white">{currentItem.label}</h2>
              <span className="rounded-full bg-zinc-800 px-2.5 py-0.5 text-xs text-zinc-300">
                {currentItem.step}
              </span>
              {currentItem.reviewGate && (
                <span className="rounded-full bg-amber-500/15 px-2.5 py-0.5 text-xs font-medium text-amber-300 ring-1 ring-amber-500/30">
                  {currentItem.reviewGate}
                </span>
              )}
            </div>
            <p className="mt-0.5 text-xs text-zinc-400">
              {bootstrap
                ? `Workspace: ${bootstrap.workspace_root}`
                : "GĐ 1 · Nền tảng: SQLite WAL, Job Engine, Settings, Nhập chương"}
            </p>
          </div>
        </header>

        <section className="flex-1 overflow-y-auto p-6">
          {error && (
            <div className="mb-4 rounded-lg border border-red-500/30 bg-red-500/10 p-3 text-sm text-red-200">
              Lỗi khởi tạo Rust core: {error}
            </div>
          )}
          {renderContent()}
        </section>
      </main>
    </div>
  );
}
