"""Tile-based text removal (inpainting) optimized for 4 GB VRAM (RTX 3050).

Plan Section 7:
- Only processes padded crop tiles around masked regions, clamped to `max_tile_size` (1024-1536 px).
- If ONNX LaMa weights (`big-lama.onnx`) exist in `models_dir`, runs ONNX Runtime with
  automatic OOM retry by halving tile size (1024 -> 768 -> 512).
- Falls back cleanly to OpenCV Telea inpainting when ONNX LaMa weights are not downloaded yet.
- Writes output PNG atomically (`*.tmp.png` -> rename) without ever modifying the source page.
"""

from __future__ import annotations

import logging
from pathlib import Path
from typing import Any

import cv2
import numpy as np

logger = logging.getLogger("comic_worker.inpaint")

_LAMA_SESSION: Any = None
_LAMA_MODEL_PATH: Path | None = None


def _load_lama_session(models_dir: Path | None) -> Any | None:
    global _LAMA_SESSION, _LAMA_MODEL_PATH
    if models_dir is None:
        return None

    candidate = models_dir / "big-lama.onnx"
    if not candidate.exists():
        return None
    if _LAMA_SESSION is not None and _LAMA_MODEL_PATH == candidate:
        return _LAMA_SESSION

    try:
        import onnxruntime as ort  # type: ignore[import-not-found]

        providers = ort.get_available_providers()
        preferred = [
            p
            for p in ("CUDAExecutionProvider", "DmlExecutionProvider", "CPUExecutionProvider")
            if p in providers
        ]
        _LAMA_SESSION = ort.InferenceSession(str(candidate), providers=preferred)
        _LAMA_MODEL_PATH = candidate
        logger.info("Loaded ONNX LaMa model from %s using %s", candidate, preferred)
        return _LAMA_SESSION
    except Exception as exc:
        logger.warning("Failed to load ONNX LaMa (%s); falling back to OpenCV: %s", candidate, exc)
        return None


def _inpaint_tile_lama(session: Any, tile_bgr: np.ndarray, mask_u8: np.ndarray) -> np.ndarray:
    """Runs ONNX LaMa on a single tile (resized to multiples of 8)."""
    th, tw = tile_bgr.shape[:2]
    pad_h = (8 - (th % 8)) % 8
    pad_w = (8 - (tw % 8)) % 8

    rgb = cv2.cvtColor(tile_bgr, cv2.COLOR_BGR2RGB)
    if pad_h or pad_w:
        rgb = cv2.copyMakeBorder(rgb, 0, pad_h, 0, pad_w, cv2.BORDER_REFLECT_101)
        mask_padded = cv2.copyMakeBorder(mask_u8, 0, pad_h, 0, pad_w, cv2.BORDER_CONSTANT, value=0)
    else:
        mask_padded = mask_u8

    img_tensor = np.transpose(rgb.astype(np.float32) / 255.0, (2, 0, 1))[None, ...]
    mask_tensor = (mask_padded > 127).astype(np.float32)[None, None, ...]

    inputs = {
        session.get_inputs()[0].name: img_tensor,
        session.get_inputs()[1].name: mask_tensor,
    }
    output = session.run(None, inputs)[0][0]
    out_rgb = np.clip(np.transpose(output, (1, 2, 0)), 0.0, 255.0)
    if out_rgb.max() <= 1.01:
        out_rgb = out_rgb * 255.0
    out_rgb_u8 = out_rgb.astype(np.uint8)[:th, :tw]
    return cv2.cvtColor(out_rgb_u8, cv2.COLOR_RGB2BGR)


def _inpaint_tile_opencv(tile_bgr: np.ndarray, mask_u8: np.ndarray) -> np.ndarray:
    """Fills uniform speech-bubble interiors cleanly; falls back to Navier-Stokes on textured art."""
    mask_bin = (mask_u8 > 127).astype(np.uint8) * 255
    ring = cv2.subtract(
        cv2.dilate(mask_bin, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (9, 9)), iterations=1),
        mask_bin,
    )
    if np.count_nonzero(ring) >= 16:
        ring_pixels = tile_bgr[ring > 0]
        if float(np.std(ring_pixels)) < 14.0:
            fill_bgr = np.median(ring_pixels, axis=0).astype(np.uint8)
            out = tile_bgr.copy()
            out[mask_bin > 0] = fill_bgr
            return out
    return cv2.inpaint(tile_bgr, mask_bin, inpaintRadius=4, flags=cv2.INPAINT_NS)


def _combine_masks(
    h: int,
    w: int,
    auto_mask_path: Path | None,
    user_mask_path: Path | None,
) -> np.ndarray:
    combined = np.zeros((h, w), dtype=np.uint8)
    if auto_mask_path and auto_mask_path.exists():
        m = cv2.imread(str(auto_mask_path), cv2.IMREAD_GRAYSCALE)
        if m is not None:
            if m.shape[:2] != (h, w):
                m = cv2.resize(m, (w, h), interpolation=cv2.INTER_NEAREST)
            combined = cv2.bitwise_or(combined, (m > 127).astype(np.uint8) * 255)

    # User mask supports RGBA paint overlay:
    # - White/red painted pixels add to mask; alpha channel > 0 marks edited regions
    # - For simplicity in Phase 2, user_mask PNG stores final white-on-black mask (255 = erase)
    if user_mask_path and user_mask_path.exists():
        um = cv2.imread(str(user_mask_path), cv2.IMREAD_GRAYSCALE)
        if um is not None:
            if um.shape[:2] != (h, w):
                um = cv2.resize(um, (w, h), interpolation=cv2.INTER_NEAREST)
            # When user explicitly paints/edits mask, merge additive mask pixels
            combined = cv2.bitwise_or(combined, (um > 127).astype(np.uint8) * 255)

    return combined


