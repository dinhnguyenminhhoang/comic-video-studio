"""VieNeu chunks from multiple requests, one model, and one ordered batch."""
from __future__ import annotations

from collections import defaultdict
from contextlib import redirect_stdout
from pathlib import Path
import gc
import sys
from typing import Any

from . import tts_local as local


def _infer(model: Any, texts: list[str], voice: str | None, size: int, temp: float) -> list[Any]:
    kwargs = dict(
        texts=texts, batch_size=size, temperature=temp,
        top_k=local._VIENEU_TOP_K, top_p=local._VIENEU_TOP_P,
        repetition_penalty=local._VIENEU_REP_PENALTY, apply_watermark=False,
    )
    if voice:
        kwargs["voice"] = voice
    # Retry GPU memory pressure in the SAME model at a smaller batch size.
    # Never create one model per input item.
    while True:
        try:
            out = model.infer_batch(**kwargs)
            if len(out) != len(texts):
                raise RuntimeError("VieNeu trả sai số chunk trong lô.")
            return out
        except RuntimeError as exc:
            if not any(t in str(exc).lower() for t in ("out of memory", "cuda")) or size == 1:
                raise
            size = max(1, size // 2)
            kwargs["batch_size"] = size
            local._clear_cuda_cache()
            print(f"[VieNeu] Giảm lô xuống {size} do thiếu VRAM.", file=sys.stderr)


def synthesize_batch(items: list[dict[str, Any]], batch_size: int = 4) -> dict[str, Any]:
    import numpy as np

    if not items or len(items) > 4:
        raise ValueError("Lô VieNeu cần từ 1 đến 4 yêu cầu.")
    ids = [str(i["id"]) for i in items]
    if len(set(ids)) != len(ids):
        raise ValueError("Lô VieNeu có mã yêu cầu trùng.")
    size = max(1, min(4, int(batch_size)))
    results: dict[str, dict[str, Any]] = {}
    requests: dict[str, dict[str, Any]] = {}
    groups: dict[str | None, list[tuple[str, int, str]]] = defaultdict(list)
    paths: set[str] = set()
    for item, ident in zip(items, ids):
        try:
            p = item["params"]
            voice = local._normalized_voice(str(p.get("voice", "vieneu")))
            if voice != "vieneu" and not voice.startswith("vieneu:"):
                raise ValueError("Lô VieNeu không nhận giọng Edge.")
            text = local._clean_text_for_tts(str(p["text"])).strip()
            if not text:
                raise ValueError("Đoạn lời đọc rỗng.")
            out = Path(p["out"])
            canonical = str(out.resolve()).casefold()
            if canonical in paths:
                raise ValueError("Hai đoạn có cùng đường dẫn audio.")
            paths.add(canonical)
            chunks = local._split_vieneu_chunks(text, max_chars=210)
            preset = voice.split(":", 1)[1] if ":" in voice else None
            requests[ident] = dict(out=out, voice=voice, chunks=chunks, audio=[None] * len(chunks))
            groups[preset].extend((ident, idx, chunk) for idx, chunk in enumerate(chunks))
        except Exception as exc:
            results[ident] = {"id": ident, "ok": False, "error": str(exc)}

    if not requests:
        return {"results": [results[i] for i in ids]}

    with redirect_stdout(sys.stderr):
        if local._VIENEU_INSTANCE is None:
            local._VIENEU_INSTANCE = local._create_vieneu_instance()
        model = local._VIENEU_INSTANCE
        reset_worker = False
        rate = int(getattr(model, "sample_rate", 48_000) or 48_000)
        for voice, jobs in groups.items():
            pending = jobs
            fallback: dict[tuple[str, int], tuple[int, Any]] = {}
            issues: dict[tuple[str, int], str] = {}
            fatal = {"audio rỗng", "audio chứa giá trị NaN/Inf", "audio quá nhỏ hoặc câm"}
            for attempt, temp in enumerate(local._VIENEU_ATTEMPT_TEMPS):
                if not pending:
                    break
                next_round = []
                # Process in bounded waves, keeping good chunks even if another
                # wave fails. infer_batch shares one voice reference per call.
                for start in range(0, len(pending), size):
                    wave = pending[start:start + size]
                    if reset_worker:
                        for ident, _, _ in wave:
                            results[ident] = {"id": ident, "ok": False,
                                "error": "Worker GPU cần khởi động lại sau lỗi CUDA."}
                        continue
                    try:
                        local._seed_numpy(voice, "\n".join(j[2] for j in wave), attempt)
                        audios = _infer(model, [j[2] for j in wave], voice, size, temp)
                    except Exception as exc:
                        if "cuda" in str(exc).lower() or "out of memory" in str(exc).lower():
                            reset_worker = True
                        for ident, _, _ in wave:
                            results[ident] = {"id": ident, "ok": False, "error": str(exc)}
                        continue
                    for (ident, index, text), audio in zip(wave, audios):
                        if ident in results:
                            continue
                        issue = local._audio_quality_issue(audio, rate, text)
                        key = ident, index
                        if issue is None:
                            requests[ident]["audio"][index] = local._safe_peak_normalize(audio, rate)
                        else:
                            issues[key] = issue
                            if issue not in fatal:
                                score = local._issue_penalty(issue)
                                if key not in fallback or score < fallback[key][0]:
                                    fallback[key] = score, local._safe_peak_normalize(audio, rate)
                            next_round.append((ident, index, text))
                pending = next_round
            for ident, index, _ in pending:
                if (ident, index) in fallback:
                    requests[ident]["audio"][index] = fallback[(ident, index)][1]
                else:
                    results[ident] = {"id": ident, "ok": False,
                                     "error": "VieNeu tạo chunk lỗi: " + issues.get((ident, index), "không rõ")}

        for ident, req in requests.items():
            if ident in results:
                continue
            tmp = req["out"].with_suffix(".batch.tmp.wav")
            try:
                if any(a is None for a in req["audio"]):
                    raise RuntimeError("Thiếu chunk, không lưu đoạn audio chưa hoàn chỉnh.")
                parts = []
                for audio in req["audio"]:
                    if parts:
                        parts.append(np.zeros(int(rate * 0.18), dtype=np.float32))
                    parts.append(local._apply_cosine_edge_fades(np.asarray(audio).reshape(-1), rate, fade_ms=8))
                parts.append(np.zeros(int(rate * 0.06), dtype=np.float32))
                audio = local._safe_peak_normalize(np.concatenate(parts), rate)
                req["out"].parent.mkdir(parents=True, exist_ok=True)
                model.save(audio, str(tmp))
                duration = local._wav_duration_ms(tmp)
                if duration <= 0:
                    raise RuntimeError("Audio tạo ra rỗng.")
                tmp.replace(req["out"])
                results[ident] = {"id": ident, "ok": True, "data": {
                    "out": str(req["out"]), "duration_ms": duration,
                    "engine": "vieneu_tts", "voice": req["voice"], "engine_policy": "strict-v1",
                }}
            except Exception as exc:
                tmp.unlink(missing_ok=True)
                results[ident] = {"id": ident, "ok": False, "error": str(exc)}
        gc.collect()
    return {"results": [results[i] for i in ids], "reset_worker": reset_worker}
