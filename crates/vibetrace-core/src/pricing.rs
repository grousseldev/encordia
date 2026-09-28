//! API-equivalent cost, computed from the LiteLLM price table
//! (`model_prices_and_context_window.json`, community maintained).
//!
//! No price is hard-coded here: prices change, so they always come from a
//! table loaded at runtime.

use std::collections::HashMap;

use serde::Deserialize;

use crate::model::{Agent, Usage};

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
}

impl ModelPrice {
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
    /// Parses the LiteLLM JSON. Entries that do not look like a model price
    /// (e.g. the `sample_spec` documentation entry) are skipped.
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

    /// Looks a model up by its exact name, then, when a provider is known,
    /// by `<provider>/<model>` (e.g. "openai/gpt-4"). The provider comes
    /// from the agent, never hard-coded here.
    pub fn get(&self, model: &str, provider: Option<&str>) -> Option<&ModelPrice> {
        self.prices.get(model).or_else(|| {
            let provider = provider?;
            self.prices.get(&format!("{provider}/{model}"))
        })
    }

    pub fn cost(&self, model: &str, provider: Option<&str>, usage: &Usage) -> Option<f64> {
        self.get(model, provider).map(|price| price.cost(usage))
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

/// Resolves the one cost to show for an agent: the recorded cost wins when
/// present, otherwise the price table estimate when a table is given and
/// the model is found in it, otherwise unknown.
pub fn resolve_cost(agent: &Agent, prices: Option<&PriceTable>) -> CostResolution {
    if let Some(cost) = agent.recorded_cost {
        return CostResolution::Recorded(cost);
    }
    let estimated = agent.model.as_deref().and_then(|model| {
        prices.and_then(|table| table.cost(model, agent.provider.as_deref(), &agent.usage))
    });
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

    // Minimal agent for the `resolve_cost` tests below: only the fields the
    // cost rule reads are set, the rest are the same for every case.
    fn agent(model: Option<&str>, provider: Option<&str>, recorded_cost: Option<f64>) -> Agent {
        Agent {
            id: "a1".to_string(),
            parent_id: None,
            spawned_by_tool_call: None,
            agent_type: None,
            description: None,
            model: model.map(str::to_string),
            provider: provider.map(str::to_string),
            started_at: None,
            ended_at: None,
            llm_calls: 1,
            usage: Usage {
                input: 1_000,
                ..Usage::default()
            },
            recorded_cost,
            tool_calls: Vec::new(),
        }
    }

    #[test]
    fn resolve_cost_prefers_the_recorded_cost_even_with_a_price_table() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        let agent = agent(Some("fake-model"), None, Some(1.23));
        assert_eq!(
            resolve_cost(&agent, Some(&table)),
            CostResolution::Recorded(1.23)
        );
    }

    #[test]
    fn resolve_cost_estimates_from_the_table_when_no_recorded_cost() {
        let table = PriceTable::from_litellm_json(TABLE).unwrap();
        let agent = agent(Some("fake-model"), None, None);
        // 1_000 input tokens * 0.000001 $/token = 0.001 $.
        assert_eq!(
            resolve_cost(&agent, Some(&table)),
            CostResolution::Estimated(0.001)
        );
    }

    #[test]
    fn resolve_cost_is_unknown_without_a_recorded_cost_or_a_price_table() {
        let agent = agent(Some("fake-model"), None, None);
        assert_eq!(resolve_cost(&agent, None), CostResolution::Unknown);
    }

    #[test]
    fn resolve_cost_estimates_via_the_provider_prefixed_model_key() {
        let table = PriceTable::from_litellm_json(
            r#"{"acme/fake-model": {"input_cost_per_token": 0.000001}}"#,
        )
        .unwrap();
        let agent = agent(Some("fake-model"), Some("acme"), None);
        assert_eq!(
            resolve_cost(&agent, Some(&table)),
            CostResolution::Estimated(0.001)
        );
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
