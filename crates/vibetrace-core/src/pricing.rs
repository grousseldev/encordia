//! API-equivalent cost, computed from the LiteLLM price table
//! (`model_prices_and_context_window.json`, community maintained).
//!
//! No price is hard-coded here: prices change, so they always come from a
//! table loaded at runtime.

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

    /// Looks a model up by its exact name, then with the `anthropic/` prefix.
    pub fn get(&self, model: &str) -> Option<&ModelPrice> {
        self.prices
            .get(model)
            .or_else(|| self.prices.get(&format!("anthropic/{model}")))
    }

    pub fn cost(&self, model: &str, usage: &Usage) -> Option<f64> {
        self.get(model).map(|price| price.cost(usage))
    }

    pub fn len(&self) -> usize {
        self.prices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prices.is_empty()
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
        let cost = table.cost("fake-model", &usage).unwrap();
        // 0.001 + 0.001 + 0.001 + 0.001
        assert!((cost - 0.004).abs() < 1e-9);
        assert!(table.cost("unknown", &usage).is_none());
    }
}
