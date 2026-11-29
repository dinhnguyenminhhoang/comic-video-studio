"""Free Vietnamese neural TTS worker module (Plan Section 8 & 13).

Priority order:
1. Microsoft Edge Neural TTS (`rany2/edge-tts`) — FREE, natural Vietnamese voices:
   - `vi-VN-NamMinhNeural` (classic YouTube comic review male narrator)
   - `vi-VN-HoaiMyNeural` (natural female narrator)
2. VieNeu-TTS (`pnnbao97/VieNeu-TTS`, `pip install vieneu`) — Apache-2.0 offline ONNX CPU.
3. Windows SAPI / deterministic WAV fallback when offline without VieNeu-TTS.
"""

from __future__ import annotations

import asyncio
import logging
import math
import shutil
import struct
import subprocess
import sys
import wave
from pathlib import Path
from typing import Any

logger = logging.getLogger("comic_worker.tts")

_VIENEU_INSTANCE: Any = None


def _clean_text_for_tts(text: str) -> str:
    """Strips markdown formatting characters that sound unnatural when read aloud."""
    cleaned = text.replace("**", "").replace("__", "").replace("`", "").replace("#", "")
    return " ".join(cleaned.split()).strip()


def _write_fallback_wav(out_path: Path, text: str, speed: float = 1.0) -> int:
    """Generates a valid 48 kHz mono 16-bit PCM WAV sized proportionally to text length."""
    sample_rate = 48000
    words = max(1, len(text.split()))
    duration_sec = max(0.6, min(30.0, (words / 2.6) / max(0.5, speed)))
    n_samples = int(sample_rate * duration_sec)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_path.with_suffix(".tmp.wav")
    with wave.open(str(tmp), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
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


def _resolve_ffmpeg() -> str | None:
    return shutil.which("ffmpeg")


def _try_edge_tts(text: str, out_path: Path, voice: str, speed: float, pitch: float = 0.0, volume: float = 1.0) -> int | None:
    """Synthesizes natural Vietnamese speech via Microsoft Edge Neural TTS (`edge-tts`)."""
    try:
        import edge_tts  # type: ignore[import-not-found]
    except Exception:
        return None

    # Map friendly aliases to real Vietnamese neural voice IDs
    voice_id = voice.strip()
    if voice_id in ("", "default", "alloy", "nam", "namminh", "vi-VN-NamMinhNeural"):
        voice_id = "vi-VN-NamMinhNeural"
    elif voice_id in ("nu", "hoaimy", "nova", "vi-VN-HoaiMyNeural"):
        voice_id = "vi-VN-HoaiMyNeural"
    elif not voice_id.startswith("vi-") and "-" not in voice_id:
        voice_id = "vi-VN-NamMinhNeural"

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
            return None

        ffmpeg = _resolve_ffmpeg()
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
        logger.warning("edge-tts failed (%s); falling back to next local engine", exc)
        tmp_mp3.unlink(missing_ok=True)
        return None


def _try_vieneu_tts(text: str, out_path: Path) -> int | None:
    """Synthesizes offline Vietnamese speech via `pnnbao97/VieNeu-TTS` (`pip install vieneu`)."""
    global _VIENEU_INSTANCE
    try:
        from vieneu import Vieneu  # type: ignore[import-not-found]

        if _VIENEU_INSTANCE is None:
            _VIENEU_INSTANCE = Vieneu()

        out_path.parent.mkdir(parents=True, exist_ok=True)
        tmp = out_path.with_suffix(".tmp.wav")
        audio = _VIENEU_INSTANCE.infer(text=text)
        _VIENEU_INSTANCE.save(audio, str(tmp))
        if tmp.exists() and tmp.stat().st_size > 44:
            tmp.replace(out_path)
            return _wav_duration_ms(out_path)
    except Exception as exc:
        logger.debug("VieNeu-TTS unavailable or failed: %s", exc)
    return None


def _try_windows_sapi(text: str, out_path: Path, speed: float) -> int | None:
    if sys.platform != "win32":
        return None
    out_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_path.with_suffix(".tmp.wav")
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
        tmp.unlink(missing_ok=True)
    return None


def synthesize_local_tts(
    text: str,
    out_path: Path,
    voice: str = "vi-VN-NamMinhNeural",
    speed: float = 1.15,
    allow_system_sapi: bool = True,
    pitch: float = 0.0,
    volume: float = 1.0,
) -> dict[str, Any]:
    """Synthesizes a WAV file for one script segment using the best available free engine."""
    clean_text = _clean_text_for_tts(text) or text
    engine = "fallback_wav"
    duration_ms: int | None = None

    # Allow explicitly forcing offline VieNeu-TTS via voice="vieneu"
    if voice.strip().lower() == "vieneu":
        duration_ms = _try_vieneu_tts(clean_text, out_path)
        if duration_ms is not None:
            engine = "vieneu_tts"

    # Primary free high-quality Vietnamese narrator: Microsoft Edge Neural TTS
    if duration_ms is None and allow_system_sapi:
        duration_ms = _try_edge_tts(clean_text, out_path, voice=voice, speed=speed, pitch=pitch, volume=volume)
        if duration_ms is not None:
            engine = "edge_tts"

    # Offline fallback: VieNeu-TTS if installed
    if duration_ms is None and allow_system_sapi:
        duration_ms = _try_vieneu_tts(clean_text, out_path)
        if duration_ms is not None:
            engine = "vieneu_tts"

    # Last-resort Windows SAPI
    if duration_ms is None and allow_system_sapi:
        duration_ms = _try_windows_sapi(clean_text, out_path, speed=speed)
        if duration_ms is not None:
            engine = "windows_sapi"

    if duration_ms is None:
        duration_ms = _write_fallback_wav(out_path, clean_text, speed=speed)
        engine = "fallback_wav"

    return {
        "out": str(out_path),
        "duration_ms": duration_ms,
        "engine": engine,
    }
