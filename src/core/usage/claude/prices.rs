use super::ReplyUsage;

const WEB_SEARCH: f64 = 0.01;

pub(super) fn cost(model: &str, usage: &ReplyUsage) -> Result<f64, String> {
    let prompt = usage
        .input_tokens
        .saturating_add(usage.cache_creation_input_tokens)
        .saturating_add(usage.cache_read_input_tokens);
    let rates = rates_for(model, usage.speed.as_deref(), prompt)?;
    let geography = match usage.inference_geo.as_deref() {
        None | Some("global") => 1.0,
        Some("us") => 1.1,
        Some(region) => return Err(format!("{model} in {region}")),
    };
    let (write_5m, write_1h) =
        usage
            .cache_creation
            .as_ref()
            .map_or((usage.cache_creation_input_tokens, 0), |split| {
                (
                    split.ephemeral_5m_input_tokens,
                    split.ephemeral_1h_input_tokens,
                )
            });
    let billed = Billed {
        input: usage.input_tokens,
        write_5m,
        write_1h,
        read: usage.cache_read_input_tokens,
        output: usage.output_tokens,
    };
    let searches = usage
        .server_tool_use
        .as_ref()
        .map_or(0, |tools| tools.web_search_requests);
    Ok(geography * rates.cost(billed) + searches as f64 * WEB_SEARCH)
}

