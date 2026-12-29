//! 計算一筆用量的費用。
//!
//! 順序是 `config.yaml` 的自訂價格、官方價格檔。兩者都沒有時回報未計價，不套用名稱
//! 相近的模型。供應商回報的實際費用由呼叫端優先採用。

use crate::prices::{
    feed::FeedStatus,
    matcher::{PriceIndex, EFFORTS},
    PriceBook, Tokens, Unpriced, Usage,
};
use crate::pricing_config::{self, normalize, OwnPrice, OwnPrices, OwnRates};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

/// 一份報表從頭到尾都使用同一個 `Pricing`，中途更新價格也不會混用。
pub struct Pricing {
    own: OwnPrices,
    /// 一份報表有數十萬列，但名稱只有數十種。
    own_found: Mutex<HashMap<String, Option<OwnPrice>>>,
    official: Arc<PriceIndex>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    pub usd: f64,
    /// 官方價格不足以確定實際費用，例如記錄沒有寫明付費平台。
    pub estimated: bool,
}

impl Pricing {
    pub fn load() -> Self {
        let official = crate::prices::current();
        let own = pricing_config::load(&official);
        report_config_warnings(&own);
        Self::new(own, official)
    }

    fn new(own: OwnPrices, official: Arc<PriceIndex>) -> Self {
        Self {
            own,
            own_found: Mutex::default(),
            official,
        }
    }

    /// 測試用：只使用指定的自訂價格，格式與 `pricing.models` 相同。
    #[cfg(test)]
    pub(crate) fn only(models: &str) -> Self {
        let official = Arc::new(PriceIndex::new(PriceBook::empty()));
        let yaml = format!("pricing: {{models: {{{models}}}}}");
        let own = pricing_config::parse(&yaml, std::path::Path::new("config.yaml"), &official);
        assert!(own.warnings.is_empty(), "{:?}", own.warnings);
        Self::new(own, official)
    }

    /// 測試用：只使用指定的官方價格。
    #[cfg(test)]
    pub(crate) fn with_prices(book: PriceBook) -> Self {
        Self::new(OwnPrices::default(), Arc::new(PriceIndex::new(book)))
    }

    pub fn cost(&self, usage: &Usage) -> Result<Cost, Unpriced> {
        let own = self.own_price(usage.model);
        let model = match &own {
            Some(OwnPrice::Fixed(rates)) => {
                return Ok(Cost {
                    usd: rates.cost(&usage.tokens),
                    estimated: false,
                })
            }
            Some(OwnPrice::SameAs(target)) => target,
            None => usage.model,
        };
        let charge = self.official.price(&Usage { model, ..*usage })?;
        Ok(Cost {
            usd: charge.usd(),
            estimated: !charge.doubts.is_empty(),
        })
    }

    fn own_price(&self, model: &str) -> Option<OwnPrice> {
        if self.own.models.is_empty() {
            return None;
        }
        let mut found = self
            .own_found
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(price) = found.get(model) {
            return price.clone();
        }
        let price = names_without_decoration(model).iter().find_map(|name| {
            let mut models = self.own.models.iter();
            let own = models.find(|own| normalize(&own.name) == *name)?;
            Some(own.price.clone())
        });
        found.insert(model.to_string(), price.clone());
        price
    }
}

impl OwnRates {
    fn cost(&self, tokens: &Tokens) -> f64 {
        // 自訂價格沒有寫入單價：Claude 沿用官方倍率，其他模型以一般輸入計價。
        let (short, long) = if self.claude { (1.25, 2.0) } else { (1.0, 1.0) };
        let input = tokens.input as f64
            + tokens.cache_write_short as f64 * short
            + tokens.cache_write_long as f64 * long;
        (input * self.input
            + tokens.cache_read as f64 * self.cache_input
            + tokens.output as f64 * self.output)
            / 1e6
    }
}

