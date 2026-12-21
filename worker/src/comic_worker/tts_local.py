"""Free Vietnamese neural TTS worker module (Plan Section 8 & 13).

The selected Edge or VieNeu engine must produce the selected voice.
Engine failures are reported; no other engine or placeholder audio is substituted.
"""

from __future__ import annotations

import asyncio
from contextlib import redirect_stdout
import hashlib
import importlib.metadata
import importlib.util
import json
import re
import shutil
import subprocess
import sys
import wave
from pathlib import Path
from typing import Any


_VIENEU_INSTANCE: Any = None


def list_local_tts_voices(engine: str) -> dict[str, Any]:
    """Inspect installed presets without importing the SDK or downloading model weights."""
    if engine == "edge":
        return {"engine": engine, "installed": importlib.util.find_spec("edge_tts") is not None,
                "version": None, "default_voice": "vi-VN-NamMinhNeural", "message": None,
                "voices": [{"id": "vi-VN-NamMinhNeural", "name": "Nam Minh", "description": "Nam · Edge miễn phí", "gender": "male"},
                           {"id": "vi-VN-HoaiMyNeural", "name": "Hoài My", "description": "Nữ · Edge miễn phí", "gender": "female"}]}
    if engine != "vieneu":
        raise ValueError(f"Engine local không hợp lệ: {engine}")
    try:
        package = importlib.metadata.distribution("vieneu")
    except importlib.metadata.PackageNotFoundError:
        return {"engine": engine, "installed": False, "version": None, "default_voice": "vieneu", "voices": [],
                "message": "VieNeu chưa được cài trong môi trường Python worker của app. Mục VieNeu trên giao diện chưa phải là bản cài SDK."}
    path = Path(package.locate_file("vieneu")) / "assets" / "voices_v3_turbo.json"
    if not path.is_file():
        return {"engine": engine, "installed": True, "version": package.version, "default_voice": "vieneu", "voices": [],
                "message": "Bản VieNeu đang cài chưa có kho giọng v3 Turbo. Cần cập nhật SDK để chọn từng giọng."}
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    presets = data.get("presets", {})
    voices = [{"id": f"vieneu:{name}", "name": name, "description": preset.get("description", ""),
               "gender": preset.get("gender", "")} for name, preset in presets.items() if isinstance(preset, dict)]
    default = data.get("default_voice")
    default_voice = f"vieneu:{default}" if default in presets else (voices[0]["id"] if voices else "vieneu")
    return {"engine": engine, "installed": True, "version": package.version, "default_voice": default_voice,
            "voices": voices, "message": None if voices else "Kho giọng VieNeu đang cài không có preset nào."}


def _clean_text_for_tts(text: str) -> str:
    """Normalizes punctuation, units and markdown so Vietnamese TTS reads naturally."""
    cleaned = text.replace("**", "").replace("__", "").replace("`", "").replace("#", "")
    cleaned = (
        cleaned.replace("“", '"')
        .replace("”", '"')
        .replace("‘", "'")
        .replace("’", "'")
        .replace("—", ", ")
        .replace("–", ", ")
        .replace("…", ", ")
    )
    cleaned = re.sub(r"(\d+)\s*%", r"\1 phần trăm", cleaned)
    cleaned = re.sub(r"\.{2,}", ", ", cleaned)
    cleaned = re.sub(r"!{2,}", "!", cleaned)
    cleaned = re.sub(r"\?{2,}", "?", cleaned)
    cleaned = re.sub(r"[\[\](){}]", " ", cleaned)
    cleaned = re.sub(r"\s+([,.;:!?])", r"\1", cleaned)
    cleaned = re.sub(r",\s*([,.!?])", r"\1", cleaned)
    cleaned = re.sub(r"([.!?])\s*,+", r"\1", cleaned)
    return " ".join(cleaned.split()).strip()


def _wav_duration_ms(path: Path) -> int:
    with wave.open(str(path), "rb") as wf:
        frames = wf.getnframes()
        rate = wf.getframerate() or 48000
        return int(round((frames / float(rate)) * 1000.0))


