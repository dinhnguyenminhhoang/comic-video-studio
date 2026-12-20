//! Provider-wide backpressure shared by manual steps and automatic chapters.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;
use tokio::time::Instant;

static API_CONCURRENCY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn set_api_concurrency(limit: usize) {
    API_CONCURRENCY.store(limit.max(1), std::sync::atomic::Ordering::Relaxed);
    if let Some(gates) = GATES.get() {
        for gate in gates.lock().unwrap().values() { gate.changed.notify_waiters(); }
    }
}
static GATES: OnceLock<Mutex<HashMap<String, Arc<ProviderGate>>>> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct HttpFailure {
    pub status: u16,
    pub retry_after_secs: Option<u64>,
    pub message: String,
}

pub fn retry_after(header: Option<&str>, body: &str) -> Option<u64> {
    if let Some(header) = header {
        if let Ok(seconds) = header.trim().parse::<u64>() {
            return Some(seconds);
        }
        if let Ok(date) = httpdate::parse_http_date(header) {
            return Some(
                date.duration_since(SystemTime::now())
                    .unwrap_or_default()
                    .as_secs()
                    .saturating_add(1),
            );
        }
    }
    // Some OpenAI-compatible proxies put the cooldown only in their JSON error message.
    static COOLDOWN: OnceLock<regex::Regex> = OnceLock::new();
    COOLDOWN.get_or_init(|| regex::Regex::new(r"(?i)(?:cooldown\s+wait|retry\s+(?:after|in))\s*[:=]?\s*(\d+(?:\.\d+)?)\s*(ms|s|seconds?|m|minutes?)?").unwrap())
        .captures(body).and_then(|captures| {
            let value = captures[1].parse::<f64>().ok()?;
            let unit = captures.get(2).map(|v| v.as_str().to_ascii_lowercase()).unwrap_or_default();
            let seconds = if unit == "ms" { value / 1000.0 } else if unit.starts_with('m') { value * 60.0 } else { value };
            Some(seconds.ceil() as u64)
        })
}

#[derive(Default)]
struct State {
    active: usize,
    limit: usize,
    configured_maximum: usize,
    successes: usize,
    cooldown: Option<Instant>,
}

#[derive(Default)]
pub struct ProviderGate {
    state: Mutex<State>,
    changed: Notify,
}

impl ProviderGate {
    pub fn shared(identity: &str) -> Arc<Self> {
        let mut gates = GATES.get_or_init(Mutex::default).lock().unwrap();
        gates.entry(identity.to_string()).or_default().clone()
    }

    pub async fn acquire(self: &Arc<Self>, maximum: usize) -> ProviderPermit {
        loop {
            let configured = API_CONCURRENCY.load(std::sync::atomic::Ordering::Relaxed);
            let maximum = if configured == 0 { maximum.max(1) } else { configured };
            // Register before checking the state to avoid missing a release notification.
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let deadline = {
                let mut state = self.state.lock().unwrap();
                if state.limit == 0 || state.limit == state.configured_maximum {
                    state.limit = maximum;
                }
                state.limit = state.limit.min(maximum);
                state.configured_maximum = maximum;
                let deadline = state.cooldown.filter(|until| *until > Instant::now());
                if deadline.is_none() && state.active < state.limit {
                    state.active += 1;
                    return ProviderPermit {
                        gate: self.clone(),
                    };
                }
                deadline
            };
            if let Some(deadline) = deadline {
                tokio::select! { _ = tokio::time::sleep_until(deadline) => {}, _ = &mut notified => {} }
            } else {
                notified.await;
            }
        }
    }
}

pub struct ProviderPermit {
    gate: Arc<ProviderGate>,
}

impl ProviderPermit {
    pub fn rate_limited(&self, seconds: Option<u64>) {
        let mut state = self.gate.state.lock().unwrap();
        state.limit = (state.limit / 2).max(1);
        state.successes = 0;
        let now = Instant::now();
        let deadline = now
            .checked_add(Duration::from_secs(seconds.unwrap_or(10).max(1)))
            .unwrap_or_else(|| now + Duration::from_secs(86_400));
        state.cooldown = Some(state.cooldown.map_or(deadline, |old| old.max(deadline)));
        self.gate.changed.notify_waiters();
    }

    pub fn succeeded(&self) {
        let mut state = self.gate.state.lock().unwrap();
        state.successes += 1;
        if state.successes >= 8 {
            state.limit = (state.limit + 1).min(state.configured_maximum.max(1));
            state.successes = 0;
        }
    }
}

impl Drop for ProviderPermit {
    fn drop(&mut self) {
        self.gate.state.lock().unwrap().active -= 1;
        self.gate.changed.notify_waiters();
    }
}
