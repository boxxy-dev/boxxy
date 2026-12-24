//! Turn-level and session-level LLM token & USD cost accounting and display formatting.

#[cfg(feature = "rig")]
use rig::completion::Usage;
use serde::{Deserialize, Serialize};

/// How much of a model call's prompt was read from the provider's prompt cache.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptCache {
    /// All prompt tokens of the call, cached ones included.
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    /// Whether the model is known to cache prompts, so a miss is worth showing.
    pub supported: bool,
}

impl PromptCache {
    /// `None` when the call reported no prompt tokens. A hit proves that the model caches.
    #[must_use]
    pub fn new(prompt_tokens: u64, cached_tokens: u64, supported: bool) -> Option<Self> {
        (prompt_tokens > 0).then(|| Self {
            prompt_tokens,
            cached_tokens: cached_tokens.min(prompt_tokens),
            supported: supported || cached_tokens > 0,
        })
    }

    /// Cached share of the prompt, with one decimal from 99% up so that a nearly full hit
    /// differs from 100% (matching `OpenCode`).
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "token counts are well within f64's 53-bit mantissa"
    )]
    pub fn hit_percent(&self) -> f64 {
        if self.prompt_tokens == 0 {
            return 0.0;
        }
        let raw = self.cached_tokens as f64 / self.prompt_tokens as f64 * 100.0;
        if (99.0..100.0).contains(&raw) {
            (raw * 10.0).floor() / 10.0
        } else {
            raw.round()
        }
    }
}

/// Serializable DTO wrapper for LLM completion usage enriched with Boxxy's
/// per-turn context-window footprint (`context_tokens` and `context_window`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageWrapper {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Tokens occupying the model's context window on the final completion call of a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Maximum context window of the model that served the turn, if known from the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Prompt cache use of the final completion call of a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<PromptCache>,
}

impl UsageWrapper {
    /// Constructs a normalized `UsageWrapper` from raw provider token/cost counters.
    #[must_use]
    pub fn from_raw(
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        total_tokens: Option<u64>,
        reasoning_tokens: Option<u64>,
        cached_input_tokens: Option<u64>,
        total_cost_usd: Option<f64>,
    ) -> Self {
        let input = input_tokens.unwrap_or(0);
        let output = output_tokens.unwrap_or(0);
        let summed = input.saturating_add(output);
        let total = total_tokens.unwrap_or(summed);
        let cost_usd = total_cost_usd.filter(|&c| c.is_finite() && c >= 0.0);

        Self {
            input_tokens: input,
            output_tokens: output,
            reasoning_tokens: reasoning_tokens.filter(|&r| r > 0),
            cached_input_tokens: cached_input_tokens.filter(|&c| c > 0),
            cost_usd,
            context_tokens: (total > 0).then_some(total),
            context_window: None,
            prompt_cache: PromptCache::new(input, cached_input_tokens.unwrap_or(0), false),
        }
    }

    /// Total tokens across this turn (`input_tokens + output_tokens`, falling back to
    /// `context_tokens` only when a gateway reported `total_tokens` without splitting input/output).
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        let summed = self.input_tokens.saturating_add(self.output_tokens);
        if summed > 0 {
            summed
        } else if let Some(ctx) = self.context_tokens {
            ctx
        } else {
            0
        }
    }

    /// Context window footprint of the final call in this turn, falling back to `total_tokens()`.
    #[must_use]
    pub const fn effective_context_tokens(&self) -> u64 {
        match self.context_tokens {
            Some(ctx) => ctx,
            None => self.total_tokens(),
        }
    }
}

#[cfg(feature = "rig")]
impl From<&Usage> for UsageWrapper {
    fn from(u: &Usage) -> Self {
        Self::from_raw(
            u.input_tokens,
            u.output_tokens,
            u.total_tokens,
            u.reasoning_tokens,
            u.cached_input_tokens,
            u.cost.map(|c| c.total),
        )
    }
}

#[cfg(feature = "rig")]
impl From<Usage> for UsageWrapper {
    fn from(u: Usage) -> Self {
        Self::from(&u)
    }
}

