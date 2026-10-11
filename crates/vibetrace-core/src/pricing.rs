//! API-equivalent cost and model Context windows, from the LiteLLM price
//! table (`model_prices_and_context_window.json`, community maintained).
//!
//! No price or window is hard-coded here: they change, so they always
//! come from a table loaded at runtime.

use std::collections::HashMap;

use serde::Deserialize;

use crate::model::Usage;

/// Prices in USD per token, as in the LiteLLM file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct ModelPrice {
    #[serde(default, rename = "input_cost_per_token")]
    pub input: f64,
    #[serde(default, rename = "output_cost_per_token")]
    pub output: f64,
    #[serde(default, rename = "cache_read_input_token_cost")]
    pub cache_read: f64,
    #[serde(default, rename = "cache_creation_input_token_cost")]
    pub cache_write: f64,
    /// The model's Context window: LiteLLM's `max_input_tokens`, and only
    /// that field (`max_tokens` is the output limit).
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
}

impl ModelPrice {
    /// Whether the entry has any per-token cost: an entry with only a
    /// Context window has none, so it estimates no cost.
    fn has_cost(&self) -> bool {
        self.input != 0.0 || self.output != 0.0 || self.cache_read != 0.0 || self.cache_write != 0.0
    }

    pub fn cost(&self, usage: &Usage) -> f64 {
        usage.input as f64 * self.input
            + usage.output as f64 * self.output
            + usage.cache_read as f64 * self.cache_read
            + usage.cache_write as f64 * self.cache_write
    }
}

#[derive(Debug, Clone, Default)]
pub struct PriceTable {
    prices: HashMap<String, ModelPrice>,
}

impl PriceTable {
    /// Parses the LiteLLM JSON. An entry is kept when it has a price or a
    /// Context window; one with neither (e.g. the `sample_spec`
    /// documentation entry) is skipped.
    pub fn from_litellm_json(json: &str) -> Result<Self, serde_json::Error> {
        let raw: HashMap<String, serde_json::Value> = serde_json::from_str(json)?;
        let prices = raw
            .into_iter()
            .filter_map(|(model, value)| {
                let price: ModelPrice = serde_json::from_value(value).ok()?;
                (price != ModelPrice::default()).then_some((model, price))
            })
            .collect();
        Ok(Self { prices })
    }

    /// The entries a model may have, in lookup order: its exact name, then,
    /// when a provider is known, `<provider>/<model>` (e.g. "openai/gpt-4").
    /// The provider comes from the agent, never hard-coded here.
    fn entries(&self, model: &str, provider: Option<&str>) -> impl Iterator<Item = &ModelPrice> {
        let prefixed =
            provider.and_then(|provider| self.prices.get(&format!("{provider}/{model}")));
        self.prices.get(model).into_iter().chain(prefixed)
    }

    /// The estimated cost, from the first entry of the model that has a
    /// price. `None` for an unknown model and for one whose entries have a
    /// window but no price.
    pub fn cost(&self, model: &str, provider: Option<&str>, usage: &Usage) -> Option<f64> {
        self.entries(model, provider)
            .find(|price| price.has_cost())
            .map(|price| price.cost(usage))
    }

    /// The Context window of a model: the `max_input_tokens` of its first
    /// entry that has one, looked up with the same keys as the price. A
    /// window of 0 is no window.
    pub fn context_window(&self, model: &str, provider: Option<&str>) -> Option<u64> {
        self.entries(model, provider)
            .find_map(|price| price.max_input_tokens.filter(|window| *window > 0))
    }

    /// Every entry of the table, keyed by its LiteLLM key, in no
    /// particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ModelPrice)> {
        self.prices
            .iter()
            .map(|(model, price)| (model.as_str(), price))
    }

    pub fn len(&self) -> usize {
        self.prices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prices.is_empty()
    }
}

/// The one cost shown for an agent (ADR 0002): the source's own recorded
/// cost, an estimate from a `PriceTable`, or nothing when neither applies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CostResolution {
    /// Cost as recorded by the source itself (e.g. oh-my-pi), verbatim.
    Recorded(f64),
    /// Cost estimated from a `PriceTable`, used only when there is no
    /// recorded cost.
    Estimated(f64),
    /// Neither a recorded cost nor a price table match: no cost to show.
    Unknown,
}

