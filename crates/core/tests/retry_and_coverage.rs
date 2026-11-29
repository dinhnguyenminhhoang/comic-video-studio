//! Offline regression tests. Every database, worker and audio artifact lives in a unique temp dir.
use anyhow::{Context, Result, ensure};
use pipeline_core::Workspace;
use pipeline_core::ai::pipeline::{RunMode, run_generate_script_confirmed};
use pipeline_core::db::*;
use pipeline_core::job::{JobEngine, ResourceLimits, is_connection_error, is_transient_error};
use pipeline_core::models::*;
use pipeline_core::project::set_chapter_audio_mode;
use pipeline_core::story::save_visual_decisions;
use pipeline_core::timeline::{build_chapter_timeline, chapter_coverage};
use pipeline_core::tts::{parse_wav_duration_ms, synthesize_chapter_tts, synthesize_segment_tts};
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("retry-and-coverage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Verify the resolved deletion target, including during assertion unwinding on Windows.
        let (Ok(path), Ok(parent)) = (self.0.canonicalize(), std::env::temp_dir().canonicalize())
        else {
            return;
        };
        if path.parent() != Some(parent.as_path())
            || !path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("retry-and-coverage-")
        {
            return;
        }
        for _ in 0..10 {
            if std::fs::remove_dir_all(&path).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

struct Fixture {
    pool: SqlitePool,
    ws: Workspace,
    series: Series,
    chapter: Chapter,
    _temp: TempDir,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let temp = TempDir::new()?;
        let ws = Workspace::new(&temp.0);
        ws.ensure_initialized()?;
        let pool = connect_and_migrate(&ws.db_path()).await?;
        let series =
            create_series(&pool, "Retry and coverage", "ko", ReadingDirection::Ltr, "").await?;
        let chapter = upsert_chapter(&pool, &series.id, "1", "").await?;
        Ok(Self {
            pool,
            ws,
            series,
            chapter,
            _temp: temp,
        })
    }

    async fn page(&self, id: &str, idx: i64) -> Result<()> {
        sqlx::query("INSERT INTO pages (id, chapter_id, idx, file, hash, width, height) VALUES (?, ?, ?, ?, 'fixture', 800, 1200)")
            .bind(id).bind(&self.chapter.id).bind(idx).bind(format!("pages/{id}.png"))
            .execute(&self.pool).await?;
        Ok(())
    }

    async fn panel(&self, page: &str, id: &str, idx: i64) -> Result<()> {
        sqlx::query("INSERT INTO panels (id, page_id, idx, bbox_json) VALUES (?, ?, ?, '{\"x\":0,\"y\":0,\"w\":800,\"h\":600}')")
            .bind(id).bind(page).bind(idx).execute(&self.pool).await?;
        Ok(())
    }

    async fn script(&self, rows: &[(&str, &[&str])]) -> Result<Vec<ScriptSegmentRecord>> {
        let ids = rows
            .iter()
            .flat_map(|(_, ids)| ids.iter().map(|id| (*id).into()))
            .collect::<Vec<String>>();
        let rows = rows
            .iter()
            .map(|(text, ids)| {
                (
                    (*text).into(),
                    ids.iter().map(|id| (*id).into()).collect(),
                    format!("fixture-{text}"),
                )
            })
            .collect::<Vec<_>>();
        replace_script_segments_for_panels(&self.pool, &self.chapter.id, &ids, &ids, &rows).await
    }

    async fn speech(texts: &[&str]) -> Result<Self> {
        let f = Self::new().await?;
        f.page("speech", 0).await?;
        let panels = (0..texts.len())
            .map(|i| format!("speech-{i}"))
            .collect::<Vec<_>>();
        for (i, panel) in panels.iter().enumerate() {
            f.panel("speech", panel, i as i64).await?;
        }
        let ids = panels.iter().map(|id| [id.as_str()]).collect::<Vec<_>>();
        let rows = texts
            .iter()
            .zip(&ids)
            .map(|(text, ids)| (*text, ids.as_slice()))
            .collect::<Vec<_>>();
        f.script(&rows).await?;
        Ok(f)
    }

    async fn coverage(&self) -> Result<ChapterCoverage> {
        chapter_coverage(&self.pool, &self.ws, &self.chapter.id).await
    }

    async fn close(self) {
        self.pool.close().await;
    }
}

#[test]
fn connection_errors_are_case_insensitive_and_do_not_include_http_client_errors() {
    for message in [
        "error sending request for url (https://offline.invalid/v1/messages)",
        "connection reset by peer",
        "connection refused",
        "connection closed before message completed",
        "error decoding response body",
        "cannot connect to proxy",
        "CaNnOt CoNnEcT to proxy",
    ] {
        for variant in [
            message.to_string(),
            message.to_uppercase(),
            format!("Context: {message}"),
        ] {
            assert!(
                is_connection_error(&variant),
                "must classify as connection error: {variant}"
            );
        }
    }
    for message in [
        "HTTP 400: Bad request",
        "Custom Proxy HTTP 401: Unauthorized",
    ] {
        assert!(
            !is_connection_error(message),
            "must not classify as connection error: {message}"
        );
    }
}

#[test]
fn transient_errors_include_transport_rate_limit_server_and_timeout_failures_only() {
    let mut retryable = vec![
        "error sending request for url (https://offline.invalid)",
        "connection reset",
        "connection refused",
        "connection closed",
        "error decoding response body",
        "cannot connect",
        "HTTP 429: Too many requests",
        "timeout",
        "request timed out",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    // Include uncommon proxy statuses, not only the usual 500/502/503.
    retryable.extend((500..=599).map(|status| format!("Custom Proxy HTTP {status}")));
    for message in retryable {
        for variant in [
            message.clone(),
            message.to_uppercase(),
            message.to_lowercase(),
        ] {
            assert!(is_transient_error(&variant), "must retry: {variant}");
        }
    }
    for message in [
        "HTTP 400: Bad request",
        "HTTP 401: Unauthorized",
        "HTTP 404: Not found",
        "Missing API key",
        "Chưa lưu API key cho Custom trong Cài đặt.",
    ] {
        for variant in [
            message.to_string(),
            message.to_uppercase(),
            message.to_lowercase(),
        ] {
            assert!(!is_transient_error(&variant), "must not retry: {variant}");
        }
    }
}

fn exclusion(page: &str, panel: Option<&str>, reason: &str) -> VisualDecision {
    VisualDecision {
        visual_id: panel.unwrap_or(page).into(),
        page_id: page.into(),
        panel_id: panel.map(Into::into),
        excluded: true,
        manual: true,
        reason: reason.into(),
    }
}

#[tokio::test]
async fn coverage_reports_skipped_reasons_partial_narration_and_missing_audio_by_page_position()
-> Result<()> {
    let f = Fixture::new().await?;
    // Sparse storage indexes deliberately differ from the displayed 1-based page positions.
    for (position, id) in [
        "bare-missing",
        "skip-whole",
        "partial",
        "skip-panels",
        "mixed",
        "bare-covered",
        "silent",
        "complete",
    ]
    .into_iter()
    .enumerate()
    {
        f.page(id, (position as i64 + 1) * 10).await?;
    }
    for (page, panels) in [
        ("skip-whole", vec!["whole-panel"]),
        ("partial", vec!["partial-a", "partial-b"]),
        ("skip-panels", vec!["skip-a", "skip-b"]),
        ("mixed", vec!["kept", "ad"]),
        ("silent", vec!["silent-panel"]),
        ("complete", vec!["complete-a", "complete-b"]),
    ] {
        for (idx, panel) in panels.into_iter().enumerate() {
            f.panel(page, panel, idx as i64).await?;
        }
    }
    save_visual_decisions(
        &f.pool,
        &f.chapter.id,
        &[
            exclusion("skip-whole", None, "  Credits page  "),
            exclusion("skip-panels", Some("skip-a"), "Advertisement"),
            exclusion("skip-panels", Some("skip-b"), "Publisher credits"),
            exclusion("mixed", Some("ad"), "Promotional panel"),
        ],
    )
    .await?;
    let rows = f
        .script(&[
            ("Only the first panel", &["partial-a"]),
            ("The kept panel", &["kept"]),
            ("The unsplit page", &["bare-covered"]),
            ("First complete panel", &["complete-a"]),
            ("Second complete panel", &["complete-b"]),
        ])
        .await?;
    update_script_segment_audio(&f.pool, &rows[0].id, "audio/first.wav", 1000).await?;
    let coverage = f.coverage().await?;
    assert_eq!(coverage.total_pages, 8);
    assert_eq!(coverage.unnarrated_pages, vec![1, 3, 7]);
    assert_eq!(
        coverage
            .skipped_pages
            .iter()
            .map(|p| p.page)
            .collect::<Vec<_>>(),
        vec![2, 4]
    );
    assert_eq!(coverage.skipped_pages[0].reason.trim(), "Credits page");
    assert!(coverage.skipped_pages[1].reason.contains("Advertisement"));
    assert!(
        coverage.skipped_pages[1]
            .reason
            .contains("Publisher credits")
    );
    assert_eq!(coverage.segments_without_audio, 4);
    assert!(
        !coverage.timeline_outdated,
        "no saved timeline is not an outdated timeline"
    );
    update_script_segment_audio(&f.pool, &rows[1].id, "audio/second.wav", 1000).await?;
    assert_eq!(f.coverage().await?.segments_without_audio, 3);
    f.close().await;
    Ok(())
}

#[tokio::test]
async fn coverage_without_a_script_or_timeline_counts_kept_pages_as_unnarrated() -> Result<()> {
    let f = Fixture::new().await?;
    f.page("unsplit", 20).await?;
    f.page("split", 80).await?;
    f.panel("split", "panel", 0).await?;
    let coverage = f.coverage().await?;
    assert_eq!(coverage.total_pages, 2);
    assert_eq!(coverage.unnarrated_pages, vec![1, 2]);
    assert!(coverage.skipped_pages.is_empty());
    assert_eq!(coverage.segments_without_audio, 0);
    assert!(!coverage.timeline_outdated);
    f.close().await;
    Ok(())
}

#[tokio::test]
async fn coverage_marks_a_saved_timeline_outdated_after_a_text_only_change() -> Result<()> {
    let f = Fixture::speech(&["Original narration"]).await?;
    assert!(!f.coverage().await?.timeline_outdated);
    let timeline = build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id).await?;
    assert_eq!(timeline.segments.len(), 1);
    assert!(timeline.segments[0].audio_abs_path.is_none());
    assert!(!f.coverage().await?.timeline_outdated);
    let row = update_script_segment(
        &f.pool,
        &timeline.segments[0].segment_id,
        "Edited narration",
        None,
        "edited",
    )
    .await?;
    assert!(
        row.audio_file.is_none(),
        "audio was absent before and after this text-only edit"
    );
    assert!(f.coverage().await?.timeline_outdated);
    build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id).await?;
    assert!(!f.coverage().await?.timeline_outdated);
    f.close().await;
    Ok(())
}

