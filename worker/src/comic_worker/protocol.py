"""JSON Lines stdin/stdout protocol loop for the long-lived image worker.

Protocol rules (Plan Section 7):
- Stdout is strictly reserved for JSON Lines protocol messages.
- All diagnostic logs MUST go to stderr so stdout JSON is never corrupted.
- Images are passed by file path, never raw bytes over pipes.
"""

from __future__ import annotations

import json
import logging
import sys
import time
from pathlib import Path
from typing import Any, Callable, TextIO

from comic_worker import __version__

logger = logging.getLogger("comic_worker")


def configure_logging() -> None:
    logging.basicConfig(
        stream=sys.stderr,
        level=logging.INFO,
        format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
    )


def detect_device() -> tuple[str, int | None]:
    """Detect available inference device without importing heavy ML stacks eagerly."""
    try:
        import onnxruntime as ort  # type: ignore[import-not-found]

        providers = ort.get_available_providers()
        if "CUDAExecutionProvider" in providers:
            return "cuda", None
        if "DmlExecutionProvider" in providers:
            return "directml", None
    except Exception:
        pass
    return "cpu", None


def emit(stream: TextIO, payload: dict[str, Any]) -> None:
    stream.write(json.dumps(payload, ensure_ascii=False) + "\n")
    stream.flush()


def _write_json_atomic(out_path: Path, payload: dict[str, Any]) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = out_path.with_suffix(out_path.suffix + ".tmp")
    tmp_path.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")
    tmp_path.replace(out_path)


def handle_ping(_params: dict[str, Any]) -> dict[str, Any]:
    return {"pong": True, "ts": time.time()}


def handle_split_panels(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.panels import split_panels

    image_path = Path(params["image"])
    reading_dir = str(params.get("reading_dir", "rtl"))
    panels = split_panels(image_path, reading_dir=reading_dir)
    if params.get("out"):
        _write_json_atomic(Path(params["out"]), {"image": str(image_path), "panels": panels})
    return {"panels": panels}


def handle_ocr_page(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.text_detect import detect_and_ocr_page

    image_path = Path(params["image"])
    out_path = Path(params["out"])
    mask_out = Path(params.get("mask_out") or out_path.with_suffix(".mask.png"))
    lang = str(params.get("lang", "auto"))
    panels = params.get("panels") or []
    models_dir = Path(params["models_dir"]) if params.get("models_dir") else None

    res = detect_and_ocr_page(
        image_path=image_path,
        mask_out_path=mask_out,
        panels=panels,
        lang=lang,
        models_dir=models_dir,
    )
    payload = {
        "image": str(image_path),
        "lang": lang,
        "detector": res["detector"],
        "mask_path": res["mask_path"],
        "regions": res["regions"],
    }
    _write_json_atomic(out_path, payload)
    return {
        "out": str(out_path),
        "mask_path": res["mask_path"],
        "regions": res["regions"],
    }


def handle_inpaint_page(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.inpaint import inpaint_page

    image_path = Path(params["image"])
    out_path = Path(params["out"])
    auto_mask = Path(params["auto_mask"]) if params.get("auto_mask") else None
    user_mask = Path(params["user_mask"]) if params.get("user_mask") else None
    use_user_mask_only = bool(params.get("use_user_mask_only", False))
    models_dir = Path(params["models_dir"]) if params.get("models_dir") else None
    max_tile_size = int(params.get("max_tile_size", 1024))

    return inpaint_page(
        image_path=image_path,
        out_path=out_path,
        auto_mask_path=auto_mask,
        user_mask_path=user_mask,
        use_user_mask_only=use_user_mask_only,
        models_dir=models_dir,
        max_tile_size=max_tile_size,
    )


def handle_tts_synthesize(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.tts_local import synthesize_local_tts

    text = str(params["text"])
    out_path = Path(params["out"])
    voice = str(params.get("voice", "default"))
    speed = float(params.get("speed", 1.0))
    return synthesize_local_tts(
        text=text,
        out_path=out_path,
        voice=voice,
        speed=speed,
        pitch=float(params.get("pitch", 0.0)),
        volume=float(params.get("volume", 1.0)),
        skip_wav_convert=bool(params.get("skip_wav_convert", False)),
    )


def handle_tts_synthesize_batch(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.tts_batch import synthesize_batch
    return synthesize_batch(params["items"], int(params.get("batch_size", 4)))


def handle_compose_thumbnails(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.thumbnails import compose_thumbnails

    return compose_thumbnails(params)


def handle_tts_list_voices(params: dict[str, Any]) -> dict[str, Any]:
    from comic_worker.tts_local import list_local_tts_voices

    return list_local_tts_voices(str(params.get("engine", "edge")))


METHODS: dict[str, Callable[[dict[str, Any]], dict[str, Any]]] = {
    "compose_thumbnails": handle_compose_thumbnails,
    "ping": handle_ping,
    "split_panels": handle_split_panels,
    "ocr_page": handle_ocr_page,
    "inpaint_page": handle_inpaint_page,
    "tts_synthesize": handle_tts_synthesize,
    "tts_synthesize_batch": handle_tts_synthesize_batch,
    "tts_list_voices": handle_tts_list_voices,
}


def run_loop(stdin: TextIO = sys.stdin, stdout: TextIO = sys.stdout) -> int:
    emit(
        stdout,
        {
            "event": "ready",
            "device": "cpu",
            "vram_free_mb": None,
            "worker_version": __version__,
        },
    )

    for raw_line in stdin:
        line = raw_line.strip()
        if not line:
            continue

        req_id: str | None = None
        try:
            req = json.loads(line)
            req_id = req.get("id")
            method = req.get("method")
            params = req.get("params") or {}

            if method == "shutdown":
                emit(stdout, {"id": req_id, "event": "result", "ok": True, "data": {"bye": True}})
                return 0

            handler = METHODS.get(method)
            if handler is None:
                emit(
                    stdout,
                    {
                        "id": req_id,
                        "event": "error",
                        "code": "UNKNOWN_METHOD",
                        "retryable": False,
                        "msg": f"Unsupported method: {method}",
                    },
                )
                continue

            data = handler(params)
            emit(stdout, {"id": req_id, "event": "result", "ok": True, "data": data})
        except FileNotFoundError as exc:
            emit(
                stdout,
                {
                    "id": req_id,
                    "event": "error",
                    "code": "FILE_NOT_FOUND",
                    "retryable": False,
                    "msg": str(exc),
                },
            )
        except Exception as exc:
            logger.exception("Unhandled error processing request %s", req_id)
            emit(
                stdout,
                {
                    "id": req_id,
                    "event": "error",
                    "code": "INTERNAL_ERROR",
                    "retryable": True,
                    "msg": str(exc),
                },
            )

    return 0
