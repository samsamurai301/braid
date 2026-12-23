//! What tokens cost at list price (ADR-014). An estimate, never a bill: a
//! person on a subscription doesn't pay per token. A model or a kind of
//! token without a known price has no cost, which is not the same as zero.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use crate::usage::Tokens;

const BUILT_IN: &str = include_str!("../prices.toml");

/// Dollars per million tokens, which is also millionths of a dollar per token.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
    cache_write_long: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Long {
    /// Prompt tokens, cached ones included, above which these rates apply.
    over: u64,
    #[serde(flatten)]
    rates: Rates,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Price {
    #[serde(flatten)]
    rates: Rates,
    fast: Option<f64>,
    us: Option<f64>,
    long: Option<Long>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct File {
    read: Option<String>,
    search: Option<f64>,
    models: HashMap<String, Price>,
}

/// How a response was served, where the agent says so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Served {
    pub fast: bool,
    /// Kept in the US on request.
    pub us: bool,
}

#[derive(Debug)]
pub struct Prices {
    /// The day the built-in prices were read.
    pub read: String,
    search: f64,
    models: HashMap<String, Price>,
}

impl Prices {
    /// The prices shipped with Braid, plus the person's own from
    /// `<home>/prices.toml`. A file that doesn't parse is reported and
    /// skipped: usage still counts.
    pub fn load(home: &Path) -> (Prices, Option<String>) {
        let mut prices = Prices::built_in();
        let path = home.join("prices.toml");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return (prices, None);
        };
        match toml::from_str::<File>(&text) {
            Ok(own) => {
                prices.models.extend(own.models);
                if let Some(s) = own.search {
                    prices.search = s;
                }
                (prices, None)
            }
            Err(e) => (prices, Some(format!("{}: {e}", path.display()))),
        }
    }

    pub fn built_in() -> Prices {
        // A test parses the shipped file, so this never falls back in a release.
        let f: File = toml::from_str(BUILT_IN).unwrap_or_default();
        Prices {
            read: f.read.unwrap_or_default(),
            search: f.search.unwrap_or_default(),
            models: f.models,
        }
    }

    /// Millionths of a dollar for one response, or `None` when any part of
    /// it has no known price.
    pub fn cost(&self, model: &str, t: &Tokens, served: Served) -> Option<u64> {
        let p = self.models.get(&base_model(model))?;
        let rates = match &p.long {
            Some(l) if t.prompt() > l.over => &l.rates,
            _ => &p.rates,
        };
        let part = |n: u64, rate: Option<f64>| match (n, rate) {
            (0, _) => Some(0.0),
            (n, Some(r)) => Some(n as f64 * r),
            (_, None) => None,
        };
        let mut sum = part(t.input, Some(rates.input))?
            + part(t.output, Some(rates.output))?
            + part(t.cache_read, rates.cache_read)?
            + part(t.cache_write, rates.cache_write)?
            + part(t.cache_write_long, rates.cache_write_long)?;
        if served.fast {
            sum *= p.fast?;
        }
        if served.us {
            sum *= p.us.unwrap_or(1.0);
        }
        sum += t.searches as f64 * self.search * 1e6;
        Some(sum.round() as u64)
    }
}

