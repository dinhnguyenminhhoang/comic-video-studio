from pathlib import Path
from types import SimpleNamespace
import sys

from comic_worker.tts_local import synthesize_local_tts
from comic_worker import tts_local


def test_local_tts_writes_valid_wav(tmp_path: Path) -> None:
    out = tmp_path / "seg_0001.wav"
    res = synthesize_local_tts(
        text="Xin chào các bạn đến với tập review truyện tranh hôm nay.",
        out_path=out,
        voice="default",
        speed=1.0,
        allow_system_sapi=False,
    )
    assert out.exists()
    assert out.stat().st_size > 44
    assert res["duration_ms"] >= 600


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
