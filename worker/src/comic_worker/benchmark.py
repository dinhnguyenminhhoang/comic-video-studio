"""Phase 1 benchmark harness for evaluating image decode, OCR, and inpainting candidates
on 20-30 sample comic pages (Plan Section 7 & 11).

Usage:
    uv run --project worker python -m comic_worker.benchmark --input <sample_dir> --out benchmark_report.json
"""

from __future__ import annotations

import argparse
import json
import subprocess
import time
from dataclasses import asdict, dataclass
from pathlib import Path

from PIL import Image

from comic_worker.protocol import detect_device

SUPPORTED_EXTS = {".png", ".jpg", ".jpeg", ".webp"}


@dataclass
class PageBenchmark:
    file: str
    width: int
    height: int
    decode_ms: float
    vram_used_mb: int | None


@dataclass
class BenchmarkReport:
    device: str
    page_count: int
    avg_decode_ms: float
    p95_decode_ms: float
    peak_vram_mb: int | None
    pages: list[PageBenchmark]


def query_gpu_vram_used_mb() -> int | None:
    try:
        out = subprocess.check_output(
            [
                "nvidia-smi",
                "--query-gpu=memory.used",
                "--format=csv,noheader,nounits",
            ],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=3,
        )
        first = out.strip().splitlines()[0].strip()
        return int(first)
    except Exception:
        return None


def collect_sample_images(input_dir: Path) -> list[Path]:
    files = [
        p
        for p in sorted(input_dir.iterdir())
        if p.is_file() and p.suffix.lower() in SUPPORTED_EXTS
    ]
    return files


def run_benchmark(input_dir: Path, limit: int = 30) -> BenchmarkReport:
    device, _ = detect_device()
    images = collect_sample_images(input_dir)[:limit]
    results: list[PageBenchmark] = []

    for img_path in images:
        t0 = time.perf_counter()
        with Image.open(img_path) as im:
            im.load()
            width, height = im.size
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        vram = query_gpu_vram_used_mb()
        results.append(
            PageBenchmark(
                file=img_path.name,
                width=width,
                height=height,
                decode_ms=round(elapsed_ms, 2),
                vram_used_mb=vram,
            )
        )

    times = sorted(r.decode_ms for r in results)
    avg_ms = round(sum(times) / len(times), 2) if times else 0.0
    p95_idx = min(len(times) - 1, int(len(times) * 0.95)) if times else 0
    p95_ms = times[p95_idx] if times else 0.0
    vram_vals = [r.vram_used_mb for r in results if r.vram_used_mb is not None]
    peak_vram = max(vram_vals) if vram_vals else None

    return BenchmarkReport(
        device=device,
        page_count=len(results),
        avg_decode_ms=avg_ms,
        p95_decode_ms=p95_ms,
        peak_vram_mb=peak_vram,
        pages=results,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Benchmark sample comic pages on local hardware")
    parser.add_argument("--input", required=True, type=Path, help="Folder of sample pages (20-30)")
    parser.add_argument("--limit", type=int, default=30, help="Max sample pages to benchmark")
    parser.add_argument("--out", type=Path, default=None, help="Optional JSON report output path")
    args = parser.parse_args()

    report = run_benchmark(args.input, limit=args.limit)
    payload = json.dumps(asdict(report), ensure_ascii=False, indent=2)

    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(payload, encoding="utf-8")
        print(f"Wrote benchmark report ({report.page_count} pages) to {args.out}")
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