#[tokio::test]
async fn coverage_marks_a_saved_timeline_outdated_after_audio_is_replaced() -> Result<()> {
    let f = Fixture::speech(&["Unchanged narration"]).await?;
    let row = list_script_segments(&f.pool, &f.chapter.id)
        .await?
        .remove(0);
    update_script_segment_audio(&f.pool, &row.id, "audio/original.wav", 1000).await?;
    build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id).await?;
    assert!(!f.coverage().await?.timeline_outdated);
    let updated =
        update_script_segment_audio(&f.pool, &row.id, "audio/replacement.wav", 1000).await?;
    assert_eq!(updated.text, row.text);
    assert!(f.coverage().await?.timeline_outdated);
    build_chapter_timeline(&f.pool, &f.ws, &f.chapter.id).await?;
    assert!(!f.coverage().await?.timeline_outdated);
    f.close().await;
    Ok(())
}

#[tokio::test]
async fn chapter_target_minutes_default_to_none_and_roundtrip_in_both_read_paths() -> Result<()> {
    let f = Fixture::new().await?;
    let other = upsert_chapter(&f.pool, &f.series.id, "2", "").await?;
    assert_eq!(f.chapter.target_minutes, None);
    assert_eq!(other.target_minutes, None);
    assert!(
        list_chapters_by_series(&f.pool, &f.series.id)
            .await?
            .iter()
            .all(|c| c.target_minutes.is_none())
    );
    for minutes in [7.25, 2.5] {
        set_chapter_target_minutes(&f.pool, &f.chapter.id, minutes).await?;
        assert_eq!(
            get_chapter_by_id(&f.pool, &f.chapter.id)
                .await?
                .unwrap()
                .target_minutes,
            Some(minutes)
        );
        let chapters = list_chapters_by_series(&f.pool, &f.series.id).await?;
        assert_eq!(
            chapters
                .iter()
                .find(|c| c.id == f.chapter.id)
                .unwrap()
                .target_minutes,
            Some(minutes)
        );
        assert_eq!(
            chapters
                .iter()
                .find(|c| c.id == other.id)
                .unwrap()
                .target_minutes,
            None
        );
    }
    f.close().await;
    Ok(())
}

