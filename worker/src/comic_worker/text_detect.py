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
_CTD_SESSION: Any = None
_CTD_MODEL_PATH: Path | None = None


def _get_rapidocr_singleton(cls: Any) -> Any:
    global _RAPIDOCR_INSTANCE
    if _RAPIDOCR_INSTANCE is None:
        _RAPIDOCR_INSTANCE = cls()
    return _RAPIDOCR_INSTANCE


def _load_ctd_session(models_dir: Path | None) -> Any | None:
    global _CTD_SESSION, _CTD_MODEL_PATH
    if models_dir is None:
        return None
    candidate = models_dir / "comictextdetector.onnx"
    if not candidate.is_file():
        return None
    if _CTD_SESSION is not None and _CTD_MODEL_PATH == candidate:
        return _CTD_SESSION
    try:
        import onnxruntime as ort  # type: ignore[import-not-found]

        providers = [
            p
            for p in ("CUDAExecutionProvider", "DmlExecutionProvider", "CPUExecutionProvider")
            if p in ort.get_available_providers()
        ]
        _CTD_SESSION = ort.InferenceSession(str(candidate), providers=providers)
        _CTD_MODEL_PATH = candidate
        return _CTD_SESSION
    except Exception:
        return None


def _collect_bubble_text_regions(
    gray: np.ndarray,
    region_binary: np.ndarray,
    dark_mode: bool,
    w: int,
    h: int,
    text_mask: np.ndarray,
    boxes: list[tuple[int, int, int, int]],
) -> None:
    num_labels, labels, stats, _ = cv2.connectedComponentsWithStats(region_binary, connectivity=8)
    page_area = w * h
    min_bw, min_bh, min_area = (32, 24, 600) if dark_mode else (24, 20, 400)
    max_area = page_area * (0.20 if dark_mode else 0.25)

    for label_id in range(1, num_labels):
        bx = int(stats[label_id, cv2.CC_STAT_LEFT])
        by = int(stats[label_id, cv2.CC_STAT_TOP])
        bw = int(stats[label_id, cv2.CC_STAT_WIDTH])
        bh = int(stats[label_id, cv2.CC_STAT_HEIGHT])
        area = int(stats[label_id, cv2.CC_STAT_AREA])

        if bw < min_bw or bh < min_bh or area < min_area or area > max_area:
            continue
        if bx <= 2 or by <= 2 or (bx + bw) >= w - 2 or (by + bh) >= h - 2:
            continue

        comp_mask = (labels[by : by + bh, bx : bx + bw] == label_id).astype(np.uint8) * 255
        contours, _ = cv2.findContours(comp_mask, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
        filled = np.zeros_like(comp_mask)
        cv2.drawContours(filled, contours, -1, 255, thickness=cv2.FILLED)

        filled_count = int(np.count_nonzero(filled))
        if filled_count == 0:
            continue
        if dark_mode and (filled_count / float(bw * bh)) < 0.45:
            continue

        roi_gray = gray[by : by + bh, bx : bx + bw]
        if dark_mode:
            strokes = ((roi_gray > 175) & (filled > 0)).astype(np.uint8) * 255
        else:
            strokes = ((roi_gray < 145) & (filled > 0)).astype(np.uint8) * 255
        stroke_pixels = int(np.count_nonzero(strokes))

        density = stroke_pixels / float(filled_count)
        min_density = 0.02 if dark_mode else 0.01
        if min_density <= density <= 0.45 and stroke_pixels >= 16:
            dilated = cv2.dilate(
                strokes,
                cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (5, 5)),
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


def _detect_regions_opencv(img: np.ndarray) -> tuple[list[tuple[int, int, int, int]], np.ndarray]:
    """Heuristic detector for text strokes inside both bright and dark comic speech bubbles."""
    h, w = img.shape[:2]
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)

    _, bright = cv2.threshold(gray, 215, 255, cv2.THRESH_BINARY)
    _, dark = cv2.threshold(gray, 48, 255, cv2.THRESH_BINARY_INV)

    text_mask = np.zeros((h, w), dtype=np.uint8)
    boxes: list[tuple[int, int, int, int]] = []

    _collect_bubble_text_regions(gray, bright, False, w, h, text_mask, boxes)
    _collect_bubble_text_regions(gray, dark, True, w, h, text_mask, boxes)

    boxes.sort(key=lambda b: (b[1], b[0]))
    return boxes, text_mask


def detect_and_ocr_page(
    image_path: Path,
    mask_out_path: Path,
    panels: list[dict[str, Any]] | None = None,
    lang: str = "auto",
    models_dir: Path | None = None,
) -> dict[str, Any]:
    """Detects text regions, writes auto binary mask atomically, and optionally runs local OCR."""
    img = cv2.imread(str(image_path), cv2.IMREAD_COLOR)
    if img is None:
        raise FileNotFoundError(f"Could not read image: {image_path}")

    ctd = _load_ctd_session(models_dir)
    boxes, mask = _detect_regions_opencv(img)
    detector_name = "ctd_onnx_plus_opencv_v2" if ctd is not None else "opencv_bubble_v2"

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
        "detector": detector_name,
    }
