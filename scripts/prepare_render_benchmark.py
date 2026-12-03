"""Create an isolated render benchmark; source library and media are read only."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sqlite3
import uuid


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chapter", required=True, help="Chapter UUID")
    parser.add_argument("--workspace", type=Path, default=Path.home() / "Documents" / "ComicVideoStudio-EN")
    parser.add_argument("--output", type=Path, default=Path(__file__).resolve().parents[1] / ".playwright-mcp" / "speed-audit")
    args = parser.parse_args()
    source = args.workspace.resolve()
    with sqlite3.connect((source / "library.db").as_uri() + "?mode=ro", uri=True) as src:
        src.row_factory = sqlite3.Row
        chapter = src.execute("SELECT s.slug,c.number FROM chapters c JOIN series s ON s.id=c.series_id WHERE c.id=?", (args.chapter,)).fetchone()
        if chapter is None:
            raise ValueError("Chapter not found")
        chapter_slug = re.sub(r"[^a-z0-9]+", "-", chapter["number"].lower()).strip("-")
        if not chapter_slug:
            raise ValueError("The chapter needs a numeric or ASCII slug for this benchmark")
        relative_render = Path("series") / chapter["slug"] / "chapters" / chapter_slug / "render"
        timeline = json.loads((source / relative_render / "timeline.json").read_text(encoding="utf-8"))
        rows = {r["id"]: r for r in src.execute("SELECT id,text,idx,audio_file,duration_ms FROM script_segments WHERE chapter_id=?", (args.chapter,))}
        if len(rows) != len(timeline["segments"]):
            raise ValueError("Timeline segment count is outdated; sync it before benchmarking")
        snapshot = args.output.resolve() / ("snapshot-" + chapter_slug + "-" + uuid.uuid4().hex[:8])
        snapshot.mkdir(parents=True, exist_ok=False)
        with sqlite3.connect(snapshot / "library.db") as dst:
            src.backup(dst)
            for seg in timeline["segments"]:
                row = rows[seg["segment_id"]]
                if seg["text"] != row["text"] or not row["audio_file"] or not row["duration_ms"]:
                    raise ValueError("Timeline text or audio is outdated")
                audio = source / row["audio_file"]
                if not audio.is_file():
                    raise FileNotFoundError(audio)
                seg.update(audio_abs_path=str(audio), duration_ms=row["duration_ms"], idx=row["idx"])
                total = seg["duration_ms"] + seg["pause_ms"]
                weight = sum(clip["duration_ms"] for clip in seg["clips"])
                cursor = 0
                for clip in seg["clips"]:
                    if not Path(clip["image_abs_path"]).is_file():
                        raise FileNotFoundError(clip["image_abs_path"])
                    before = cursor
                    cursor += clip["duration_ms"]
                    clip["duration_ms"] = total * cursor // weight - total * before // weight
                dst.execute("UPDATE script_segments SET audio_file=? WHERE id=?", (str(audio), row["id"]))
            for row in src.execute("SELECT id,file FROM pages WHERE chapter_id=?", (args.chapter,)):
                dst.execute("UPDATE pages SET file=? WHERE id=?", (str(source / row["file"]), row["id"]))
        render = snapshot / relative_render
        render.mkdir(parents=True)
        (render / "timeline.json").write_text(json.dumps(timeline, ensure_ascii=False, indent=2), encoding="utf-8")
        (snapshot / ".isolated-performance-benchmark").write_text("Isolated render output; source media are read only.", encoding="utf-8")
        manifest = {
            "workspace": str(snapshot), "chapter_id": args.chapter,
            "segments": len(rows), "clips": sum(len(s["clips"]) for s in timeline["segments"]),
            "duration_ms": sum(s["duration_ms"] + s["pause_ms"] for s in timeline["segments"]),
        }
        (args.output.resolve() / "latest-snapshot.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
        print(json.dumps(manifest, ensure_ascii=False))


if __name__ == "__main__":
    main()
