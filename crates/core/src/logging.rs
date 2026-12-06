//! Separate rolling runtime log files for the desktop GUI app (`logs/app.log`)
//! and the Chat/Agent CLI (`logs/agent.log`), with ANSI stripping and secret redaction.
use crate::models::{RunnerOrigin, RuntimeLogSnapshot};
use crate::secrets::redact_secrets;
use crate::workspace::Workspace;
use anyhow::Result;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Rotate log file to `*.old.log` once it reaches 5 MB.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const DEFAULT_TAIL_LINES: usize = 300;
const MAX_TAIL_LINES: usize = 2000;

pub fn log_file_path(ws: &Workspace, runner: RunnerOrigin) -> PathBuf {
    let filename = match runner {
        RunnerOrigin::App => "app.log",
        RunnerOrigin::Agent => "agent.log",
    };
    ws.logs_dir().join(filename)
}

/// Removes ANSI CSI escape sequences (e.g. `\x1b[32m`) so plain log files stay readable in UI.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            let _ = chars.next();
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Thread-safe `std::io::Write` sink usable directly with `tracing_subscriber::fmt().with_writer(...)`.
/// Supports late binding via `set_log_file` so the desktop app attaches `logs/app.log` only after
/// acquiring `application.lock`.
#[derive(Clone, Default)]
pub struct DualLogWriter {
    target: Arc<Mutex<Option<PathBuf>>>,
    echo_stderr: bool,
}

impl DualLogWriter {
    pub fn new(echo_stderr: bool) -> Self {
        Self {
            target: Arc::new(Mutex::new(None)),
            echo_stderr,
        }
    }

    pub fn set_log_file(&self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut guard = self.target.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(path);
    }
}

impl Write for DualLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.echo_stderr {
            let _ = io::stderr().write_all(buf);
        }
        let guard = self.target.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = guard.as_ref() {
            let text = String::from_utf8_lossy(buf);
            let cleaned = redact_secrets(&strip_ansi(&text));
            if path.metadata().map(|m| m.len()).unwrap_or(0) >= MAX_LOG_BYTES {
                let backup = path.with_extension("old.log");
                let _ = fs::remove_file(&backup);
                let _ = fs::rename(path, &backup);
            }
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = file.write_all(cleaned.as_bytes());
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.echo_stderr {
            let _ = io::stderr().flush();
        }
        Ok(())
    }
}

pub fn read_runtime_log(
    ws: &Workspace,
    runner: RunnerOrigin,
    max_lines: usize,
) -> Result<RuntimeLogSnapshot> {
    let limit = if max_lines == 0 {
        DEFAULT_TAIL_LINES
    } else {
        max_lines.min(MAX_TAIL_LINES)
    };
    let path = log_file_path(ws, runner);
    if !path.is_file() {
        return Ok(RuntimeLogSnapshot {
            runner,
            log_path: path.display().to_string(),
            size_bytes: 0,
            lines: Vec::new(),
        });
    }
    let raw = fs::read(&path)?;
    let size_bytes = raw.len() as u64;
    let text = String::from_utf8_lossy(&raw);
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .take(limit)
        .map(str::to_string)
        .collect();
    lines.reverse();
    Ok(RuntimeLogSnapshot {
        runner,
        log_path: path.display().to_string(),
        size_bytes,
        lines,
    })
}

pub fn clear_runtime_log(ws: &Workspace, runner: RunnerOrigin) -> Result<()> {
    fs::create_dir_all(ws.logs_dir())?;
    let path = log_file_path(ws, runner);
    if path.exists() {
        fs::write(&path, b"")?;
    }
    let backup = path.with_extension("old.log");
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }
    Ok(())
}
