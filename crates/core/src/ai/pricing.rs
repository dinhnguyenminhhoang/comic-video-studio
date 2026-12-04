use crate::models::{ProviderId, TokenUsage};

/// Default approximate per-1M-token USD prices (input, output).
/// Users can customize or override these in settings as provider pricing changes.
pub fn estimate_cost_usd(provider: ProviderId, model: &str, usage: &TokenUsage) -> f64 {
    let m = model.to_ascii_lowercase();
    let (in_per_m, out_per_m) = match provider {
        ProviderId::OpenAi => {
            if m.contains("mini") || m.contains("nano") {
                (0.15, 0.60)
            } else {
                (2.50, 10.00)
            }
        }
        ProviderId::Anthropic => {
            if m.contains("haiku") {
                (0.80, 4.00)
            } else if m.contains("opus") {
                (15.00, 75.00)
            } else {
                (3.00, 15.00)
            }
        }
        ProviderId::Gemini => {
            if m.contains("flash") {
                (0.15, 0.60)
            } else {
                (1.25, 10.00)
            }
        }
        ProviderId::Custom => {
            if m.contains("flash") || m.contains("mini") || m.contains("nano") {
                (0.15, 0.60)
            } else if m.contains("haiku") {
                (0.80, 4.00)
            } else if m.contains("opus") {
                (15.00, 75.00)
            } else if m.contains("claude") || m.contains("sonnet") {
                (3.00, 15.00)
            } else {
                (2.00, 8.00)
            }
        }
    };

    let cost = (usage.input_tokens as f64 / 1_000_000.0) * in_per_m
        + (usage.output_tokens as f64 / 1_000_000.0) * out_per_m;
    (cost * 1_000_000.0).round() / 1_000_000.0
}