def _resolve_ffmpeg() -> str | None:
    return shutil.which("ffmpeg")


def _try_edge_tts(
    text: str,
    out_path: Path,
    voice: str,
    speed: float,
    pitch: float = 0.0,
    volume: float = 1.0,
    skip_wav_convert: bool = False,
) -> int:
    """Synthesizes natural Vietnamese speech via Microsoft Edge Neural TTS (`edge-tts`)."""
    try:
        import edge_tts  # type: ignore[import-not-found]
    except ImportError as exc:
        raise RuntimeError("Edge TTS chưa được cài trong môi trường worker.") from exc

    # Map friendly aliases to real Vietnamese neural voice IDs
    voice_id = _normalized_voice(voice)
    if voice_id == "vieneu" or "-" not in voice_id:
        raise ValueError(f"Giọng Edge không hợp lệ: {voice!r}.")

    pct = int(round((max(0.5, min(2.0, speed)) - 1.0) * 100))
    rate_str = f"{pct:+d}%"

    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_mp3 = out_path.with_suffix(".edge.mp3")

    async def _run() -> None:
        # Edge exposes prosody controls, not natural-language acting instructions.
        pitch_hz = int(round(max(-12.0, min(12.0, pitch)) * 5.0))
        volume_pct = int(round((max(0.0, min(2.0, volume)) - 1.0) * 100))
        comm = edge_tts.Communicate(text=text, voice=voice_id, rate=rate_str,
                                    pitch=f"{pitch_hz:+d}Hz", volume=f"{volume_pct:+d}%")
        await comm.save(str(tmp_mp3))

    try:
        asyncio.run(_run())
        if not tmp_mp3.exists() or tmp_mp3.stat().st_size < 256:
            raise RuntimeError("Dịch vụ không trả về audio hợp lệ.")

        ffmpeg = None if skip_wav_convert else _resolve_ffmpeg()
        if ffmpeg:
            tmp_wav = out_path.with_suffix(".tmp.wav")
            subprocess.run(
                [
                    ffmpeg,
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-i",
                    str(tmp_mp3),
                    "-ar",
                    "48000",
                    "-ac",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    str(tmp_wav),
                ],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=30,
            )
            tmp_mp3.unlink(missing_ok=True)
            tmp_wav.replace(out_path)
            return _wav_duration_ms(out_path)

        # If FFmpeg is not in PATH, store MP3 bytes at out_path (Rust postprocessor handles it)
        tmp_mp3.replace(out_path)
        return max(600, int(round((len(text.split()) / 2.6) * 1000.0 / max(0.5, speed))))
    except Exception as exc:
        tmp_mp3.unlink(missing_ok=True)
        raise RuntimeError(f"Edge TTS ({voice_id}) thất bại: {exc}") from exc


_VIENEU_ATTEMPT_TEMPS = (0.55, 0.45, 0.35, 0.25)
_VIENEU_TOP_K = 15
_VIENEU_TOP_P = 0.88
_VIENEU_REP_PENALTY = 1.15


def _seed_numpy(voice: str | None, text: str, attempt: int) -> None:
    try:
        import numpy as np
    except ImportError:
        return
    digest = hashlib.blake2b(
        f"{voice or ''}|{text}|{attempt}".encode("utf-8"), digest_size=4
    ).digest()
    np.random.seed(int.from_bytes(digest, "little"))