/// Resolves the one cost to show for an agent (ADR 0002): the recorded
/// cost wins when present, otherwise the price table estimate when a
/// table is given and the model is found in it, otherwise unknown.
///
/// Takes only what the rule needs, not a full `Agent`: a caller with just
/// a derived Archive row (no full parse) shares this exact code path
/// with one that has a parsed `Agent`.
pub fn resolve_cost(
    recorded_cost: Option<f64>,
    model: Option<&str>,
    provider: Option<&str>,
    usage: &Usage,
    prices: Option<&PriceTable>,
) -> CostResolution {
    if let Some(cost) = recorded_cost {
        return CostResolution::Recorded(cost);
    }
    let estimated =
        model.and_then(|model| prices.and_then(|table| table.cost(model, provider, usage)));
    match estimated {
        Some(cost) => CostResolution::Estimated(cost),
        None => CostResolution::Unknown,
    }
}

/// Combines every agent's resolved cost (ADR 0002) into one session total.
/// An unknown-cost agent counts as 0 towards the sum. The result's kind
/// tells the whole story: unknown when no agent cost is known, estimated
/// when at least one known cost is an estimate, recorded when every known
/// cost is recorded.
pub fn session_total_cost(resolutions: &[CostResolution]) -> CostResolution {
    let mut total = 0.0;
    let mut any_known = false;
    let mut any_estimated = false;
    for resolution in resolutions {
        match resolution {
            CostResolution::Recorded(cost) => {
                total += cost;
                any_known = true;
            }
            CostResolution::Estimated(cost) => {
                total += cost;
                any_known = true;
                any_estimated = true;
            }
            CostResolution::Unknown => {}
        }
    }
    if !any_known {
        CostResolution::Unknown
    } else if any_estimated {
        CostResolution::Estimated(total)
    } else {
        CostResolution::Recorded(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up prices, only to test the arithmetic.
    const TABLE: &str = r#"{
        "sample_spec": { "max_tokens": "doc entry" },
        "fake-model": {
            "input_cost_per_token": 0.000001,
            "output_cost_per_token": 0.00001,
            "cache_read_input_token_cost": 0.0000001,
            "cache_creation_input_token_cost": 0.000002
        }
    }"#;

    #[test]
    fn computes_cost_from_litellm_table() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        assert_eq!(table.len(), 1);

        let usage = Usage {
            input: 1_000,
            output: 100,
            cache_read: 10_000,
            cache_write: 500,
        };
        let cost = table.cost("fake-model", None, &usage).unwrap();
        // 0.001 + 0.001 + 0.001 + 0.001
        assert!((cost - 0.004).abs() < 1e-9);
        assert!(table.cost("unknown", None, &usage).is_none());
    }

    #[test]
    fn bare_model_key_wins_and_unknown_model_stays_unknown() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        // "fake-model" only exists under the bare key: no provider needed.
        assert!(table.cost("fake-model", Some("acme"), &usage).is_some());
        // No key at all, bare or prefixed: still unknown.
        assert!(table.cost("unknown", Some("acme"), &usage).is_none());
    }

    #[test]
    fn resolve_cost_prefers_the_recorded_cost_even_with_a_price_table() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert_eq!(
            resolve_cost(Some(1.23), Some("fake-model"), None, &usage, Some(&table)),
            CostResolution::Recorded(1.23)
        );
    }

    #[test]
    fn resolve_cost_estimates_from_the_table_when_no_recorded_cost() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        // 1_000 input tokens * 0.000001 $/token = 0.001 $.
        assert_eq!(
            resolve_cost(None, Some("fake-model"), None, &usage, Some(&table)),
            CostResolution::Estimated(0.001)
        );
    }

    #[test]
    fn resolve_cost_is_unknown_without_a_recorded_cost_or_a_price_table() {
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert_eq!(
            resolve_cost(None, Some("fake-model"), None, &usage, None),
            CostResolution::Unknown
        );
    }

    #[test]
    fn resolve_cost_estimates_via_the_provider_prefixed_model_key() {
        let table = PriceTable::from_litellm_json(
            r#"{"acme/fake-model": {"input_cost_per_token": 0.000001}}"#,
        )
        .unwrap();
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert_eq!(
            resolve_cost(None, Some("fake-model"), Some("acme"), &usage, Some(&table)),
            CostResolution::Estimated(0.001)
        );
    }

    #[test]
    fn context_window_is_the_max_input_tokens_not_the_output_limit() {
        let table = PriceTable::from_litellm_json(
            r#"{"fake-model": {"input_cost_per_token": 0.000001,
                               "max_tokens": 64000,
                               "max_input_tokens": 1000000}}"#,
        )
        .unwrap();
        assert_eq!(table.context_window("fake-model", None), Some(1_000_000));
    }

    #[test]
    fn an_entry_without_max_input_tokens_has_no_context_window() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        assert_eq!(table.context_window("fake-model", None), None);
        assert_eq!(table.context_window("unknown", Some("acme")), None);
    }

    #[test]
    fn an_entry_with_only_a_window_is_kept_and_has_no_cost() {
        let table = PriceTable::from_litellm_json(r#"{"free-model": {"max_input_tokens": 32000}}"#)
            .unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.context_window("free-model", None), Some(32_000));
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert!(table.cost("free-model", None, &usage).is_none());
        assert_eq!(
            resolve_cost(None, Some("free-model"), None, &usage, Some(&table)),
            CostResolution::Unknown
        );
    }

    #[test]
    fn an_entry_with_neither_a_price_nor_a_window_is_dropped() {
        let table = PriceTable::from_litellm_json(
            r#"{"empty-model": {"max_tokens": 4096, "mode": "chat"}}"#,
        )
        .unwrap();
        assert!(table.is_empty());
        assert_eq!(table.context_window("empty-model", None), None);
    }

    #[test]
    fn context_window_is_found_via_the_provider_prefixed_key() {
        let table =
            PriceTable::from_litellm_json(r#"{"acme/fake-model": {"max_input_tokens": 200000}}"#)
                .unwrap();
        assert_eq!(
            table.context_window("fake-model", Some("acme")),
            Some(200_000)
        );
        assert_eq!(table.context_window("fake-model", None), None);
        assert_eq!(table.context_window("fake-model", Some("other")), None);
    }

    #[test]
    fn a_window_of_zero_is_no_context_window() {
        let table = PriceTable::from_litellm_json(
            r#"{"fake-model": {"input_cost_per_token": 0.000001, "max_input_tokens": 0},
                "acme/fake-model": {"max_input_tokens": 200000}}"#,
        )
        .unwrap();
        assert_eq!(table.context_window("fake-model", None), None);
        assert_eq!(
            table.context_window("fake-model", Some("acme")),
            Some(200_000)
        );
    }

    #[test]
    fn a_bare_entry_with_only_a_window_does_not_hide_the_price_of_the_prefixed_one() {
        let table = PriceTable::from_litellm_json(
            r#"{"fake-model": {"max_input_tokens": 128000},
                "acme/fake-model": {"input_cost_per_token": 0.000001}}"#,
        )
        .unwrap();
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert_eq!(
            resolve_cost(None, Some("fake-model"), Some("acme"), &usage, Some(&table)),
            CostResolution::Estimated(0.001)
        );
        assert_eq!(
            table.context_window("fake-model", Some("acme")),
            Some(128_000)
        );
    }

    #[test]
    fn a_bare_entry_without_a_window_does_not_hide_the_window_of_the_prefixed_one() {
        let table = PriceTable::from_litellm_json(
            r#"{"fake-model": {"input_cost_per_token": 0.000001},
                "acme/fake-model": {"input_cost_per_token": 0.000002,
                                    "max_input_tokens": 200000}}"#,
        )
        .unwrap();
        assert_eq!(
            table.context_window("fake-model", Some("acme")),
            Some(200_000)
        );
        assert_eq!(table.context_window("fake-model", None), None);
        let usage = Usage {
            input: 1_000,
            ..Usage::default()
        };
        assert_eq!(table.cost("fake-model", Some("acme"), &usage), Some(0.001));
    }

    #[test]
    fn session_total_cost_sums_every_agent_when_all_are_recorded() {
        let resolutions = [
            CostResolution::Recorded(1.5),
            CostResolution::Recorded(2.25),
        ];
        assert_eq!(
            session_total_cost(&resolutions),
            CostResolution::Recorded(3.75)
        );
    }

    #[test]
    fn session_total_cost_is_estimated_when_one_known_cost_is_estimated() {
        let resolutions = [
            CostResolution::Recorded(1.0),
            CostResolution::Estimated(0.5),
        ];
        assert_eq!(
            session_total_cost(&resolutions),
            CostResolution::Estimated(1.5)
        );
    }

    #[test]
    fn session_total_cost_is_unknown_when_no_agent_cost_is_known() {
        let resolutions = [CostResolution::Unknown, CostResolution::Unknown];
        assert_eq!(session_total_cost(&resolutions), CostResolution::Unknown);
    }

    #[test]
    fn session_total_cost_counts_unknown_agents_as_zero_and_stays_recorded() {
        let resolutions = [CostResolution::Recorded(2.0), CostResolution::Unknown];
        assert_eq!(
            session_total_cost(&resolutions),
            CostResolution::Recorded(2.0)
        );
    }
}