/// 自訂名稱可以吸收 `:1017`、` · low`、`-high` 這類裝飾，但不可以只比對名稱的一部分：
/// 自訂 `gpt-5` 不會影響 `gpt-5.5` 或 `gpt-5-mini`。
fn names_without_decoration(model: &str) -> Vec<String> {
    let plain = model.split([':', '[', '(', '·']).next().unwrap_or(model);
    let mut rest = plain.rsplit('/').next().unwrap_or(plain).trim();
    let mut names = vec![model, plain, rest];
    while let Some(head) = EFFORTS
        .iter()
        .find_map(|word| rest.strip_suffix(word)?.strip_suffix('-'))
    {
        names.push(head);
        rest = head;
    }
    names.into_iter().map(normalize).collect()
}

/// 「費用標準」畫面的內容。
#[derive(Serialize)]
pub struct PriceTable {
    pub own: OwnPrices,
    pub update: FeedStatus,
    pub book: PriceBook,
}

/// 桌面程式使用：先讀看板最新存下來的價格與更新狀態。
pub fn saved_price_table() -> PriceTable {
    crate::prices::feed::reload();
    crate::prices::feed::reload_status();
    price_table()
}

pub fn price_table() -> PriceTable {
    let official = crate::prices::current();
    PriceTable {
        own: pricing_config::load(&official),
        update: crate::prices::feed::status(),
        book: official.book().clone(),
    }
}

/// 設定檔每次計價都會重新讀取，同一則警告只印一次。
fn report_config_warnings(own: &OwnPrices) {
    static REPORTED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    for warning in &own.warnings {
        if reported.insert(warning.clone()) {
            eprintln!("⚠️ 自訂模型價格設定：{warning}");
        }
    }
}

/// 啟動時列出 `config.yaml` 的自訂價格。
pub fn announce_own_prices() {
    let own = pricing_config::load(&crate::prices::current());
    if let Some(summary) = own.summary() {
        println!("{summary}");
    }
    report_config_warnings(&own);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(model: &str, tokens: Tokens) -> Usage<'_> {
        Usage {
            agent: "claude",
            model,
            at: "2026-12-27T00:00:00Z".parse().unwrap(),
            tokens,
            merged: false,
        }
    }

    #[test]
    fn own_prices_win_without_affecting_similar_names() {
        let official = Arc::new(PriceIndex::new(PriceBook::bundled()));
        let yaml = "pricing:\n  models:\n    gpt-5: {input: 100, output: 0}\n    claude-opus-5-6: {input: 200, output: 0}\n    team-model: claude-opus-5-5\n";
        let own = pricing_config::parse(yaml, std::path::Path::new("config.yaml"), &official);
        let pricing = Pricing::new(own, official);
        let tokens = Tokens {
            input: 100_000,
            ..Tokens::default()
        };
        let cost = |model| {
            pricing
                .cost(&usage(model, tokens))
                .map(|cost| cost.usd * 10.0)
        };
        for (model, expected) in [
            ("gpt-5", Ok(100.0)),
            ("gpt-5-high", Ok(100.0)),
            ("GPT-5 · low", Ok(100.0)),
            ("claude-opus-5-6[1m]", Ok(200.0)),
            // 自訂 `gpt-5` 不可以影響這些模型。
            ("gpt-5.5", Ok(5.0)),
            ("gpt-5-mini", Err(Unpriced::UnknownModel)),
            // 別名使用目標模型的官方價格。
            ("team-model", Ok(4.0)),
            ("team-model:1017", Ok(4.0)),
            ("team-model-2", Err(Unpriced::UnknownModel)),
            ("claude-opus-5-5", Ok(4.0)),
        ] {
            assert_eq!(cost(model), expected, "{model}");
        }
    }

    #[test]
    fn own_prices_charge_every_kind_of_token() {
        let prices = "input: 2, cache_input: 0.5, output: 10";
        let pricing = Pricing::only(&format!("local: {{{prices}}}, my-claude: {{{prices}}}"));
        let tokens = Tokens {
            input: 1_000_000,
            output: 100_000,
            cache_read: 1_000_000,
            cache_write_short: 1_000_000,
            cache_write_long: 1_000_000,
        };
        for (model, expected) in [
            ("local", 2.0 + 1.0 + 0.5 + 2.0 + 2.0),
            ("my-claude", 2.0 + 1.0 + 0.5 + 2.5 + 4.0),
        ] {
            let cost = pricing.cost(&usage(model, tokens)).unwrap();
            assert!((cost.usd - expected).abs() < 1e-9, "{model}: {}", cost.usd);
        }
    }
}