fn rates_for(model: &str, speed: Option<&str>, prompt: u64) -> Result<Rates, String> {
    let undated = match model.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit()) => {
            base
        }
        _ => model,
    };
    let price = PRICES
        .iter()
        .find(|price| price.model == undated)
        .ok_or_else(|| model.to_owned())?;
    let rates = match speed {
        None | Some("standard") => Some(match price.long_prompt {
            Some(long) if prompt > long.above => long.rates,
            _ => price.standard,
        }),
        Some("fast") => price.fast,
        Some(_) => None,
    };
    rates.ok_or_else(|| format!("{model} at speed {}", speed.unwrap_or_default()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    input: f64,
    write_5m: f64,
    write_1h: f64,
    read: f64,
    output: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Billed {
    input: u64,
    write_5m: u64,
    write_1h: u64,
    read: u64,
    output: u64,
}

impl Rates {
    fn cost(&self, billed: Billed) -> f64 {
        (billed.input as f64 * self.input
            + billed.write_5m as f64 * self.write_5m
            + billed.write_1h as f64 * self.write_1h
            + billed.read as f64 * self.read
            + billed.output as f64 * self.output)
            / 1_000_000.0
    }
}

#[derive(Clone, Copy)]
struct LongPrompt {
    above: u64,
    rates: Rates,
}

struct Price {
    model: &'static str,
    standard: Rates,
    fast: Option<Rates>,
    long_prompt: Option<LongPrompt>,
}

const fn rates(input: f64, write_5m: f64, write_1h: f64, read: f64, output: f64) -> Rates {
    Rates {
        input,
        write_5m,
        write_1h,
        read,
        output,
    }
}

const fn price(model: &'static str, standard: Rates) -> Price {
    Price {
        model,
        standard,
        fast: None,
        long_prompt: None,
    }
}

// USD per million tokens: input, 5m cache write, 1h cache write, cache read, output.
// Source: https://platform.claude.com/docs/en/about-claude/pricing, read 2026-12-18.
const PRICES: &[Price] = &[
    Price {
        fast: Some(rates(16.0, 20.0, 32.0, 0.40, 80.0)),
        ..price("claude-fable-5-2", rates(8.0, 10.0, 16.0, 0.20, 40.0))
    },
    Price {
        fast: Some(rates(16.0, 20.0, 32.0, 0.40, 80.0)),
        ..price("claude-mythos-5-2", rates(8.0, 10.0, 16.0, 0.20, 40.0))
    },
    price("claude-fable-5-1", rates(10.0, 12.5, 20.0, 0.25, 50.0)),
    price("claude-mythos-5-1", rates(10.0, 12.5, 20.0, 0.25, 50.0)),
    price("claude-fable-5", rates(10.0, 12.5, 20.0, 1.0, 50.0)),
    price("claude-mythos-5", rates(10.0, 12.5, 20.0, 1.0, 50.0)),
    Price {
        fast: Some(rates(8.0, 10.0, 16.0, 0.40, 40.0)),
        ..price("claude-opus-5-5", rates(4.0, 5.0, 8.0, 0.20, 20.0))
    },
    Price {
        fast: Some(rates(10.0, 12.5, 20.0, 1.0, 50.0)),
        ..price("claude-opus-5", rates(5.0, 6.25, 10.0, 0.50, 25.0))
    },
    price("claude-opus-4-8", rates(5.0, 6.25, 10.0, 0.50, 25.0)),
    price("claude-opus-4-7", rates(5.0, 6.25, 10.0, 0.50, 25.0)),
    price("claude-opus-4-6", rates(5.0, 6.25, 10.0, 0.50, 25.0)),
    price("claude-opus-4-5", rates(5.0, 6.25, 10.0, 0.50, 25.0)),
    price("claude-opus-4-1", rates(15.0, 18.75, 30.0, 1.50, 75.0)),
    price("claude-opus-4", rates(15.0, 18.75, 30.0, 1.50, 75.0)),
    price("claude-sonnet-5-5", rates(2.0, 2.5, 4.0, 0.10, 10.0)),
    price("claude-sonnet-5", rates(2.0, 2.5, 4.0, 0.20, 10.0)),
    price("claude-sonnet-4-6", rates(3.0, 3.75, 6.0, 0.30, 15.0)),
    price("claude-sonnet-4-5", rates(3.0, 3.75, 6.0, 0.30, 15.0)),
    price("claude-sonnet-4", rates(3.0, 3.75, 6.0, 0.30, 15.0)),
    Price {
        long_prompt: Some(LongPrompt {
            above: 100_000,
            rates: rates(0.50, 0.625, 1.0, 0.05, 2.50),
        }),
        ..price("claude-haiku-5-5", rates(0.10, 0.125, 0.20, 0.01, 0.50))
    },
    price("claude-haiku-4-5", rates(1.0, 1.25, 2.0, 0.10, 5.0)),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const OPUS: &str = "claude-opus-5-5";

    fn priced(model: &str, usage: Value) -> Option<f64> {
        let usage: ReplyUsage = serde_json::from_value(usage).expect("fixture usage");
        cost(model, &usage).ok()
    }

    fn assert_cost(found: Option<f64>, expected: f64) {
        let found = found.expect("a priced reply");
        assert!(
            (found - expected).abs() < 1e-9,
            "cost {found} against {expected}"
        );
    }

    #[test]
    fn claude_code_prices_this_opus_reply_at_2_2493522() {
        let usage = json!({
            "input_tokens": 1186,
            "cache_creation_input_tokens": 99166,
            "cache_read_input_tokens": 4947601,
            "output_tokens": 23088,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 0,
                "ephemeral_1h_input_tokens": 99166,
            },
            "speed": "standard",
            "inference_geo": "global",
        });
        assert_cost(priced(OPUS, usage), 2.2493522);
    }

    #[test]
    fn cache_writes_without_a_duration_use_the_5_minute_rate() {
        let usage = json!({ "cache_creation_input_tokens": 1_000_000 });
        assert_cost(priced(OPUS, usage), 5.0);
    }

    #[test]
    fn a_dated_model_id_matches_its_undated_price() {
        let usage = json!({ "output_tokens": 1_000_000 });
        assert_cost(priced("claude-sonnet-4-5-20250929", usage.clone()), 15.0);
        assert_cost(priced("claude-opus-4-20250514", usage.clone()), 75.0);
        assert_cost(priced("claude-mythos-5-1", usage.clone()), 50.0);
        assert_eq!(priced("claude-opus-4-1-preview", usage.clone()), None);
        assert_eq!(priced("claude-opus-5-5-2026", usage), None);
    }

    #[test]
    fn haiku_5_5_prices_a_prompt_above_100_000_tokens_higher() {
        let at_limit = json!({
            "input_tokens": 40_000,
            "cache_creation_input_tokens": 10_000,
            "cache_read_input_tokens": 50_000,
            "output_tokens": 1_000,
        });
        assert_cost(
            priced("claude-haiku-5-5", at_limit),
            (40_000.0 * 0.10 + 10_000.0 * 0.125 + 50_000.0 * 0.01 + 1_000.0 * 0.50) / 1e6,
        );
        let above = json!({
            "input_tokens": 40_001,
            "cache_creation_input_tokens": 10_000,
            "cache_read_input_tokens": 50_000,
            "output_tokens": 1_000,
        });
        assert_cost(
            priced("claude-haiku-5-5", above),
            (40_001.0 * 0.50 + 10_000.0 * 0.625 + 50_000.0 * 0.05 + 1_000.0 * 2.50) / 1e6,
        );
    }

    #[test]
    fn us_inference_costs_10_percent_more_and_a_web_search_costs_a_cent() {
        let us = json!({ "output_tokens": 1_000_000, "inference_geo": "us" });
        assert_cost(priced(OPUS, us), 22.0);
        let fast = json!({ "output_tokens": 1_000_000, "speed": "fast" });
        assert_cost(priced(OPUS, fast), 40.0);
        let searches = json!({ "server_tool_use": { "web_search_requests": 3 } });
        assert_cost(priced(OPUS, searches), 0.03);
    }
}
