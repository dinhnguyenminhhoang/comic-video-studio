//! One model owner per WorkerPool. Caller cancellation closes its reply channel,
//! not the shared model process or the other requests in its batch.
use super::{WorkerClient, WorkerPool};
use crate::models::{WorkerEvent, WorkerRequest};
use anyhow::{Result, anyhow};
use serde_json::json;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

pub(super) struct Pending {
    request: WorkerRequest,
    reply: oneshot::Sender<std::result::Result<WorkerEvent, String>>,
}

pub(super) async fn submit(
    pool: &WorkerPool,
    program: &Path,
    args: &[&str],
    max_slots: usize,
    request: WorkerRequest,
) -> Result<WorkerEvent> {
    pool.limits
        .lock()
        .unwrap()
        .entry("vieneu".into())
        .or_insert(max_slots.max(1));
    let sender = {
        let mut owner = pool.vieneu.lock().unwrap();
        if owner.as_ref().is_none_or(|sender| sender.is_closed()) {
            let (tx, rx) = mpsc::channel(64);
            *owner = Some(tx);
            tokio::spawn(run(
                program.to_path_buf(),
                args.iter().map(|s| s.to_string()).collect(),
                pool.limits.clone(),
                rx,
            ));
        }
        owner.as_ref().unwrap().clone()
    };
    let (reply, response) = oneshot::channel();
    sender
        .send(Pending { request, reply })
        .await
        .map_err(|_| anyhow!("Worker VieNeu đã dừng, hãy chạy lại phần thiếu."))?;
    response
        .await
        .map_err(|_| anyhow!("Worker VieNeu không trả kết quả."))?
        .map_err(anyhow::Error::msg)
}