#[tokio::test]
async fn dubbing_script_generation_does_not_set_narration_target_minutes() -> Result<()> {
    let f = Fixture::new().await?;
    f.page("dialogue", 0).await?;
    assert_eq!(f.chapter.target_minutes, None);
    apply_vision_dialogues(
        &f.pool,
        &[VisionPanelDialogues {
            page_id: "dialogue".into(),
            panel_id: None,
            dialogues: vec![SceneDialogue {
                region_id: None,
                speaker: None,
                text_original: "Hello".into(),
                text_vi: "Xin chào.".into(),
                emotion: String::new(),
                text_kind: "dialogue".into(),
            }],
        }],
    )
    .await?;
    set_chapter_audio_mode(&f.pool, &f.chapter.id, Some(AudioMode::Dubbing)).await?;
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    for minutes in [8.5, 3.0] {
        let rows = run_generate_script_confirmed(
            &f.pool,
            &f.ws,
            &engine,
            &f.chapter.id,
            minutes,
            RunMode::MissingOnly,
            false,
        )
        .await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "Xin chào.");
        assert_eq!(
            get_chapter_by_id(&f.pool, &f.chapter.id)
                .await?
                .unwrap()
                .target_minutes,
            None
        );
        assert_eq!(
            list_chapters_by_series(&f.pool, &f.series.id).await?[0].target_minutes,
            None
        );
    }
    let calls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_calls")
        .fetch_one(&f.pool)
        .await?;
    assert_eq!(calls, 0);
    f.close().await;
    Ok(())
}

