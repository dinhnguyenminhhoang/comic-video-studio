import { confirmDialog } from "./dialog";
import { tauriApi } from "./tauriApi";

/** Every entry point, including Retry, must review replacement of manual work/audio. */
export async function startReviewedAutoRun(
  chapterId: string,
  seriesId: string,
  options?: { freshRebuild?: boolean },
) {
  const [chapters, segments, series] = await Promise.all([
    tauriApi.listChapters(seriesId), tauriApi.listScriptSegments(chapterId), tauriApi.listSeries(),
  ]);
  const chapter = chapters.find(c => c.id === chapterId);
  if (!chapter) throw new Error("Không tìm thấy chương.");
  if (options?.freshRebuild) {
    const ok = await confirmDialog({
      title: "Tạo mới toàn bộ video từ đầu",
      message: `Xóa toàn bộ dữ liệu đã xử lý của chương ${chapter.number} (tách khung, OCR, ảnh xóa chữ, bản dịch, kịch bản, giọng đọc, timeline, bộ nhớ riêng chương này và video cũ) rồi chạy mới lại toàn bộ theo cài đặt hiện tại.\n\nẢnh trang gốc, hồ sơ nhân vật, từ điển và bộ nhớ các chương trước vẫn được giữ nguyên. Quá trình này sẽ gọi lại API tính phí. Tiếp tục?`,
      confirmLabel: "Tạo mới từ đầu",
      danger: true,
    });
    if (!ok) return null;
    return tauriApi.startAutoRun(chapterId, true, true);
  }
  const mode = chapter.audio_mode ?? series.find(s => s.id === seriesId)?.audio_mode ?? "narration";
  const protectedWork = segments.some(s => s.edited || s.audio_file !== null);
  const needsReview = segments.length > 0 && (chapter.script_audio_mode !== mode
    || (chapter.story_revision !== chapter.script_story_revision && protectedWork));
  if (needsReview && !await confirmDialog({ title: "Thay kịch bản cũ", message: "Chế độ audio hoặc phần nội dung giữ/bỏ đã thay đổi. Chạy tiếp sẽ thay kịch bản và audio cũ, kể cả đoạn đã sửa tay. Tiếp tục?", danger: true })) return null;
  return tauriApi.startAutoRun(chapterId, needsReview, false);
}