def _audio_quality_issue(audio: Any, sample_rate: int, text: str) -> str | None:
    """Detects empty, silent, NaN/Inf, clipped, crackly, truncated, gapped, or abruptly cut waveforms."""
    if audio is None:
        return "audio rỗng"
    try:
        import numpy as np
    except ImportError:
        return None
    if isinstance(audio, np.ndarray) and audio.size == 0:
        return "audio rỗng"
    try:
        if len(audio) == 0:
            return None
    except TypeError:
        pass
    arr = np.asarray(audio, dtype=np.float32).reshape(-1)
    if arr.size == 0:
        return "audio rỗng"
    if not np.all(np.isfinite(arr)):
        return "audio chứa giá trị NaN/Inf"
    peak = float(np.max(np.abs(arr)))
    rms = float(np.sqrt(np.mean(arr * arr)))
    if peak < 0.015 or rms < 0.003:
        return "audio quá nhỏ hoặc câm"
    sr = max(int(sample_rate or 48_000), 1)
    duration_s = float(arr.size) / float(sr)
    clip_ratio = float(np.mean(np.abs(arr) >= 0.995))
    if peak <= 1.005 and clip_ratio > 0.015:
        return "audio bị méo đỉnh (clipping)"
    if arr.size > 1:
        raw_jumps = int(np.sum(np.abs(np.diff(arr)) > 0.55))
        norm = arr / max(peak, 1e-6)
        norm_jumps = int(np.sum(np.abs(np.diff(norm)) > 0.60))
        jump_limit = max(10, int(duration_s * 5))
        if raw_jumps > jump_limit or norm_jumps > jump_limit:
            return "audio bị rè/nhiễu xung"
    words = len(text.split())
    if words >= 5 and duration_s < max(0.75, words * 0.21):
        return "audio bị cụt bất thường"
    if words >= 4 and duration_s > max(6.0, words * 1.15):
        return "audio bị kéo dài/lặp bất thường"

    win_20 = max(1, int(sr * 0.020))
    if arr.size >= win_20 * 4:
        n_win = arr.size // win_20
        env20 = np.sqrt(np.mean(arr[: n_win * win_20].reshape(n_win, win_20) ** 2, axis=1))
        if float(np.std(env20)) > 0.02:
            active_thresh = max(0.008, peak * 0.04)
            active_idx = np.flatnonzero(env20 > active_thresh)
            if active_idx.size >= 2 and words <= 25:
                interior = env20[int(active_idx[0]) : int(active_idx[-1]) + 1] <= active_thresh
                max_gap_wins = 0
                cur_gap = 0
                for is_sil in interior:
                    if is_sil:
                        cur_gap += 1
                        if cur_gap > max_gap_wins:
                            max_gap_wins = cur_gap
                    else:
                        cur_gap = 0
                if max_gap_wins * 0.020 > 2.2:
                    return "audio bị ngắt quãng bất thường"
            if duration_s >= 0.4 and active_idx.size > 0:
                tail_samples = max(1, int(sr * 0.025))
                tail_rms = float(np.sqrt(np.mean(arr[-tail_samples:] ** 2)))
                active_rms = float(np.mean(env20[active_idx]))
                if tail_rms > active_rms * 0.30:
                    return "audio bị cắt cụt cuối câu"
    return None


def _apply_cosine_edge_fades(arr: Any, sample_rate: int, fade_ms: float) -> Any:
    import numpy as np

    fade_samples = int(round(max(int(sample_rate or 48_000), 1) * (fade_ms / 1000.0)))
    if fade_samples <= 0 or arr.size <= 2 * fade_samples:
        return arr
    ramp = (0.5 * (1.0 - np.cos(np.linspace(0.0, np.pi, fade_samples, dtype=np.float32)))).astype(np.float32)
    out = arr.copy()
    out[:fade_samples] *= ramp
    out[-fade_samples:] *= ramp[::-1]
    return out


def _safe_peak_normalize(audio: Any, sample_rate: int = 48_000) -> Any:
    try:
        if len(audio) == 0:
            return audio
    except TypeError:
        pass
    try:
        import numpy as np
    except ImportError:
        return audio
    arr = np.asarray(audio, dtype=np.float32)
    if arr.size == 0 or not np.all(np.isfinite(arr)):
        return audio
    arr = arr - float(np.mean(arr))
    peak = float(np.max(np.abs(arr)))
    if peak == 0.0:
        return arr
    if peak > 0.94:
        arr = arr * (0.94 / peak)
    return _apply_cosine_edge_fades(arr, sample_rate, fade_ms=6.0)


