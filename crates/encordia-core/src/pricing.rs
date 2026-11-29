//! API-equivalent cost and model Context windows, from the LiteLLM price
//! table (`model_prices_and_context_window.json`, community maintained),
//! seen through a [`PriceHistory`]: the price in force at the date of each
//! LLM call (ADR 0017 and 0018).
//!
//! No price or window is hard-coded here: they change, so they always
//! come from a table loaded at runtime.

use std::collections::HashMap;
use std::iter::Sum;
use std::ops::AddAssign;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{LlmCallUsage, RecordedCost, TokenKindCosts, Usage, recorded_cost_is_complete};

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

/// The versions of every model's price: per LiteLLM key, each `(valid_from,
/// price)` the key had (ADR 0018). Every read names a date and gets the
/// price in force then, so a later price change never rewrites a past cost.
#[derive(Debug, Clone, Default)]
pub struct PriceHistory {
    /// Per key, oldest version first.
    versions: HashMap<String, Vec<(DateTime<Utc>, ModelPrice)>>,
}

impl PriceHistory {
    /// A history from stored versions `(LiteLLM key, valid_from, price)`,
    /// given in any order.
    pub fn from_versions(
        versions: impl IntoIterator<Item = (String, DateTime<Utc>, ModelPrice)>,
    ) -> Self {
        let mut by_key: HashMap<String, Vec<(DateTime<Utc>, ModelPrice)>> = HashMap::new();
        for (key, valid_from, price) in versions {
            by_key.entry(key).or_default().push((valid_from, price));
        }
        for list in by_key.values_mut() {
            list.sort_by_key(|(valid_from, _)| *valid_from);
        }
        Self { versions: by_key }
    }

    /// One table as a history of one version per key, valid at every date:
    /// what `serve --prices` prices with.
    pub fn single(table: PriceTable) -> Self {
        Self::from_versions(
            table
                .prices
                .into_iter()
                .map(|(key, price)| (key, DateTime::<Utc>::MIN_UTC, price)),
        )
    }

    /// The version of `key` in force at `at`: the latest `valid_from` not
    /// after it, the oldest version when `at` is before all of them, the
    /// newest when there is no date.
    fn version_at(&self, key: &str, at: Option<DateTime<Utc>>) -> Option<&ModelPrice> {
        let versions = self.versions.get(key)?;
        let version = match at {
            None => versions.last(),
            Some(at) => versions
                .iter()
                .rev()
                .find(|(valid_from, _)| *valid_from <= at)
                .or(versions.first()),
        };
        version.map(|(_, price)| price)
    }

    /// The versions a model may have at `at`, in lookup order: its exact
    /// name, then, when a provider is known, `<provider>/<model>` (e.g.
    /// "openai/gpt-4"). The provider comes from the call, never hard-coded
    /// here.
    fn candidates(
        &self,
        model: &str,
        provider: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> impl Iterator<Item = &ModelPrice> {
        let bare = self.version_at(model, at);
        let prefixed =
            provider.and_then(|provider| self.version_at(&format!("{provider}/{model}"), at));
        bare.into_iter().chain(prefixed)
    }

    /// The price of a model at `at`, from the first key whose version in
    /// force has a price. `None` for an unknown model and for one whose
    /// entries have a window but no price.
    pub fn price_at(
        &self,
        model: &str,
        provider: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> Option<ModelPrice> {
        self.candidates(model, provider, at)
            .find(|price| price.has_cost())
            .copied()
    }

    /// The Context window of a model at `at`: the `max_input_tokens` of the
    /// first key whose version in force has one, looked up with the same
    /// keys as the price. A window of 0 is no window.
    pub fn context_window_at(
        &self,
        model: &str,
        provider: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> Option<u64> {
        self.candidates(model, provider, at)
            .find_map(|price| price.max_input_tokens.filter(|window| *window > 0))
    }
}

/// What a [`CostSum`] amounts to, as the API serializes it and TypeScript
/// sees it: the Source's own recorded cost, an estimate from a price, or
/// nothing when no part is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum CostKind {
    /// Every known part is a cost recorded by the Source (e.g. oh-my-pi),
    /// verbatim.
    Recorded,
    /// At least one known part is estimated from a price.
    Estimated,
    /// No part is known: no cost to show.
    Unknown,
}

/// The cost of one or more LLM calls (ADR 0017): the one type of every
/// aggregate (agent, session, project). Its amount holds the known parts
/// only; the calls priced unknown are counted next to it, never silently
/// taken for 0. `Default` is the sum over no call: unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostSum {
    usd: f64,
    known: bool,
    estimated: bool,
    /// Calls whose model the price history does not know (or that have no
    /// model): their cost is missing from the amount.
    pub unknown_calls: u32,
}

impl CostSum {
    /// A part the Source recorded.
    pub fn recorded(usd: f64) -> Self {
        Self {
            usd,
            known: true,
            estimated: false,
            unknown_calls: 0,
        }
    }