// Only stdlib modules: importing this package cannot load the real worker, models or providers.
const FAKE_WORKER: &str = r#"
import json
import math
from pathlib import Path
import struct
import sys
import wave

root = Path(__file__).resolve().parent.parent
plans = json.loads((root / 'plans.json').read_text(encoding='utf-8'))
log = root / 'attempts.jsonl'

def emit(event):
    print(json.dumps(event), flush=True)

emit({'event': 'ready', 'device': 'offline-fixture', 'vram_free_mb': None, 'worker_version': 'retry-test'})
for line in sys.stdin:
    req = json.loads(line)
    assert req['method'] == 'tts_synthesize', req
    p = req['params']
    previous = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
    attempt = 1 + sum(row['text'] == p['text'] for row in previous)
    with log.open('a', encoding='utf-8') as stream:
        stream.write(json.dumps({'text': p['text'], 'attempt': attempt}) + '\n')
    assert p['text'] in plans, 'Unplanned request: ' + p['text']
    plan = plans[p['text']]
    error = plan[min(attempt - 1, len(plan) - 1)]
    if error is not None:
        emit({'event': 'error', 'id': req['id'], 'code': 'OFFLINE_TEST_ERROR',
              'retryable': 'no audio was received' in error.lower(), 'msg': error})
        continue
    out = Path(p['out'])
    out.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(out), 'wb') as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(16000)
        wav.writeframes(b''.join(struct.pack('<h', int(8000 * math.sin(2 * math.pi * 440 * i / 16000)))
                                 for i in range(16000)))
    emit({'event': 'result', 'id': req['id'], 'ok': True,
          'data': {'engine': 'edge_tts', 'voice': p['voice'], 'engine_policy': p['engine_policy']}})
"#;

