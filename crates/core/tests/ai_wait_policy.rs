//! Simulate long inference without waiting minutes in real time. Only loopback HTTP and a
//! small fake Python worker are used; no model/provider credentials or paid requests.
use pipeline_core::ai::providers::HttpLlmProvider;
use pipeline_core::ai::{ChatMessage, ContentPart, LlmProvider, UnifiedRequest};
use pipeline_core::job::{JobEngine, ResourceLimits};
use pipeline_core::models::{ProviderId, WorkerEvent, WorkerRequest};
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

async fn pass_old_processing_limits() {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(900)).await;
    tokio::time::resume();
    // Give already-expired timers a chance to finish before observing the pending task.
    tokio::time::sleep(Duration::from_millis(5)).await;
}

#[tokio::test]
async fn all_llm_transports_allow_inference_beyond_the_old_fixed_timeouts() {
    for provider in [
        ProviderId::OpenAi,
        ProviderId::Custom,
        ProviderId::Anthropic,
        ProviderId::Gemini,
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let (received, receive) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buffer = [0_u8; 8192];
            let (start, length) = loop {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                data.extend_from_slice(&buffer[..count]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&data[..end]);
                    let size = header
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .unwrap()
                        .1
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    break (end + 4, size);
                }
            };
            while data.len() < start + length {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                data.extend_from_slice(&buffer[..count]);
            }
            received.send(()).unwrap();
            if released.await.is_err() {
                return;
            }
            let body=match provider {
                ProviderId::Anthropic=>json!({"content":[{"type":"text","text":"completed"}],"stop_reason":"end_turn"}),
                ProviderId::Gemini=>json!({"candidates":[{"content":{"parts":[{"text":"completed"}]},"finishReason":"STOP"}]}),
                _=>json!({"choices":[{"message":{"content":"completed"},"finish_reason":"stop"}]}),
            }.to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        });
        let client =
            HttpLlmProvider::with_key_and_base_url(provider, "offline-placeholder", Some(base));
        let request = UnifiedRequest {
            model: "fixture".into(),
            system: "Fixture request".into(),
            messages: vec![ChatMessage {
                role: "user".into(),
                parts: vec![ContentPart {
                    text: Some("hello".into()),
                    image_path: None,
                }],
            }],
            json_schema: None,
            temperature: None,
            max_tokens: Some(8),
        };
        let running = tokio::spawn(async move { client.generate(request).await });
        tokio::time::timeout(Duration::from_secs(5), receive)
            .await
            .unwrap()
            .unwrap();
        pass_old_processing_limits().await;
        assert!(
            !running.is_finished(),
            "{provider:?} must not fail while the provider is still processing"
        );
        release.send(()).unwrap();
        let response = tokio::time::timeout(Duration::from_secs(2), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(response.text.as_deref(), Some("completed"));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn waiting_for_a_shared_speech_cache_does_not_expire() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_lazy("sqlite::memory:")
        .unwrap();
    let engine = JobEngine::new(pool.clone(), ResourceLimits::default());
    let owner = engine.lock_cache("same-speech").await.unwrap();
    let waiter = engine.clone();
    let (started, ready) = oneshot::channel();
    let waiting = tokio::spawn(async move {
        started.send(()).unwrap();
        waiter.lock_cache("same-speech").await
    });
    ready.await.unwrap();
    tokio::task::yield_now().await;
    pass_old_processing_limits().await;
    assert!(!waiting.is_finished());
    drop(owner);
    let lease = tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(lease);
    pool.close().await;
}

#[tokio::test]
async fn local_model_processing_has_no_default_300_second_cutoff() {
    let Ok(python) = pipeline_core::image_ops::resolve_worker_python() else {
        eprintln!("Local Python unavailable; local process acceptance skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("ai-wait-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let started = root.join("started");
    let release = root.join("release");
    let script = "import json,sys,time,pathlib\nprint(json.dumps({'event':'ready','device':'cpu','vram_free_mb':None,'worker_version':'fixture'}),flush=True)\nfor line in sys.stdin:\n pathlib.Path(sys.argv[1]).write_text('started')\n while not pathlib.Path(sys.argv[2]).exists(): time.sleep(.005)\n print(json.dumps({'event':'result','id':'fixture','ok':True,'data':{}}),flush=True)\n";
    let mut client = tokio::time::timeout(
        Duration::from_secs(5),
        pipeline_core::worker::WorkerClient::spawn(
            &python,
            &[
                "-u",
                "-c",
                script,
                started.to_str().unwrap(),
                release.to_str().unwrap(),
            ],
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let running = tokio::spawn(async move {
        client
            .call(WorkerRequest {
                id: "fixture".into(),
                method: "test".into(),
                params: json!({}),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    pass_old_processing_limits().await;
    assert!(!running.is_finished());
    std::fs::write(&release, b"ready").unwrap();
    let response = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(response, WorkerEvent::Result { ok: true, .. }));
    let path = root.canonicalize().unwrap();
    assert_eq!(
        path.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("ai-wait-policy-")
    );
    for _ in 0..10 {
        if std::fs::remove_dir_all(&path).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
