import type { Chapter } from "./tauriApi";

export type ChapterSortOrder = "desc" | "asc";

const CHAPTER_SORT_STORAGE_KEY = "comicVideoStudio.chapterSortOrder";

export function readSavedChapterSortOrder(): ChapterSortOrder {
  try {
    const raw = window.localStorage.getItem(CHAPTER_SORT_STORAGE_KEY);
    if (raw === "asc" || raw === "desc") return raw;
  } catch {
    // Ignore storage access errors.
  }
  return "desc";
}

export function saveChapterSortOrder(order: ChapterSortOrder): void {
  try {
    window.localStorage.setItem(CHAPTER_SORT_STORAGE_KEY, order);
  } catch {
    // Ignore storage access errors.
  }
}

function parseChapterSortNumber(raw: string): number | null {
  const trimmed = raw.trim();
  if (
    trimmed.length > 0 &&
    trimmed.length <= 32 &&
    !trimmed.startsWith(".") &&
    !trimmed.endsWith(".") &&
    /^[0-9.]+$/.test(trimmed)
  ) {
    const exact = Number(trimmed);
    if (Number.isFinite(exact) && exact >= 0) {
      return exact;
    }
  }
  const match = trimmed.match(/\d+(?:\.\d+)?/);
  if (match) {
    const extracted = Number(match[0]);
    if (Number.isFinite(extracted) && extracted >= 0) {
      return extracted;
    }
  }
  return null;
}

export function compareChapters(
  a: Pick<Chapter, "number" | "created_at"> & { id?: string },
  b: Pick<Chapter, "number" | "created_at"> & { id?: string },
  order: ChapterSortOrder = "desc",
): number {
  const na = parseChapterSortNumber(a.number);
  const nb = parseChapterSortNumber(b.number);

  // Numeric chapters always stay ahead of non-numeric special chapters.
  if (na !== null && nb === null) return -1;
  if (na === null && nb !== null) return 1;

  if (na !== null && nb !== null && na !== nb) {
    return order === "desc" ? (nb < na ? -1 : 1) : (na < nb ? -1 : 1);
  }

  if (a.created_at !== b.created_at) {
    return order === "desc"
      ? (b.created_at < a.created_at ? -1 : 1)
      : (a.created_at < b.created_at ? -1 : 1);
  }

  if (a.number !== b.number) {
    return order === "desc"
      ? (b.number < a.number ? -1 : 1)
      : (a.number < b.number ? -1 : 1);
  }

  const ida = a.id ?? "";
  const idb = b.id ?? "";
  if (ida === idb) return 0;
  return order === "desc" ? (idb < ida ? -1 : 1) : (ida < idb ? -1 : 1);
}

export function sortChapters<T extends Pick<Chapter, "number" | "created_at"> & { id?: string }>(
  chapters: readonly T[],
  order: ChapterSortOrder = "desc",
): T[] {
  return [...chapters].sort((a, b) => compareChapters(a, b, order));
}