    /// A part estimated from a price.
    pub fn estimated(usd: f64) -> Self {
        Self {
            usd,
            known: true,
            estimated: true,
            unknown_calls: 0,
        }
    }

    /// One call that could not be priced.
    pub fn unknown_call() -> Self {
        Self {
            unknown_calls: 1,
            ..Self::default()
        }
    }

    /// Unknown when no part is known, else estimated when any part is,
    /// else recorded.
    pub fn kind(&self) -> CostKind {
        if !self.known {
            CostKind::Unknown
        } else if self.estimated {
            CostKind::Estimated
        } else {
            CostKind::Recorded
        }
    }

    /// The amount of the known parts; `None` only for an unknown sum.
    pub fn usd(&self) -> Option<f64> {
        self.known.then_some(self.usd)
    }
}

impl AddAssign for CostSum {
    fn add_assign(&mut self, other: Self) {
        self.usd += other.usd;
        self.known |= other.known;
        self.estimated |= other.estimated;
        self.unknown_calls += other.unknown_calls;
    }
}

impl Sum for CostSum {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), |mut total, part| {
            total += part;
            total
        })
    }
}

/// The cost of each call of one agent, in the order of `calls` (ADR 0002,
/// ADR 0017). When the agent's recorded cost is complete every call costs
/// its recorded total. Otherwise each call is estimated at the price in
/// force at its start, falling back to its end, and is unknown when its
/// model is missing or not in the history; a call with no token costs 0
/// and is known.
///
/// The rule is the agent's, so `calls` must be all of an agent's calls.
pub fn call_costs(calls: &[LlmCallUsage], history: &PriceHistory) -> Vec<CostSum> {
    let recorded = recorded_cost_is_complete(calls);
    calls
        .iter()
        .map(|call| call_cost(call, recorded, history))
        .collect()
}

/// The cost of one agent: the sum of [`call_costs`].
pub fn calls_cost(calls: &[LlmCallUsage], history: &PriceHistory) -> CostSum {
    call_costs(calls, history).into_iter().sum()
}

/// What a call is priced on, under the agent's rule: the one switch
/// [`call_cost`] and [`call_kind_cost`] share, so a call's parts always add
/// up to its cost.
enum CallBasis {
    /// The agent's recorded cost is complete: the call's own, if any.
    Recorded(Option<RecordedCost>),
    /// No token: costs 0, and is known.
    NoToken,
    /// Estimated at this price.
    Estimated(ModelPrice),
    /// No model, or one the history does not know.
    Unknown,
}

/// The price a call is estimated at is that in force at its start, falling
/// back to its end; `None` when it has no model or the history does not know it.
fn call_price(call: &LlmCallUsage, history: &PriceHistory) -> Option<ModelPrice> {
    call.model.as_deref().and_then(|model| {
        history.price_at(
            model,
            call.provider.as_deref(),
            call.started_at.or(call.ended_at),
        )
    })
}

/// What a call is priced on, under the agent's rule.
fn call_basis(
    call: &LlmCallUsage,
    recorded_is_complete: bool,
    history: &PriceHistory,
) -> CallBasis {
    if recorded_is_complete {
        return CallBasis::Recorded(call.recorded_cost);
    }
    if call.usage.total() == 0 {
        return CallBasis::NoToken;
    }
    match call_price(call, history) {
        Some(price) => CallBasis::Estimated(price),
        None => CallBasis::Unknown,
    }
}

fn call_cost(call: &LlmCallUsage, recorded_is_complete: bool, history: &PriceHistory) -> CostSum {
    match call_basis(call, recorded_is_complete, history) {
        CallBasis::Recorded(recorded) => CostSum::recorded(recorded.map_or(0.0, |cost| cost.total)),
        CallBasis::NoToken => CostSum::estimated(0.0),
        CallBasis::Estimated(price) => CostSum::estimated(price.cost(&call.usage)),
        CallBasis::Unknown => CostSum::unknown_call(),
    }
}

