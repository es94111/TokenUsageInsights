//! 官方價格檔：每個價格都有生效時間，一律用「用量發生的時間」查價。
//!
//! 新價格只會新增一個時段，不會改到更早的用量。找不到價格的模型回報為未計價，
//! 不套用名稱相近的模型，也不算成 0 元。

pub mod feed;
pub mod matcher;

use chrono::{DateTime, Datelike, Timelike, Utc};
use matcher::PriceIndex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

/// 美元／每百萬 token，以百萬分之一美元的整數保存；同一批用量在每台電腦都得到相同金額。
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Price(u64);

impl TryFrom<f64> for Price {
    type Error = String;

    fn try_from(usd: f64) -> Result<Self, String> {
        let scaled = usd * 1e6;
        let rounded = scaled.round();
        if !(0.0..=1e10).contains(&rounded) || (scaled - rounded).abs() > 1e-3 {
            return Err(format!("價格超出範圍或小數超過六位: {usd}"));
        }
        Ok(Self(rounded as u64))
    }
}

impl From<Price> for f64 {
    fn from(price: Price) -> Self {
        price.0 as f64 / 1e6
    }
}

impl Price {
    /// 單位是 1e-12 美元。
    fn times(self, tokens: u64) -> u128 {
        u128::from(self.0) * u128::from(tokens)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Standard,
    Fast,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    #[serde(default, skip_serializing_if = "is_default")]
    pub mode: Mode,
    /// 提示達到這個 token 數時，整個請求改用這一列。「超過 272K」寫成 272001。
    #[serde(default, skip_serializing_if = "is_default")]
    pub min_prompt_tokens: u64,
    /// 尖峰價：只在週一到週五的這些 UTC 小時適用，例如 `[[12, 18]]`。
    #[serde(default, skip_serializing_if = "is_default")]
    pub weekday_hours_utc: Vec<(u32, u32)>,
    pub input: Price,
    pub output: Price,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<Price>,
    /// 保存時間（`5m`、`30m`、`1h`、`12h` 或 `default`）對應的寫入價格。
    #[serde(default, skip_serializing_if = "is_default")]
    pub cache_write: BTreeMap<String, Price>,
}

impl Rate {
    fn applies(&self, mode: Mode, prompt_tokens: u64, at: DateTime<Utc>) -> bool {
        let in_hours = self.weekday_hours_utc.is_empty()
            || at.weekday().num_days_from_monday() < 5
                && self
                    .weekday_hours_utc
                    .iter()
                    .any(|(start, end)| (*start..*end).contains(&at.hour()));
        self.mode == mode && self.min_prompt_tokens <= prompt_tokens && in_hours
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    /// 省略代表模型上市起。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<DateTime<Utc>>,
    /// 官方沒有公告確切時間時，這段期間的用量標示為推估。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertain: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub rates: Vec<Rate>,
    /// 公告出處，只顯示文字，程式不會開啟。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrices {
    /// 依生效時間由舊到新排列。
    pub periods: Vec<Period>,
    /// 官方有、但這個格式無法表達的規則，例如排除國定假日。有值時費用標示為推估。
    #[serde(default, skip_serializing_if = "is_default")]
    pub not_modeled: Vec<String>,
}

/// `models` 的鍵是「付費平台/模型」。同一個模型在不同平台的價格可能不同。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PriceBook {
    pub schema: u32,
    /// 只增不減；較小的版本代表檔案被換回舊版。
    pub revision: u64,
    pub generated_at: DateTime<Utc>,
    pub models: BTreeMap<String, ModelPrices>,
    /// 完整名稱對應到 `models` 的鍵，不支援萬用字元。
    pub aliases: BTreeMap<String, String>,
    /// 舊的發布端把還沒確認的改價記在這裡，現在另外存放。保留欄位才讀得懂舊檔案。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending: BTreeMap<String, (DateTime<Utc>, DateTime<Utc>)>,
}

/// 隨程式發行的價格檔；第一次下載之前與離線時使用。
const BUNDLED: &str = include_str!("../../prices/v1.json");
const SCHEMA: u32 = 1;

static CURRENT: LazyLock<RwLock<Arc<PriceIndex>>> =
    LazyLock::new(|| RwLock::new(Arc::new(PriceIndex::new(PriceBook::bundled()))));

/// 目前使用的價格。同一份報表必須從頭到尾使用同一個回傳值。
pub fn current() -> Arc<PriceIndex> {
    CURRENT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

impl PriceBook {
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            schema: SCHEMA,
            revision: 0,
            generated_at: DateTime::UNIX_EPOCH,
            models: BTreeMap::new(),
            aliases: BTreeMap::new(),
            pending: BTreeMap::new(),
        }
    }

