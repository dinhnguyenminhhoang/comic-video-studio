"""Local Vietnamese TTS worker module (Plan Section 8 & 13).

Supports:
1. VieNeu-TTS / ONNX Vietnamese engine when installed in the worker environment.
2. Windows SAPI (PowerShell System.Speech) fallback on Windows when no neural weights
   are downloaded yet.
3. Deterministic WAV synthesis fallback for automated tests / headless CI.
"""

from __future__ import annotations

import logging
import math
import struct
import subprocess
import sys
import wave
from pathlib import Path
from typing import Any

logger = logging.getLogger("comic_worker.tts")


def _write_fallback_wav(out_path: Path, text: str, speed: float = 1.0) -> int:
    """Generates a valid 48 kHz mono 16-bit PCM WAV sized proportionally to text length."""
    sample_rate = 48000
    words = max(1, len(text.split()))
    # ~2.6 words/sec Vietnamese narration baseline
    duration_sec = max(0.6, min(30.0, (words / 2.6) / max(0.5, speed)))
    n_samples = int(sample_rate * duration_sec)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_path.with_suffix(".tmp.wav")
    with wave.open(str(tmp), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        # Write gentle low-amplitude silence so audio track is valid PCM without harsh noise
        frames = bytearray(n_samples * 2)
        for i in range(min(sample_rate // 10, n_samples)):
            val = int(120 * math.sin(2.0 * math.pi * 220.0 * i / sample_rate))
            struct.pack_into("<h", frames, i * 2, val)
        wf.writeframes(bytes(frames))
    tmp.replace(out_path)
    return int(round(duration_sec * 1000))


def _wav_duration_ms(path: Path) -> int:
    with wave.open(str(path), "rb") as wf:
        frames = wf.getnframes()
        rate = wf.getframerate() or 48000
        return int(round((frames / float(rate)) * 1000.0))


def _try_windows_sapi(text: str, out_path: Path, speed: float) -> int | None:
    if sys.platform != "win32":
        return None
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_path.with_suffix(".tmp.wav")
    # SAPI rate is integer -10..10
    sapi_rate = max(-10, min(10, int(round((speed - 1.0) * 5.0))))
    safe_text = text.replace("'", "''")
    safe_out = str(tmp).replace("'", "''")
    ps_script = (
        "Add-Type -AssemblyName System.Speech; "
        "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
        f"$s.Rate = {sapi_rate}; "
        f"$s.SetOutputToWaveFile('{safe_out}'); "
        f"$s.Speak('{safe_text}'); "
        "$s.Dispose();"
    )
    try:
        subprocess.run(
            ["powershell", "-NoProfile", "-Command", ps_script],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=30,
        )
        if tmp.exists() and tmp.stat().st_size > 44:
            tmp.replace(out_path)
            return _wav_duration_ms(out_path)
    except Exception as exc:
        logger.warning("Windows SAPI TTS failed (%s); falling back to placeholder WAV", exc)
        if tmp.exists():
            tmp.unlink(missing_ok=True)
    return None


def synthesize_local_tts(
    text: str,
    out_path: Path,
    voice: str = "default",
    speed: float = 1.0,
    allow_system_sapi: bool = True,
) -> dict[str, Any]:
    """Synthesizes a WAV file for one script segment using the best available local engine."""
    engine = "fallback_wav"
    duration_ms: int | None = None

    # Hook for VieNeu-TTS ONNX when installed in worker venv
    try:
        import vieneu_tts  # type: ignore[import-not-found]

        out_path.parent.mkdir(parents=True, exist_ok=True)
        tmp = out_path.with_suffix(".tmp.wav")
        vieneu_tts.synthesize_to_file(text=text, output_path=str(tmp), voice=voice, speed=speed)
        if tmp.exists():
            tmp.replace(out_path)
            duration_ms = _wav_duration_ms(out_path)
            engine = "vieneu_tts"
    except Exception:
        pass

    if duration_ms is None and allow_system_sapi:
        sapi_ms = _try_windows_sapi(text, out_path, speed)
        if sapi_ms is not None:
            duration_ms = sapi_ms
            engine = "windows_sapi"

    if duration_ms is None:
        duration_ms = _write_fallback_wav(out_path, text, speed=speed)
        engine = "fallback_wav"

    return {
        "out": str(out_path),
        "duration_ms": duration_ms,
        "engine": engine,
    }
