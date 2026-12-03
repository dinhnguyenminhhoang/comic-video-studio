import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { ImagePlus, Trash2 } from "lucide-react";
import { isTauriRuntime, toAssetUrl, type VideoCard } from "../lib/tauriApi";

interface VideoCardFieldsProps {
  title: string;
  subtitle: string;
  placeholder: string;
  value: VideoCard;
  onChange: (next: VideoCard) => void;
  compact?: boolean;
  extraPlaceholders?: string[];
}

export function VideoCardFields({
  title,
  subtitle,
  placeholder,
  value,
  onChange,
  compact = false,
  extraPlaceholders = [],
}: VideoCardFieldsProps) {
  const [imgError, setImgError] = useState(false);

  const pickImage = async () => {
    if (!isTauriRuntime()) return;
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "Ảnh mở đầu / kết thúc", extensions: ["png", "jpg", "jpeg", "webp"] }],
    });
    if (typeof selected === "string") {
      setImgError(false);
      onChange({ ...value, image_path: selected });
    }
  };

  const fileName = value.image_path?.split(/[\\/]/).pop() ?? null;

  return (
    <div className={`rounded-lg border border-zinc-800 bg-zinc-950/60 ${compact ? "p-2.5 space-y-2" : "p-4 space-y-3"}`}>
      <label className="flex cursor-pointer items-start gap-2.5">
        <input
          type="checkbox"
          checked={value.enabled}
          onChange={(e) => onChange({ ...value, enabled: e.target.checked })}
          className="mt-0.5 h-4 w-4 accent-indigo-500"
        />
        <span>
          <span className={`block font-semibold text-zinc-100 ${compact ? "text-xs" : "text-sm"}`}>
            {title}
          </span>
          <span className="block text-[11px] text-zinc-400">{subtitle}</span>
        </span>
      </label>

      {value.enabled && (
        <div className="space-y-2.5 border-t border-zinc-800/80 pt-2.5">
          <label className="block space-y-1">
            <span className="text-[11px] text-zinc-400">
              Lời thoại đọc (hỗ trợ <code className="text-indigo-300">{"{series}"}</code>,{" "}
              <code className="text-indigo-300">{"{chapter}"}</code>
              {extraPlaceholders.map((p) => (
                <span key={p}>
                  , <code className="text-indigo-300">{p}</code>
                </span>
              ))}
              ; để trống nếu chỉ hiện ảnh)
            </span>
            <textarea
              rows={compact ? 2 : 3}
              value={value.text}
              onChange={(e) => onChange({ ...value, text: e.target.value })}
              placeholder={placeholder}
              className="w-full rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1.5 text-xs text-zinc-100 placeholder:text-zinc-600 focus:border-indigo-500 focus:outline-none"
            />
          </label>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={pickImage}
              className="inline-flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
            >
              <ImagePlus className="h-3.5 w-3.5" />
              {value.image_path ? "Đổi ảnh đi kèm" : "Chọn ảnh đi kèm"}
            </button>
            {value.image_path && (
              <button
                type="button"
                onClick={() => {
                  setImgError(false);
                  onChange({ ...value, image_path: null });
                }}
                className="inline-flex items-center gap-1 rounded px-2 py-1 text-[11px] text-zinc-400 hover:bg-zinc-800 hover:text-red-300"
              >
                <Trash2 className="h-3 w-3" />
                Bỏ ảnh
              </button>
            )}
            <span className="truncate font-mono text-[11px] text-zinc-400" title={value.image_path ?? undefined}>
              {fileName ?? "Không chọn ảnh (dùng khung truyện đầu/cuối nếu có lời thoại)"}
            </span>
          </div>

          {value.image_path && isTauriRuntime() && !imgError && (
            <img
              src={toAssetUrl(value.image_path)}
              alt={title}
              onError={() => setImgError(true)}
              className={`rounded-md border border-zinc-800 object-cover ${compact ? "max-h-24" : "max-h-36"}`}
            />
          )}

          <label className="block space-y-1">
            <span className="text-[11px] text-zinc-400">
              {value.text.trim()
                ? "Nghỉ chờ sau khi đọc xong (ms)"
                : "Thời gian giữ ảnh (ms, tối thiểu 1000ms)"}
            </span>
            <input
              type="number"
              min={0}
              max={60000}
              step={100}
              value={value.pause_ms}
              onChange={(e) =>
                onChange({
                  ...value,
                  pause_ms: Math.max(0, Math.min(60000, Number(e.target.value) || 0)),
                })
              }
              className="w-36 rounded-md border border-zinc-800 bg-zinc-950 px-2.5 py-1 font-mono text-xs text-zinc-100 focus:border-indigo-500 focus:outline-none"
            />
          </label>
        </div>
      )}
    </div>
  );
}
