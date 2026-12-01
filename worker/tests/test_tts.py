from pathlib import Path
from types import SimpleNamespace
import sys
import wave
import json
import pytest

from comic_worker.tts_local import synthesize_local_tts
from comic_worker import tts_local


def test_local_tts_writes_valid_wav(tmp_path: Path, monkeypatch) -> None:
    out = tmp_path / "seg_0001.wav"
    def edge(text, path, **kwargs):
        with wave.open(str(path), "wb") as output:
            output.setnchannels(1)
            output.setsampwidth(2)
            output.setframerate(48000)
            output.writeframes(b"\x00\x00" * 48000)
        return 1000
    monkeypatch.setattr(tts_local, "_try_edge_tts", edge)
    res = synthesize_local_tts(
        text="Xin chào các bạn đến với tập review truyện tranh hôm nay.",
        out_path=out,
        voice="default",
        speed=1.0,
    )
    assert out.exists()
    assert out.stat().st_size > 44
    assert res["duration_ms"] >= 600
    assert res["voice"] == "vi-VN-NamMinhNeural"
    assert res["engine"] == "edge_tts"
    assert res["engine_policy"] == "strict-v1"


def test_edge_failure_does_not_substitute_another_engine_or_placeholder(tmp_path, monkeypatch):
    def failed(*args, **kwargs):
        raise RuntimeError("Edge unavailable")
    def forbidden(*args, **kwargs):
        pytest.fail("VieNeu must not be used after Edge fails")
    monkeypatch.setattr(tts_local, "_try_edge_tts", failed)
    monkeypatch.setattr(tts_local, "_try_vieneu_tts", forbidden)
    out = tmp_path / "failed.wav"
    with pytest.raises(RuntimeError, match="Edge unavailable"):
        synthesize_local_tts("Text", out, voice="vi-VN-HoaiMyNeural")
    assert not out.exists()


def test_vieneu_failure_does_not_fall_back_to_edge(tmp_path, monkeypatch):
    def failed(*args, **kwargs):
        raise RuntimeError("VieNeu missing")
    def forbidden(*args, **kwargs):
        pytest.fail("Edge must not be substituted for VieNeu")
    monkeypatch.setattr(tts_local, "_try_vieneu_tts", failed)
    monkeypatch.setattr(tts_local, "_try_edge_tts", forbidden)
    with pytest.raises(RuntimeError, match="VieNeu missing"):
        synthesize_local_tts("Text", tmp_path / "failed.wav", voice="vieneu")


def test_unknown_voice_is_not_silently_changed_to_nam_minh(tmp_path, monkeypatch):
    monkeypatch.setitem(sys.modules, "edge_tts", SimpleNamespace())
    with pytest.raises(ValueError, match="Edge"):
        tts_local._try_edge_tts("Text", tmp_path / "out.wav", "invalid_voice", 1.0)


def test_edge_delivery_controls_reach_the_engine(tmp_path, monkeypatch):
    captured = {}

    class FakeCommunicate:
        def __init__(self, **kwargs):
            captured.update(kwargs)

        async def save(self, path):
            Path(path).write_bytes(b"fake-audio" * 100)

    monkeypatch.setitem(sys.modules, "edge_tts", SimpleNamespace(Communicate=FakeCommunicate))
    monkeypatch.setattr(tts_local, "_resolve_ffmpeg", lambda: None)
    result = tts_local._try_edge_tts("Lời thoại", tmp_path / "voice.wav",
                                     "vi-VN-HoaiMyNeural", 0.9, pitch=2.0, volume=0.8)
    assert result is not None
    assert captured == {"text": "Lời thoại", "voice": "vi-VN-HoaiMyNeural",
                        "rate": "-10%", "pitch": "+10Hz", "volume": "-20%"}


def test_vieneu_catalog_is_read_from_installed_assets_without_loading_model(tmp_path, monkeypatch):
    assets = tmp_path / "vieneu" / "assets"
    assets.mkdir(parents=True)
    (assets / "voices_v3_turbo.json").write_text(json.dumps({"default_voice": "Trúc Ly", "presets": {
        "Trúc Ly": {"description": "Nữ miền Bắc", "gender": "female"},
        "Quang Sơn": {"description": "Nam miền Trung", "gender": "male"},
    }}, ensure_ascii=False), encoding="utf-8")
    package = SimpleNamespace(version="3.8.5", locate_file=lambda name: tmp_path / name)
    monkeypatch.setattr(tts_local.importlib.metadata, "distribution", lambda name: package)
    monkeypatch.setitem(sys.modules, "vieneu", SimpleNamespace(Vieneu=lambda **kwargs: pytest.fail("Catalog must not load model weights")))
    catalog = tts_local.list_local_tts_voices("vieneu")
    assert catalog["installed"]
    assert catalog["default_voice"] == "vieneu:Trúc Ly"
    assert [v["name"] for v in catalog["voices"]] == ["Trúc Ly", "Quang Sơn"]
    assert all(v["id"].startswith("vieneu:") for v in catalog["voices"])


