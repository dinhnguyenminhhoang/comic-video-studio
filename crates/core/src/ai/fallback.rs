//! Per-job primary failure tracking shared by every configured model fallback.

use crate::ai::rate_limit::HttpFailure;
use crate::ai::{LlmProvider, ModelInfo, ProviderCaps, UnifiedRequest, UnifiedResponse};
use crate::models::ProviderId;
use anyhow::Result;
use async_trait::async_trait;
use std::sync::Mutex;

/// The first provider failure must reach job backoff even for normally permanent HTTP errors.
#[derive(Debug, thiserror::Error)]
#[error("Model chính gặp lỗi; thử lại để xác định lỗi có lặp lại hay không")]
pub(crate) struct PrimaryFailure { pub retry_budget: u32 }

/// Consumed by the task's recovery path before it can make another primary request.
#[derive(Debug, thiserror::Error)]
#[error("Tác vụ đã chuyển sang model dự phòng")]
pub(crate) struct FallbackRequired;

pub(crate) fn fallback_required(error: &anyhow::Error) -> bool {
    error.is::<FallbackRequired>()
}

#[derive(Debug, PartialEq, Eq)]
enum FailureKey {
    Http(u16, String),
    Timeout,
    Transport(String),
    Response(String),
}

fn normalized(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn failure_key(error: &anyhow::Error) -> Option<FailureKey> {
    if let Some(failure) = error.downcast_ref::<HttpFailure>() {
        // Compare the provider's error code/type/message, excluding request IDs and
        // other envelope metadata that change on every request.
        let message = failure
            .message
            .find('{')
            .and_then(|start| {
                serde_json::from_str::<serde_json::Value>(&failure.message[start..]).ok()
            })
            .and_then(|body| {
                let detail = body.get("error").unwrap_or(&body);
                if let Some(message) = detail.as_str() {
                    return Some(normalized(message));
                }
                let fields = ["code", "type", "message"].map(|key| detail.get(key).cloned());
                fields
                    .iter()
                    .any(Option::is_some)
                    .then(|| serde_json::json!(fields).to_string())
            })
            .unwrap_or_else(|| normalized(&failure.message));
        return Some(FailureKey::Http(failure.status, message));
    }
    if error.is::<tokio::time::error::Elapsed>() {
        return Some(FailureKey::Timeout);
    }
    if let Some(request) = error.downcast_ref::<reqwest::Error>() {
        if request.is_timeout() {
            return Some(FailureKey::Timeout);
        }
        return Some(FailureKey::Transport(normalized(
            &error.root_cause().to_string(),
        )));
    }
    if let Some(response) = error.downcast_ref::<serde_json::Error>() {
        let message = response.to_string();
        let problem = message.split(" at line ").next().unwrap_or(&message);
        return Some(FailureKey::Response(format!(
            "{:?}:{}",
            response.classify(),
            normalized(problem)
        )));
    }
    let message = error.to_string();
    if message.starts_with("CONTENT_REFUSED:")
        || message == "Provider returned empty choices"
        || message == "Gemini returned empty candidates"
    {
        return Some(FailureKey::Response(normalized(&message)));
    }
    // Budgets, local image/filesystem failures, credentials and handoff waits are
    // intentionally not provider failures. They must not spend money on fallback.
    None
}

#[derive(Default)]
struct FailureStreak {
    last: Option<FailureKey>,
    count: u32,
    switched: bool,
}

/// Own one state per Vision unit, script unit or memory job, outside the retry closure.
/// After switching, retries and chunk splits bypass primary until that job ends.
pub(crate) struct FallbackState {
    enabled: bool,
    primary_failure_limit: u32,
    streak: Mutex<FailureStreak>,
}

impl FallbackState {
    #[cfg(test)]
    pub(crate) fn new(enabled: bool) -> Self {
        Self::with_retries(enabled, crate::models::default_fallback_retries())
    }
    pub(crate) fn with_retries(enabled: bool, retries: u32) -> Self {
        Self {
            enabled,
            primary_failure_limit: retries.min(crate::models::MAX_FALLBACK_RETRIES) + 1,
            streak: Mutex::new(FailureStreak::default()),
        }
    }

    fn switched(&self) -> bool {
        self.enabled && self.streak.lock().unwrap().switched
    }

    pub(crate) fn activate(&self) {
        if self.enabled {
            self.streak.lock().unwrap().switched = true;
        }
    }

    fn success(&self) {
        let mut streak = self.streak.lock().unwrap();
        streak.last = None;
        streak.count = 0;
    }

    fn failure(&self, error: anyhow::Error) -> anyhow::Error {
        if !self.enabled {
            return error;
        }
        let Some(key) = failure_key(&error) else {
            self.success();
            return error;
        };
        let mut streak = self.streak.lock().unwrap();
        streak.count = if streak.last.as_ref() == Some(&key) {
            streak.count.saturating_add(1)
        } else {
            1
        };
        streak.last = Some(key);
        if streak.count >= self.primary_failure_limit {
            streak.switched = true;
            error.context(FallbackRequired)
        } else {
            error.context(PrimaryFailure { retry_budget: self.primary_failure_limit + 2 })
        }
    }
}

pub(crate) struct TrackedPrimary<'a> {
    pub inner: &'a dyn LlmProvider,
    pub state: &'a FallbackState,
}