async fn collect(first: Pending, rx: &mut mpsc::Receiver<Pending>, max: usize) -> Vec<Pending> {
    let mut batch = vec![first];
    let until = tokio::time::Instant::now() + Duration::from_millis(40);
    while batch.len() < max {
        match tokio::time::timeout_at(until, rx.recv()).await {
            Ok(Some(item)) if !item.reply.is_closed() => batch.push(item),
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    batch.retain(|item| !item.reply.is_closed());
    batch
}

async fn all_cancelled(batch: &[Pending]) {
    loop {
        if batch.iter().all(|item| item.reply.is_closed()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn distribute(batch: Vec<Pending>, event: WorkerEvent) {
    let result = match event {
        WorkerEvent::Result { ok: true, data, .. } => data
            .get("results")
            .and_then(|v| v.as_array())
            .cloned()
            .ok_or_else(|| "Worker VieNeu trả sai cấu trúc lô.".to_string()),
        WorkerEvent::Error { msg, .. } => Err(msg),
        _ => Err("Worker VieNeu trả sự kiện không hợp lệ.".into()),
    };
    // Validate all IDs before delivering successes, so a truncated/mixed
    // protocol reply cannot associate audio with another segment.
    let valid = result.as_ref().is_ok_and(|items| {
        items.len() == batch.len()
            && batch.iter().all(|p| {
                items
                    .iter()
                    .filter(|v| v["id"].as_str() == Some(p.request.id.as_str()))
                    .count()
                    == 1
            })
    });
    for pending in batch {
        let answer =
            if valid {
                let row = result
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|v| v["id"].as_str() == Some(pending.request.id.as_str()))
                    .unwrap();
                if row["ok"].as_bool() == Some(true) {
                    Ok(WorkerEvent::Result {
                        id: pending.request.id,
                        ok: true,
                        data: row["data"].clone(),
                        vram_peak_mb: None,
                    })
                } else {
                    Ok(WorkerEvent::Error {
                        id: Some(pending.request.id),
                        code: "TTS_BATCH_ITEM_FAILED".into(),
                        retryable: false,
                        msg: row["error"]
                            .as_str()
                            .unwrap_or("VieNeu không tạo được đoạn audio.")
                            .into(),
                    })
                }
            } else {
                Err(result.as_ref().err().cloned().unwrap_or_else(|| {
                    "Lô VieNeu thiếu hoặc trùng mã đoạn, không nhận audio.".into()
                }))
            };
        let _ = pending.reply.send(answer);
    }
}

async fn run(
    program: PathBuf,
    args: Vec<String>,
    limits: Arc<Mutex<HashMap<String, usize>>>,
    mut rx: mpsc::Receiver<Pending>,
) {
    let mut worker: Option<WorkerClient> = None;
    loop {
        let first = tokio::select! {
            item=rx.recv() => match item {Some(p)=>p,None=>break},
            _=tokio::time::sleep(Duration::from_secs(30)) => {
                // WorkerPool owns the sole sender when no callers are queued.
                // Release the GPU model when that pool has been dropped.
                if rx.sender_strong_count()==0 {break;}
                continue;
            }
        };
        if first.reply.is_closed() {
            continue;
        }
        // A small bounded GPU batch fits the 4 GB class of devices; 4 slots
        // mean four texts sharing weights, never four sets of weights.
        let limit = limits
            .lock()
            .unwrap()
            .get("vieneu")
            .copied()
            .unwrap_or(1)
            .clamp(1, 4);
        let batch = collect(first, &mut rx, limit).await;
        if batch.is_empty() {
            continue;
        }
        if worker.is_none() {
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            match WorkerClient::spawn(&program, &args).await {
                Ok(client) => worker = Some(client),
                Err(error) => {
                    for item in batch {
                        let _ = item.reply.send(Err(error.to_string()));
                    }
                    continue;
                }
            }
        }
        let req = WorkerRequest {
            id: uuid::Uuid::new_v4().to_string(),
            method: "tts_synthesize_batch".into(),
            params: json!({"items":batch.iter().map(|p|json!({
                "id":p.request.id,"params":p.request.params
            })).collect::<Vec<_>>(),"batch_size":limit}),
        };
        let outcome = tokio::select! {
            result=worker.as_mut().unwrap().call_with_timeout(req,Duration::from_secs(300))=>result,
            _=all_cancelled(&batch)=>Err(anyhow!("Tất cả yêu cầu trong lô đã hủy.")),
        };
        match outcome {
            Ok(event) => {
                let reset = match &event {
                    WorkerEvent::Error { .. } => true,
                    WorkerEvent::Result { data, .. } => {
                        data["reset_worker"].as_bool() == Some(true)
                    }
                    _ => true,
                };
                distribute(batch, event);
                if reset {
                    if let Some(client) = worker.take() {
                        let _ = client.shutdown().await;
                    }
                }
            }
            Err(error) => {
                if let Some(client) = worker.take() {
                    let _ = client.shutdown().await;
                }
                for item in batch {
                    let _ = item.reply.send(Err(error.to_string()));
                }
            }
        }
    }
    if let Some(client) = worker {
        let _ = client.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pending(
        id: &str,
    ) -> (
        Pending,
        oneshot::Receiver<std::result::Result<WorkerEvent, String>>,
    ) {
        let (reply, rx) = oneshot::channel();
        (
            Pending {
                request: WorkerRequest {
                    id: id.into(),
                    method: "tts_synthesize".into(),
                    params: json!({}),
                },
                reply,
            },
            rx,
        )
    }
    #[tokio::test]
    async fn coalesces_requests_and_ignores_cancelled_waiters() {
        let (tx, mut rx) = mpsc::channel(8);
        let (first, _first_rx) = pending("a");
        let (cancelled, cancelled_rx) = pending("b");
        drop(cancelled_rx);
        let (third, _third_rx) = pending("c");
        tx.send(cancelled).await.unwrap();
        tx.send(third).await.unwrap();
        let batch = collect(first, &mut rx, 2).await;
        assert_eq!(
            batch
                .iter()
                .map(|p| p.request.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "c"]
        );
    }
    #[tokio::test]
    async fn routes_out_of_order_replies_and_isolates_failures() {
        let (a, ra) = pending("a");
        let (b, rb) = pending("b");
        distribute(
            vec![a, b],
            WorkerEvent::Result {
                id: "batch".into(),
                ok: true,
                vram_peak_mb: None,
                data: json!({"results":[{"id":"b","ok":false,"error":"bad text"},
                {"id":"a","ok":true,"data":{"out":"a.wav"}}]}),
            },
        );
        assert!(
            matches!(ra.await.unwrap().unwrap(),WorkerEvent::Result {data,..} if data["out"]=="a.wav")
        );
        assert!(
            matches!(rb.await.unwrap().unwrap(),WorkerEvent::Error {msg,..} if msg=="bad text")
        );
    }
    #[tokio::test]
    async fn rejects_duplicate_reply_ids() {
        let (a, ra) = pending("a");
        let (b, rb) = pending("b");
        distribute(
            vec![a, b],
            WorkerEvent::Result {
                id: "batch".into(),
                ok: true,
                vram_peak_mb: None,
                data: json!({"results":[{"id":"a","ok":true},{"id":"a","ok":true}]}),
            },
        );
        assert!(ra.await.unwrap().is_err());
        assert!(rb.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn cancelling_one_slot_keeps_the_other_slot_alive() {
        let (a, ra) = pending("a");
        let (b, rb) = pending("b");
        drop(ra);
        let batch = vec![a, b];
        assert!(
            tokio::time::timeout(Duration::from_millis(10), all_cancelled(&batch))
                .await
                .is_err()
        );
        distribute(
            batch,
            WorkerEvent::Result {
                id: "batch".into(),
                ok: true,
                vram_peak_mb: None,
                data: json!({"results":[{"id":"a","ok":true,"data":{"out":"a.wav"}},
                {"id":"b","ok":true,"data":{"out":"b.wav"}}]}),
            },
        );
        assert!(
            matches!(rb.await.unwrap().unwrap(),WorkerEvent::Result {data,..} if data["out"]=="b.wav")
        );
    }
    #[tokio::test]
    async fn four_slots_and_resize_reuse_the_same_python_process() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("speech-owner-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir)?;
        let script = dir.join("fake.py");
        std::fs::write(
            &script,
            r#"
import json,sys,os
print(json.dumps(dict(event="ready",device="cpu",vram_free_mb=None,worker_version="test")),flush=True)
for line in sys.stdin:
 r=json.loads(line)
 items=r["params"]["items"]
 print(json.dumps(dict(event="result",id=r["id"],ok=True,data=dict(results=[
   dict(id=i["id"],ok=True,data=dict(pid=os.getpid(),count=len(items))) for i in items
 ]))),flush=True)
"#,
        )?;
        let python = if cfg!(windows) {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../worker/.venv/Scripts/python.exe")
        } else {
            PathBuf::from("python3")
        };
        let pool = WorkerPool::default();
        let mut tasks = Vec::new();
        for n in 0..4 {
            let (pool, python, script) = (pool.clone(), python.clone(), script.clone());
            tasks.push(tokio::spawn(async move {
                pool.call_pooled(
                    &python,
                    &[script.to_str().unwrap()],
                    "vieneu",
                    4,
                    WorkerRequest {
                        id: n.to_string(),
                        method: "tts_synthesize".into(),
                        params: json!({}),
                    },
                )
                .await
            }));
        }
        let mut pid = None;
        for task in tasks {
            let event = task.await??;
            let WorkerEvent::Result { data, .. } = event else {
                panic!("Expected individual result")
            };
            assert_eq!(data["count"], 4);
            if let Some(expected) = pid {
                assert_eq!(data["pid"].as_u64(), Some(expected));
            }
            pid = data["pid"].as_u64();
        }
        pool.resize_pool("vieneu", 1).await;
        let event = pool
            .call_pooled(
                &python,
                &[script.to_str().unwrap()],
                "vieneu",
                1,
                WorkerRequest {
                    id: "next".into(),
                    method: "tts_synthesize".into(),
                    params: json!({}),
                },
            )
            .await?;
        assert!(matches!(event,WorkerEvent::Result {data,..}
            if data["pid"].as_u64()==pid && data["count"]==1));
        drop(pool);
        // No persistent database or audio is involved in this protocol test.
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
