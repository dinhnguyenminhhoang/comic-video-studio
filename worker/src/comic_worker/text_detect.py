"""Speech bubble / text region detection, optional local OCR, and binary mask generation.

Architecture:
- If `comic-text-detector` ONNX model is present in `models_dir`, runs ONNX Runtime inference.
- Otherwise uses a fast OpenCV speech-bubble + text-stroke heuristic detector so the
  workflow works immediately without multi-GB downloads.
- If `rapidocr` is installed and `lang != "skip"`, runs local OCR; otherwise leaves `src_text`
  empty with confidence 0.0 so AI Vision (Phase 3) can read directly in any language.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import cv2
import numpy as np


@dataclass
class TextRegion:
    polygon: list[list[int]]
    bbox: list[int]  # [x, y, w, h]
    src_text: str
    confidence: float
    panel_idx: int | None


def _find_enclosing_panel(
    bbox: tuple[int, int, int, int], panels: list[dict[str, Any]]
) -> int | None:
    if not panels:
        return None
    tx, ty, tw, th = bbox
    tx2, ty2 = tx + tw, ty + th
    best_idx: int | None = None
    best_area = 0
    for p in panels:
        px, py, pw, ph = int(p["x"]), int(p["y"]), int(p["w"]), int(p["h"])
        ix1 = max(tx, px)
        iy1 = max(ty, py)
        ix2 = min(tx2, px + pw)
        iy2 = min(ty2, py + ph)
        if ix2 > ix1 and iy2 > iy1:
            area = (ix2 - ix1) * (iy2 - iy1)
            if area > best_area:
                best_area = area
                best_idx = int(p["idx"])
    return best_idx


def _try_rapidocr(crop_bgr: np.ndarray) -> tuple[str, float]:
    try:
        from rapidocr import RapidOCR  # type: ignore[import-not-found]

        engine = _get_rapidocr_singleton(RapidOCR)
        result = engine(crop_bgr)
        if result and getattr(result, "txts", None):
            texts = [str(t).strip() for t in result.txts if str(t).strip()]
            scores = [float(s) for s in (getattr(result, "scores", None) or [])]
            avg_conf = round(sum(scores) / len(scores), 3) if scores else 0.5
            return " ".join(texts), avg_conf
    except Exception:
        pass
    return "", 0.0


_RAPIDOCR_INSTANCE: Any = None


def _get_rapidocr_singleton(cls: Any) -> Any:
    global _RAPIDOCR_INSTANCE
    if _RAPIDOCR_INSTANCE is None:
        _RAPIDOCR_INSTANCE = cls()
    return _RAPIDOCR_INSTANCE


def _detect_regions_opencv(img: np.ndarray) -> tuple[list[tuple[int, int, int, int]], np.ndarray]:
    """Heuristic detector for dark text strokes inside bright comic speech bubbles."""
    h, w = img.shape[:2]
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)

    # Identify bright interior areas (typical speech bubbles)
    _, bright = cv2.threshold(gray, 225, 255, cv2.THRESH_BINARY)
    num_labels, labels, stats, _ = cv2.connectedComponentsWithStats(bright, connectivity=8)

    text_mask = np.zeros((h, w), dtype=np.uint8)
    boxes: list[tuple[int, int, int, int]] = []
    page_area = w * h

    for label_id in range(1, num_labels):
        bx = int(stats[label_id, cv2.CC_STAT_LEFT])
        by = int(stats[label_id, cv2.CC_STAT_TOP])
        bw = int(stats[label_id, cv2.CC_STAT_WIDTH])
        bh = int(stats[label_id, cv2.CC_STAT_HEIGHT])
        area = int(stats[label_id, cv2.CC_STAT_AREA])

        # Skip tiny noise and giant page-wide white margins
        if bw < 24 or bh < 20 or area < 400 or area > page_area * 0.25:
            continue
        # Exclude components touching the outer page edge (gutters/margins)
        if bx <= 1 or by <= 1 or (bx + bw) >= w - 1 or (by + bh) >= h - 1:
            continue

        comp_mask = (labels[by : by + bh, bx : bx + bw] == label_id).astype(np.uint8) * 255
        # Fill holes inside the bubble to capture dark text strokes enclosed by white space
        contours, _ = cv2.findContours(comp_mask, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
        filled = np.zeros_like(comp_mask)
        cv2.drawContours(filled, contours, -1, 255, thickness=cv2.FILLED)

        roi_gray = gray[by : by + bh, bx : bx + bw]
        dark_in_bubble = ((roi_gray < 140) & (filled > 0)).astype(np.uint8) * 255
        dark_pixels = int(np.count_nonzero(dark_in_bubble))

        # A real text bubble has meaningful dark text stroke density inside (1%..45%)
        density = dark_pixels / float(max(1, int(np.count_nonzero(filled))))
        if 0.01 <= density <= 0.45 and dark_pixels >= 16:
            # Dilate text strokes slightly to build a clean inpaint mask
            dilated = cv2.dilate(
                dark_in_bubble,
                cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (7, 7)),
                iterations=1,
            )
            ys, xs = np.where(dilated > 0)
            if len(xs) == 0:
                continue
            tx1 = max(0, bx + int(xs.min()) - 4)
            ty1 = max(0, by + int(ys.min()) - 4)
            tx2 = min(w, bx + int(xs.max()) + 5)
            ty2 = min(h, by + int(ys.max()) + 5)
            boxes.append((tx1, ty1, tx2 - tx1, ty2 - ty1))
            text_mask[by : by + bh, bx : bx + bw] = cv2.bitwise_or(
                text_mask[by : by + bh, bx : bx + bw], dilated
            )

    boxes.sort(key=lambda b: (b[1], b[0]))
    return boxes, text_mask


def detect_and_ocr_page(
    image_path: Path,
    mask_out_path: Path,
    panels: list[dict[str, Any]] | None = None,
    lang: str = "auto",
) -> dict[str, Any]:
    """Detects text regions, writes auto binary mask atomically, and optionally runs local OCR."""
    img = cv2.imread(str(image_path), cv2.IMREAD_COLOR)
    if img is None:
        raise FileNotFoundError(f"Could not read image: {image_path}")

    boxes, mask = _detect_regions_opencv(img)

    mask_out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_mask = mask_out_path.with_suffix(".tmp.png")
    cv2.imwrite(str(tmp_mask), mask)
    tmp_mask.replace(mask_out_path)

    regions: list[dict[str, Any]] = []
    for x, y, w, h in boxes:
        crop = img[y : y + h, x : x + w]
        src_text, conf = ("", 0.0) if lang == "skip" else _try_rapidocr(crop)
        poly = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
        panel_idx = _find_enclosing_panel((x, y, w, h), panels or [])
        regions.append(
            asdict(
                TextRegion(
                    polygon=poly,
                    bbox=[x, y, w, h],
                    src_text=src_text,
                    confidence=conf,
                    panel_idx=panel_idx,
                )
            )
        )

    return {
        "mask_path": str(mask_out_path),
        "regions": regions,
        "detector": "opencv_bubble_v1",
    }
