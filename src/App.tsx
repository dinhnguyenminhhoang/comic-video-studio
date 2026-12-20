import { useCallback, useEffect, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  Activity,
  ArrowLeft,
  ArrowRight,
  ArrowUpDown,
  Eraser,
  Film,
  FolderInput,
  FolderOpen,
  Languages,
  LayoutGrid,
  Library,
  Scissors,
  ScrollText,
  Settings,
  SlidersHorizontal,
  Upload,
  Zap,
} from "lucide-react";
import { AutomationView } from "./components/AutomationView";
import { CleanView } from "./components/CleanView";
import { ImportView } from "./components/ImportView";
import { JobsView } from "./components/JobsView";
import { LibraryView } from "./components/LibraryView";
import { ConfirmHost } from "./components/Modal";
import { PanelsView } from "./components/PanelsView";
import { ScriptView } from "./components/ScriptView";
import { SettingsView } from "./components/SettingsView";
import { ShortsView } from "./components/ShortsView";
import { TimelineView } from "./components/TimelineView";
import { TranslateView } from "./components/TranslateView";
import { ProjectSettingsView } from "./components/ProjectSettingsView";
import { PublishView } from "./components/PublishView";
import { StoryMemoryView } from "./components/StoryMemoryView";
import { secondaryButtonClass } from "./lib/projectSettings";
import { isTauriRuntime, tauriApi } from "./lib/tauriApi";
import { useWorkspaceSync } from "./lib/useWorkspaceSync";
import { useAppStore, type WorkspaceTab } from "./store/useAppStore";

interface NavItem {
  id: WorkspaceTab;
  label: string;
  /** One sentence on what to do on this screen. */
  help: string;
  icon: typeof FolderInput;
  step?: string;
}

const MANAGE: NavItem[] = [
  { id: "library", label: "Thư viện", icon: Library, help: "Xem, sửa, xóa bộ truyện và chương; xem video đã xuất." },
  { id: "project", label: "Cài đặt bộ truyện", icon: SlidersHorizontal, help: "Nhân vật, giọng đọc, phong cách nói và tự động lấy chương mới." },
  { id: "story", label: "Cốt truyện", icon: ScrollText, help: "Xem và sửa bộ nhớ từng chương, nhân vật, quan hệ, thuật ngữ và tuyến truyện còn dở." },
  { id: "automation", label: "Tiến trình tự động", icon: Zap, help: "Theo dõi các lượt tạo video: hủy, chạy tiếp hoặc xem kết quả." },
];

const STEPS: NavItem[] = [
  { id: "import", label: "Nhập chương", step: "1", icon: FolderInput, help: "Dán link chương hoặc chọn thư mục ảnh, rồi kiểm tra thứ tự trang." },
  { id: "panels", label: "Tách khung", step: "2", icon: LayoutGrid, help: "Tách trang thành từng khung hình; kéo chuột để sửa khung bị sai." },
  { id: "clean", label: "Xóa chữ", step: "3–4", icon: Eraser, help: "Tìm chữ trên ảnh, tô cọ phần còn sót rồi xóa. Phát hiện lại chữ sẽ bỏ bản dịch chưa sửa tay." },
  { id: "translate", label: "Hiểu ảnh & Dịch", step: "5–6", icon: Languages, help: "Cho AI đọc ảnh và dịch, sau đó sửa câu hoặc người nói nếu sai." },
  { id: "script", label: "Kịch bản & Giọng", step: "7–8", icon: ScrollText, help: "Tạo kịch bản, kiểm tra từng đoạn rồi tạo giọng đọc." },
  { id: "timeline", label: "Xuất video", step: "9", icon: Film, help: "Đồng bộ timeline, xem trước 540p rồi xuất bản 1080p." },
  { id: "shorts", label: "Video Short", step: "9b", icon: Scissors, help: "Cắt video chính thành từng phân đoạn Short dọc 9:16 hoặc ngang 16:9 với mở đầu, kết thúc và hook riêng." },
  { id: "publish", label: "Đăng YouTube", step: "10", icon: Upload, help: "Kiểm tra tiêu đề, mô tả, chế độ hiển thị rồi đăng video 1080p lên kênh." },
];

const SYSTEM: NavItem[] = [
  { id: "settings", label: "Cài đặt AI & API", icon: Settings, help: "Khóa API, model, giới hạn chi phí, Google Drive và kênh YouTube." },
  { id: "jobs", label: "Nhật ký tác vụ", icon: Activity, help: "Nhật ký hệ thống và tác vụ tách riêng giữa App và Chat / Agent CLI." },
];