/// The Rewrite cost of `tokens` rewritten by `call` (spec #504, ADR 0053):
/// the tokens at the price of a cache write minus that of a cache read, from
/// the Price history at the call's date, whatever the Source recorded. A
/// model the history does not know is an unknown cost.
pub fn rewrite_cost(call: &LlmCallUsage, tokens: u64, history: &PriceHistory) -> CostSum {
    match call_price(call, history) {
        Some(price) => CostSum::estimated(tokens as f64 * (price.cache_write - price.cache_read)),
        None => CostSum::unknown_call(),
    }
}

/// A cost split by token kind, in USD (spec #214). `unsplit` is the part of
/// a recorded total the Source did not split by kind: encordia never
/// invents a split.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct KindCosts {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub unsplit: f64,
}

impl AddAssign for KindCosts {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.unsplit += other.unsplit;
    }
}

impl From<TokenKindCosts> for KindCosts {
    /// A split the Source wrote: nothing left unsplit.
    fn from(split: TokenKindCosts) -> Self {
        Self {
            input: split.input,
            output: split.output,
            cache_read: split.cache_read,
            cache_write: split.cache_write,
            unsplit: 0.0,
        }
    }
}

/// The split by token kind of the cost of each call of one agent, in the
/// order of `calls`, under the same rule as [`call_costs`] (so the parts of
/// a call add up to its cost). A recorded cost is split as the Source wrote
/// it, or is all `unsplit`; an estimate is the price of each kind times its
/// tokens; a call that costs nothing or is unknown splits into nothing.
///
/// The rule is the agent's, so `calls` must be all of an agent's calls.
pub fn call_kind_costs(calls: &[LlmCallUsage], history: &PriceHistory) -> Vec<KindCosts> {
    let recorded = recorded_cost_is_complete(calls);
    calls
        .iter()
        .map(|call| call_kind_cost(call, recorded, history))
        .collect()
}