def test_missing_vieneu_reports_missing_sdk_instead_of_returning_edge_voices(monkeypatch):
    def missing(name):
        raise tts_local.importlib.metadata.PackageNotFoundError(name)
    monkeypatch.setattr(tts_local.importlib.metadata, "distribution", missing)
    catalog = tts_local.list_local_tts_voices("vieneu")
    assert not catalog["installed"]
    assert catalog["voices"] == []
    assert "chưa được cài" in catalog["message"]


def test_vieneu_preset_id_reaches_inference_and_audio_identity(tmp_path, monkeypatch):
    captured = {}
    class FakeVieneu:
        def list_preset_voices(self):
            return [("Trúc Ly · Nữ", "Trúc Ly")]
        def infer(self, **kwargs):
            captured.update(kwargs)
            return []
        def save(self, audio, path):
            with wave.open(str(path), "wb") as output:
                output.setnchannels(1)
                output.setsampwidth(2)
                output.setframerate(48000)
                output.writeframes(b"\x00\x00" * 48000)
    monkeypatch.setitem(sys.modules, "vieneu", SimpleNamespace(Vieneu=FakeVieneu))
    monkeypatch.setattr(tts_local, "_VIENEU_INSTANCE", FakeVieneu())
    result = synthesize_local_tts("Lời kiểm tra", tmp_path / "voice.wav", voice="vieneu:Trúc Ly")
    assert captured["voice"] == "Trúc Ly"
    assert result["voice"] == "vieneu:Trúc Ly"
    assert result["engine"] == "vieneu_tts"
    with pytest.raises(RuntimeError, match="không có trong bản SDK"):
        synthesize_local_tts("Text", tmp_path / "invalid.wav", voice="vieneu:Missing")


def test_clean_text_for_tts_normalizes_punctuation() -> None:
    raw = "**Trác Phàm** — 'Không thể nào...' hắn hét lên!! [cười]??"
    cleaned = tts_local._clean_text_for_tts(raw)
    assert cleaned == "Trác Phàm , 'Không thể nào, ' hắn hét lên! cười ?"


def test_vieneu_uses_stable_sampling_and_retries_crackly_or_silent_audio(tmp_path, monkeypatch) -> None:
    import numpy as np

    calls: list[dict] = []
    saved_peaks: list[float] = []
    sr = 48_000
    t = np.linspace(0.0, 1.5, int(sr * 1.5), endpoint=False, dtype=np.float32)
    clean_wave = 1.2 * np.sin(2.0 * np.pi * 220.0 * t).astype(np.float32)  # peak > 0.95 to test normalization

    # Take 1: NaN/Inf corrupted; Take 2: crackly impulse jumps; Take 3: clean wave
    nan_wave = np.array([np.nan, 0.1, 0.2] * 1000, dtype=np.float32)
    crackly_wave = np.zeros(sr, dtype=np.float32)
    crackly_wave[::10] = 0.85
    crackly_wave[1::10] = -0.85
    takes = [nan_wave, crackly_wave, clean_wave]

    class FakeVieneu:
        sample_rate = sr

        def list_preset_voices(self):
            return [("Ngọc Huyền", "Ngọc Huyền")]

        def infer(self, **kwargs):
            calls.append(kwargs)
            return takes.pop(0)

        def save(self, audio, path):
            arr = np.asarray(audio, dtype=np.float32)
            saved_peaks.append(float(np.max(np.abs(arr))))
            pcm = (np.clip(arr, -1.0, 1.0) * 32767.0).astype(np.int16)
            with wave.open(str(path), "wb") as output:
                output.setnchannels(1)
                output.setsampwidth(2)
                output.setframerate(sr)
                output.writeframes(pcm.tobytes())

    monkeypatch.setitem(sys.modules, "vieneu", SimpleNamespace(Vieneu=FakeVieneu))
    monkeypatch.setattr(tts_local, "_VIENEU_INSTANCE", FakeVieneu())

    res = synthesize_local_tts("Trác Phàm gầm lên một tiếng.", tmp_path / "stable.wav", voice="vieneu:Ngọc Huyền")
    assert res["engine"] == "vieneu_tts"
    assert len(calls) == 3
    assert [c["temperature"] for c in calls] == [0.55, 0.45, 0.35]
    assert all(c["top_k"] == 15 and c["top_p"] == 0.88 and c["repetition_penalty"] == 1.15 for c in calls)
    assert len(saved_peaks) == 1 and saved_peaks[0] <= 0.951


def test_vieneu_raises_when_all_attempts_produce_silent_audio(tmp_path, monkeypatch) -> None:
    import numpy as np

    class SilentVieneu:
        sample_rate = 48_000

        def list_preset_voices(self):
            return [("Ngọc Huyền", "Ngọc Huyền")]

        def infer(self, **kwargs):
            return np.zeros(24_000, dtype=np.float32)

        def save(self, audio, path):
            pytest.fail("must not save silent audio")

    monkeypatch.setitem(sys.modules, "vieneu", SimpleNamespace(Vieneu=SilentVieneu))
    monkeypatch.setattr(tts_local, "_VIENEU_INSTANCE", SilentVieneu())

    with pytest.raises(RuntimeError, match="audio quá nhỏ hoặc câm"):
        synthesize_local_tts("Kiểm tra im lặng", tmp_path / "silent.wav", voice="vieneu:Ngọc Huyền")
