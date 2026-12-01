//! Performance and recovery invariants; no provider keys or paid requests.
use pipeline_core::ai::batch::{
    narration_word_budget, pack_missing_units, page_units, proportional_words,
};
use pipeline_core::ai::rate_limit::{ProviderGate, retry_after};
use pipeline_core::db::{connect_and_migrate, create_series, upsert_chapter};
use pipeline_core::models::{ReadingDirection, TtsConfig, WorkerEvent, WorkerRequest};
use pipeline_core::worker::WorkerPool;
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("speed-pipeline-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let Ok(path) = self.0.canonicalize() else {
            return;
        };
        if path.parent() == Some(std::env::temp_dir().canonicalize().unwrap().as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("speed-pipeline-")
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[test]
fn batching_reduces_requests_without_losing_page_order_or_checkpoints() {
    let pages = (1..=12).map(|i| (i, vec![i])).collect();
    let units = page_units(pages, 6);
    let mut cached = vec![false; 12];
    let packed = pack_missing_units(units.clone(), &cached, 6, 4);
    assert_eq!(packed.len(), 3);
    assert_eq!(
        packed
            .iter()
            .flat_map(|u| u.items.clone())
            .collect::<Vec<_>>(),
        (1..=12).collect::<Vec<_>>()
    );
    cached[4] = true;
    let packed = pack_missing_units(units, &cached, 6, 4);
    assert_eq!(
        packed.iter().map(|u| u.key()).collect::<Vec<_>>(),
        [
            "pages_001_004",
            "page_005_1",
            "pages_006_009",
            "pages_010_012"
        ]
    );
    let split = page_units(vec![(1, (0..9).collect::<Vec<_>>()), (2, vec![9])], 6);
    let packed = pack_missing_units(split, &[], 6, 4);
    assert_eq!(
        packed.len(),
        3,
        "oversized page shards keep their original checkpoints"
    );
}

#[test]
fn small_pages_share_the_chapter_word_budget_instead_of_each_adding_thirty_words() {
    let allocated = (0..136)
        .map(|i| proportional_words(775, [i], 136))
        .collect::<Vec<_>>();
    assert_eq!(allocated.iter().sum::<usize>(), 775);
    assert!(allocated.iter().all(|n| *n <= 6));
    assert_eq!(proportional_words(775, 0..136, 136), 775);
}

#[tokio::test]
async fn word_budget_learns_the_selected_voices_rate_and_applies_requested_speed() {
    let temp = Temp::new();
    let pool = connect_and_migrate(&temp.0.join("library.db"))
        .await
        .unwrap();
    let series = create_series(&pool, "Speed fixture", "vi", ReadingDirection::Ltr, "")
        .await
        .unwrap();
    let chapter = upsert_chapter(&pool, &series.id, "1", "").await.unwrap();
    let mut cfg = TtsConfig::default();
    cfg.voice = "speed-fixture".into();
    cfg.speed = 1.25;
    assert_eq!(narration_word_budget(&pool, &cfg, 5.0).await.unwrap(), 1625);
    let mut old = cfg.clone();
    old.speed = 1.0;
    for idx in 0..5 {
        sqlx::query("INSERT INTO script_segments (id, chapter_id, idx, text, audio_file, duration_ms, audio_voice, audio_config_json) VALUES (?, ?, ?, ?, 'sample.wav', 20000, ?, ?)")
            .bind(uuid::Uuid::new_v4().to_string()).bind(&chapter.id).bind(idx)
            .bind(vec!["từ"; 90].join(" ")).bind(&cfg.voice).bind(serde_json::to_string(&old).unwrap())
            .execute(&pool).await.unwrap();
    }
    assert_eq!(narration_word_budget(&pool, &cfg, 5.0).await.unwrap(), 1688);
    assert!(narration_word_budget(&pool, &cfg, f32::NAN).await.is_err());
    pool.close().await;
}

#[test]
fn retry_after_understands_seconds_http_dates_and_proxy_cooldowns() {
    assert_eq!(retry_after(Some("145"), ""), Some(145));
    assert_eq!(
        retry_after(None, "All accounts rate-limited. Cooldown wait 12.4s"),
        Some(13)
    );
    assert_eq!(retry_after(None, "retry in 2 minutes"), Some(120));
    let date = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(60));
    assert!((59..=61).contains(&retry_after(Some(&date), "").unwrap()));
    assert_eq!(retry_after(None, "unrelated account 123"), None);
}