/// Live session-level context and cost metrics displayed in the Claw sidebar.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionUsage {
    /// Tokens in the current context window (from the latest completion request).
    pub context_tokens: u64,
    /// Maximum context window of the active model, if known from the catalog.
    pub context_window: Option<u64>,
    /// Cumulative tokens consumed across all turns in the session.
    pub total_tokens: u64,
    /// Cumulative cost in USD across all turns in the session.
    pub cost_usd: f64,
    /// Number of tool calls executed in the session.
    #[serde(default)]
    pub tools_used: u64,
    /// Prompt cache use of the latest completion request.
    #[serde(default)]
    pub prompt_cache: Option<PromptCache>,
}

impl SessionUsage {
    /// Context window utilization percentage (rounded to nearest integer, matching `OpenCode`),
    /// or `None` if the model's context window is unknown.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "token counts are positive integers well within f64's 53-bit mantissa and rounded to non-negative u64 percentage"
    )]
    pub fn context_percent(&self) -> Option<u64> {
        let limit = self.context_window.filter(|&w| w > 0)?;
        let tokens = self.display_tokens();
        let pct = ((tokens as f64 / limit as f64) * 100.0).round();
        if pct.is_finite() && pct >= 0.0 {
            Some(pct as u64)
        } else {
            Some(0)
        }
    }

    /// Tokens currently occupying the active conversation's context window.
    ///
    /// Never falls back to cumulative `total_tokens`, ensuring side-channel `/btw` queries
    /// or subagent/image calls never inflate context window occupancy or `% used`.
    #[must_use]
    pub const fn display_tokens(&self) -> u64 {
        self.context_tokens
    }

    /// Takes over the prompt cache use of a turn. A model that has cached before still does,
    /// so a later miss shows as one.
    pub fn note_prompt_cache(&mut self, usage: &UsageWrapper) {
        if let Some(mut cache) = usage.prompt_cache {
            cache.supported |= self.prompt_cache.is_some_and(|c| c.supported);
            self.prompt_cache = Some(cache);
        }
    }

    /// Prompt cache use of the latest request as text, or `None` when the model is not known
    /// to cache prompts.
    #[must_use]
    pub fn cache_label(&self) -> Option<String> {
        let cache = self.prompt_cache.filter(|c| c.supported)?;
        Some(if cache.cached_tokens == 0 {
            "Cold start · 0% cached".to_string()
        } else {
            format!("{}% cached", cache.hit_percent())
        })
    }

    /// Applies a turn's `UsageWrapper` to this session accumulator.
    pub fn record_turn(&mut self, usage: &UsageWrapper) {
        let turn_total = usage.total_tokens();
        self.total_tokens = self.total_tokens.saturating_add(turn_total);
        let ctx = usage.effective_context_tokens();
        if ctx > 0 {
            self.context_tokens = ctx;
        }
        self.note_prompt_cache(usage);
        if let Some(window) = usage.context_window.filter(|&w| w > 0) {
            self.context_window = Some(window);
        }
        if !self.cost_usd.is_finite() || self.cost_usd < 0.0 {
            self.cost_usd = 0.0;
        }
        if let Some(cost) = usage.cost_usd
            && cost.is_finite()
            && cost > 0.0
        {
            self.cost_usd += cost;
        }
    }

    /// Applies an ephemeral `/btw` side-query's `UsageWrapper` to cumulative session totals
    /// (`total_tokens` and `cost_usd`) without overwriting the main turn's `context_tokens`.
    pub fn record_side_turn(&mut self, usage: &UsageWrapper) {
        let turn_total = usage.total_tokens();
        self.total_tokens = self.total_tokens.saturating_add(turn_total);
        if self.context_window.is_none()
            && let Some(window) = usage.context_window.filter(|&w| w > 0)
        {
            self.context_window = Some(window);
        }
        if !self.cost_usd.is_finite() || self.cost_usd < 0.0 {
            self.cost_usd = 0.0;
        }
        if let Some(cost) = usage.cost_usd
            && cost.is_finite()
            && cost > 0.0
        {
            self.cost_usd += cost;
        }
    }
}

/// Formats an integer with ASCII comma thousands separators (e.g. `25236` -> `"25,236"`)
/// using a stack buffer so only the final `String` is allocated.
#[must_use]
pub fn format_number_with_commas(mut n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }

    // Max formatted `u64::MAX` is `"18,446,744,073,709,551,615"` (26 ASCII bytes).
    let mut buf = [0u8; 26];
    let mut pos = buf.len();
    let mut digits_in_group = 0u8;

    while n > 0 {
        if digits_in_group == 3 {
            pos -= 1;
            buf[pos] = b',';
            digits_in_group = 0;
        }
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        digits_in_group += 1;
    }

    // All written bytes are guaranteed ASCII digits and commas (`0x2C..=0x39`).
    std::str::from_utf8(&buf[pos..]).unwrap_or("0").to_string()
}