#[async_trait]
impl LlmProvider for TrackedPrimary<'_> {
    fn output_retries(&self) -> u32 {
        if self.state.enabled {
            self.state.primary_failure_limit - 1
        } else {
            self.inner.output_retries()
        }
    }
    fn id(&self) -> ProviderId {
        self.inner.id()
    }

    fn caps(&self, model: &str) -> ProviderCaps {
        self.inner.caps(model)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        self.inner.list_models().await
    }

    async fn generate(&self, request: UnifiedRequest) -> Result<UnifiedResponse> {
        if self.state.switched() {
            return Err(FallbackRequired.into());
        }
        match self.inner.generate(request).await {
            Ok(response) => {
                self.state.success();
                Ok(response)
            }
            Err(error) => Err(self.state.failure(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;

    #[test]
    fn configured_retries_control_exact_switch_point() {
        for retries in [0, 1, 3, 10] {
            let state = FallbackState::with_retries(true, retries);
            for attempt in 1..=retries + 1 {
                let error = state.failure(http_error(502, "unavailable", "any"));
                assert_eq!(fallback_required(&error), attempt == retries + 1);
            }
        }
    }

    fn http_error(status: u16, message: &str, request_id: &str) -> anyhow::Error {
        HttpFailure {
            status,
            retry_after_secs: None,
            message: format!(
                "Proxy HTTP {status}: {}",
                serde_json::json!({
                    "error": {"type": "api_error", "message": message},
                    "request_id": request_id,
                })
            ),
        }
        .into()
    }

    #[test]
    fn matching_errors_ignore_request_metadata_and_switch_on_second_occurrence() {
        let state = FallbackState::new(true);
        assert!(
            state
                .failure(http_error(502, "Cannot connect", "a"))
                .is::<PrimaryFailure>()
        );
        assert!(!state.switched());
        assert!(fallback_required(&state.failure(http_error(
            502,
            "Cannot connect",
            "b"
        ))));
        assert!(state.switched());
    }

    #[test]
    fn different_status_or_message_starts_a_new_streak() {
        let state = FallbackState::new(true);
        for (status, message) in [
            (502, "Cannot connect"),
            (503, "Cannot connect"),
            (503, "Overloaded"),
        ] {
            assert!(
                state
                    .failure(http_error(status, message, "a"))
                    .is::<PrimaryFailure>()
            );
            assert!(!state.switched());
        }
        assert!(fallback_required(&state.failure(http_error(
            503,
            "Overloaded",
            "b"
        ))));
    }

    #[test]
    fn success_breaks_the_streak_and_jobs_are_independent() {
        let state = FallbackState::new(true);
        let other_job = FallbackState::new(true);
        let _ = state.failure(http_error(502, "Cannot connect", "a"));
        state.success();
        assert!(
            state
                .failure(http_error(502, "Cannot connect", "b"))
                .is::<PrimaryFailure>()
        );
        assert!(
            other_job
                .failure(http_error(502, "Cannot connect", "c"))
                .is::<PrimaryFailure>()
        );
        assert!(!state.switched());
        assert!(!other_job.switched());
        assert!(fallback_required(&state.failure(http_error(
            502,
            "Cannot connect",
            "d"
        ))));
        assert!(!other_job.switched());
    }

    #[test]
    fn disabled_fallback_keeps_original_errors() {
        let state = FallbackState::new(false);
        for _ in 0..3 {
            let err = state.failure(http_error(502, "Cannot connect", "a"));
            assert!(!err.is::<PrimaryFailure>());
            assert!(!fallback_required(&err));
            assert_eq!(err.downcast_ref::<HttpFailure>().unwrap().status, 502);
        }
        state.activate();
        assert!(!state.switched());
    }

    #[test]
    fn local_failures_never_trigger_fallback_and_break_provider_streaks() {
        let state = FallbackState::new(true);
        for message in [
            "Daily API budget exceeded",
            "Failed to open image for Vision",
            "Handoff pending",
            "timeout in a filename",
        ] {
            let _ = state.failure(http_error(502, "Cannot connect", "a"));
            let err = state.failure(anyhow!(message));
            assert!(!err.is::<PrimaryFailure>());
            assert!(!fallback_required(&err));
            assert!(!state.switched());
            state.success();
        }
    }

    #[test]
    fn an_explicit_switch_stays_active_for_the_rest_of_the_job() {
        let state = FallbackState::new(true);
        state.activate();
        state.success();
        assert!(state.switched());
    }

    #[tokio::test]
    async fn profile_timeouts_with_context_use_the_same_streak() {
        let state = FallbackState::new(true);
        for attempt in 1..=2 {
            let timeout =
                tokio::time::timeout(std::time::Duration::ZERO, std::future::pending::<()>())
                    .await
                    .unwrap_err();
            let error =
                state.failure(anyhow::Error::new(timeout).context("AI timeout sau 30 giây"));
            assert_eq!(fallback_required(&error), attempt == 2);
        }
    }
}
