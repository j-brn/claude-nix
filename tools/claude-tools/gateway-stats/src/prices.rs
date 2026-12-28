//! What the tokens of a call cost at the prices of the API.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use usage_format::Int53;

const PICO_PER_MICRO: u128 = 1_000_000;

/// The tokens of one call.
#[derive(Clone, Copy, Deserialize)]
pub struct Tokens {
    #[serde(rename = "in")]
    pub input: Int53,
    #[serde(rename = "out")]
    pub output: Int53,
    #[serde(rename = "cr")]
    pub cache_read: Int53,
    #[serde(rename = "cw")]
    pub cache_write: Int53,
    #[serde(rename = "un")]
    pub unclassified: Int53,
}

/// A cost in millionths of a millionth of a dollar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PicoDollars(u128);

impl PicoDollars {
    /// The sum of two costs.
    pub fn plus(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    /// The cost rounded to millionths of a dollar.
    pub fn to_micro(self) -> Int53 {
        let micro = self.0.saturating_add(PICO_PER_MICRO / 2) / PICO_PER_MICRO;

        u64::try_from(micro)
            .ok()
            .and_then(|micro| Int53::try_from(micro).ok())
            .unwrap_or(Int53::MAX)
    }
}

/// The price of one token of each kind in [`PicoDollars`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rates {
    #[serde(rename = "in")]
    input: u64,
    #[serde(rename = "out")]
    output: u64,
    #[serde(rename = "cr")]
    cache_read: u64,
    #[serde(rename = "cw")]
    cache_write: u64,
}

/// The rates of a call whose prompt has more than `above` tokens.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tier {
    above: u64,
    rates: Rates,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Price {
    rates: Rates,
    tier: Option<Tier>,
}

/// The price of each known model.
#[derive(Deserialize)]
pub struct Prices(HashMap<String, Price>);

impl Prices {
    /// Reads the file of prices.
    pub fn read(path: &Path) -> Result<Self> {
        let json = fs::read(path).with_context(|| format!("reading {}", path.display()))?;

        serde_json::from_slice(&json).with_context(|| format!("reading {}", path.display()))
    }

    /// The cost of one call of `model`, `None` without a known price.
    pub fn cost(&self, model: &str, tokens: &Tokens) -> Option<PicoDollars> {
        let price = self.0.get(without_variant(model))?;
        let prompt = [tokens.input, tokens.cache_read, tokens.cache_write];
        let prompt: u64 = prompt.map(u64::from).iter().sum();
        let rates = match &price.tier {
            Some(tier) if prompt > tier.above => &tier.rates,
            _ => &price.rates,
        };
        let cost = [
            (tokens.input, rates.input),
            (tokens.output, rates.output),
            (tokens.cache_read, rates.cache_read),
            (tokens.cache_write, rates.cache_write),
            (tokens.unclassified, rates.input),
        ]
        .into_iter()
        .map(|(tokens, rate)| u128::from(u64::from(tokens)) * u128::from(rate))
        .sum();

        Some(PicoDollars(cost))
    }
}

/// The name without the variant in brackets at its end, as in `claude-opus-5-6[1m]`.
fn without_variant(model: &str) -> &str {
    model
        .strip_suffix(']')
        .and_then(|model| model.rsplit_once('['))
        .map_or(model, |(name, _)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices() -> Prices {
        serde_json::from_str(
            r#"{
                "flat": {"rates": {"in": 5, "out": 7, "cr": 11, "cw": 13}},
                "tiered": {
                    "rates": {"in": 1, "out": 1, "cr": 1, "cw": 1},
                    "tier": {"above": 100, "rates": {"in": 5, "out": 7, "cr": 11, "cw": 13}}
                }
            }"#,
        )
        .unwrap()
    }

    fn tokens(counts: [u64; 5]) -> Tokens {
        let [input, output, cache_read, cache_write, unclassified] =
            counts.map(|count| Int53::try_from(count).unwrap());

        Tokens {
            input,
            output,
            cache_read,
            cache_write,
            unclassified,
        }
    }

    #[test]
    fn a_call_costs_the_sum_of_its_kinds() {
        let cost = |model, counts| prices().cost(model, &tokens(counts));
        let sum = 5 + 2 * 7 + 3 * 11 + 4 * 13 + 5 * 5;

        assert_eq!(cost("flat", [1, 2, 3, 4, 5]), Some(PicoDollars(sum)));
        assert_eq!(cost("flat[1m]", [1, 2, 3, 4, 5]), Some(PicoDollars(sum)));
        assert_eq!(cost("flat]", [1, 2, 3, 4, 5]), None);
        assert_eq!(cost("Qwen/Qwen3", [1, 2, 3, 4, 5]), None);
    }

    #[test]
    fn a_long_prompt_costs_the_higher_tier() {
        let cost = |counts| prices().cost("tiered", &tokens(counts));

        assert_eq!(cost([50, 900, 25, 25, 0]), Some(PicoDollars(1000)));
        assert_eq!(
            cost([51, 0, 25, 25, 0]),
            Some(PicoDollars(51 * 5 + 25 * 11 + 25 * 13))
        );
    }

    #[test]
    fn a_cost_is_rounded_once_and_stays_within_its_type() {
        assert_eq!(u64::from(PicoDollars(499_999).to_micro()), 0);
        assert_eq!(u64::from(PicoDollars(500_000).to_micro()), 1);
        assert_eq!(PicoDollars(u128::MAX).to_micro(), Int53::MAX);

        let half = PicoDollars(500_000);

        assert_eq!(u64::from(half.plus(half).to_micro()), 1);
    }
}