/// The model's own ID: without a provider's prefix, a context tag, a cloud
/// version or a release date. `claude-opus-5` stays apart from
/// `claude-opus-5-6`: nothing is matched by its start.
fn base_model(id: &str) -> String {
    let id = id.split('[').next().unwrap_or(id).trim();
    let id = id.rsplit('/').next().unwrap_or(id);
    let id = match id.find("anthropic.") {
        Some(at) => &id[at + "anthropic.".len()..],
        None => id,
    };
    let id = id.split(['@', ':']).next().unwrap_or(id);
    let id = match id.rsplit_once("-v") {
        Some((head, v)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => id,
    };
    // -20261101, or -2026-11-01.
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((head, d)) = id.rsplit_once('-') {
        if digits(d, 8) {
            return head.to_string();
        }
        if digits(d, 2)
            && let Some((h2, m)) = head.rsplit_once('-')
            && digits(m, 2)
            && let Some((h3, y)) = h2.rsplit_once('-')
            && digits(y, 4)
        {
            return h3.to_string();
        }
    }
    id.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: u64, output: u64) -> Tokens {
        Tokens {
            input,
            output,
            ..Tokens::default()
        }
    }

    #[test]
    fn the_shipped_prices_parse_and_are_sane() {
        let f: File = toml::from_str(BUILT_IN).unwrap();
        assert_eq!(f.read.as_deref().map(str::len), Some(10));
        assert!(f.models.len() > 20);
        for (id, p) in &f.models {
            assert_eq!(&base_model(id), id, "{id} would never be found");
            assert!(p.rates.output > p.rates.input, "{id}");
            if let Some(r) = p.rates.cache_read {
                assert!(r < p.rates.input, "{id}");
            }
            if let Some(l) = &p.long {
                assert!(l.rates.input > p.rates.input, "{id}");
            }
        }
    }

    #[test]
    fn a_response_costs_what_the_price_page_says() {
        let p = Prices::built_in();
        // The page's own worked example: 10,000 input, 40,000 cached and
        // 15,000 output tokens on Opus 5.6 come to $0.348.
        let t = Tokens {
            input: 10_000,
            cache_read: 40_000,
            output: 15_000,
            ..Tokens::default()
        };
        assert_eq!(
            p.cost("claude-opus-5-6", &t, Served::default()),
            Some(348_000)
        );
        let fast = Served {
            fast: true,
            us: false,
        };
        assert_eq!(p.cost("claude-opus-5-6", &t, fast), Some(696_000));
        let us = Served {
            fast: false,
            us: true,
        };
        assert_eq!(p.cost("claude-opus-5-6", &t, us), Some(382_800));
        let search = Tokens {
            searches: 3,
            ..Tokens::default()
        };
        assert_eq!(
            p.cost("claude-opus-5-6", &search, Served::default()),
            Some(30_000)
        );
    }

    #[test]
    fn long_prompts_are_priced_by_the_whole_prompt() {
        let p = Prices::built_in();
        let short = Tokens {
            input: 1_000,
            cache_read: 99_000,
            ..Tokens::default()
        };
        let long = Tokens {
            cache_read: 99_001,
            ..short
        };
        let d = Served::default();
        assert_eq!(p.cost("claude-haiku-5-5", &short, d), Some(1_090));
        assert_eq!(p.cost("claude-haiku-5-5", &long, d), Some(5_450));
    }

    #[test]
    fn unknown_is_not_free() {
        let p = Prices::built_in();
        let d = Served::default();
        assert_eq!(p.cost("some-local-model", &tokens(10, 10), d), None);
        // Known model, but no price for this kind of token or this speed.
        let write = Tokens {
            cache_write: 5,
            ..tokens(10, 10)
        };
        assert_eq!(p.cost("gpt-5.4", &write, d), None);
        let fast = Served {
            fast: true,
            us: false,
        };
        assert_eq!(p.cost("claude-haiku-4-5", &tokens(10, 10), fast), None);
    }

    #[test]
    fn a_model_is_found_under_any_providers_name_and_no_other() {
        for id in [
            "claude-opus-5-6",
            "claude-opus-5-6[1m]",
            "claude-opus-5-6-20261101",
            "us.anthropic.claude-opus-5-6-v1:0",
            "anthropic/claude-opus-5-6",
            "claude-opus-5-6@20261101",
        ] {
            assert_eq!(base_model(id), "claude-opus-5-6", "{id}");
        }
        assert_eq!(base_model("claude-opus-5"), "claude-opus-5");
        assert_eq!(base_model("gpt-5.6-luna-2026-07-01"), "gpt-5.6-luna");
        assert_eq!(base_model("gpt-5.6-luna"), "gpt-5.6-luna");
    }

    #[test]
    fn a_person_adds_their_own_prices() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("prices.toml"),
            "[models]\n\"my-model\" = { input = 1, output = 2 }\n\"claude-opus-5-6\" = { input = 3, output = 6 }\n",
        )
        .unwrap();
        let (p, problem) = Prices::load(tmp.path());
        assert_eq!(problem, None);
        let d = Served::default();
        assert_eq!(p.cost("my-model", &tokens(1_000, 1_000), d), Some(3_000));
        assert_eq!(p.cost("claude-opus-5-6", &tokens(1_000, 0), d), Some(3_000));
        assert_eq!(p.cost("claude-opus-5-5", &tokens(1_000, 0), d), Some(4_000));

        std::fs::write(tmp.path().join("prices.toml"), "models = 3").unwrap();
        let (p, problem) = Prices::load(tmp.path());
        assert!(problem.unwrap().contains("prices.toml"));
        assert_eq!(p.cost("claude-opus-5-6", &tokens(1_000, 0), d), Some(4_000));
    }
}