fn call_kind_cost(
    call: &LlmCallUsage,
    recorded_is_complete: bool,
    history: &PriceHistory,
) -> KindCosts {
    match call_basis(call, recorded_is_complete, history) {
        CallBasis::Recorded(None) | CallBasis::NoToken | CallBasis::Unknown => KindCosts::default(),
        CallBasis::Recorded(Some(recorded)) => match recorded.by_kind {
            Some(split) => split.into(),
            None => KindCosts {
                unsplit: recorded.total,
                ..KindCosts::default()
            },
        },
        CallBasis::Estimated(price) => KindCosts {
            input: call.usage.input as f64 * price.input,
            output: call.usage.output as f64 * price.output,
            cache_read: call.usage.cache_read as f64 * price.cache_read,
            cache_write: call.usage.cache_write as f64 * price.cache_write,
            unsplit: 0.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::model::{RecordedCost, TokenKindCosts};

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

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn input(tokens: u64) -> Usage {
        Usage {
            input: tokens,
            ..Usage::default()
        }
    }

    fn input_price(per_token: f64, window: Option<u64>) -> ModelPrice {
        ModelPrice {
            input: per_token,
            max_input_tokens: window,
            ..ModelPrice::default()
        }
    }

    /// A history from `(key, valid_from, input price per token, window)`.
    fn history(versions: &[(&str, &str, f64, Option<u64>)]) -> PriceHistory {
        PriceHistory::from_versions(versions.iter().map(|(key, valid_from, price, window)| {
            (
                key.to_string(),
                at(valid_from),
                input_price(*price, *window),
            )
        }))
    }

    fn price_of(history: &PriceHistory, model: &str, when: Option<&str>) -> Option<f64> {
        history
            .price_at(model, None, when.map(at))
            .map(|price| price.input)
    }

    fn call(model: Option<&str>, when: Option<&str>, usage: Usage) -> LlmCallUsage {
        LlmCallUsage {
            started_at: when.map(at),
            ended_at: None,
            model: model.map(str::to_string),
            provider: None,
            usage,
            recorded_cost: None,
        }
    }

    fn recorded(mut call: LlmCallUsage, total: f64) -> LlmCallUsage {
        call.recorded_cost = Some(RecordedCost {
            total,
            by_kind: None,
        });
        call
    }

    fn usd(sum: CostSum) -> f64 {
        sum.usd().expect("a known cost")
    }

    // --- PriceHistory

    #[test]
    fn price_at_takes_the_version_in_force_at_the_date() {
        let history = history(&[
            ("fake-model", "2026-01-01T00:00:00Z", 0.000001, None),
            ("fake-model", "2026-06-01T00:00:00Z", 0.000002, None),
        ]);

        // Before the first version: the oldest.
        assert_eq!(
            price_of(&history, "fake-model", Some("2025-12-01T00:00:00Z")),
            Some(0.000001)
        );
        // Between two versions.
        assert_eq!(
            price_of(&history, "fake-model", Some("2026-03-01T00:00:00Z")),
            Some(0.000001)
        );
        // A version is in force from its own `valid_from`.
        assert_eq!(
            price_of(&history, "fake-model", Some("2026-06-01T00:00:00Z")),
            Some(0.000002)
        );
        // After the last one.
        assert_eq!(
            price_of(&history, "fake-model", Some("2027-01-01T00:00:00Z")),
            Some(0.000002)
        );
        // No date: the newest.
        assert_eq!(price_of(&history, "fake-model", None), Some(0.000002));
        assert_eq!(price_of(&history, "unknown", None), None);
    }

    #[test]
    fn the_order_the_versions_are_given_in_does_not_matter() {
        let history = history(&[
            ("fake-model", "2026-06-01T00:00:00Z", 0.000002, None),
            ("fake-model", "2026-01-01T00:00:00Z", 0.000001, None),
        ]);

        assert_eq!(
            price_of(&history, "fake-model", Some("2026-03-01T00:00:00Z")),
            Some(0.000001)
        );
        assert_eq!(price_of(&history, "fake-model", None), Some(0.000002));
    }

    #[test]
    fn a_model_added_in_a_later_version_prices_an_earlier_call_with_its_oldest_version() {
        let history = history(&[
            ("old-model", "2026-01-01T00:00:00Z", 0.000001, None),
            ("new-model", "2026-06-01T00:00:00Z", 0.000003, None),
        ]);

        assert_eq!(
            price_of(&history, "new-model", Some("2026-02-01T00:00:00Z")),
            Some(0.000003)
        );
    }

    #[test]
    fn the_provider_prefixed_key_is_looked_up_version_by_version() {
        let history = history(&[
            ("acme/fake-model", "2026-01-01T00:00:00Z", 0.000001, None),
            ("acme/fake-model", "2026-06-01T00:00:00Z", 0.000002, None),
        ]);
        let price = |provider: Option<&str>, when: &str| {
            history
                .price_at("fake-model", provider, Some(at(when)))
                .map(|price| price.input)
        };

        assert_eq!(price(Some("acme"), "2026-03-01T00:00:00Z"), Some(0.000001));
        assert_eq!(price(Some("acme"), "2026-07-01T00:00:00Z"), Some(0.000002));
        // Without the provider, or with another one, no key matches.
        assert_eq!(price(None, "2026-07-01T00:00:00Z"), None);
        assert_eq!(price(Some("other"), "2026-07-01T00:00:00Z"), None);
    }

    #[test]
    fn the_bare_key_wins_over_the_prefixed_one_and_a_window_only_entry_has_no_price() {
        let history = PriceHistory::single(
            PriceTable::from_litellm_json(
                r#"{"fake-model": {"input_cost_per_token": 0.000001},
                    "acme/fake-model": {"input_cost_per_token": 0.000002},
                    "free-model": {"max_input_tokens": 32000},
                    "acme/free-model": {"input_cost_per_token": 0.000004}}"#,
            )
            .unwrap(),
        );
        let price = |model: &str| {
            history
                .price_at(model, Some("acme"), None)
                .map(|price| price.input)
        };

        assert_eq!(price("fake-model"), Some(0.000001));
        // The bare entry has a window but no price: the prefixed one prices.
        assert_eq!(price("free-model"), Some(0.000004));
        assert_eq!(
            history.price_at("free-model", None, None),
            None,
            "a window-only entry estimates no cost"
        );
    }

    #[test]
    fn context_window_at_follows_the_version_the_key_and_ignores_a_zero_window() {
        let history = history(&[
            (
                "fake-model",
                "2026-01-01T00:00:00Z",
                0.000001,
                Some(100_000),
            ),
            (
                "fake-model",
                "2026-06-01T00:00:00Z",
                0.000001,
                Some(200_000),
            ),
            ("zero-model", "2026-01-01T00:00:00Z", 0.000001, Some(0)),
            // The bare entry has no window: the prefixed one gives it.
            ("bare-model", "2026-01-01T00:00:00Z", 0.000001, None),
            (
                "acme/bare-model",
                "2026-01-01T00:00:00Z",
                0.000001,
                Some(64_000),
            ),
        ]);
        let window = |model: &str, provider: Option<&str>, when: Option<&str>| {
            history.context_window_at(model, provider, when.map(at))
        };

        assert_eq!(
            window("fake-model", None, Some("2026-03-01T00:00:00Z")),
            Some(100_000)
        );
        assert_eq!(
            window("fake-model", None, Some("2025-01-01T00:00:00Z")),
            Some(100_000)
        );
        assert_eq!(window("fake-model", None, None), Some(200_000));
        assert_eq!(window("zero-model", None, None), None);
        assert_eq!(window("bare-model", None, None), None);
        assert_eq!(window("bare-model", Some("acme"), None), Some(64_000));
        assert_eq!(window("unknown", Some("acme"), None), None);
    }

    #[test]
    fn a_single_table_is_valid_at_every_date() {
        let history = PriceHistory::single(PriceTable::from_litellm_json(TABLE).unwrap());

        for when in [
            None,
            Some("0001-01-01T00:00:00Z"),
            Some("2026-03-01T00:00:00Z"),
            Some("9000-01-01T00:00:00Z"),
        ] {
            assert_eq!(price_of(&history, "fake-model", when), Some(0.000001));
        }
        // The sample entry of the file is not a model.
        assert_eq!(price_of(&history, "sample_spec", None), None);
    }

    #[test]
    fn an_empty_history_knows_no_model() {
        let history = PriceHistory::default();

        assert_eq!(price_of(&history, "fake-model", None), None);
        assert_eq!(history.context_window_at("fake-model", None, None), None);
    }

    // --- The cost of calls

    #[test]
    fn a_call_is_estimated_with_the_price_of_the_date_it_started() {
        let history = history(&[
            ("fake-model", "2026-01-01T00:00:00Z", 0.000001, None),
            ("fake-model", "2026-06-01T00:00:00Z", 0.000002, None),
        ]);
        let calls = [
            call(
                Some("fake-model"),
                Some("2026-03-01T00:00:00Z"),
                input(1_000),
            ),
            call(
                Some("fake-model"),
                Some("2026-07-01T00:00:00Z"),
                input(1_000),
            ),
        ];

        let costs = call_costs(&calls, &history);

        assert!((usd(costs[0]) - 0.001).abs() < 1e-12);
        assert!((usd(costs[1]) - 0.002).abs() < 1e-12);
    }

    #[test]
    fn a_call_with_no_start_is_priced_at_its_end() {
        let history = history(&[
            ("fake-model", "2026-01-01T00:00:00Z", 0.000001, None),
            ("fake-model", "2026-06-01T00:00:00Z", 0.000002, None),
        ]);
        let mut only_ended = call(Some("fake-model"), None, input(1_000));
        only_ended.ended_at = Some(at("2026-03-01T00:00:00Z"));
        // No date at all: the newest version.
        let undated = call(Some("fake-model"), None, input(1_000));

        let costs = call_costs(&[only_ended, undated], &history);

        assert!((usd(costs[0]) - 0.001).abs() < 1e-12);
        assert!((usd(costs[1]) - 0.002).abs() < 1e-12);
    }

    #[test]
    fn two_models_in_one_agent_are_priced_each_with_its_own() {
        let history = history(&[
            ("model-a", "2026-01-01T00:00:00Z", 0.000001, None),
            ("model-b", "2026-01-01T00:00:00Z", 0.000010, None),
        ]);
        let calls = [
            call(Some("model-a"), None, input(1_000)),
            call(Some("model-b"), None, input(1_000)),
        ];

        let total = calls_cost(&calls, &history);

        assert_eq!(total.kind(), CostKind::Estimated);
        assert!((usd(total) - 0.011).abs() < 1e-12);
        assert_eq!(total.unknown_calls, 0);
    }

    #[test]
    fn recorded_costs_win_when_every_billed_call_has_one() {
        let history = history(&[("fake-model", "2026-01-01T00:00:00Z", 0.000001, None)]);
        let calls = [
            recorded(call(Some("fake-model"), None, input(1_000)), 1.25),
            recorded(call(Some("fake-model"), None, input(1_000)), 2.5),
            // No token: needs no recorded cost, and costs 0.
            call(None, None, Usage::default()),
        ];

        let total = calls_cost(&calls, &history);

        assert_eq!(total.kind(), CostKind::Recorded);
        assert_eq!(usd(total), 3.75);
        assert_eq!(total.unknown_calls, 0);
    }

    #[test]
    fn recorded_costs_are_all_or_nothing_per_agent() {
        let history = history(&[("fake-model", "2026-01-01T00:00:00Z", 0.000001, None)]);
        // One billed call has no recorded cost: no call uses its recorded
        // cost, every call is estimated (ADR 0002).
        let calls = [
            recorded(call(Some("fake-model"), None, input(1_000)), 100.0),
            call(Some("fake-model"), None, input(1_000)),
        ];

        let total = calls_cost(&calls, &history);

        assert_eq!(total.kind(), CostKind::Estimated);
        assert!((usd(total) - 0.002).abs() < 1e-12);
    }

    #[test]
    fn recorded_costs_are_known_without_any_price_history() {
        let calls = [recorded(call(Some("mystery"), None, input(1_000)), 0.75)];

        let total = calls_cost(&calls, &PriceHistory::default());

        assert_eq!(total.kind(), CostKind::Recorded);
        assert_eq!(usd(total), 0.75);
    }

    #[test]
    fn a_call_with_no_token_costs_zero_and_is_never_unknown() {
        // No model, no price in the history: still known.
        let total = calls_cost(
            &[call(None, None, Usage::default())],
            &PriceHistory::default(),
        );

        assert_eq!(total.usd(), Some(0.0));
        assert_eq!(total.unknown_calls, 0);
    }

    #[test]
    fn a_call_of_an_unknown_model_is_counted_and_adds_nothing() {
        let history = history(&[("fake-model", "2026-01-01T00:00:00Z", 0.000001, None)]);
        let calls = [
            call(Some("fake-model"), None, input(1_000)),
            call(Some("mystery"), None, input(1_000)),
            // A call with no model at all is unknown too.
            call(None, None, input(1_000)),
        ];

        let total = calls_cost(&calls, &history);

        assert_eq!(total.kind(), CostKind::Estimated);
        assert!((usd(total) - 0.001).abs() < 1e-12);
        assert_eq!(total.unknown_calls, 2);
    }

    #[test]
    fn a_sum_with_only_unknown_calls_is_unknown() {
        let total = calls_cost(
            &[call(Some("mystery"), None, input(1_000))],
            &PriceHistory::default(),
        );

        assert_eq!(total.kind(), CostKind::Unknown);
        assert_eq!(total.usd(), None);
        assert_eq!(total.unknown_calls, 1);
    }

    #[test]
    fn a_sum_over_no_call_is_unknown() {
        let total = calls_cost(&[], &PriceHistory::default());

        assert_eq!(total.kind(), CostKind::Unknown);
        assert_eq!(total.unknown_calls, 0);
    }

    #[test]
    fn a_rewrite_costs_its_tokens_at_cache_write_minus_cache_read() {
        let history = PriceHistory::single(PriceTable::from_litellm_json(TABLE).unwrap());

        let known = rewrite_cost(
            &call(Some("fake-model"), None, input(1_000)),
            1_000,
            &history,
        );
        let unknown = rewrite_cost(&call(Some("mystery"), None, input(1_000)), 1_000, &history);

        assert_eq!(known.kind(), CostKind::Estimated);
        assert!((usd(known) - 0.0019).abs() < 1e-12);
        assert_eq!(unknown.kind(), CostKind::Unknown);
        assert_eq!(unknown.unknown_calls, 1);
    }

    // --- Sums

    #[test]
    fn a_sum_is_recorded_when_every_known_part_is() {
        let total: CostSum = [CostSum::recorded(1.5), CostSum::recorded(2.25)]
            .into_iter()
            .sum();

        assert_eq!(total.kind(), CostKind::Recorded);
        assert_eq!(total.usd(), Some(3.75));
    }

    #[test]
    fn a_sum_is_estimated_as_soon_as_one_part_is() {
        let total: CostSum = [CostSum::recorded(1.0), CostSum::estimated(0.5)]
            .into_iter()
            .sum();

        assert_eq!(total.kind(), CostKind::Estimated);
        assert_eq!(total.usd(), Some(1.5));
    }

    #[test]
    fn a_sum_with_no_known_part_is_unknown_and_keeps_its_unknown_calls() {
        let total: CostSum = [CostSum::unknown_call(), CostSum::unknown_call()]
            .into_iter()
            .sum();

        assert_eq!(total.kind(), CostKind::Unknown);
        assert_eq!(total.usd(), None);
        assert_eq!(total.unknown_calls, 2);
    }

    #[test]
    fn unknown_calls_add_up_next_to_a_known_amount_without_changing_its_kind() {
        let total: CostSum = [CostSum::recorded(2.0), CostSum::unknown_call()]
            .into_iter()
            .sum();

        assert_eq!(total.kind(), CostKind::Recorded);
        assert_eq!(total.usd(), Some(2.0));
        assert_eq!(total.unknown_calls, 1);
    }

    // --- The split of a cost by token kind

    fn kinds_history() -> PriceHistory {
        PriceHistory::from_versions([(
            "fake-model".to_string(),
            at("2026-01-01T00:00:00Z"),
            ModelPrice {
                input: 1.0,
                output: 10.0,
                cache_read: 0.5,
                cache_write: 2.0,
                max_input_tokens: None,
            },
        )])
    }

    fn usage_of(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
        Usage {
            input,
            output,
            cache_read,
            cache_write,
        }
    }

    #[test]
    fn an_estimated_call_splits_into_the_price_of_each_kind_times_its_tokens() {
        let calls = [call(
            Some("fake-model"),
            Some("2026-02-01T00:00:00Z"),
            usage_of(3, 2, 4, 5),
        )];

        let split = call_kind_costs(&calls, &kinds_history());

        assert_eq!(
            split,
            vec![KindCosts {
                input: 3.0,
                output: 20.0,
                cache_read: 2.0,
                cache_write: 10.0,
                unsplit: 0.0,
            }]
        );
    }

    #[test]
    fn a_recorded_call_takes_the_split_the_source_wrote() {
        let mut one = recorded(call(Some("m"), None, usage_of(1, 1, 1, 1)), 10.0);
        one.recorded_cost.as_mut().unwrap().by_kind = Some(TokenKindCosts {
            input: 1.0,
            output: 6.0,
            cache_read: 0.5,
            cache_write: 2.5,
        });

        let split = call_kind_costs(&[one], &PriceHistory::default());

        assert_eq!(
            split,
            vec![KindCosts {
                input: 1.0,
                output: 6.0,
                cache_read: 0.5,
                cache_write: 2.5,
                unsplit: 0.0,
            }]
        );
    }

    #[test]
    fn a_recorded_total_the_source_did_not_split_is_unsplit() {
        let calls = [recorded(call(Some("m"), None, usage_of(1, 1, 1, 1)), 4.0)];

        let split = call_kind_costs(&calls, &PriceHistory::default());

        assert_eq!(
            split,
            vec![KindCosts {
                unsplit: 4.0,
                ..KindCosts::default()
            }]
        );
    }

    #[test]
    fn a_zero_token_call_and_an_unknown_call_split_into_nothing() {
        let calls = [
            call(Some("fake-model"), None, Usage::default()),
            call(Some("mystery"), None, usage_of(9, 9, 9, 9)),
        ];

        let split = call_kind_costs(&calls, &kinds_history());

        assert_eq!(split, vec![KindCosts::default(), KindCosts::default()]);
    }

    #[test]
    fn an_agent_with_an_incomplete_recorded_cost_is_split_by_estimate_for_every_call() {
        // One call has a recorded cost, the other used tokens and has none:
        // all or nothing, so the recorded one is estimated too.
        let calls = [
            recorded(call(Some("fake-model"), None, usage_of(1, 0, 0, 0)), 99.0),
            call(Some("fake-model"), None, usage_of(2, 0, 0, 0)),
        ];

        let split = call_kind_costs(&calls, &kinds_history());

        assert_eq!(split[0].input, 1.0);
        assert_eq!(split[0].unsplit, 0.0);
        assert_eq!(split[1].input, 2.0);
    }
}