    pub fn bundled() -> Self {
        Self::parse(BUNDLED.as_bytes()).expect("隨程式發行的價格檔必須正確")
    }

    /// 內容不完整時整份拒絕，不使用其中一部分。
    pub fn parse(content: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct SchemaOnly {
            schema: u32,
        }

        let describe = |error: serde_json::Error| format!("價格檔格式錯誤: {error}");
        // 先只看版本：新版可能改了其他欄位，直接解析會被誤判成檔案損壞。
        let SchemaOnly { schema } = serde_json::from_slice(content).map_err(describe)?;
        if schema != SCHEMA {
            return Err(format!("不支援的價格檔版本 {schema}，請更新程式"));
        }
        let book: Self = serde_json::from_slice(content).map_err(describe)?;
        for (key, prices) in &book.models {
            prices
                .check()
                .map_err(|reason| format!("{key}: {reason}"))?;
        }
        match book
            .aliases
            .iter()
            .find(|(_, key)| !book.models.contains_key(*key))
        {
            Some((alias, key)) => Err(format!("別名 {alias} 指向不存在的 {key}")),
            None => Ok(book),
        }
    }
}

impl ModelPrices {
    /// 某個時間點適用的價格列。
    pub fn rates_at(&self, at: DateTime<Utc>) -> &[Rate] {
        let period = self
            .periods
            .iter()
            .rfind(|period| period.from.is_none_or(|from| from <= at));
        period.map_or(&[], |period| &period.rates)
    }

    fn check(&self) -> Result<(), &'static str> {
        let in_order = self
            .periods
            .windows(2)
            .all(|pair| pair[1].from.is_some() && pair[0].from < pair[1].from);
        if self.periods.is_empty() || !in_order {
            return Err("時段沒有依時間排列");
        }
        let has_base = |period: &Period| {
            period.rates.iter().any(|rate| {
                rate.mode == Mode::Standard
                    && rate.min_prompt_tokens == 0
                    && rate.weekday_hours_utc.is_empty()
            })
        };
        if !self.periods.iter().all(has_base) {
            return Err("缺少基本價格");
        }
        Ok(())
    }
}

/// 四種 token 互不重疊。
#[derive(Clone, Copy, Debug, Default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// 保存 5 或 30 分鐘。
    pub cache_write_short: u64,
    /// 保存 1 或 12 小時。
    pub cache_write_long: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Usage<'a> {
    pub agent: &'a str,
    pub model: &'a str,
    pub at: DateTime<Utc>,
    pub tokens: Tokens,
    /// 這一列合併了多次請求，無法得知單次的提示長度。
    pub merged: bool,
}

/// 費用只是推估的原因。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Doubt {
    /// 改價的確切時間沒有公告。
    ChangeTime,
    /// 記錄沒有寫明是向哪個平台付費。
    Platform,
    /// 帶日期的版本，以沒有日期的模型計價。
    DatedVersion,
    /// 合併了多次請求，可能誤用長提示的價格。
    MergedRequests,
    /// 官方規則中有無法表達的部分。
    NotModeled,
    /// 沒有對應的快取價格，以一般輸入計價。
    CachePrice,
    /// 供應商的快取寫入比較貴，但工具沒有記錄寫入了多少。
    CacheWrites,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Charge {
    pub key: String,
    /// 單位是 1e-12 美元。
    pub pico_usd: u128,
    /// 空的代表可以確定。
    pub doubts: Vec<Doubt>,
}

