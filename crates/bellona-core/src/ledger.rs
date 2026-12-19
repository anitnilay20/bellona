use serde::{Deserialize, Serialize};

/// Estimates turn cost in USD from input, output, and cached input token counts.
pub fn estimate_turn_cost_usd(
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
) -> f64 {
    let m = model.to_ascii_lowercase();
    // Rates per 1M tokens: (input_usd, output_usd, cached_input_usd)
    let (in_rate, out_rate, cache_rate) = if m.contains("opus") || m.contains("fable") {
        (15.0, 75.0, 1.50)
    } else if m.contains("haiku") || m.contains("flash") || m.contains("mini") {
        (0.80, 4.0, 0.08)
    } else if m.contains("o3") {
        (10.0, 40.0, 2.50)
    } else if m.contains("gpt-5") || m.contains("codex") {
        (2.50, 10.0, 0.25)
    } else if m.contains("gemini") {
        (1.25, 10.0, 0.31)
    } else {
        // Sonnet / default frontier coding tier
        (3.0, 15.0, 0.30)
    };

    let billable_in = input_tokens.saturating_sub(cached_tokens);
    let cost_in = (billable_in as f64 / 1_000_000.0) * in_rate;
    let cost_cache = (cached_tokens as f64 / 1_000_000.0) * cache_rate;
    let cost_out = (output_tokens as f64 / 1_000_000.0) * out_rate;
    cost_in + cost_cache + cost_out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetPolicy {
    pub scope_id: String,
    pub limit_usd: Option<f64>,
    pub warn_ratio: f64,
    pub auto_pause: bool,
}

impl Default for BudgetPolicy {
    fn default() -> Self {
        Self {
            scope_id: "project".into(),
            limit_usd: None,
            warn_ratio: 0.80,
            auto_pause: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum BudgetCheckOutcome {
    WithinBudget {
        spent_usd: f64,
        limit_usd: Option<f64>,
    },
    Warning {
        spent_usd: f64,
        limit_usd: f64,
    },
    Exceeded {
        spent_usd: f64,
        limit_usd: f64,
        paused_workers: Vec<String>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UnitSpendSummary {
    pub unit_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub tokens_saved: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NamedSpend {
    pub name: String,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProjectSpendSummary {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub tokens_saved: u64,
    pub cost_usd: f64,
    pub by_provider: Vec<NamedSpend>,
    pub by_domain: Vec<NamedSpend>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_turn_cost_with_cached_discount() {
        let full = estimate_turn_cost_usd("claude-sonnet-4", 100_000, 10_000, 0);
        let cached = estimate_turn_cost_usd("claude-sonnet-4", 100_000, 10_000, 80_000);
        assert!(full > cached);
        // 20k * $3/1M ($0.06) + 80k * $0.30/1M ($0.024) + 10k * $15/1M ($0.15) = $0.234
        assert!((cached - 0.234).abs() < 1e-6);
    }
}