fn attempts(root: &Path) -> Result<Vec<String>> {
    let path = root.join("attempts.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    std::fs::read_to_string(path)?
        .lines()
        .map(|line| {
            let row: serde_json::Value = serde_json::from_str(line)?;
            Ok(row["text"]
                .as_str()
                .context("worker log has no text")?
                .into())
        })
        .collect()
}

fn has_audio(f: &Fixture, row: &ScriptSegmentRecord) -> Result<()> {
    let path = f.ws.root().join(
        row.audio_file
            .as_ref()
            .context("segment audio was not saved")?,
    );
    let bytes = std::fs::read(path)?;
    ensure!(
        parse_wav_duration_ms(&bytes).is_some_and(|ms| ms > 0),
        "saved audio is not a nonempty WAV"
    );
    ensure!(
        row.duration_ms.is_some_and(|ms| ms > 0),
        "audio duration was not saved"
    );
    ensure!(
        row.audio_engine.as_deref() == Some("edge_tts"),
        "wrong local engine identity"
    );
    Ok(())
}

async fn speech_retry_case(root: &Path) -> Result<()> {
    let f = Fixture::speech(&["retry-no-audio"]).await?;
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    let row = list_script_segments(&f.pool, &f.chapter.id)
        .await?
        .remove(0);
    let saved = synthesize_segment_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        &row.id,
        &TtsConfig::default(),
    )
    .await?;
    ensure!(
        attempts(root)?
            .iter()
            .filter(|text| *text == "retry-no-audio")
            .count()
            == 3,
        "expected two failures then a successful third attempt"
    );
    has_audio(&f, &saved)?;
    let persisted = list_script_segments(&f.pool, &f.chapter.id)
        .await?
        .remove(0);
    ensure!(
        persisted.audio_file == saved.audio_file,
        "audio must persist in SQLite"
    );
    has_audio(&f, &persisted)?;
    f.close().await;
    Ok(())
}

async fn speech_permanent_error_case(root: &Path) -> Result<()> {
    let f = Fixture::speech(&["permanent-error"]).await?;
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    let row = list_script_segments(&f.pool, &f.chapter.id)
        .await?
        .remove(0);
    let result = synthesize_segment_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        &row.id,
        &TtsConfig::default(),
    )
    .await;
    ensure!(
        result.is_err(),
        "a permanent error must not become a success"
    );
    ensure!(
        attempts(root)?
            .iter()
            .filter(|text| *text == "permanent-error")
            .count()
            == 1,
        "non-transient error must be tried exactly once"
    );
    ensure!(
        list_script_segments(&f.pool, &f.chapter.id).await?[0]
            .audio_file
            .is_none(),
        "failed segment must have no audio"
    );
    f.close().await;
    Ok(())
}

async fn speech_chapter_continues_case(root: &Path) -> Result<()> {
    let texts = ["continue-before", "continue-failure", "continue-after"];
    let start = attempts(root)?.len();
    let f = Fixture::speech(&texts).await?;
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    let result = synthesize_chapter_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        &TtsConfig::default(),
    )
    .await;
    let error = result
        .err()
        .context("chapter must report its failed segment")?
        .to_string();
    ensure!(
        error.contains("đoạn 2:"),
        "chapter error must identify failed segment #2: {error}"
    );
    ensure!(
        error.contains("Unsupported offline voice"),
        "chapter error lost the worker cause: {error}"
    );
    ensure!(
        attempts(root)?[start..] == texts,
        "chapter must attempt the segment after the failure"
    );
    let rows = list_script_segments(&f.pool, &f.chapter.id).await?;
    ensure!(rows.len() == 3, "chapter lost a segment");
    has_audio(&f, &rows[0])?;
    ensure!(
        rows[1].audio_file.is_none(),
        "failed segment must remain without audio"
    );
    has_audio(&f, &rows[2])?;
    f.close().await;
    Ok(())
}

async fn speech_chapter_stops_case(root: &Path) -> Result<()> {
    // The success after two failures must reset the counter; the next three failures stop it.
    let texts = [
        "reset-fail-1",
        "reset-fail-2",
        "reset-success",
        "stop-fail-1",
        "stop-fail-2",
        "stop-fail-3",
        "never-attempt",
    ];
    let start = attempts(root)?.len();
    let f = Fixture::speech(&texts).await?;
    let engine = JobEngine::new(f.pool.clone(), ResourceLimits::default());
    let result = synthesize_chapter_tts(
        &f.pool,
        &f.ws,
        &engine,
        &f.chapter.id,
        &TtsConfig::default(),
    )
    .await;
    let error = result
        .err()
        .context("chapter must report consecutive failures")?
        .to_string();
    ensure!(
        error.contains("đoạn 1, 2, 4, 5, 6:"),
        "chapter must report every attempted failed segment: {error}"
    );
    ensure!(
        attempts(root)?[start..] == texts[..6],
        "must reset after success, then stop after exactly three consecutive failures"
    );
    let rows = list_script_segments(&f.pool, &f.chapter.id).await?;
    ensure!(rows.len() == texts.len(), "chapter lost a segment");
    has_audio(&f, &rows[2])?;
    ensure!(
        rows.iter()
            .enumerate()
            .all(|(i, row)| (i == 2) == row.audio_file.is_some()),
        "failed and unattempted segments must remain without audio"
    );
    f.close().await;
    Ok(())
}