#[tokio::test]
async fn every_http_transport_preserves_provider_retry_after_for_the_shared_queue() {
    use pipeline_core::ai::providers::HttpLlmProvider;
    use pipeline_core::ai::rate_limit::HttpFailure;
    use pipeline_core::ai::{LlmProvider, UnifiedRequest};
    use pipeline_core::models::ProviderId;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for provider in [
        ProviderId::OpenAi,
        ProviderId::Custom,
        ProviderId::Anthropic,
        ProviderId::Gemini,
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 8192];
            let mut data = Vec::new();
            loop {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                data.extend_from_slice(&buffer[..count]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&data[..end]);
                    let length = header
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    if data.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 145\r\nContent-Length: 4\r\nConnection: close\r\n\r\nslow").await.unwrap();
        });
        let client =
            HttpLlmProvider::with_key_and_base_url(provider, "offline-placeholder", Some(base));
        let error = client
            .generate(UnifiedRequest {
                model: "fixture".into(),
                system: String::new(),
                messages: Vec::new(),
                json_schema: None,
                temperature: None,
                max_tokens: None,
            })
            .await
            .unwrap_err();
        let failure = error.downcast_ref::<HttpFailure>().unwrap();
        assert_eq!(failure.status, 429);
        assert_eq!(failure.retry_after_secs, Some(145));
        server.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn rate_limit_cooldown_is_shared_and_waiting_can_be_cancelled() {
    let id = uuid::Uuid::new_v4().to_string();
    let gate = ProviderGate::shared(&id);
    let first = gate.acquire(4).await;
    first.rate_limited(Some(60));
    drop(first);
    let second = ProviderGate::shared(&id);
    let waiting = tokio::spawn(async move { second.acquire(4).await });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(59)).await;
    assert!(!waiting.is_finished());
    waiting.abort();
    let _ = waiting.await;
    tokio::time::advance(Duration::from_secs(1)).await;
    let a = gate.acquire(4).await;
    let b = gate.acquire(4).await;
    let third = gate.clone();
    let waiting = tokio::spawn(async move { third.acquire(4).await });
    tokio::task::yield_now().await;
    assert!(
        !waiting.is_finished(),
        "429 reduces the shared concurrency from 4 to 2"
    );
    drop(a);
    let c = waiting.await.unwrap();
    drop(c);
    drop(b);
}

#[tokio::test]
async fn malformed_huge_retry_after_cannot_panic_the_queue() {
    let gate = ProviderGate::shared(&uuid::Uuid::new_v4().to_string());
    let permit = gate.acquire(4).await;
    permit.rate_limited(Some(u64::MAX));
}

fn request(id: &str, block: bool) -> WorkerRequest {
    WorkerRequest {
        id: id.into(),
        method: "probe".into(),
        params: json!({"block": block}),
    }
}
fn pid(event: WorkerEvent) -> u64 {
    let WorkerEvent::Result { data, .. } = event else {
        panic!("expected result")
    };
    data["pid"].as_u64().unwrap()
}

