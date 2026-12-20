//! Runs the script and its speech side by side: they use different resources, as the script is
//! written by a remote model while speech is made by its own engine.
use crate::Workspace;
use crate::ai::pipeline::{RunMode, run_generate_script_configured};
use crate::db::{SqlitePool, list_script_segments};
use crate::job::JobEngine;
use crate::models::{ScriptSegmentRecord, TtsConfig};
use crate::tts::synthesize_segment_tts;
use anyhow::{Result, anyhow};
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const POLL: Duration = Duration::from_millis(250);
/// Several in a row means the speech engine is broken, not one segment.
const MAX_FAILURES_IN_A_ROW: usize = 3;

/// How far the script is, as seen by the speaker.
#[derive(Default)]
struct Writing {
    finished: CancellationToken,
    succeeded: AtomicBool,
}

/// Writes the script and speaks each new segment as soon as it is saved. Once the whole script
/// is written, every segment that still has no audio is spoken too, with one more try for those
/// that failed meanwhile. The script and its speech are produced by the same functions as the
/// separate steps.
#[allow(clippy::too_many_arguments)]
pub async fn generate_script_with_speech(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    target_minutes: f32,
    mode: RunMode,
    confirm_mode_change: bool,
    tts: &TtsConfig,
) -> Result<Vec<ScriptSegmentRecord>> {
    crate::project::validate_tts(tts)?;
    // Segments from before may be about to be replaced, so they wait for the script to finish.
    let earlier: HashSet<String> = list_script_segments(pool, chapter_id)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    // In Agent Handoff mode, finish all script handoff answers BEFORE starting TTS synthesis
    // so pending script units exit in milliseconds instead of spawning stale TTS jobs.
    if crate::ai::handoff::is_active() {
        run_generate_script_configured(
            pool,
            ws,
            engine,
            chapter_id,
            target_minutes,
            mode,
            confirm_mode_change,
            Some(tts),
        )
        .await?;
        let writing = Writing::default();
        writing.succeeded.store(true, Ordering::Relaxed);
        writing.finished.cancel();
        let speech_error =
            speak_segments(pool, ws, engine, chapter_id, tts, &earlier, &writing).await;
        let segments = list_script_segments(pool, chapter_id).await?;
        let silent = segments.iter().filter(|s| s.audio_file.is_none()).count();
        if silent > 0 {
            let reason = speech_error.unwrap_or_else(|| "không rõ lý do".into());
            return Err(anyhow!(
                "Kịch bản đã xong nhưng còn {silent}/{} đoạn chưa có giọng đọc: {reason}\nBấm “Tạo TTS cả chương” để làm tiếp phần còn thiếu.",
                segments.len()
            ));
        }
        return Ok(segments);
    }

    let writing = Writing::default();
    let script = async {
        let result = run_generate_script_configured(
            pool,
            ws,
            engine,
            chapter_id,
            target_minutes,
            mode,
            confirm_mode_change,
            Some(tts),
        )
        .await;
        writing.succeeded.store(result.is_ok(), Ordering::Relaxed);
        writing.finished.cancel();
        result
    };
    let speech = speak_segments(pool, ws, engine, chapter_id, tts, &earlier, &writing);
    let (script, speech_error) = tokio::join!(script, speech);
    script?;
    let segments = list_script_segments(pool, chapter_id).await?;
    let silent = segments.iter().filter(|s| s.audio_file.is_none()).count();
    if silent > 0 {
        let reason = speech_error.unwrap_or_else(|| "không rõ lý do".into());
        return Err(anyhow!(
            "Kịch bản đã xong nhưng còn {silent}/{} đoạn chưa có giọng đọc: {reason}\nBấm “Tạo TTS cả chương” để làm tiếp phần còn thiếu.",
            segments.len()
        ));
    }
    Ok(segments)
}

/// Returns the last speech error, if any.
async fn speak_segments(
    pool: &SqlitePool,
    ws: &Workspace,
    engine: &JobEngine,
    chapter_id: &str,
    tts: &TtsConfig,
    earlier: &HashSet<String>,
    writing: &Writing,
) -> Option<String> {
    let mut attempted = HashSet::new();
    let mut in_flight = HashSet::new();
    let mut running = FuturesUnordered::new();
    let mut failures = 0;
    let mut last_pass = false;
    let mut last_error = None;
    loop {
        let limit = engine.tts_concurrency();
        let finished = writing.finished.is_cancelled();
        if finished && !last_pass && in_flight.is_empty() {
            last_pass = true;
            attempted.clear();
            failures = 0;
        }
        // After a failed script only what this run wrote is spoken, so the error shows soon.
        let include_earlier = finished && writing.succeeded.load(Ordering::Relaxed);
        if running.len() < engine.tts_concurrency() && failures < MAX_FAILURES_IN_A_ROW {
            match list_script_segments(pool, chapter_id).await {
                Ok(segments) => {
                    for segment in segments {
                        if running.len() >= engine.tts_concurrency() {
                            break;
                        }
                        if segment.audio_file.is_none()
                            && (include_earlier || !earlier.contains(&segment.id))
                            && !attempted.contains(&segment.id)
                            && !in_flight.contains(&segment.id)
                        {
                            let id = segment.id.clone();
                            attempted.insert(id.clone());
                            in_flight.insert(id.clone());
                            running.push(async move {
                                let res = synthesize_segment_tts(pool, ws, engine, chapter_id, &id, tts).await;
                                (id, res)
                            });
                        }
                    }
                }
                Err(error) => {
                    last_error = Some(error.to_string());
                }
            }
        }
        if !running.is_empty() {
            tokio::select! {
                _ = engine.wait_tts_limit_change(limit) => {},
                Some((id, res)) = running.next() => {
                    in_flight.remove(&id);
                    match res {
                        Ok(_) => failures = 0,
                        Err(error) => {
                            failures += 1;
                            tracing::warn!("Speech for segment {id} failed: {error:#}");
                            last_error = Some(error.to_string());
                        }
                    }
                }
                _ = tokio::time::sleep(POLL), if !finished && running.len() < engine.tts_concurrency() => {}
            }
            continue;
        }
        if finished && last_pass {
            return last_error;
        }
        tokio::select! {
            _ = writing.finished.cancelled() => {}
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}
