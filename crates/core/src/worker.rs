use crate::models::{WorkerEvent, WorkerRequest};
use crate::process_group::{HideWindow, ProcessGroup};
use anyhow::{Context, Result, anyhow};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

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
                WorkerEvent::Result { .. } | WorkerEvent::Error { .. } => return Ok(evt),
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