#[test]
fn local_speech_retries_continue_and_stop_offline() -> Result<()> {
    const CHILD_ROOT: &str = "COMIC_RETRY_COVERAGE_CHILD_ROOT";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = PathBuf::from(root);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        return runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(90), async {
                // Run all four cases even if one exposes a defect, retaining each failure in the output.
                let results = [
                    (
                        "transient retry saves audio",
                        speech_retry_case(&root).await,
                    ),
                    (
                        "permanent error attempted once",
                        speech_permanent_error_case(&root).await,
                    ),
                    (
                        "chapter continues and names failed segment",
                        speech_chapter_continues_case(&root).await,
                    ),
                    (
                        "chapter stops after three consecutive failures",
                        speech_chapter_stops_case(&root).await,
                    ),
                ];
                let mut failures = Vec::new();
                for (name, result) in results {
                    match result {
                        Ok(()) => eprintln!("PASS: {name}"),
                        Err(error) => failures.push(format!("{name}: {error:#}")),
                    }
                }
                ensure!(failures.is_empty(), "{}", failures.join("\n"));
                Ok(())
            })
            .await
            .context("offline speech cases exceeded 90 seconds")?
        });
    }

    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let python = repo.join(if cfg!(windows) {
        "worker/.venv/Scripts/python.exe"
    } else {
        "worker/.venv/bin/python"
    });
    ensure!(
        python.is_file(),
        "not covered: offline worker interpreter is unavailable: {}",
        python.display()
    );
    let temp = TempDir::new()?;
    let package = temp.0.join("comic_worker");
    std::fs::create_dir(&package)?;
    std::fs::write(
        package.join("__init__.py"),
        "# Offline protocol fixture; no real worker imports.\n",
    )?;
    std::fs::write(package.join("__main__.py"), FAKE_WORKER)?;
    let plans = serde_json::json!({
        "retry-no-audio": ["No audio was received", "nO aUdIo WaS rEcEiVeD", null],
        "permanent-error": ["Unsupported offline voice", null],
        "continue-before": [null], "continue-failure": ["Unsupported offline voice"], "continue-after": [null],
        "reset-fail-1": ["Unsupported offline voice"], "reset-fail-2": ["Unsupported offline voice"],
        "reset-success": [null], "stop-fail-1": ["Unsupported offline voice"],
        "stop-fail-2": ["Unsupported offline voice"], "stop-fail-3": ["Unsupported offline voice"],
        "never-attempt": [null]
    });
    std::fs::write(temp.0.join("plans.json"), serde_json::to_vec(&plans)?)?;
    let mut paths = vec![temp.0.clone()];
    if let Some(existing) = std::env::var_os("PYTHONPATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    let pythonpath = std::env::join_paths(paths)?;

    // Verify the import before calling product code, so a path error cannot launch the real worker.
    let check = Command::new(&python)
        .args(["-c", "import comic_worker, pathlib, sys; assert pathlib.Path(comic_worker.__file__).resolve() == pathlib.Path(sys.argv[1]).resolve()"])
        .arg(package.join("__init__.py")).env("PYTHONPATH", &pythonpath)
        .env("PYTHONNOUSERSITE", "1").env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(&temp.0).output().context("not covered: cannot start offline Python")?;
    ensure!(
        check.status.success(),
        "not covered: fake worker import failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    // Command::env changes only the child environment; no unsafe process-wide set_var is needed.
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "local_speech_retries_continue_and_stop_offline",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ROOT, &temp.0)
        .env("COMIC_WORKER_PYTHON", &python)
        .env("PYTHONPATH", &pythonpath)
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(&temp.0)
        .output()?;
    eprintln!("{}", String::from_utf8_lossy(&output.stdout));
    eprintln!("{}", String::from_utf8_lossy(&output.stderr));
    ensure!(
        output.status.success(),
        "offline local speech regression test failed: {}",
        output.status
    );
    Ok(())
}
