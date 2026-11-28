import io
import json
from pathlib import Path

from PIL import Image

from comic_worker.protocol import run_loop


def _run_messages(messages: list[dict]) -> list[dict]:
    stdin = io.StringIO("\n".join(json.dumps(m) for m in messages) + "\n")
    stdout = io.StringIO()
    code = run_loop(stdin=stdin, stdout=stdout)
    assert code == 0
    return [json.loads(line) for line in stdout.getvalue().splitlines() if line.strip()]


def test_ready_and_ping_roundtrip() -> None:
    events = _run_messages([{"id": "1", "method": "ping", "params": {}}])
    assert events[0]["event"] == "ready"
    assert events[1]["event"] == "result"
    assert events[1]["id"] == "1"
    assert events[1]["ok"] is True
    assert events[1]["data"]["pong"] is True


def test_unknown_method_returns_non_retryable_error() -> None:
    events = _run_messages([{"id": "2", "method": "does_not_exist", "params": {}}])
    assert events[1]["event"] == "error"
    assert events[1]["code"] == "UNKNOWN_METHOD"
    assert events[1]["retryable"] is False


def test_ocr_page_writes_atomic_output_and_mask(tmp_path: Path) -> None:
    img = tmp_path / "page_0001.png"
    Image.new("RGB", (200, 300), color=(255, 255, 255)).save(img)
    out = tmp_path / "ai" / "ocr_0001.json"
    mask_out = tmp_path / "masks" / "0001_auto.png"

    events = _run_messages(
        [
            {
                "id": "3",
                "method": "ocr_page",
                "params": {
                    "image": str(img),
                    "lang": "skip",
                    "out": str(out),
                    "mask_out": str(mask_out),
                },
            }
        ]
    )
    assert events[1]["event"] == "result"
    assert events[1]["ok"] is True
    assert out.exists()
    assert mask_out.exists()
    data = json.loads(out.read_text(encoding="utf-8"))
    assert data["lang"] == "skip"
    assert isinstance(data["regions"], list)