def _issue_penalty(issue: str) -> int:
    # Lower is less severe; crackle/clipping/truncation are heavily penalized.
    penalties = {
        "audio bị kéo dài/lặp bất thường": 10,
        "audio bị ngắt quãng bất thường": 20,
        "audio bị cắt cụt cuối câu": 35,
        "audio bị cụt bất thường": 50,
        "audio bị méo đỉnh (clipping)": 60,
        "audio bị rè/nhiễu xung": 70,
    }
    return penalties.get(issue, 80)


_VIENEU_MIN_FREE_VRAM_BYTES = 1_050 * 1024 * 1024


def _clear_cuda_cache() -> None:
    try:
        import torch  # type: ignore[import-not-found]

        if torch.cuda.is_available():
            torch.cuda.empty_cache()
    except Exception:
        pass


def _create_vieneu_instance(force_cpu: bool = False) -> Any:
    from vieneu import Vieneu  # type: ignore[import-not-found]

    if not force_cpu:
        try:
            import torch  # type: ignore[import-not-found]

            if torch.cuda.is_available():
                free_vram, _total_vram = torch.cuda.mem_get_info()
                if free_vram >= _VIENEU_MIN_FREE_VRAM_BYTES:
                    print("[VieNeu] Đang dùng GPU CUDA (bfloat16)", file=sys.stderr)
                    return Vieneu(
                        mode="v3turbo",
                        backend="pytorch",
                        device="cuda",
                        dtype="bfloat16",
                        max_batch_size=4,
                        max_streams=4,
                    )
                print(
                    f"[VieNeu] VRAM trống chỉ còn {free_vram / (1024 ** 2):.0f} MB (< 1050 MB), tạm dùng ONNX/CPU.",
                    file=sys.stderr,
                )
        except Exception as gpu_exc:
            print(
                f"[VieNeu] Không khởi tạo được GPU CUDA ({gpu_exc}), chuyển về ONNX/CPU.",
                file=sys.stderr,
            )
            _clear_cuda_cache()
    return Vieneu(mode="v3turbo", backend="onnx", threads=2, max_batch_size=4)


def _split_vieneu_chunks(text: str, max_chars: int = 210) -> list[str]:
    """Split long narration segments into natural 1-2 sentence chunks so VieNeu-TTS never drops trailing clauses."""
    raw_sents = [s.strip() for s in re.split(r"(?<=[.!?])\s+", text.strip()) if s.strip()]
    if not raw_sents:
        return [text.strip()] if text.strip() else []

    # Break any unusually long single sentence (> 260 chars) on semicolon or comma near its midpoint.
    pieces: list[str] = []
    for sent in raw_sents:
        if len(sent) <= 260:
            pieces.append(sent)
            continue
        clauses = [p.strip() for p in re.split(r"(?<=[;,])\s+", sent) if p.strip()]
        if len(clauses) <= 1:
            pieces.append(sent)
            continue
        buf = ""
        for cl in clauses:
            if buf and len(buf) + 1 + len(cl) > max_chars:
                pieces.append(buf)
                buf = cl
            else:
                buf = f"{buf} {cl}".strip() if buf else cl
        if buf:
            pieces.append(buf)

    # Merge tiny adjacent sentences so short lines don't sound choppy.
    chunks: list[str] = []
    cur = ""
    for piece in pieces:
        if cur and len(cur) + 1 + len(piece) > max_chars:
            chunks.append(cur)
            cur = piece
        else:
            cur = f"{cur} {piece}".strip() if cur else piece
    if cur:
        chunks.append(cur)
    return chunks


