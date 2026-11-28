from pathlib import Path

from PIL import Image

from comic_worker.benchmark import run_benchmark


def test_benchmark_runs_on_sample_directory(tmp_path: Path) -> None:
    for idx in range(3):
        img = Image.new("RGB", (64, 96), color=(idx * 40, 100, 150))
        img.save(tmp_path / f"page_{idx + 1:02d}.png")

    report = run_benchmark(tmp_path, limit=10)
    assert report.page_count == 3
    assert report.avg_decode_ms >= 0.0
    assert report.pages[0].width == 64
    assert report.pages[0].height == 96
