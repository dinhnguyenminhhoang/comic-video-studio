"""Panel splitting for manga (RTL), western/manhua (LTR), and vertical webtoon strips.

Plan Section 7:
- Manga/Comic: OpenCV white/black gutter & contour detection, ordered by reading direction.
- Webtoon: find uniform-color horizontal bands to cut tall strips without slicing artwork.
- Runs purely on CPU so GPU VRAM remains free for OCR / inpainting.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass
from pathlib import Path

import cv2
import numpy as np


@dataclass
class PanelBox:
    idx: int
    x: int
    y: int
    w: int
    h: int


def _order_panels_reading_dir(
    boxes: list[tuple[int, int, int, int]], reading_dir: str
) -> list[tuple[int, int, int, int]]:
    """Groups panel boxes into horizontal bands and orders within each band."""
    if not boxes:
        return []

    # Sort primarily by top-y to build visual rows
    sorted_by_y = sorted(boxes, key=lambda b: (b[1], b[0]))
    rows: list[list[tuple[int, int, int, int]]] = []

    for box in sorted_by_y:
        _, y, _, h = box
        cy = y + h * 0.5
        placed = False
        for row in rows:
            # Compare vertical center against row vertical span
            ry_min = min(r[1] for r in row)
            ry_max = max(r[1] + r[3] for r in row)
            if ry_min <= cy <= ry_max:
                row.append(box)
                placed = True
                break
        if not placed:
            rows.append([box])

    ordered: list[tuple[int, int, int, int]] = []
    reverse_x = reading_dir == "rtl"
    for row in rows:
        row.sort(key=lambda b: b[0], reverse=reverse_x)
        ordered.extend(row)
    return ordered


def _detect_webtoon_strips(img: np.ndarray) -> list[tuple[int, int, int, int]]:
    """Splits a vertical webtoon image along uniform-color horizontal bands."""
    h, w = img.shape[:2]
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    row_std = np.std(gray, axis=1)
    # Rows with very low horizontal variance are solid whitespace/background gutters
    is_gutter = row_std < 6.0

    min_gutter_px = max(12, int(w * 0.015))
    min_panel_h = max(80, int(w * 0.2))

    cuts: list[int] = [0]
    run_start: int | None = None
    for y in range(h):
        if is_gutter[y]:
            if run_start is None:
                run_start = y
        else:
            if run_start is not None:
                run_len = y - run_start
                if run_len >= min_gutter_px:
                    mid = run_start + run_len // 2
                    if mid - cuts[-1] >= min_panel_h:
                        cuts.append(mid)
                run_start = None
    if h - cuts[-1] >= min_panel_h or len(cuts) == 1:
        cuts.append(h)
    else:
        cuts[-1] = h

    # Fallback: if a resulting strip is still very tall (> 1.65 * width), slice evenly
    final_boxes: list[tuple[int, int, int, int]] = []
    max_strip_h = int(w * 1.65)
    for y0, y1 in zip(cuts[:-1], cuts[1:]):
        seg_h = y1 - y0
        if seg_h <= 0:
            continue
        if seg_h > max_strip_h and max_strip_h > 0:
            chunks = max(2, int(np.ceil(seg_h / max_strip_h)))
            step = seg_h // chunks
            for i in range(chunks):
                cy0 = y0 + i * step
                cy1 = y1 if i == chunks - 1 else y0 + (i + 1) * step
                final_boxes.append((0, cy0, w, cy1 - cy0))
        else:
            final_boxes.append((0, y0, w, seg_h))

    return final_boxes or [(0, 0, w, h)]


def _detect_manga_panels(img: np.ndarray, reading_dir: str) -> list[tuple[int, int, int, int]]:
    """Detects comic/manga panels using adaptive border/gutter thresholding + contours."""
    h, w = img.shape[:2]
    page_area = float(w * h)
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)

    # Determine dominant background brightness (white gutter vs dark gutter)
    border_pixels = np.concatenate(
        [gray[0, :], gray[-1, :], gray[:, 0], gray[:, -1]]
    )
    is_light_bg = float(np.median(border_pixels)) >= 128.0

    if is_light_bg:
        # Non-white artwork/borders become foreground (255)
        _, mask = cv2.threshold(gray, 240, 255, cv2.THRESH_BINARY_INV)
    else:
        # Non-black artwork/borders become foreground (255)
        _, mask = cv2.threshold(gray, 20, 255, cv2.THRESH_BINARY)

    # Close small gaps inside panels while preserving gutters
    k_size = max(3, int(min(w, h) * 0.005) | 1)
    kernel = cv2.getStructuringElement(cv2.MORPH_RECT, (k_size, k_size))
    closed = cv2.morphologyEx(mask, cv2.MORPH_CLOSE, kernel, iterations=2)

    contours, _ = cv2.findContours(closed, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
    min_area = page_area * 0.025
    candidates: list[tuple[int, int, int, int]] = []
    for cnt in contours:
        x, y, bw, bh = cv2.boundingRect(cnt)
        area = bw * bh
        if area >= min_area and bw >= 40 and bh >= 40:
            candidates.append((int(x), int(y), int(bw), int(bh)))

    # Filter out boxes completely contained within another larger box
    filtered: list[tuple[int, int, int, int]] = []
    for i, a in enumerate(candidates):
        ax1, ay1, aw, ah = a
        ax2, ay2 = ax1 + aw, ay1 + ah
        contained = False
        for j, b in enumerate(candidates):
            if i == j:
                continue
            bx1, by1, bw, bh = b
            bx2, by2 = bx1 + bw, by1 + bh
            if ax1 >= bx1 - 4 and ay1 >= by1 - 4 and ax2 <= bx2 + 4 and ay2 <= by2 + 4:
                if (bw * bh) > (aw * ah):
                    contained = True
                    break
        if not contained:
            filtered.append(a)

    if not filtered:
        return [(0, 0, w, h)]

    return _order_panels_reading_dir(filtered, reading_dir)


def split_panels(image_path: Path, reading_dir: str = "rtl") -> list[dict]:
    """Detects panels for an image file and returns ordered panel dicts."""
    img = cv2.imread(str(image_path), cv2.IMREAD_COLOR)
    if img is None:
        raise FileNotFoundError(f"Could not read image: {image_path}")

    h, w = img.shape[:2]
    # Auto-use webtoon strip cutting for very tall vertical manhua/webtoon strips
    if reading_dir == "vertical" or (w > 0 and h > w * 2.2):
        boxes = _detect_webtoon_strips(img)
    else:
        boxes = _detect_manga_panels(img, reading_dir)

    return [
        asdict(PanelBox(idx=i, x=x, y=y, w=w, h=h))
        for i, (x, y, w, h) in enumerate(boxes)
    ]
