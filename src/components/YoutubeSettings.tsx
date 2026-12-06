import { useEffect, useState } from "react";
import { KeyRound, Loader2, Upload } from "lucide-react";
import { confirmDialog } from "../lib/dialog";
import { buttonClass, inputClass, secondaryButtonClass } from "../lib/projectSettings";
import { isTauriRuntime, tauriApi, type YoutubeStatus } from "../lib/tauriApi";

export function YoutubeSettings() {
  const [status, setStatus] = useState<YoutubeStatus | null>(null);
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [busy, setBusy] = useState<"save" | "connect" | "disconnect" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriApi.getYoutubeStatus().then(setStatus).catch((error) => setNotice(String(error)));
    // Leaving the screen abandons a sign-in that is still waiting for the browser.
    return () => { tauriApi.cancelYoutubeConnect().catch(() => {}); };
  }, []);

  const run = async (kind: "save" | "connect" | "disconnect", action: () => Promise<YoutubeStatus>, done: string) => {
    setBusy(kind);
    setNotice(null);
    try {
      setStatus(await action());
      setNotice(done);
      if (kind === "save") {
        setClientId("");
        setClientSecret("");
      }
    } catch (error) {
      setNotice(String(error));
    } finally {
      setBusy(null);
    }
  };

  const handleDisconnect = async () => {
    const ok = await confirmDialog({
      title: "Ngắt kết nối YouTube",
      message: "Xóa phiên đăng nhập khỏi máy này. Muốn thu hồi quyền phía Google, vào myaccount.google.com/permissions.",
      confirmLabel: "Ngắt kết nối",
    });
    if (ok) await run("disconnect", tauriApi.disconnectYoutube, "Đã ngắt kết nối YouTube.");
  };

  return (
    <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Upload className="h-4 w-4 text-red-400" />
          <h3 className="text-sm font-semibold text-white">Kênh YouTube (đăng video ở Bước 10)</h3>
        </div>
        {status?.connected ? (
          <span className="rounded bg-emerald-500/15 px-2 py-0.5 text-[11px] text-emerald-300">Đã kết nối · {status.channel?.title}</span>
        ) : (
          <span className="rounded bg-zinc-800 px-2 py-0.5 text-[11px] text-zinc-400">Chưa kết nối</span>
        )}
      </div>

      <ol className="mt-3 list-decimal space-y-1 pl-4 text-xs text-zinc-400">
        <li>Trong Google Cloud Console, bật <strong>YouTube Data API v3</strong> cho một dự án.</li>
        <li>Cấu hình màn hình đồng ý OAuth; nếu để chế độ Testing, thêm email của bạn vào Test users (phiên đăng nhập sẽ hết hạn sau 7 ngày).</li>
        <li>Tạo OAuth Client loại <strong>Desktop app</strong>, dán Client ID và Client Secret vào đây, bấm Lưu.</li>
        <li>Bấm <strong>Kết nối kênh</strong>, đăng nhập trên trình duyệt và cấp đủ quyền (xem kênh, tải video và quản lý danh sách phát / Playlist).</li>
      </ol>
      <p className="mt-2 text-xs text-amber-300/90">Dự án API chưa được Google kiểm duyệt có thể chỉ đăng được video ở chế độ riêng tư. Nếu bạn kết nối kênh từ bản cũ và cần thêm video vào Playlist, hãy bấm <strong>Kết nối lại / đổi kênh</strong> một lần để cấp thêm quyền Playlist.</p>

      <div className="mt-3 grid gap-2 md:grid-cols-2">
        <input type="password" aria-label="YouTube Client ID" className={inputClass} value={clientId} onChange={(e) => setClientId(e.target.value)}
          placeholder={status?.client_configured ? `Client ID đã lưu ••••${status.client_id_last4 ?? ""}` : "OAuth Client ID"} />
        <input type="password" aria-label="YouTube Client Secret" className={inputClass} value={clientSecret} onChange={(e) => setClientSecret(e.target.value)}
          placeholder={status?.client_configured ? "Client Secret đã lưu" : "OAuth Client Secret"} />
      </div>

      <div className="mt-3 flex flex-wrap items-center gap-2">
        {(clientId || clientSecret) && (
          <button type="button" disabled={busy !== null || !clientId.trim() || !clientSecret.trim()} className={`inline-flex items-center gap-1.5 ${buttonClass}`}
            onClick={() => run("save", () => tauriApi.saveYoutubeClient(clientId, clientSecret), "Đã lưu vào Windows Credential Manager.")}>
            <KeyRound className="h-4 w-4" />Lưu OAuth Client
          </button>
        )}
        <button type="button" disabled={busy !== null || !status?.client_configured} className={`inline-flex items-center gap-1.5 ${buttonClass}`}
          onClick={() => run("connect", tauriApi.connectYoutube, "Đã kết nối kênh YouTube.")}>
          {busy === "connect" && <Loader2 className="h-4 w-4 animate-spin" />}
          {busy === "connect" ? "Đang chờ đăng nhập trên trình duyệt…" : status?.connected ? "Kết nối lại / đổi kênh" : "Kết nối kênh"}
        </button>
        {busy === "connect" && (
          <button type="button" className={secondaryButtonClass} onClick={() => tauriApi.cancelYoutubeConnect().catch((error) => setNotice(String(error)))}>Hủy</button>
        )}
        {status?.connected && (
          <button type="button" disabled={busy !== null} className={secondaryButtonClass} onClick={handleDisconnect}>Ngắt kết nối</button>
        )}
      </div>
      {notice && <p role="status" className="mt-3 break-words rounded-md bg-indigo-500/10 p-2.5 text-xs text-indigo-200">{notice}</p>}
    </section>
  );
}