/// Formats a non-negative currency value rounded to 2 decimal places with ASCII comma
/// thousands separators (e.g. `("$", 1234.567)` -> `"$1,234.57"`, `("₹", 1425.9)` -> `"₹1,425.90"`).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped finite non-negative cent count fits comfortably in u64"
)]
pub fn format_currency_amount(symbol: &str, amount: f64) -> String {
    let safe = if amount.is_finite() && amount > 0.0 {
        amount
    } else {
        0.0
    };
    let scaled = (safe * 100.0).round();
    let cents = if scaled.is_finite() && scaled >= 0.0 && scaled < (u64::MAX as f64) {
        scaled as u64
    } else {
        0
    };
    format!(
        "{symbol}{}.{:02}",
        format_number_with_commas(cents / 100),
        cents % 100
    )
}

/// Formats a USD amount like `OpenCode`'s `Intl.NumberFormat("en-US", { style: "currency", currency: "USD" })`
/// (e.g. `0.05` -> `"$0.05"`, `1234.567` -> `"$1,234.57"`).
#[must_use]
pub fn format_usd(amount: f64) -> String {
    format_currency_amount("$", amount)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_wrapper_from_raw_normalizes_zeros_and_non_finite_costs() {
        let wrapper = UsageWrapper::from_raw(Some(150), Some(50), None, Some(20), Some(100), None);
        assert_eq!(wrapper.input_tokens, 150);
        assert_eq!(wrapper.output_tokens, 50);
        assert_eq!(wrapper.reasoning_tokens, Some(20));
        assert_eq!(wrapper.cached_input_tokens, Some(100));
        assert_eq!(wrapper.cost_usd, None);
        assert_eq!(wrapper.context_tokens, Some(200));
        assert_eq!(wrapper.context_window, None);

        let empty = UsageWrapper::from_raw(None, None, None, Some(0), Some(0), Some(f64::NAN));
        assert_eq!(empty.input_tokens, 0);
        assert_eq!(empty.output_tokens, 0);
        assert_eq!(empty.reasoning_tokens, None);
        assert_eq!(empty.cached_input_tokens, None);
        assert_eq!(empty.cost_usd, None);
        assert_eq!(empty.context_tokens, None);
    }

    #[test]
    fn prompt_cache_label_follows_the_latest_turn() {
        let percent = |cached, prompt| {
            PromptCache::new(prompt, cached, false)
                .unwrap()
                .hit_percent()
        };
        assert!((percent(13_172, 14_132) - 93.0).abs() < 1e-9);
        assert!((percent(99_900, 100_000) - 99.9).abs() < 1e-9);
        assert!((percent(99_999, 100_000) - 99.9).abs() < 1e-9);
        assert!((percent(200, 100) - 100.0).abs() < 1e-9);
        assert_eq!(PromptCache::new(0, 0, true), None);

        let turn = |cached| UsageWrapper::from_raw(Some(1_000), Some(10), None, None, cached, None);
        let mut su = SessionUsage::default();
        assert_eq!(su.cache_label(), None);
        su.record_turn(&turn(None));
        assert_eq!(su.cache_label(), None, "not known to cache");
        su.record_turn(&turn(Some(900)));
        assert_eq!(su.cache_label().as_deref(), Some("90% cached"));
        su.record_side_turn(&turn(Some(100)));
        assert_eq!(su.cache_label().as_deref(), Some("90% cached"));
        su.record_turn(&turn(Some(0)));
        assert_eq!(su.cache_label().as_deref(), Some("Cold start · 0% cached"));
    }

    #[cfg(feature = "rig")]
    #[test]
    fn usage_wrapper_from_rig_usage_handles_values_and_defaults() {
        let usage = Usage::default()
            .input_tokens(150)
            .output_tokens(50)
            .reasoning_tokens(20)
            .cached_input_tokens(100);

        let wrapper = UsageWrapper::from(&usage);
        assert_eq!(wrapper.input_tokens, 150);
        assert_eq!(wrapper.output_tokens, 50);
        assert_eq!(wrapper.reasoning_tokens, Some(20));
        assert_eq!(wrapper.cached_input_tokens, Some(100));
        assert_eq!(wrapper.context_tokens, Some(200));
        assert_eq!(wrapper, UsageWrapper::from(usage));
    }

    #[test]
    fn session_usage_and_formatting_handle_boundaries_and_corrupted_floats() {
        assert_eq!(format_number_with_commas(0), "0");
        assert_eq!(format_number_with_commas(999), "999");
        assert_eq!(format_number_with_commas(1_000), "1,000");
        assert_eq!(format_number_with_commas(25_236), "25,236");
        assert_eq!(format_number_with_commas(1_048_576), "1,048,576");
        assert_eq!(
            format_number_with_commas(u64::MAX),
            "18,446,744,073,709,551,615"
        );

        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(-5.0), "$0.00");
        assert_eq!(format_usd(f64::NAN), "$0.00");
        assert_eq!(format_usd(f64::INFINITY), "$0.00");
        assert_eq!(format_usd(0.0512), "$0.05");
        assert_eq!(format_usd(1.2), "$1.20");
        assert_eq!(format_usd(1_234.567), "$1,234.57");
        assert_eq!(format_currency_amount("₹", 1_425.9), "₹1,425.90");

        // Total-only gateway fallback in UsageWrapper::total_tokens()
        let total_only = UsageWrapper::from_raw(None, None, Some(420), None, None, Some(0.01));
        assert_eq!(total_only.total_tokens(), 420);

        let mut su = SessionUsage {
            cost_usd: f64::NAN,
            ..SessionUsage::default()
        };
        assert_eq!(su.context_percent(), None);

        // Turn-0 `/btw` side query accumulates total_tokens & cost without polluting display_tokens / % used
        su.record_side_turn(&UsageWrapper {
            input_tokens: 1_500,
            output_tokens: 100,
            reasoning_tokens: None,
            cached_input_tokens: None,
            cost_usd: Some(0.02),
            context_tokens: Some(1_600),
            context_window: Some(1_048_576),
            prompt_cache: None,
        });
        assert_eq!(su.total_tokens, 1_600);
        assert_eq!(su.context_tokens, 0);
        assert_eq!(su.display_tokens(), 0);
        assert_eq!(su.context_percent(), Some(0));
        assert!((su.cost_usd - 0.02).abs() < 1e-9);

        su.record_turn(&UsageWrapper {
            input_tokens: 20_000,
            output_tokens: 5_236,
            reasoning_tokens: None,
            cached_input_tokens: None,
            cost_usd: Some(0.05),
            context_tokens: Some(25_236),
            context_window: Some(1_048_576),
            prompt_cache: None,
        });

        assert_eq!(su.total_tokens, 26_836);
        assert_eq!(su.context_tokens, 25_236);
        assert_eq!(su.context_window, Some(1_048_576));
        assert_eq!(su.context_percent(), Some(2));
        assert!((su.cost_usd - 0.07).abs() < 1e-9);

        // Zero context_window or unpriced local model preserves valid window & accumulated cost
        su.record_turn(&UsageWrapper {
            input_tokens: 1_000,
            output_tokens: 500,
            reasoning_tokens: None,
            cached_input_tokens: None,
            cost_usd: None,
            context_tokens: Some(26_736),
            context_window: Some(0),
            prompt_cache: None,
        });
        assert_eq!(su.total_tokens, 28_336);
        assert_eq!(su.context_window, Some(1_048_576));
        assert!((su.cost_usd - 0.07).abs() < 1e-9);

        // Side-turn (/btw) usage accumulates total_tokens and cost_usd without clobbering context_tokens
        su.record_side_turn(&UsageWrapper {
            input_tokens: 4_000,
            output_tokens: 200,
            reasoning_tokens: None,
            cached_input_tokens: Some(3_800),
            cost_usd: Some(0.01),
            context_tokens: Some(4_200),
            context_window: Some(1_048_576),
            prompt_cache: None,
        });
        assert_eq!(su.total_tokens, 32_536);
        assert_eq!(su.context_tokens, 26_736);
        assert!((su.cost_usd - 0.08).abs() < 1e-9);
    }
}
