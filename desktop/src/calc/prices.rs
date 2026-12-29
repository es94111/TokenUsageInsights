//! 費用標準表：把價格檔整理成每個模型一列。規則和網頁的 `price-utils.js` 相同。

use chrono::{DateTime, Utc};
use token_usage_insights::{
    prices::{Mode, Period, PriceBook, Rate},
    pricing::PriceTable,
    pricing_config::OwnPrice,
};

/// 輸入、快取讀取與輸出；沒有公告的是 `None`。
pub type Prices = [Option<f64>; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// 搜尋比對的文字。
    pub key: String,
    pub model: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `config.yaml` 自訂的價格。
    Own(Prices),
    /// `config.yaml` 指定和另一個模型相同。
    SameAs(String),
    Official {
        platform: String,
        now: Prices,
        /// 已經改過幾次價格。
        changes: usize,
        /// 已經公告、還沒生效的改價。
        next: Option<DateTime<Utc>>,
        /// 由新到舊。
        history: Vec<Since>,
    },
}

/// 某個時間開始的價格。
#[derive(Clone, Debug, PartialEq)]
pub struct Since {
    pub from: Option<DateTime<Utc>>,
    pub active: bool,
    pub rates: Vec<(Case, Prices)>,
    pub source: Option<String>,
}

/// 什麼情況適用這個價格；全部都是預設值就是標準價。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Case {
    pub fast: bool,
    pub long_prompt: u64,
    pub peak_hours: Vec<(u32, u32)>,
}

fn prices(rate: &Rate) -> Prices {
    [Some(rate.input), rate.cache_read, Some(rate.output)].map(|price| price.map(f64::from))
}

fn case(rate: &Rate) -> Case {
    Case {
        fast: rate.mode == Mode::Fast,
        long_prompt: rate.min_prompt_tokens,
        peak_hours: rate.weekday_hours_utc.clone(),
    }
}

fn official(book: &PriceBook, now: DateTime<Utc>) -> impl Iterator<Item = Row> + '_ {
    let started = move |period: &Period| period.from.is_none_or(|from| from <= now);
    book.models.iter().map(move |(key, model)| {
        let (platform, name) = key.split_once('/').unwrap_or(("", key));
        let count = model
            .periods
            .iter()
            .filter(|period| started(period))
            .count();
        let base = |period: &Period| {
            let rate = period
                .rates
                .iter()
                .find(|rate| case(rate) == Case::default());
            rate.map_or([None; 3], prices)
        };
        let active = count.checked_sub(1);
        let history = model.periods.iter().enumerate().rev();
        let history = history.map(|(ix, period)| Since {
            from: period.from,
            active: active == Some(ix),
            rates: period
                .rates
                .iter()
                .map(|rate| (case(rate), prices(rate)))
                .collect(),
            source: period.source.clone(),
        });
        Row {
            key: key.clone(),
            model: name.into(),
            kind: Kind::Official {
                platform: platform.into(),
                now: active.map_or([None; 3], |ix| base(&model.periods[ix])),
                changes: count.saturating_sub(1),
                next: model.periods.get(count).and_then(|period| period.from),
                history: history.collect(),
            },
        }
    })
}

/// 自訂的價格在最前面。
pub fn rows(table: &PriceTable, now: DateTime<Utc>) -> Vec<Row> {
    let own = table.own.models.iter().map(|own| Row {
        key: own.name.clone(),
        model: own.name.clone(),
        kind: match &own.price {
            OwnPrice::Fixed(rates) => {
                Kind::Own([rates.input, rates.cache_input, rates.output].map(Some))
            }
            OwnPrice::SameAs(model) => Kind::SameAs(model.clone()),
        },
    });
    own.chain(official(&table.book, now)).collect()
}

/// 忽略大小寫、空白與符號，`opus 5.6` 可以找到 `claude-opus-5-6`。
pub fn plain(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// 單價最多六位小數，至少兩位。
pub fn unit(price: Option<f64>) -> String {
    let Some(price) = price else {
        return "—".into();
    };
    let text = format!("{price:.6}");
    let (whole, digits) = text.split_once('.').unwrap_or((&text, ""));
    format!("${whole}.{:0<2}", digits.trim_end_matches('0'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use token_usage_insights::{
        prices::feed::FeedStatus,
        pricing_config::{OwnModel, OwnPrices},
    };

    fn table() -> PriceTable {
        let book = r#"{"schema": 1, "revision": 1, "generated_at": "2026-12-01T00:00:00Z", "aliases": {},
            "models": {"openai/gpt-9": {"periods": [
                {"rates": [{"input": 4, "output": 8}]},
                {"from": "2026-11-01T00:00:00Z", "source": "公告", "rates": [
                    {"mode": "fast", "input": 6, "cache_read": 0.6, "output": 12},
                    {"input": 3, "cache_read": 0.3, "output": 6},
                    {"input": 5, "output": 9, "min_prompt_tokens": 200001}]},
                {"from": "2027-01-01T00:00:00Z", "rates": [{"input": 9, "output": 9}]}]}}}"#;
        PriceTable {
            own: OwnPrices {
                models: vec![OwnModel {
                    name: "team".into(),
                    price: OwnPrice::SameAs("gpt-9".into()),
                }],
                ..OwnPrices::default()
            },
            update: FeedStatus::default(),
            book: PriceBook::parse(book.as_bytes()).unwrap(),
        }
    }

    #[test]
    fn a_model_shows_the_price_in_force_and_what_comes_next() {
        let rows = rows(&table(), "2026-12-24T00:00:00Z".parse().unwrap());
        assert_eq!(rows[0].kind, Kind::SameAs("gpt-9".into()));
        let Kind::Official {
            platform,
            now,
            changes,
            next,
            history,
        } = &rows[1].kind
        else {
            panic!("{:?}", rows[1]);
        };
        assert_eq!(
            (platform.as_str(), rows[1].model.as_str()),
            ("openai", "gpt-9")
        );
        // 快速模式與長提示不是標準價。
        assert_eq!(*now, [Some(3.0), Some(0.3), Some(6.0)]);
        assert_eq!(*changes, 1);
        assert_eq!(*next, "2027-01-01T00:00:00Z".parse().ok());
        let active: Vec<_> = history.iter().map(|since| since.active).collect();
        assert_eq!(active, [false, true, false]);
        assert!(history[1].rates[0].0.fast);
        assert_eq!(history[1].rates[2].0.long_prompt, 200_001);
        assert_eq!(history[2].from, None);
    }

    #[test]
    fn prices_keep_their_small_digits() {
        let shown = [
            Some(3.0),
            Some(0.075),
            Some(0.0145),
            Some(12.5),
            Some(0.0),
            None,
        ];
        assert_eq!(
            shown.map(unit),
            ["$3.00", "$0.075", "$0.0145", "$12.50", "$0.00", "—"]
        );
        assert_eq!(plain("Opus 5.6"), "opus56");
    }
}