const NAV_GROUPS = [
  { title: "Quản lý", items: MANAGE },
  { title: "Làm từng bước", items: STEPS },
  { title: "Hệ thống", items: SYSTEM },
];

const selectClass = "max-w-64 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-sm text-zinc-100";

/** Which series and chapter the current screen is working on. */
function ContextBar({ showChapter }: { showChapter: boolean }) {
  const {
    seriesList,
    selectedSeriesId,
    setSelectedSeriesId,
    chapters,
    selectedChapterId,
    setSelectedChapterId,
    chapterSortOrder,
    toggleChapterSortOrder,
  } = useAppStore();
  return <div className="flex flex-wrap items-center gap-3">
    <label className="flex items-center gap-2 text-xs text-zinc-400">Bộ truyện
      <select className={selectClass} value={selectedSeriesId ?? ""} onChange={(e) => setSelectedSeriesId(e.target.value || null)}>
        {seriesList.length === 0 && <option value="">Chưa có bộ truyện</option>}
        {seriesList.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
      </select>
    </label>
    {showChapter && <div className="flex items-center gap-1.5">
      <label className="flex items-center gap-2 text-xs text-zinc-400">Chương
        <select className={selectClass} value={selectedChapterId ?? ""} onChange={(e) => setSelectedChapterId(e.target.value || null)}>
          {chapters.length === 0 && <option value="">Chưa có chương</option>}
          {chapters.map((c) => <option key={c.id} value={c.id}>{c.youtube_uploaded ? "✓ [YT] " : ""}Chương {c.number}{c.title ? ` — ${c.title}` : ""}</option>)}
        </select>
      </label>
      {chapters.length > 1 && (
        <button
          type="button"
          onClick={toggleChapterSortOrder}
          title={chapterSortOrder === "desc" ? "Đang xếp mới nhất ở đầu — bấm để xếp từ Chương 1" : "Đang xếp Chương 1 ở đầu — bấm để xếp mới nhất ở đầu"}
          className="inline-flex items-center gap-1 rounded-md border border-zinc-700 bg-zinc-900 px-2 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800 hover:text-white"
        >
          <ArrowUpDown className="h-3.5 w-3.5" />
          <span>{chapterSortOrder === "desc" ? "Mới nhất" : "1 → N"}</span>
        </button>
      )}
    </div>}
  </div>;
}

export default function App() {
  const activeTab = useAppStore((state) => state.activeTab);
  const setActiveTab = useAppStore((state) => state.setActiveTab);
  const bootstrap = useAppStore((state) => state.bootstrap);
  const setBootstrap = useAppStore((state) => state.setBootstrap);
  const setJobs = useAppStore((state) => state.setJobs);
  const setLastJobUpdate = useAppStore((state) => state.setLastJobUpdate);
  const setAutoRuns = useAppStore((state) => state.setAutoRuns);
  const activeRuns = useAppStore((s) => s.autoRuns.filter((r) => r.status === "queued" || r.status === "running").length);
  const [error, setError] = useState<string | null>(null);
  const reportError = useCallback((message: string) => setError(message), []);
  // Declared before the loaders so that it cannot clear an error they report on mount.
  useEffect(() => { setError(null); }, [activeTab]);
  useWorkspaceSync(reportError);

  useEffect(() => {
    if (!isTauriRuntime()) return;

    let jobsRequest = 0;
    let active = true;

    tauriApi
      .getBootstrapInfo()
      .then((info) => setBootstrap(info))
      .catch((err: unknown) => setError(`Lỗi khởi tạo: ${String(err)}`));

    tauriApi
      .subscribeJobs((evt) => {
        if (evt.event === "updated") setLastJobUpdate(evt.data);
        const request = ++jobsRequest;
        tauriApi.listJobs().then(jobs => { if (active && request === jobsRequest) setJobs(jobs); }).catch(() => {});
      })
      .catch(() => {});
    return () => { active = false; };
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

  const allItems = NAV_GROUPS.flatMap((group) => group.items);
  const currentItem = allItems.find((item) => item.id === activeTab) ?? allItems[0];
  const stepIndex = STEPS.findIndex((item) => item.id === activeTab);
  const previous = stepIndex > 0 ? STEPS[stepIndex - 1] : null;
  const next = stepIndex >= 0 && stepIndex < STEPS.length - 1 ? STEPS[stepIndex + 1] : null;

  const renderContent = () => {
    if (activeTab === "project") return <ProjectSettingsView />;
    if (activeTab === "story") return <StoryMemoryView />;
    if (activeTab === "import") return <ImportView />;
    if (activeTab === "panels") return <PanelsView />;
    if (activeTab === "clean") return <CleanView />;
    if (activeTab === "translate") return <TranslateView />;
    if (activeTab === "script") return <ScriptView />;
    if (activeTab === "timeline") return <TimelineView />;
    if (activeTab === "shorts") return <ShortsView />;
    if (activeTab === "publish") return <PublishView />;
    if (activeTab === "settings") return <SettingsView />;
    if (activeTab === "jobs") return <JobsView />;
    if (activeTab === "automation") return <AutomationView />;
    return <LibraryView />;
  };

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-zinc-950 text-zinc-100">
      <aside className="flex w-60 shrink-0 flex-col border-r border-zinc-800 bg-zinc-900/60">
        <h1 className="border-b border-zinc-800 px-4 py-4 text-base font-semibold tracking-tight text-white">
          Comic Video Studio
        </h1>

        <nav className="flex-1 space-y-4 overflow-y-auto p-2">
          {NAV_GROUPS.map((group) => (
            <div key={group.title} className="space-y-0.5">
              <h2 className="px-3 pb-1 text-[11px] font-semibold uppercase tracking-wider text-zinc-500">{group.title}</h2>
              {group.items.map((item) => {
                const Icon = item.icon;
                const active = currentItem.id === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    aria-current={active ? "page" : undefined}
                    onClick={() => setActiveTab(item.id)}
                    className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2 text-left text-sm transition-colors ${
                      active
                        ? "bg-indigo-600 font-medium text-white"
                        : "text-zinc-300 hover:bg-zinc-800 hover:text-white"
                    }`}
                  >
                    <Icon className="h-4 w-4 shrink-0" />
                    <span className="flex-1">{item.label}</span>
                    {item.step && <span className={`text-[11px] ${active ? "text-indigo-100" : "text-zinc-500"}`}>{item.step}</span>}
                    {item.id === "automation" && activeRuns > 0 && <span className="rounded-full bg-amber-500 px-1.5 text-[11px] font-semibold text-black">{activeRuns}</span>}
                  </button>
                );
              })}
            </div>
          ))}
        </nav>

        {bootstrap && (
          <button
            type="button"
            title={bootstrap.workspace_root}
            onClick={() => revealItemInDir(bootstrap.workspace_root).catch((err) => setError(String(err)))}
            className="flex items-center gap-2 border-t border-zinc-800 px-4 py-3 text-left text-xs text-zinc-400 hover:text-white"
          >
            <FolderOpen className="h-4 w-4 shrink-0" />
            Mở thư mục dữ liệu · v{bootstrap.app_version}
          </button>
        )}
      </aside>

      <main className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <header className="shrink-0 space-y-3 border-b border-zinc-800 px-6 py-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-xl font-semibold text-white">
                {currentItem.step ? `Bước ${currentItem.step} · ` : ""}{currentItem.label}
              </h2>
              <p className="mt-0.5 text-sm text-zinc-400">{currentItem.help}</p>
            </div>
            {stepIndex >= 0 && <div className="flex gap-2">
              {previous && <button type="button" className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`} onClick={() => setActiveTab(previous.id)}><ArrowLeft className="h-4 w-4" />{previous.label}</button>}
              {next && <button type="button" className={`inline-flex items-center gap-1.5 ${secondaryButtonClass}`} onClick={() => setActiveTab(next.id)}>{next.label}<ArrowRight className="h-4 w-4" /></button>}
            </div>}
          </div>
          {(stepIndex >= 0 || currentItem.id === "project" || currentItem.id === "story") && <ContextBar showChapter={stepIndex >= 0 || currentItem.id === "story"} />}
        </header>

        <section key={activeTab} data-workspace-scroll className="min-h-0 min-w-0 flex-1 overflow-y-auto overflow-x-hidden bg-zinc-950 p-6">
          {error && (
            <div role="alert" className="mb-4 rounded-lg border border-red-500/30 bg-red-500/10 p-3 text-sm text-red-200">
              {error}
            </div>
          )}
          {renderContent()}
        </section>
      </main>
      <ConfirmHost />
    </div>
  );
}
