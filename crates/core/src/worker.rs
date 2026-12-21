use crate::models::{WorkerEvent, WorkerRequest};
use crate::process_group::{HideWindow, ProcessGroup};
use anyhow::{Context, Result, anyhow};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
mod vieneu_batch;

/// Minimal JSON Lines client for the long-lived Python image worker.
/// Protocol: Rust writes one JSON object per line to stdin; worker emits JSON events on stdout.
/// The child process is attached to a Windows Job Object so it never outlives the host app.
pub struct WorkerClient {
    child: Child,
    _process_group: Option<ProcessGroup>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    pub ready_info: WorkerEvent,
}

/// Reuse model weights between requests. A checked-out process belongs to the request:
/// dropping a cancelled request kills it rather than leaving an unread response in the pool.
#[derive(Clone, Default)]
pub struct WorkerPool {
    slots: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<WorkerClient>>>>>>,
    rr: Arc<std::sync::atomic::AtomicUsize>,
    limits: Arc<Mutex<HashMap<String, usize>>>,
    vieneu: Arc<Mutex<Option<tokio::sync::mpsc::Sender<vieneu_batch::Pending>>>>,
}

impl WorkerPool {
    pub async fn resize_pool(&self, pool_key: &str, max_slots: usize) {
        let max_slots = max_slots.max(1);
        self.limits.lock().unwrap().insert(pool_key.into(), max_slots);
        let retired = self.slots.lock().unwrap().iter().filter_map(|(key, slot)| {
            let mut parts = key.rsplit('|');
            let index = parts.next()?.parse::<usize>().ok()?;
            (parts.next()? == pool_key && index >= max_slots).then(|| slot.clone())
        }).collect::<Vec<_>>();
        for slot in retired {
            if let Ok(mut idle) = slot.try_lock() { idle.take(); }
        }
    }
    pub async fn call(
        &self,
        program: &Path,
        args: &[&str],
        req: WorkerRequest,
    ) -> Result<WorkerEvent> {
        self.call_pooled(program, args, "default", 1, req).await
    }

    /// Dispatches `req` across up to `max_slots` warm worker processes sharing `pool_key`.
    pub async fn call_pooled(
        &self,
        program: &Path,
        args: &[&str],
        pool_key: &str,
        max_slots: usize,
        req: WorkerRequest,
    ) -> Result<WorkerEvent> {
        if pool_key == "vieneu" {
            return vieneu_batch::submit(self, program, args, max_slots, req).await;
        }
        let slots = *self.limits.lock().unwrap().entry(pool_key.into()).or_insert(max_slots.max(1));
        let slot_idx = if slots == 1 {
            0
        } else {
            self.rr.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % slots
        };
        let candidates = {
            let mut workers = self.slots.lock().unwrap();
            (0..slots).map(|offset| {
                let index = (slot_idx + offset) % slots;
                let key = format!("{}|{:?}|{pool_key}|{index}", program.display(), args);
                (index, workers.entry(key).or_default().clone())
            }).collect::<Vec<_>>()
        };
        // Prefer an idle worker instead of queuing behind a slow round-robin worker.
        let available = candidates.iter().find_map(|(index, slot)| {
            slot.clone().try_lock_owned().ok().map(|guard| (*index, guard))
        });
        let (slot_idx, mut idle) = match available {
            Some(worker) => worker,
            None => (candidates[0].0, candidates[0].1.clone().lock_owned().await),
        };
        let mut client = match idle.take() {
            Some(mut client) => {
                if client.child.try_wait()?.is_none() {
                    client
                } else {
                    WorkerClient::spawn(program, args).await?
                }
            }
            None => WorkerClient::spawn(program, args).await?,
        };
        let result = client.call(req).await;
        let current_limit = self.limits.lock().unwrap().get(pool_key).copied().unwrap_or(slots);
        if result.is_ok() && slot_idx < current_limit {
            *idle = Some(client);
        }
        result
    }
}

impl WorkerClient {
    pub async fn spawn(program: &Path, args: &[&str]) -> Result<Self> {
        let mut cmd = Command::new(program);
        cmd.hide_window();
        cmd.args(args)
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("Failed to spawn worker: {}", program.display()))?;

        let process_group = match ProcessGroup::new() {
            Ok(pg) => {
                if let Some(pid) = child.id() {
                    if let Err(err) = pg.assign_pid(pid) {
                        tracing::warn!("Could not assign worker pid {pid} to Job Object: {err}");
                    }
                }
                Some(pg)
            }
            Err(err) => {
                tracing::warn!("Could not create Windows Job Object: {err}");
                None
            }
        };

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Worker stdin unavailable"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("Worker stdout unavailable"))?,
        );

        let mut client = Self {
            child,
            _process_group: process_group,
            stdin,
            stdout,
            ready_info: WorkerEvent::Ready {
                device: "unknown".into(),
                vram_free_mb: None,
                worker_version: "0.0.0".into(),
            },
        };

        let ready = tokio::time::timeout(Duration::from_secs(30), client.read_event())
            .await
            .context("Worker không sẵn sàng sau 30 giây.")??;
        match ready {
            WorkerEvent::Ready { .. } => {
                client.ready_info = ready;
                Ok(client)
            }
            other => Err(anyhow!("Expected Ready event from worker, got: {other:?}")),
        }
    }

    pub async fn ping(&mut self) -> Result<WorkerEvent> {
        self.call(WorkerRequest {
            id: uuid::Uuid::new_v4().to_string(),
            method: "ping".into(),
            params: serde_json::json!({}),
        })
        .await
    }

    pub async fn call(&mut self, req: WorkerRequest) -> Result<WorkerEvent> {
        self.call_inner(req).await
    }

    pub async fn call_with_timeout(
        &mut self,
        req: WorkerRequest,
        deadline: Duration,
    ) -> Result<WorkerEvent> {
        match tokio::time::timeout(deadline, self.call_inner(req)).await {
            Ok(result) => result,
            Err(_) => {
                let _ = self.child.kill().await;
                Err(anyhow!(
                    "Worker xử lý quá {} giây và đã được dừng. Có thể chạy lại phần còn thiếu.",
                    deadline.as_secs().max(1)
                ))
            }
        }
    }

    async fn call_inner(&mut self, req: WorkerRequest) -> Result<WorkerEvent> {
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await?;

        loop {
            let evt = self.read_event().await?;
            match evt {
                WorkerEvent::Progress { .. } | WorkerEvent::Ready { .. } => continue,
                WorkerEvent::Result { ref id, .. } if id == &req.id => return Ok(evt),
                WorkerEvent::Error { ref id, .. } if id.as_deref() == Some(req.id.as_str()) => {
                    return Ok(evt);
                }
                _ => {
                    return Err(anyhow!(
                        "Worker trả kết quả không đúng mã yêu cầu; tiến trình sẽ được khởi động lại."
                    ));
                }
            }
        }
    }

    async fn read_event(&mut self) -> Result<WorkerEvent> {
        let mut buf = String::new();
        let n = self.stdout.read_line(&mut buf).await?;
        if n == 0 {
            return Err(anyhow!("Worker closed stdout unexpectedly"));
        }
        let evt: WorkerEvent = serde_json::from_str(buf.trim())
            .with_context(|| format!("Invalid worker JSON line: {}", buf.trim()))?;
        Ok(evt)
    }

    pub async fn shutdown(mut self) -> Result<()> {
        let _ = self.child.kill().await;
        Ok(())
    }
}
