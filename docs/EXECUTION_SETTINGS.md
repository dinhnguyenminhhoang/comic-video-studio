# Execution settings

The AI & API settings screen has separate provider, task, execution, storage and YouTube groups. Save remains available in every group.

## Independent pools

- AI/API concurrency: 1–64 jobs, default 4 when missing or empty. Existing explicit settings are preserved.
- TTS concurrency: 1–64 jobs, default 4. This is shared across chapters in one application process, including local Edge and VieNeu workers.
- Saving resizes the existing pools immediately. Reducing capacity allows running work to finish; new work waits until active usage falls below the new limit. Increasing capacity wakes queued work.
- Local TTS no longer has a separate fixed one-job-per-chapter scheduler. Warm worker capacity follows the TTS setting. Retired idle workers are dropped; retired busy workers finish and are then dropped.
- VieNeu jobs take a shared GPU hardware lock. Multiple speech jobs may run together, while OCR/inpainting retain their exclusive GPU lock. Each VieNeu process may load a model; available RAM/VRAM and CPU/GPU throughput still determine performance.
- The desktop application and CLI read the same saved limits. Pools are per process; GPU and FFmpeg hardware locks coordinate processes.

## Retry and fallback

The global retry setting defaults to 1. Each Vision, script or story-memory task can override it; an empty task override inherits the global setting.

- 0: switch after the first provider failure.
- 1: retry once; switch on the second consecutive matching provider failure.
- N: switch on failure N+1. A different provider failure or successful primary response resets the streak.
- Normal output corrections use the task retry setting. Truncated responses and output with no usable items may enter chunk recovery sooner.
- After selecting fallback, subsequent job retries and chunk recovery remain on fallback rather than re-calling the failed primary.
- Retry settings are captured for a new task; pool capacity changes apply to the current queue.

Fallback requires an explicitly configured model/provider. Existing fallback profiles are preserved. Enabling a new fallback leaves its model blank for the user to choose. Without a fallback, normal retries/output recovery remain available, then the task reports failure; no other model is chosen automatically. Matching primary/fallback provider and model produce a warning even if token limits differ.

## Diagnostics and verification

The error panel and detailed job table include story/chapter context from database joins. The detailed table retains its Result/Error column. Terminal job failures also write story/chapter names to the runtime log.

Focused tests cover default/legacy settings, null/empty settings, task retry overrides including zero, independent pools, live capacity changes, cancellation, fallback selection, missing fallbacks, and story/chapter diagnostics. `scripts/test-settings-ui.cjs` renders actual React settings and log components in memory without creating a production app bundle or changing persisted settings.
