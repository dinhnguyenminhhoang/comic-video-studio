"""Free Vietnamese neural TTS worker module (Plan Section 8 & 13).

The selected Edge or VieNeu engine must produce the selected voice.
Engine failures are reported; no other engine or placeholder audio is substituted.
"""

from __future__ import annotations

import asyncio
from contextlib import redirect_stdout
import importlib.metadata
import importlib.util
import json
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
    """Strips markdown formatting characters that sound unnatural when read aloud."""
    cleaned = text.replace("**", "").replace("__", "").replace("`", "").replace("#", "")
    return " ".join(cleaned.split()).strip()


def _wav_duration_ms(path: Path) -> int:
    with wave.open(str(path), "rb") as wf:
        frames = wf.getnframes()
        rate = wf.getframerate() or 48000
        return int(round((frames / float(rate)) * 1000.0))


def _resolve_ffmpeg() -> str | None:
    return shutil.which("ffmpeg")


def _try_edge_tts(text: str, out_path: Path, voice: str, speed: float, pitch: float = 0.0, volume: float = 1.0) -> int:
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
        tmp_mp3.unlink(missing_ok=True)
        raise RuntimeError(f"Edge TTS ({voice_id}) thất bại: {exc}") from exc


def _try_vieneu_tts(text: str, out_path: Path, voice: str | None = None) -> int:
    """Synthesizes offline Vietnamese speech via `pnnbao97/VieNeu-TTS` (`pip install vieneu`)."""
    global _VIENEU_INSTANCE
    try:
        # Third-party SDK diagnostics must never corrupt stdout's JSON Lines protocol.
        with redirect_stdout(sys.stderr):
            from vieneu import Vieneu  # type: ignore[import-not-found]

            if _VIENEU_INSTANCE is None:
                _VIENEU_INSTANCE = Vieneu(mode="v3turbo", backend="onnx")

            out_path.parent.mkdir(parents=True, exist_ok=True)
            tmp = out_path.with_suffix(".tmp.wav")
            if voice is not None:
                available = {voice_id for _, voice_id in _VIENEU_INSTANCE.list_preset_voices()}
                if voice not in available:
                    raise ValueError(f"Giọng VieNeu không có trong bản SDK này: {voice}")
            audio = _VIENEU_INSTANCE.infer(text=text, **({"voice": voice} if voice else {}))
            _VIENEU_INSTANCE.save(audio, str(tmp))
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
) -> dict[str, Any]:
    """Use exactly the selected engine and never cache a different voice as a success."""
    clean_text = _clean_text_for_tts(text) or text
    voice = _normalized_voice(voice)
    if voice == "vieneu" or voice.startswith("vieneu:"):
        preset = voice.split(":", 1)[1] if ":" in voice else None
        duration_ms = _try_vieneu_tts(clean_text, out_path, voice=preset)
        engine = "vieneu_tts"
    else:
        duration_ms = _try_edge_tts(clean_text, out_path, voice=voice, speed=speed, pitch=pitch, volume=volume)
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
