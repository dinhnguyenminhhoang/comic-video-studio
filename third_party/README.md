# Third-Party Open Source Repositories

Optional clones for local worker integration and benchmarking (see `docs/PLAN.md` Section 13):

```bash
git clone --depth 1 https://github.com/zyddnys/manga-image-translator
git clone --depth 1 https://github.com/kha-white/manga-ocr
git clone --depth 1 https://github.com/RapidAI/RapidOCR
git clone --depth 1 https://github.com/dmMaze/comic-text-detector
git clone --depth 1 https://github.com/advimman/lama
git clone --depth 1 https://github.com/pnnbao97/VieNeu-TTS
```

> License note: `manga-image-translator` and `comic-text-detector` are **GPL-3.0**. Copying GPL source directly into `worker/` subjects the worker to GPL. For closed-source distribution, load model weights independently and verify each weight license.