def _try_vieneu_tts(text: str, out_path: Path, voice: str | None = None) -> int:
    """Synthesizes offline Vietnamese speech via `pnnbao97/VieNeu-TTS` (`pip install vieneu`)."""
    global _VIENEU_INSTANCE
    try:
        # Third-party SDK diagnostics must never corrupt stdout's JSON Lines protocol.
        with redirect_stdout(sys.stderr):
            if _VIENEU_INSTANCE is None:
                _VIENEU_INSTANCE = _create_vieneu_instance()

            out_path.parent.mkdir(parents=True, exist_ok=True)
            tmp = out_path.with_suffix(".tmp.wav")
            if voice is not None:
                available = {voice_id for _, voice_id in _VIENEU_INSTANCE.list_preset_voices()}
                if voice not in available:
                    raise ValueError(f"Giọng VieNeu không có trong bản SDK này: {voice}")

            sample_rate = int(getattr(_VIENEU_INSTANCE, "sample_rate", 48_000) or 48_000)
            chosen_audio: Any = None
            best_fallback: tuple[int, Any] | None = None
            last_issue: str | None = None
            fatal_issues = ("audio rỗng", "audio chứa giá trị NaN/Inf", "audio quá nhỏ hoặc câm")

            def _infer_once(segment_text: str, temp: float, attempt_idx: int) -> Any:
                global _VIENEU_INSTANCE
                _seed_numpy(voice, segment_text, attempt_idx)
                kwargs: dict[str, Any] = {
                    "text": segment_text,
                    "temperature": temp,
                    "top_k": _VIENEU_TOP_K,
                    "top_p": _VIENEU_TOP_P,
                    "repetition_penalty": _VIENEU_REP_PENALTY,
                    "apply_watermark": False,
                }
                if voice:
                    kwargs["voice"] = voice
                try:
                    return _VIENEU_INSTANCE.infer(**kwargs)
                except RuntimeError as exc:
                    msg = str(exc).lower()
                    if getattr(_VIENEU_INSTANCE, "backend", "") == "pytorch" and (
                        "out of memory" in msg or "cuda" in msg
                    ):
                        print(
                            f"[VieNeu] Lỗi CUDA/VRAM ({exc}), tự chuyển về ONNX/CPU và thử lại...",
                            file=sys.stderr,
                        )
                        _VIENEU_INSTANCE = None
                        _clear_cuda_cache()
                        _VIENEU_INSTANCE = _create_vieneu_instance(force_cpu=True)
                        return _VIENEU_INSTANCE.infer(**kwargs)
                    raise

            def _synth_single(seg_text: str, seed_base: int = 0) -> tuple[Any | None, tuple[int, Any] | None, str | None]:
                local_best: tuple[int, Any] | None = None
                local_issue: str | None = None
                for attempt, temp in enumerate(_VIENEU_ATTEMPT_TEMPS):
                    candidate = _infer_once(seg_text, temp, seed_base + attempt)
                    issue = _audio_quality_issue(candidate, sample_rate, seg_text)
                    if issue is None:
                        return _safe_peak_normalize(candidate, sample_rate), local_best, None
                    local_issue = issue
                    print(
                        f"[VieNeu] Lần thử {attempt + 1}/{len(_VIENEU_ATTEMPT_TEMPS)} có vấn đề ({issue}), đang tạo lại...",
                        file=sys.stderr,
                    )
                    if issue not in fatal_issues:
                        score = _issue_penalty(issue)
                        if local_best is None or score < local_best[0]:
                            local_best = (score, _safe_peak_normalize(candidate, sample_rate))
                return None, local_best, local_issue

            # Proactively split long multi-sentence segments up front so VieNeu never drops trailing sentences.
            chunks = _split_vieneu_chunks(text, max_chars=210)
            if len(chunks) >= 2:
                try:
                    import numpy as np

                    joined_parts: list[Any] = []
                    silence_gap = np.zeros(int(sample_rate * 0.18), dtype=np.float32)
                    split_ok = True
                    for c_idx, chunk_text in enumerate(chunks):
                        part_audio, part_fb, part_issue = _synth_single(chunk_text, seed_base=100 + c_idx * 10)
                        if part_audio is None and part_fb is not None:
                            part_audio = part_fb[1]
                        if part_audio is None:
                            last_issue = part_issue
                            split_ok = False
                            break
                        arr_part = np.asarray(part_audio, dtype=np.float32).reshape(-1)
                        if arr_part.size == 0:
                            split_ok = False
                            break
                        if joined_parts:
                            joined_parts.append(silence_gap)
                        joined_parts.append(_apply_cosine_edge_fades(arr_part, sample_rate, fade_ms=8.0))
                    if split_ok and joined_parts:
                        tail_pad = np.zeros(int(sample_rate * 0.06), dtype=np.float32)
                        joined_parts.append(tail_pad)
                        chosen_audio = _safe_peak_normalize(np.concatenate(joined_parts), sample_rate)
                except ImportError:
                    pass

            if chosen_audio is None:
                chosen_audio, best_fallback, last_issue = _synth_single(text, seed_base=0)
                if chosen_audio is None and best_fallback is not None:
                    chosen_audio = best_fallback[1]
                if chosen_audio is None:
                    raise RuntimeError(
                        f"VieNeu tạo audio lỗi sau {len(_VIENEU_ATTEMPT_TEMPS)} lần thử: {last_issue or 'không rõ lỗi'}"
                    )
                try:
                    import numpy as np

                    arr_chosen = np.asarray(chosen_audio, dtype=np.float32).reshape(-1)
                    if arr_chosen.size > 0:
                        tail_pad = np.zeros(int(sample_rate * 0.06), dtype=np.float32)
                        chosen_audio = np.concatenate([arr_chosen, tail_pad])
                except ImportError:
                    pass

            _VIENEU_INSTANCE.save(chosen_audio, str(tmp))
            if getattr(_VIENEU_INSTANCE, "backend", "") == "pytorch":
                _clear_cuda_cache()
        if tmp.exists() and tmp.stat().st_size > 44:
            tmp.replace(out_path)
            return _wav_duration_ms(out_path)
        raise RuntimeError("VieNeu không trả về WAV hợp lệ.")
    except Exception as exc:
        raise RuntimeError(f"VieNeu-TTS thất bại; hãy kiểm tra VieNeu trong môi trường worker: {exc}") from exc