#[tokio::test]
async fn speech_worker_is_reused_but_a_cancelled_request_never_reuses_its_process() {
    let python = pipeline_core::image_ops::resolve_worker_python().unwrap();
    let temp = Temp::new();
    let started = temp.0.join("started");
    let script = "import json,sys,os,time,pathlib\nprint(json.dumps({'event':'ready','device':'cpu','vram_free_mb':None,'worker_version':'fixture'}),flush=True)\nfor line in sys.stdin:\n r=json.loads(line)\n if r['params']['block']:\n  pathlib.Path(sys.argv[1]).write_text('started')\n  while True: time.sleep(.005)\n print(json.dumps({'event':'result','id':r['id'],'ok':True,'data':{'pid':os.getpid()}}),flush=True)\n";
    let args = ["-u", "-c", script, started.to_str().unwrap()];
    let workers = WorkerPool::default();
    let one = pid(workers
        .call(&python, &args, request("one", false))
        .await
        .unwrap());
    assert_eq!(
        one,
        pid(workers
            .call(&python, &args, request("two", false))
            .await
            .unwrap())
    );
    let (child_pool, child_python, marker) = (workers.clone(), python.clone(), started.clone());
    let blocked = tokio::spawn(async move {
        child_pool
            .call(
                &child_python,
                &["-u", "-c", script, marker.to_str().unwrap()],
                request("blocked", true),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    blocked.abort();
    let _ = blocked.await;
    let next = pid(tokio::time::timeout(
        Duration::from_secs(5),
        workers.call(&python, &args, request("next", false)),
    )
    .await
    .unwrap()
    .unwrap());
    assert_ne!(
        one, next,
        "a cancelled RPC must restart before reading another reply"
    );
    drop(workers);
}

#[tokio::test]
#[ignore = "Offline VieNeu model benchmark; writes only to a unique temporary workspace"]
async fn live_warm_speech_runs_three_requests_through_one_worker() {
    let python = pipeline_core::image_ops::resolve_worker_python().unwrap();
    let temp = Temp::new();
    let workers = WorkerPool::default();
    for i in 0..3 {
        let started = std::time::Instant::now();
        let response = workers.call(&python, &["-m", "comic_worker"], WorkerRequest {
            id: format!("warm-{i}"), method: "tts_synthesize".into(),
            params: json!({"text": "Trước đường kiếm xé gió lao tới, nam tử tóc bạc siết chặt binh khí, ánh mắt lóe lên sát khí khi tập trung đối phó với từng mảnh kình khí đang cuộn trào.", "voice": "vieneu:Ngọc Huyền", "out": temp.0.join(format!("speech-{i}.wav")), "speed": 1.25, "pitch": 0, "volume": 1}),
        }).await.unwrap();
        let WorkerEvent::Result { ok, data, .. } = response else {
            panic!("model returned an error: {response:?}")
        };
        assert!(ok);
        assert_eq!(data["engine"], "vieneu_tts");
        assert_eq!(data["voice"], "vieneu:Ngọc Huyền");
        println!(
            "WARM_SPEECH {}",
            json!({"request": i + 1, "elapsed_ms": started.elapsed().as_millis(), "audio_ms": data["duration_ms"]})
        );
    }
    drop(workers);
}

#[tokio::test]
#[ignore = "Requires an explicitly prepared isolated snapshot in COMIC_BENCH_WORKSPACE and COMIC_BENCH_CHAPTER"]
async fn live_saved_chapter_render_benchmark() {
    let root = std::env::var("COMIC_BENCH_WORKSPACE").expect("isolated snapshot required");
    let chapter = std::env::var("COMIC_BENCH_CHAPTER").unwrap();
    let ws = pipeline_core::Workspace::new(root);
    assert!(
        ws.root().join(".isolated-performance-benchmark").is_file(),
        "refusing to benchmark a live library"
    );
    let pool = connect_and_migrate(&ws.db_path()).await.unwrap();
    let engine = pipeline_core::job::JobEngine::new(pool.clone(), Default::default());
    let start = std::time::Instant::now();
    let output = pipeline_core::render::render_chapter_video(&pool, &ws, &engine, &chapter, false)
        .await
        .unwrap();
    println!(
        "CHAPTER_RENDER {}",
        json!({"elapsed_ms": start.elapsed().as_millis(), "result": output})
    );
    pool.close().await;
}