impl Charge {
    pub fn usd(&self) -> f64 {
        self.pico_usd as f64 / 1e12
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unpriced {
    NoModelName,
    UnknownModel,
    /// 有這個模型，但沒有公告這種模式的價格。
    NoRate,
    /// 用量早於已知的第一個價格。
    BeforeFirstPrice,
}

/// 官方沒有公告這些模型「快速模式＋長提示」的價格。價格檔曾用倍率推算這一列，已發布的
/// 歷史不可以改寫，所以在這裡略過。
const NO_FAST_LONG_PROMPTS: [&str; 2] = ["openai/gpt-5.4", "openai/gpt-5.5"];

/// 這些工具會記錄快取寫入，沒有寫入就是真的沒有。
const RECORDS_CACHE_WRITES: [&str; 4] = ["claude", "codex", "pi", "omp"];

impl ModelPrices {
    fn charge(
        &self,
        key: &str,
        mode: Mode,
        usage: &Usage,
        doubts: &mut Vec<Doubt>,
    ) -> Result<u128, Unpriced> {
        let period = self
            .periods
            .iter()
            .rfind(|period| period.from.is_none_or(|from| from <= usage.at))
            .ok_or(Unpriced::BeforeFirstPrice)?;
        let tokens = usage.tokens;
        let prompt = tokens
            .input
            .saturating_add(tokens.cache_read)
            .saturating_add(tokens.cache_write_short)
            .saturating_add(tokens.cache_write_long);
        let listed = |mode: Mode| {
            let announced = |rate: &&Rate| {
                mode == Mode::Standard
                    || rate.min_prompt_tokens == 0
                    || !NO_FAST_LONG_PROMPTS.contains(&key)
            };
            period
                .rates
                .iter()
                .filter(move |rate| rate.applies(mode, prompt, usage.at))
                .filter(announced)
                .max_by_key(|rate| (rate.min_prompt_tokens, !rate.weekday_hours_utc.is_empty()))
        };
        let rate = listed(mode).ok_or(Unpriced::NoRate)?;
        // 長提示另有價格，但沒有公告快速模式的長提示價格時，不可以用短提示的價格代替。
        if rate.min_prompt_tokens == 0
            && listed(Mode::Standard).is_some_and(|usual| usual.min_prompt_tokens > 0)
        {
            return Err(Unpriced::NoRate);
        }

        let mut uncertain = self.periods.iter().filter_map(|period| period.uncertain);
        if uncertain.any(|(start, end)| (start..end).contains(&usage.at)) {
            doubts.push(Doubt::ChangeTime);
        }
        if usage.merged && rate.min_prompt_tokens > 0 {
            doubts.push(Doubt::MergedRequests);
        }
        if !self.not_modeled.is_empty() {
            doubts.push(Doubt::NotModeled);
        }
        let writes = tokens.cache_write_short + tokens.cache_write_long;
        let costs_more = rate.cache_write.values().any(|price| *price > rate.input);
        // 第一次呼叫只有寫入、沒有讀取，所以不能用有沒有讀取快取來判斷。
        if !RECORDS_CACHE_WRITES.contains(&usage.agent)
            && costs_more
            && tokens.input > 0
            && writes == 0
        {
            doubts.push(Doubt::CacheWrites);
        }

        let mut cached = |price: Option<Price>, no_surcharge: bool, count: u64| {
            if count > 0 && price.is_none() && !no_surcharge {
                doubts.push(Doubt::CachePrice);
            }
            price.unwrap_or(rate.input).times(count)
        };
        let write = |labels: [&str; 3]| {
            labels
                .iter()
                .find_map(|label| rate.cache_write.get(*label).copied())
        };
        // 沒有列出寫入價格的供應商，寫入就是一般輸入，不是缺資料。
        let free_write = rate.cache_write.is_empty();
        Ok(rate.input.times(tokens.input)
            + rate.output.times(tokens.output)
            + cached(rate.cache_read, false, tokens.cache_read)
            + cached(
                write(["5m", "30m", "default"]),
                free_write,
                tokens.cache_write_short,
            )
            + cached(
                write(["1h", "12h", "default"]),
                free_write,
                tokens.cache_write_long,
            ))
    }
}

#[cfg(test)]
mod tests;