def _normalized_voice(voice: str) -> str:
    if voice.strip().lower().startswith("vieneu:"):
        preset = voice.strip().split(":", 1)[1].strip()
        if not preset:
            raise ValueError("Hãy chọn một giọng VieNeu cụ thể.")
        return f"vieneu:{preset}"
    aliases = {
        "": "vi-VN-NamMinhNeural", "default": "vi-VN-NamMinhNeural", "alloy": "vi-VN-NamMinhNeural",
        "nam": "vi-VN-NamMinhNeural", "namminh": "vi-VN-NamMinhNeural", "vi-vn-namminhneural": "vi-VN-NamMinhNeural",
        "nu": "vi-VN-HoaiMyNeural", "hoaimy": "vi-VN-HoaiMyNeural", "nova": "vi-VN-HoaiMyNeural", "vi-vn-hoaimyneural": "vi-VN-HoaiMyNeural",
        "vieneu": "vieneu",
    }
    return aliases.get(voice.strip().lower(), voice.strip())


def synthesize_local_tts(
    text: str,
    out_path: Path,
    voice: str = "vi-VN-NamMinhNeural",
    speed: float = 1.15,
    pitch: float = 0.0,
    volume: float = 1.0,
    skip_wav_convert: bool = False,
) -> dict[str, Any]:
    """Use exactly the selected engine and never cache a different voice as a success."""
    clean_text = _clean_text_for_tts(text) or text
    voice = _normalized_voice(voice)
    if voice == "vieneu" or voice.startswith("vieneu:"):
        preset = voice.split(":", 1)[1] if ":" in voice else None
        duration_ms = _try_vieneu_tts(clean_text, out_path, voice=preset)
        engine = "vieneu_tts"
    else:
        duration_ms = _try_edge_tts(
            clean_text,
            out_path,
            voice=voice,
            speed=speed,
            pitch=pitch,
            volume=volume,
            skip_wav_convert=skip_wav_convert,
        )
        engine = "edge_tts"
    if duration_ms is None or duration_ms <= 0 or not out_path.is_file():
        raise RuntimeError(f"{engine} không tạo được audio của giọng {voice}.")

    return {
        "out": str(out_path),
        "duration_ms": duration_ms,
        "engine": engine,
        "voice": voice,
        "engine_policy": "strict-v1",
    }
