import sys
import tempfile
import unittest
import wave
from pathlib import Path
from unittest.mock import patch

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from comic_worker import tts_batch, tts_local
from comic_worker.protocol import run_loop


class FakeModel:
    sample_rate = 24000

    def __init__(self):
        self.calls = []

    def infer_batch(self, **kwargs):
        self.calls.append(kwargs)
        return [np.full(6000, 0.05, dtype=np.float32) for _ in kwargs["texts"]]

    def save(self, audio, path):
        with wave.open(path, "wb") as f:
            f.setnchannels(1)
            f.setsampwidth(2)
            f.setframerate(self.sample_rate)
            f.writeframes((audio * 32767).astype(np.int16).tobytes())


class BatchTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.model = FakeModel()
        self.init = patch.object(tts_local, "_create_vieneu_instance", return_value=self.model).start()
        self.old = tts_local._VIENEU_INSTANCE
        tts_local._VIENEU_INSTANCE = None
        self.quality = patch.object(tts_local, "_audio_quality_issue", return_value=None).start()
        self.addCleanup(patch.stopall)
        self.addCleanup(setattr, tts_local, "_VIENEU_INSTANCE", self.old)

    def item(self, n, voice="vieneu:Ngọc Huyền"):
        return {"id": str(n), "params": {"text": f"Đoạn thứ {n}.", "voice": voice,
                "out": str(Path(self.tmp.name) / f"{n}.wav")}}

    def test_four_requests_share_one_model_and_true_batch(self):
        items = [self.item(n) for n in range(4)]
        result = tts_batch.synthesize_batch(items)
        self.assertEqual(self.init.call_count, 1)
        self.assertEqual(len(self.model.calls), 1)
        self.assertEqual(len(self.model.calls[0]["texts"]), 4)
        self.assertEqual(self.model.calls[0]["batch_size"], 4)
        self.assertEqual([r["id"] for r in result["results"]], ["0", "1", "2", "3"])
        self.assertTrue(all(r["ok"] for r in result["results"]))
        tts_batch.synthesize_batch([self.item(5)])
        self.assertEqual(self.init.call_count, 1)

    def test_voices_are_not_mixed_and_bad_item_is_isolated(self):
        items = [self.item(1), self.item(2, "vieneu:Hải Đăng"), self.item(3)]
        items[2]["params"]["text"] = ""
        rows = tts_batch.synthesize_batch(items)["results"]
        self.assertEqual([r["ok"] for r in rows], [True, True, False])
        self.assertEqual([c["voice"] for c in self.model.calls], ["Ngọc Huyền", "Hải Đăng"])

    def test_chunk_ownership_and_retry_only_failed_chunk(self):
        items = [self.item(1), self.item(2)]
        with patch.object(tts_local, "_split_vieneu_chunks", return_value=["Một.", "Hai."]):
            self.quality.side_effect = [None, "audio bị kéo dài/lặp bất thường", None, None, None]
            rows = tts_batch.synthesize_batch(items)["results"]
        self.assertTrue(all(r["ok"] for r in rows))
        self.assertEqual([len(c["texts"]) for c in self.model.calls], [4, 1])
        for r in rows:
            with wave.open(r["data"]["out"]) as f:
                self.assertEqual(f.getnframes(), 2 * 6000 + int(24000 * .18) + int(24000 * .06))

    def test_oom_reduces_batch_using_same_instance(self):
        original = self.model.infer_batch
        def infer(**kwargs):
            if kwargs["batch_size"] > 1:
                raise RuntimeError("CUDA out of memory")
            return original(**kwargs)
        self.model.infer_batch = infer
        with patch.object(tts_local, "_clear_cuda_cache"):
            result = tts_batch.synthesize_batch([self.item(1), self.item(2)])
        self.assertTrue(all(r["ok"] for r in result["results"]))
        self.assertEqual(self.init.call_count, 1)
        self.assertEqual(self.model.calls[0]["batch_size"], 1)

    def test_json_lines_routes_batch_reply(self):
        import io
        import json
        req = {"id": "batch", "method": "tts_synthesize_batch", "params": {"items": [self.item(1)]}}
        out = io.StringIO()
        run_loop(io.StringIO(json.dumps(req) + "\n"), out)
        events = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertEqual(events[1]["id"], "batch")
        self.assertTrue(events[1]["data"]["results"][0]["ok"])

    def test_unrecoverable_cuda_requests_one_worker_restart(self):
        self.model.infer_batch = lambda **kw: (_ for _ in ()).throw(RuntimeError("CUDA out of memory"))
        with patch.object(tts_local, "_clear_cuda_cache"):
            result = tts_batch.synthesize_batch([self.item(1), self.item(2)])
        self.assertTrue(result["reset_worker"])
        self.assertTrue(all(not r["ok"] for r in result["results"]))


if __name__ == "__main__":
    unittest.main()
