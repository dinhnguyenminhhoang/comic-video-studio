from pathlib import Path

from comic_worker.tts_local import synthesize_local_tts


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