def inpaint_page(
    image_path: Path,
    out_path: Path,
    auto_mask_path: Path | None = None,
    user_mask_path: Path | None = None,
    use_user_mask_only: bool = False,
    models_dir: Path | None = None,
    max_tile_size: int = 1024,
) -> dict[str, Any]:
    """Inpaints masked text regions using padded tiles around each masked cluster."""
    img = cv2.imread(str(image_path), cv2.IMREAD_COLOR)
    if img is None:
        raise FileNotFoundError(f"Could not read image: {image_path}")

    h, w = img.shape[:2]
    mask = _combine_masks(
        h,
        w,
        None if use_user_mask_only else auto_mask_path,
        user_mask_path,
    )

    result = img.copy()
    engine = "noop"
    tiles_processed = 0

    if np.count_nonzero(mask) > 0:
        session = _load_lama_session(models_dir)
        engine = "lama_onnx" if session is not None else "opencv_telea"

        # Group nearby masks into dilated clusters so each bubble is inpainted in context
        cluster_mask = cv2.dilate(
            mask,
            cv2.getStructuringElement(cv2.MORPH_RECT, (32, 32)),
            iterations=1,
        )
        contours, _ = cv2.findContours(cluster_mask, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
        pad = 64

        for cnt in contours:
            cx, cy, cw, ch = cv2.boundingRect(cnt)
            x1 = max(0, cx - pad)
            y1 = max(0, cy - pad)
            x2 = min(w, cx + cw + pad)
            y2 = min(h, cy + ch + pad)

            tile_img = result[y1:y2, x1:x2]
            tile_mask = mask[y1:y2, x1:x2]
            if np.count_nonzero(tile_mask) == 0:
                continue

            th, tw = tile_img.shape[:2]
            scale = 1.0
            if max(th, tw) > max_tile_size:
                scale = max_tile_size / float(max(th, tw))

            if scale < 1.0:
                sw = max(8, int(tw * scale))
                sh = max(8, int(th * scale))
                work_img = cv2.resize(tile_img, (sw, sh), interpolation=cv2.INTER_AREA)
                work_mask = cv2.resize(tile_mask, (sw, sh), interpolation=cv2.INTER_NEAREST)
            else:
                work_img = tile_img
                work_mask = tile_mask

            if session is not None:
                cleaned_tile = _run_lama_with_oom_fallback(session, work_img, work_mask)
            else:
                cleaned_tile = _inpaint_tile_opencv(work_img, work_mask)

            if scale < 1.0:
                cleaned_tile = cv2.resize(cleaned_tile, (tw, th), interpolation=cv2.INTER_CUBIC)

            # Feathered alpha blend across mask edges while keeping untouched artwork 100% crisp
            alpha_hard = (tile_mask > 127).astype(np.float32)
            alpha_soft = cv2.GaussianBlur(alpha_hard, (3, 3), 0.7)[..., None]
            blended = (
                cleaned_tile.astype(np.float32) * alpha_soft
                + tile_img.astype(np.float32) * (1.0 - alpha_soft)
            )
            result[y1:y2, x1:x2] = np.clip(np.rint(blended), 0, 255).astype(np.uint8)
            tiles_processed += 1

    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_out = out_path.with_suffix(".tmp.png")
    cv2.imwrite(str(tmp_out), result)
    tmp_out.replace(out_path)

    return {
        "out": str(out_path),
        "engine": engine,
        "tiles_processed": tiles_processed,
    }


def _run_lama_with_oom_fallback(
    session: Any, tile_bgr: np.ndarray, mask_u8: np.ndarray
) -> np.ndarray:
    """Retries ONNX LaMa at smaller tile dimensions if GPU OOM occurs, else OpenCV fallback."""
    th, tw = tile_bgr.shape[:2]
    for factor in (1.0, 0.75, 0.5):
        try:
            if factor == 1.0:
                return _inpaint_tile_lama(session, tile_bgr, mask_u8)
            sw = max(16, int(tw * factor))
            sh = max(16, int(th * factor))
            small_img = cv2.resize(tile_bgr, (sw, sh), interpolation=cv2.INTER_AREA)
            small_mask = cv2.resize(mask_u8, (sw, sh), interpolation=cv2.INTER_NEAREST)
            out_small = _inpaint_tile_lama(session, small_img, small_mask)
            return cv2.resize(out_small, (tw, th), interpolation=cv2.INTER_CUBIC)
        except Exception as exc:
            logger.warning("LaMa tile failed at scale %.2f (%s); retrying smaller", factor, exc)
    return _inpaint_tile_opencv(tile_bgr, mask_u8)
